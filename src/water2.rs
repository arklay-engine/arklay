//! RE 2's water objects (`Mizu_trans`, 0x4C7DE0): a surface is a grid of
//! square cells, two triangles each, and the original draws only the cells
//! whose middle is in the shown cut's view quad. A cell with a body in it is
//! drawn again in finer pieces (`Mizu_div_ck`, 0x4C81A0), as many of them as
//! the room's `mizu_div_set` allows.

use crate::anim::Mat4x3;
use crate::model::TmdObject;
use crate::objects::ObjectAsset;
use crate::render::Camera;

/// A cell's side.
const CELL: i32 = 1800;

/// Each object `Type`'s columns and rows (0x52E2E0).
const SIZE: [[u8; 2]; 15] = [
    [8, 7],
    [2, 4],
    [2, 11],
    [2, 5],
    [11, 10],
    [2, 12],
    [3, 11],
    [2, 12],
    [3, 13],
    [3, 5],
    [1, 2],
    [1, 1],
    [3, 14],
    [4, 10],
    [4, 8],
];

/// The cells a row of a grid has, its first the highest bit (0x52E310, from
/// the word 0x52E300 names): all of them, but in these two.
fn row_cells(kind: usize, row: usize) -> u16 {
    const HARBOUR: [u16; 7] = [0x3F00, 0x3E00, 0x3C00, 0x7C00, 0x7C00, 0x7C00, 0xFC00];
    const JUNCTION: [u16; 10] = [
        0x0600, 0x3FE0, 0x3FE0, 0x1F80, 0x1F80, 0x1F80, 0xFF80, 0xFF80, 0xF000, 0xF000,
    ];
    match kind {
        0 => HARBOUR[row],
        4 => JUNCTION[row],
        _ => u16::MAX,
    }
}

/// The quads of a cell drawn in finer pieces (0x52E410): the four corners of
/// each, across and along the cell in 18ths of it. They cover it once.
const PIECES: [[[u8; 2]; 4]; 13] = [
    [[18, 18], [12, 15], [0, 18], [6, 15]],
    [[3, 12], [3, 6], [0, 18], [0, 0]],
    [[12, 3], [18, 0], [6, 3], [0, 0]],
    [[18, 18], [18, 0], [15, 12], [15, 6]],
    [[6, 15], [6, 12], [0, 18], [3, 12]],
    [[6, 6], [6, 3], [3, 6], [0, 0]],
    [[15, 6], [18, 0], [12, 6], [12, 3]],
    [[18, 18], [15, 12], [12, 15], [12, 12]],
    [[12, 15], [12, 12], [6, 15], [6, 12]],
    [[6, 12], [6, 6], [3, 12], [3, 6]],
    [[12, 6], [12, 3], [6, 6], [6, 3]],
    [[15, 12], [15, 6], [12, 12], [12, 6]],
    [[12, 12], [12, 6], [6, 12], [6, 6]],
];

/// Each cell of a surface in its model's order: its column and its row.
fn cells(kind: usize) -> impl Iterator<Item = [usize; 2]> {
    let [columns, rows] = SIZE.get(kind).copied().unwrap_or_default();
    (0..usize::from(rows)).flat_map(move |row| {
        (0..usize::from(columns))
            .filter(move |&column| row_cells(kind, row) & 0x8000 >> column != 0)
            .map(move |column| [column, row])
    })
}

/// The cell of the surface at `pos` that has `body` in it (`Mizu_div_main`,
/// 0x4C8260), whatever its height: over a hole of the grid, none.
pub fn cell_of(kind: u16, pos: [i32; 3], turn: i16, body: [i32; 3]) -> Option<usize> {
    let (x, z) = (body[0] - pos[0], body[2] - pos[2]);
    let (across, along) = match turn >> 10 & 3 {
        0 => (x, z),
        1 => (-z, x),
        2 => (-x, -z),
        _ => (z, -x),
    };
    let at = |offset: i32| {
        usize::try_from(offset)
            .ok()
            .map(|offset| offset / CELL as usize)
    };
    let cell = [at(across)?, at(along)?];
    cells(usize::from(kind)).position(|of| of == cell)
}

