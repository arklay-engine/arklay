//! RE 2's water objects (`Mizu_trans`, 0x4C7DE0): a surface is a grid of
//! square cells, two triangles each, and the original draws only the cells
//! whose middle is in the shown cut's view quad.

use crate::model::TmdObject;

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

/// The cells of a surface `Mizu_trans` leaves out, a bit each in the order
/// its model has them, for an object of `kind` at `pos`, turned by `turn`,
/// in the room and the live cut. The cells it draws as flat quads of the
/// screen instead (`Mizu_sub0`, in rooms 408 and 40A) stay in the model.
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
            // The ring a quad is culled by.
            if let Some(quad) = &mut prim.quad {
                quad.swap(0, 1);
            }
        }
    }
    *turned = hidden;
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

    #[test]
    fn a_turned_cell_turns_back() {
        let prim = |first| crate::model::TmdPrim {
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
            quad: Some([first, first + 1, first + 3, first + 2]),
            uv_nudge: [0; 3],
        };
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
        assert_eq!(object.prims[2].quad, Some([7, 6, 9, 8]));
        turn_cells(&mut object, &mut turned, 0);
        assert_eq!(object, drawn);
    }
}