/// The cells of a surface `Mizu_trans` leaves out, a bit each in the order
/// its model has them, for an object of `kind` at `pos`, turned by `turn`,
/// in the room and the live cut. The cells it draws as flat quads of the
/// screen instead ([`flat_cells`]) stay in the model.
pub fn hidden_cells(
    kind: u16,
    pos: [i32; 3],
    turn: i16,
    room: (u8, u8),
    cut: usize,
    in_view: impl Fn([i32; 3]) -> bool,
) -> u128 {
    let kind = usize::from(kind);
    let Some(&[columns, rows]) = SIZE.get(kind) else {
        return 0;
    };
    // The way the grid runs from the object's place, by its quarter turn. An
    // odd one swaps the axes: its columns run along Z.
    let quarter = turn >> 10 & 3;
    let step_x = if quarter < 2 { CELL } else { -CELL };
    let step_z = if matches!(quarter, 0 | 3) {
        CELL
    } else {
        -CELL
    };
    let mut hidden = 0;
    let mut cell = 0;
    for row in 0..usize::from(rows) {
        for column in 0..usize::from(columns) {
            if row_cells(kind, row) & 0x8000 >> column == 0 {
                continue;
            }
            let (along_x, along_z) = match quarter & 1 {
                0 => (column as i32, row as i32),
                _ => (row as i32, column as i32),
            };
            let middle = [
                pos[0] + step_x / 2 + along_x * step_x,
                pos[1],
                pos[2] + step_z / 2 + along_z * step_z,
            ];
            if !in_view(middle) {
                hidden |= 1 << cell;
            }
            cell += 1;
        }
    }
    let always: &[u32] = match (room.0, room.1, cut) {
        (4, 0x08, 2 | 3) => &[0x1A, 0x1B, 0x3F],
        (4, 0x08, 4 | 10) => &[0x3F],
        (4, 0x0A, 10) => &[5],
        _ => &[],
    };
    always.iter().fold(hidden, |bits, cell| bits | 1 << cell)
}

/// The cells `Mizu_trans` draws as flat quads of the screen in the room and
/// the live cut (`Mizu_sub0`, 0x43E4C0). arklay draws them as they are, but a
/// body in one doesn't divide it: `Mizu_sub0` has turned the cell away before
/// `Mizu_div_main` asks.
pub fn flat_cells(room: (u8, u8), cut: usize) -> &'static [usize] {
    match (room.0, room.1, cut) {
        (4, 0x08, 3) => &[0x20, 0x27, 0x28, 0x3B, 0x3E],
        (4, 0x08, 2 | 4 | 10) => &[0x3B, 0x3E],
        (4, 0x0A, 10) => &[3, 4, 10],
        _ => &[],
    }
}

/// `Mizu_sub1` and `Mizu_sub2` on each cell whose bit in `turned` isn't as
/// `hidden` has it: two corners of its triangles trade places, so a hidden
/// one faces away and the cull drops it.
pub fn turn_cells(object: &mut TmdObject, turned: &mut u128, hidden: u128) {
    let mut change = *turned ^ hidden;
    while change != 0 {
        let cell = change.trailing_zeros() as usize;
        change &= change - 1;
        for prim in object.prims.iter_mut().skip(cell * 2).take(2) {
            prim.vertices.swap(0, 1);
            prim.uv.swap(0, 1);
            prim.normals.swap(0, 1);
            prim.uv_nudge.swap(0, 1);
        }
    }
    *turned = hidden;
}

/// Whether any cell of the surface faces `camera`, drawn at `world` in the
/// room (`Mizu_ck_visible`, 0x43EC30): whether its first three corners turn
/// the right way on the screen, wherever they are. `Mizu_trans` leaves the
/// whole of one that faces away, as it does from below, as it was and
/// undrawn: its hidden cells, turned over, would be the ones to show.
pub fn faces(asset: &ObjectAsset, world: &Mat4x3, camera: &Camera) -> bool {
    let Some(object) = asset.model.objects.first() else {
        return false;
    };
    let view = (camera.set_view()).comp(&crate::player2::Matrix::of_drawn(world));
    let own = object.prims.len() - asset.divided_cells.len() * PIECES.len() * 2;
    let mut quads = object.prims[..own].iter().step_by(2).enumerate();
    quads.any(|(cell, prim)| {
        let [a, b, c] = prim.vertices.map(|index| {
            let vertex = object.vertices.get(usize::from(index));
            let point = vertex.copied().unwrap_or_default().map(i32::from);
            camera.rot_trans_pers(&view, point).0.map(i64::from)
        });
        let turn = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        // The model's own quad, before [`turn_cells`] turned it.
        let turned = asset.turned_cells.checked_shr(cell as u32).unwrap_or(0) & 1 != 0;
        if turned { turn < 0 } else { turn > 0 }
    })
}

/// Draw the cells `now` in `PIECES`, after the surface's own polygons, in
/// place of those `divided` has. Each piece shows its share of the texture's
/// first 128 by 127 texels, where a cell of the model shows 64 by 64: the
/// water under a body is twice as fine.
pub fn divide(object: &mut TmdObject, divided: &mut Vec<usize>, kind: u16, now: &[usize]) {
    if divided == now {
        return;
    }
    const CORNERS: usize = PIECES.len() * 4;
    const TRIANGLES: usize = PIECES.len() * 2;
    let own = |len: usize, each: usize| len.saturating_sub(divided.len() * each);
    object
        .vertices
        .truncate(own(object.vertices.len(), CORNERS));
    object.prims.truncate(own(object.prims.len(), TRIANGLES));
    divided.clear();
    for &cell in now {
        let Some([column, row]) = cells(usize::from(kind)).nth(cell) else {
            continue;
        };
        let Some(like) = object.prims.get(cell * 2).cloned() else {
            continue;
        };
        for piece in PIECES {
            let first = object.vertices.len() as u16;
            for [across, along] in piece {
                let at =
                    |cell: usize, part: u8| (cell as i32 * CELL + i32::from(part) * 100) as i16;
                object
                    .vertices
                    .push([at(column, across), 0, at(row, along)]);
            }
            for fan in [[0usize, 1, 2], [1, 3, 2]] {
                object.prims.push(crate::model::TmdPrim {
                    vertices: fan.map(|corner| first + corner as u16),
                    normals: [like.normals[0]; 3],
                    uv: fan.map(|corner| {
                        let [across, along] = piece[corner].map(u16::from);
                        [(across * 127 / 18) as u8, (along * 126 / 18) as u8]
                    }),
                    uv_nudge: [0; 3],
                    ..like.clone()
                });
            }
        }
        divided.push(cell);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ELSEWHERE: (u8, u8) = (3, 4);

    fn cells(kind: u16, turn: i16) -> Vec<[i32; 3]> {
        let seen = std::cell::RefCell::new(Vec::new());
        hidden_cells(kind, [100, -5, 200], turn, ELSEWHERE, 0, |at| {
            seen.borrow_mut().push(at);
            true
        });
        seen.into_inner()
    }

    /// Every room's surface has two triangles a cell.
    #[test]
    fn a_grid_has_as_many_cells_as_its_model_has_quads() {
        let counts: Vec<usize> = (0..15).map(|kind| cells(kind, 0).len()).collect();
        assert_eq!(
            counts,
            [36, 8, 22, 10, 64, 24, 33, 24, 39, 15, 2, 1, 42, 40, 32]
        );
    }

    #[test]
    fn a_grid_runs_from_its_object_by_the_quarter_turn() {
        let first_three = |turn| cells(1, turn)[..3].to_vec();
        assert_eq!(
            first_three(0),
            [[1000, -5, 1100], [2800, -5, 1100], [1000, -5, 2900]]
        );
        assert_eq!(
            first_three(0x400),
            [[1000, -5, -700], [1000, -5, -2500], [2800, -5, -700]]
        );
        assert_eq!(
            first_three(0x800),
            [[-800, -5, -700], [-2600, -5, -700], [-800, -5, -2500]]
        );
        assert_eq!(
            first_three(-0x400),
            [[-800, -5, 1100], [-800, -5, 2900], [-2600, -5, 1100]]
        );
        // The harbour's first cell is its first row's third.
        assert_eq!(cells(0, 0)[0], [4600, -5, 1100]);
    }

    #[test]
    fn a_cell_out_of_the_cuts_view_is_hidden() {
        let hidden = |room, cut| hidden_cells(1, [0; 3], 0, room, cut, |at| at[2] < 3600);
        assert_eq!(hidden(ELSEWHERE, 2), 0b1111_0000);
        // Room 408's own cells, whatever its view quad.
        let channel = (4, 8);
        assert_eq!(hidden(channel, 2), 1 << 63 | 0b11 << 26 | 0b1111_0000);
        assert_eq!(hidden(channel, 5), 0b1111_0000);
    }

    /// A body is in the cell whose middle [`hidden_cells`] asks about, at
    /// each quarter turn.
    #[test]
    fn a_body_is_in_the_cell_round_it() {
        for turn in [0, 0x400, 0x800, -0x400] {
            for (cell, middle) in cells(0, turn).into_iter().enumerate() {
                for off in [[0, 0], [-899, 899], [899, -899]] {
                    let body = [middle[0] + off[0], -3000, middle[2] + off[1]];
                    assert_eq!(cell_of(0, [100, -5, 200], turn, body), Some(cell));
                }
            }
        }
        // Off the grid on each side, and over the harbour's first hole.
        let at = |x, z| cell_of(0, [100, -5, 200], 0, [x, 0, z]);
        assert_eq!([at(3700, 100), at(100 + 8 * 1800, 1100)], [None, None]);
        assert_eq!([at(3700, 200), at(3699, 200)], [Some(0), None]);
        assert_eq!(at(4600, 200 + 7 * 1800), None);
    }

    fn prim(first: u16) -> crate::model::TmdPrim {
        crate::model::TmdPrim {
            vertices: [first, first + 1, first + 2],
            normals: [0; 3],
            uv: [[0; 2]; 3],
            clut: 0,
            tsb: 0,
            textured: true,
            blend: true,
            mix: crate::model::PacketMix::SourceColour,
            raw_y: false,
            flat_color: None,
            quad: None,
            uv_nudge: [0; 3],
        }
    }

    /// `Mizu_trans`' calls of `Mizu_sub0`, by the room and the cut.
    #[test]
    fn rooms_408_and_40a_draw_some_cells_flat() {
        for (room, cut, flat) in [
            (0x08, 1, &[][..]),
            (0x08, 2, &[0x3B, 0x3E]),
            (0x08, 3, &[0x20, 0x27, 0x28, 0x3B, 0x3E]),
            (0x08, 4, &[0x3B, 0x3E]),
            (0x08, 10, &[0x3B, 0x3E]),
            (0x0A, 9, &[]),
            (0x0A, 10, &[3, 4, 10]),
        ] {
            assert_eq!(flat_cells((4, room), cut), flat, "{room:x} cut {cut}");
        }
        assert!(flat_cells((3, 0x0A), 10).is_empty());
    }

    /// The pieces cover their cell once, facing as the model's quads do, with
    /// the whole texture over it, and go when the body leaves the cell.
    #[test]
    fn a_divided_cell_is_drawn_in_thirteen_quads() {
        let mut object = TmdObject {
            vertices: vec![[0; 3]; 8],
            prims: (0..16).map(|index| prim(index * 3)).collect(),
            ..TmdObject::default()
        };
        object.prims[10].clut = 7;
        let drawn = object.clone();
        let mut divided = Vec::new();
        // Kind 1 has two columns: cell 5 is the second of the third row.
        divide(&mut object, &mut divided, 1, &[5]);
        assert_eq!(divided, [5]);
        assert_eq!(object.prims[..16], drawn.prims);
        assert_eq!((object.prims.len(), object.vertices.len()), (42, 60));
        let mut twice_area = 0;
        for prim in &object.prims[16..] {
            assert_eq!((prim.clut, prim.mix), (7, drawn.prims[0].mix));
            let [a, b, c] = prim.vertices.map(|index| {
                let [x, y, z] = object.vertices[usize::from(index)].map(i32::from);
                assert_eq!(y, 0);
                assert!((1800..=3600).contains(&x) && (3600..=5400).contains(&z));
                [x, z]
            });
            let turn = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            // The model's: from its corner along the rows, then across.
            assert!(turn <= 0);
            twice_area -= turn;
            for (&index, uv) in prim.vertices.iter().zip(prim.uv) {
                let [x, _, z] = object.vertices[usize::from(index)].map(i32::from);
                assert_eq!(i32::from(uv[0]), (x - 1800) / 100 * 127 / 18);
                assert_eq!(i32::from(uv[1]), (z - 3600) / 100 * 7);
            }
        }
        assert_eq!(twice_area, 2 * 1800 * 1800);

        divide(&mut object, &mut divided, 1, &[0, 5]);
        assert_eq!((object.prims.len(), object.vertices.len()), (68, 112));
        divide(&mut object, &mut divided, 1, &[]);
        assert_eq!(object, drawn);
    }

    /// A surface faces a camera above it and not one below, whichever of its
    /// cells are turned over or in pieces.
    #[test]
    fn a_surface_seen_from_below_faces_away() {
        let mut object = TmdObject::default();
        for row in 0..4i16 {
            for column in 0..2i16 {
                let first = object.vertices.len() as u16;
                for [across, along] in [[0, 0], [0, 1], [1, 0], [1, 1]] {
                    (object.vertices).push([(column + across) * 1800, 0, (row + along) * 1800]);
                }
                for fan in [[0, 1, 2], [1, 3, 2]] {
                    object.prims.push(crate::model::TmdPrim {
                        vertices: fan.map(|corner| first + corner),
                        ..prim(0)
                    });
                }
            }
        }
        let mut asset = ObjectAsset {
            pair_index: 0,
            model: crate::model::Tmd {
                objects: vec![object],
            },
            texture: crate::model::Texture8 {
                width: 0,
                height: 0,
                indices: Vec::new(),
                palettes: Vec::new(),
                stp: Vec::new(),
            },
            hd_name: None,
            turned_cells: 0,
            divided_cells: Vec::new(),
            colour_rows: None,
        };
        let world = Mat4x3 {
            r: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]],
            t: [500, -1000, 300],
        };
        let camera = |y| Camera::from_re2_view([1800, y, -4000], [1800, y / 2, 3000], 300);
        for hidden in [0, 0b1010_0001, 0xFF] {
            let ObjectAsset {
                model,
                turned_cells,
                divided_cells,
                ..
            } = &mut asset;
            let object = &mut model.objects[0];
            turn_cells(object, turned_cells, hidden);
            divide(
                object,
                divided_cells,
                1,
                if hidden == 0 { &[] } else { &[3] },
            );
            assert!(faces(&asset, &world, &camera(-5000)), "{hidden:b}");
            assert!(!faces(&asset, &world, &camera(3000)), "{hidden:b}");
            // One whose far end is up shows its face to an eye a little
            // under it, and one whose far end is down hides it from one a
            // little over it.
            for (angle, drawn) in [(0x100, true), (-0x100, false)] {
                let tilted = crate::player2::Matrix {
                    m: crate::player2::rot_matrix([angle, 0, 0]),
                    t: world.t,
                };
                for y in [-600, 600] {
                    assert_eq!(
                        faces(&asset, &tilted.drawn(), &camera(y)),
                        drawn,
                        "{angle} {y}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_turned_cell_turns_back() {
        let mut object = TmdObject {
            prims: (0..4).map(|index| prim(index * 3)).collect(),
            ..TmdObject::default()
        };
        let drawn = object.clone();
        let mut turned = 0;
        turn_cells(&mut object, &mut turned, 0b10);
        let first: Vec<u16> = object.prims.iter().map(|prim| prim.vertices[0]).collect();
        assert_eq!(first, [0, 3, 7, 10]);
        turn_cells(&mut object, &mut turned, 0b10);
        assert_eq!(object.prims[2].vertices, [7, 6, 8]);
        turn_cells(&mut object, &mut turned, 0);
        assert_eq!(object, drawn);
    }
}
