//! RE 2's object colour changes (`Cc_work`, `0x980B00`): an object whose
//! `obj_model_set` asks for one has the palette of its texture turned, a
//! step every few ticks, as the water's shimmer, a flame's flicker or a
//! screen's roll.
//!
//! On the PlayStation a step copied sixteen colours of the texture's CLUT
//! over its first sixteen. The PC port makes a second texture of the first
//! with up to four palettes, each the first palette begun sixteen entries
//! further on (`Marni_color_change`, `0x43CE40`), and draws the object's
//! polygons with one of them (`FUN_0043e020`). The monitors of rooms 507 and
//! 612 it draws as a quad of their own instead, by the step: a piece of the
//! texture, or nearly black.

use crate::model::{PALETTE_ROW_LEN, PacketMix, Texture8};
use crate::objects::ObjectAsset;

/// The work's first byte: its texture's palette turns.
const COLOUR: u8 = 0x80;
/// The palettes `Marni_color_change` makes at most.
const MOST_PALETTES: u8 = 4;
/// A CLUT row's place in a polygon's `clut` word.
const CLUT_ROW: u16 = 0x1FF << 6;
/// The first row of the PlayStation's CLUTs.
const FIRST_ROW: usize = 480;
/// The rows a `clut` word can name from [`FIRST_ROW`].
const ROWS: usize = 32;

/// A room as `Get_room_id` gives it: the stage from 1 and the room. An Extreme
/// Battle room has the stage of the room it is made from (`RoomId::re2_stage`).
type StageRoom = (u8, u8);

/// Room 615, whose vial in the machine (object 6) is made of four palettes 32
/// entries apart whatever its steps, and whose step is halved to pick one.
const LAB_MACHINE: StageRoom = (6, 0x15);
/// Room 60A, whose flames are added to the picture (`DAT_00671754` 3).
const FLAMES: StageRoom = (6, 0x0A);
/// Room 507, whose objects 3 to 5 are the static of its monitor.
const POWER_MONITOR: StageRoom = (5, 0x07);
/// Room 612, whose objects 0 to 10 are the screens of its wall and monitor.
const WALL_OF_SCREENS: StageRoom = (6, 0x12);
/// What the GPU renderer, which draws the model and not its [`Screen`], shows
/// between two of a screen's pictures (`0x80808`).
const DARK: [u8; 4] = [8, 8, 8, 255];

/// A `Cc_work`, as `Obj_model_set` (`0x4E56B0`) makes one for an instruction
/// whose third byte has `0x80` or `0x40`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColourChange {
    /// The object it is for (`+0x48`).
    pub object: u8,
    /// `+0`: `0x80` for a colour change (`0x40`, a texture change, which no
    /// room asks for and nothing draws), and how it steps in the low bits.
    pub mode: u8,
    /// `+1`: the ticks counted.
    pub count: u8,
    /// `+2`: the ticks a step lasts.
    pub speed: u8,
    /// `+3`: the steps.
    pub steps: u8,
    /// `+0x38`: the step last taken, as the CLUT's x it stood for (16 a
    /// step).
    x: i16,
    /// How many palettes the object's texture had at the last `Tex_ctr`
    /// ([`make_palettes`]).
    palettes: u8,
    /// The palette the object's polygons were last given, once `Tex_ctr`
    /// has run.
    shown: Option<u8>,
    /// The last [`Picture::Cut`] a monitor's packet was given
    /// ([`Screen::last`]), on a tick that was drawn or not.
    last: Option<(u8, [[u8; 2]; 4])>,
}

impl ColourChange {
    pub fn new(object: u8, mode: u8, speed: u8, steps: u8) -> Self {
        Self {
            object,
            mode,
            count: 0,
            speed,
            steps,
            x: 0,
            palettes: 0,
            shown: None,
            last: None,
        }
    }

    /// `Col_chg_set` (`0x4E8F40`): the mode's low bits and the three bytes
    /// after it. The palettes made at the load stay as they are.
    pub fn set(&mut self, mode: u8, count: u8, speed: u8, steps: u8) {
        self.mode = self.mode & 0xC0 | mode;
        self.count = count;
        self.speed = speed;
        self.steps = steps;
    }

    /// How many palettes `Marni_color_change` makes for this work: as many
    /// as it has steps at the load.
    fn makes(&self, room: StageRoom) -> u8 {
        if room == LAB_MACHINE && self.object == 6 {
            MOST_PALETTES
        } else {
            self.steps.min(MOST_PALETTES)
        }
    }

    /// `Col_chg` (`0x4CC9E0`): the step for this tick, by the mode. 0 holds
    /// the step `steps` names; 1 counts up once and stays on the last; 2
    /// goes round; 3 counts up and 4 back down, each handing over to the
    /// other.
    fn step(&mut self) {
        let span = i32::from(self.steps) * i32::from(self.speed);
        let step = |count: u8, speed: u8| (i16::from(count.checked_div(speed).unwrap_or(0))) << 4;
        match self.mode & 0x7F {
            0 => self.x = i16::from(self.steps) << 4,
            1 => {
                self.x = step(self.count, self.speed);
                if i32::from(self.count) != span - 1 {
                    self.count = self.count.wrapping_add(1);
                }
            }
            2 => {
                self.x = step(self.count, self.speed);
                self.count = self.count.wrapping_add(1);
                if i32::from(self.count) == span {
                    self.count = 0;
                }
            }
            3 => {
                self.x = step(self.count, self.speed);
                self.count = self.count.wrapping_add(1);
                if i32::from(self.count) == span {
                    self.mode = COLOUR | 4;
                    self.count = self.count.wrapping_sub(self.speed);
                }
            }
            4 => {
                self.count = self.count.wrapping_sub(1);
                self.x = step(self.count, self.speed);
                if self.count == 0 {
                    self.mode = COLOUR | 3;
                    self.count = self.speed;
                }
            }
            _ => {}
        }
    }

    /// `Tex_ctr` (`0x4CC950`) on this work, each tick `Om_move` runs: its
    /// step, and the palette `FUN_0043e020` (`0x43E020`) gives the object's
    /// polygons for it, of the `palettes` its texture has.
    pub fn tick(&mut self, room: StageRoom, palettes: u8) {
        if self.mode & COLOUR == 0 {
            return;
        }
        self.step();
        self.palettes = palettes;
        let step = i32::from(self.x) / if room == LAB_MACHINE { 32 } else { 16 };
        self.shown = Some(match self.palettes {
            0 => 0,
            palettes => (step % i32::from(palettes)) as u8,
        });
        if let Some(Picture::Cut { row, uv }) = screen(room, self.object, i32::from(self.x)) {
            self.last = Some((row, uv));
        }
    }

    /// What the object's polygons are drawn with, once `Tex_ctr` has run.
    pub fn shown(&self, room: StageRoom) -> Option<Shown> {
        let palette = self.shown?;
        if let Some(picture) = screen(room, self.object, i32::from(self.x)) {
            let wall = room == WALL_OF_SCREENS;
            return Some(Shown::Screen {
                screen: Screen {
                    picture,
                    corners: if wall { [0, 3, 2, 1] } else { [0, 1, 2, 3] },
                    half: wall,
                    last: self.last,
                },
                striped: wall && self.palettes != 0,
            });
        }
        Some(Shown::Palette {
            palette,
            palettes: self.palettes,
            apart: if room == LAB_MACHINE && self.object == 6 {
                32
            } else {
                16
            },
            adds: room == FLAMES,
        })
    }
}

/// `Sce_col_chg_init` (`0x4E4180`), after the room's first pass of its
/// scripts: how many palettes `Marni_color_change` makes of each object's
/// texture. It makes them for the object the texture is of, by that object's
/// first colour change, and for no other object that shares the texture
/// (`owners`, [`crate::objects::ObjectTable::texture_owners`]). They outlast
/// the works: one made later finds them.
pub fn make_palettes(changes: &mut [ColourChange], room: StageRoom, owners: &[u8]) -> Vec<u8> {
    let mut made = vec![0; owners.len()];
    for change in (changes.iter_mut()).filter(|change| change.mode & COLOUR != 0) {
        change.x = 0;
        let object = usize::from(change.object);
        if owners.get(object) == Some(&change.object) && made[object] == 0 {
            made[object] = change.makes(room);
        }
    }
    (owners.iter())
        .map(|&owner| made.get(usize::from(owner)).copied().unwrap_or(0))
        .collect()
}

/// Whether CLUT row `row` of `texture` is one [`show`] made to go round: its
/// first begun 16 entries further on, or 32 or 48 with the ones before it
/// above. Room 615's, 32 apart, are the colour its vial takes instead, and
/// aren't.
pub fn is_round_row(texture: &Texture8, row: usize) -> bool {
    let (rows, _) = texture.palettes.as_chunks::<PALETTE_ROW_LEN>();
    let turned = |row: usize, by: usize| {
        let (first, made) = (&rows[0], &rows[row]);
        first[by..] == made[..PALETTE_ROW_LEN - by] && first[..by] == made[PALETTE_ROW_LEN - by..]
    };
    row < rows.len()
        && (1..usize::from(MOST_PALETTES))
            .filter(|&palette| palette <= row)
            .any(|palette| turned(row, 16 * palette) && turned(row - palette + 1, 16))
}

/// The piece of its texture a screen shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picture {
    /// Off: the last one, dimmed ([`Screen::last`]).
    Off,
    /// By its CLUT row and the texel at each vertex of the model's one quad.
    Cut { row: u8, uv: [[u8; 2]; 4] },
}

/// The packet `Om_disp` (`0x43D5D0`) draws a screen's object as: a sprite, not
/// a model. Its corners are whole pixels ([`crate::render::Camera::rot_trans_pers`])
/// at one depth, so its texels lie evenly across it, however it is turned, and
/// they are taken nearest and unlit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    pub picture: Picture,
    /// The model's vertices in the packet's order, which is a strip of two
    /// triangles (`ObjTexture_set_tmd`).
    pub corners: [u8; 4],
    /// Room 612's, blended by half (`0x100000`).
    pub half: bool,
    /// The last [`Picture::Cut`]'s row and texels, which a screen that is off
    /// still shows, by [`OFF_LEVEL`]: `FUN_0043e020` changes only the packet's
    /// type (`0x1004D`) and colour. `None` before the first, when the packet
    /// has no texture and `TransSprPoly` draws nothing.
    pub last: Option<(u8, [[u8; 2]; 4])>,
}

/// What a texel of a screen that is off is multiplied by, over 255: the
/// packet's colour, `0x080808`, doubled (`FUN_0040bcf0`).
pub const OFF_LEVEL: u8 = 0x10;

/// The screens `FUN_0043e020` draws as a quad (`ObjTexture_set_tmd`,
/// `0x43D190`, makes the packet), by the CLUT's x their step stands for:
/// `None` for any other object.
///
/// Room 507's flicker between dark and static, the static the other way up
/// every other time. Room 612's first six roll a strip of lines down the
/// screen, and its other five show three frames of static between dark ones.
fn screen(room: StageRoom, object: u8, x: i32) -> Option<Picture> {
    let lit = x & 0x10 != 0;
    // Room 612's quad has its vertices in the order 0, 3, 2, 1.
    let strip = |row, u: u8, v: u8| Picture::Cut {
        row,
        uv: [[u, v + 0x1F], [u + 0x40, v], [u + 0x40, v + 0x1F], [u, v]],
    };
    match (room, object) {
        (WALL_OF_SCREENS, 0..=5) => Some(strip(0, 0, (x / 16) as u8)),
        (WALL_OF_SCREENS, 6..=10) if lit => {
            let at = x % 0x60;
            let u = if at < 0x20 { 0 } else { 0x40 };
            Some(strip(1, u, ((at * 2 - 0x40) & 0x7F) as u8))
        }
        (POWER_MONITOR, 3..=5) if lit => Some(Picture::Cut {
            row: 0,
            uv: if x >> 5 & 1 == 0 {
                [[0x7E, 0xFE], [0, 0xFE], [0x7C, 0], [0, 0]]
            } else {
                [[0, 0], [0x7C, 0], [0, 0xFE], [0x7E, 0xFE]]
            },
        }),
        (WALL_OF_SCREENS, 6..=10) | (POWER_MONITOR, 3..=5) => Some(Picture::Off),
        _ => None,
    }
}

/// What [`ColourChange::shown`] says to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// One of the palettes made of the texture's first: how many, how many
    /// entries apart, and whether a blending object is added to the picture.
    Palette {
        palette: u8,
        palettes: u8,
        apart: u8,
        adds: bool,
    },
    /// A monitor's screen. `striped` when `Marni_color_change` has painted
    /// room 612's texture over (`stripe`).
    Screen { screen: Screen, striped: bool },
}

/// What [`show`] has done to an object's texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MadeRows {
    /// Palettes added after its own rows.
    Palettes {
        /// The row of palette 1; palette 0 is the texture's first row.
        first: usize,
        palettes: u8,
        apart: u8,
    },
    /// A row of `DARK`, and the texels painted over or not.
    Screen { dark: usize, striped: bool },
}

/// Draw `asset` as its colour change shows it.
pub fn show(asset: &mut ObjectAsset, shown: Shown) {
    if asset.texture.palettes.len() < PALETTE_ROW_LEN {
        return;
    }
    match shown {
        Shown::Palette {
            palette,
            palettes,
            apart,
            adds,
        } => show_palette(asset, palette, (palettes, apart), adds),
        Shown::Screen { screen, striped } => show_screen(asset, screen, striped),
    }
}

/// Draw `asset` with palette `palette` of the texture `Marni_color_change`
/// makes: palette `n` is the texture's first CLUT row begun `n * apart`
/// entries further on, going round at 256. They are added to the texture as
/// rows after its own, once, and every polygon takes the row. (The original
/// gives the palette to the model's first group of polygons, by CLUT and
/// page; every model with a work has the one group.)
fn show_palette(asset: &mut ObjectAsset, palette: u8, (palettes, apart): (u8, u8), adds: bool) {
    let texture = &mut asset.texture;
    let first = match asset.colour_rows {
        Some(MadeRows::Palettes { first, .. }) => first,
        _ => texture.palettes.len() / PALETTE_ROW_LEN,
    };
    if first + usize::from(palettes) > ROWS {
        return;
    }
    let made = MadeRows::Palettes {
        first,
        palettes,
        apart,
    };
    if asset.colour_rows != Some(made) {
        texture.palettes.truncate(first * PALETTE_ROW_LEN);
        texture.stp.truncate(first * PALETTE_ROW_LEN);
        for palette in 1..usize::from(palettes) {
            for index in 0..PALETTE_ROW_LEN {
                let from = (palette * usize::from(apart) + index) % PALETTE_ROW_LEN;
                texture.palettes.push(texture.palettes[from]);
                if let Some(&stp) = texture.stp.get(from) {
                    texture.stp.push(stp);
                }
            }
        }
        asset.colour_rows = Some(made);
    }
    let row = match palette {
        0 => 0,
        palette => first + usize::from(palette) - 1,
    };
    for prim in asset.model.objects.iter_mut().flat_map(|o| &mut o.prims) {
        prim.clut = in_row(prim.clut, row);
        if adds && prim.blend {
            prim.mix = PacketMix::Add;
        }
    }
}

/// Draw `asset`, whose model is one quad, as a monitor's screen.
fn show_screen(asset: &mut ObjectAsset, screen: Screen, striped: bool) {
    let texture = &mut asset.texture;
    let (dark, painted) = match asset.colour_rows {
        Some(MadeRows::Screen { dark, striped }) => (dark, striped),
        _ => {
            let dark = texture.palettes.len() / PALETTE_ROW_LEN;
            if dark >= ROWS {
                return;
            }
            texture.palettes.extend([DARK; PALETTE_ROW_LEN]);
            texture.stp.resize(texture.palettes.len(), false);
            (dark, false)
        }
    };
    if striped && !painted {
        stripe(texture);
    }
    asset.colour_rows = Some(MadeRows::Screen {
        dark,
        striped: striped || painted,
    });
    for object in &mut asset.model.objects {
        object.screen = Some(screen);
    }
    for prim in asset.model.objects.iter_mut().flat_map(|o| &mut o.prims) {
        match screen.picture {
            Picture::Off => prim.clut = in_row(prim.clut, dark),
            Picture::Cut { row, uv } => {
                prim.clut = in_row(prim.clut, usize::from(row));
                for (at, &vertex) in prim.uv.iter_mut().zip(&prim.vertices) {
                    if let Some(&uv) = uv.get(usize::from(vertex)) {
                        *at = uv;
                    }
                }
                prim.uv_nudge = [0; 3];
            }
        }
    }
}

/// `clut` with its row the `row`th of the texture's.
fn in_row(clut: u16, row: usize) -> u16 {
    clut & !CLUT_ROW | ((FIRST_ROW + row) as u16) << 6
}

/// What `Marni_color_change` paints over the texture of room 612's object 0,
/// which its other screens share: the upper half in lines of entries 1 to
/// 15, and the static below its left half five times more, `0x20` entries
/// further on each, one below it and four down the right half.
fn stripe(texture: &mut Texture8) {
    let width = texture.width as usize;
    if width < 0x80 || texture.indices.len() < width * 0x80 {
        return;
    }
    for (y, line) in texture.indices.chunks_mut(width).take(0x40).enumerate() {
        line.fill((y % 0xF + 1) as u8);
    }
    for y in 0..0x20 {
        for x in 0..0x40 {
            let texel = texture.indices[(0x40 + y) * width + x];
            for (copy, (left, top)) in [
                (0, 0x60),
                (0x40, 0),
                (0x40, 0x20),
                (0x40, 0x40),
                (0x40, 0x60),
            ]
            .into_iter()
            .enumerate()
            {
                let further = 0x20 * (copy as u8 + 1);
                texture.indices[(top + y) * width + left + x] = texel.wrapping_add(further);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ELSEWHERE: StageRoom = (3, 2);

    /// The palettes over `ticks` for an object whose texture is its own.
    fn shown_over(work: &mut ColourChange, room: StageRoom, ticks: usize) -> Vec<u8> {
        let palettes = work.makes(room);
        (0..ticks)
            .map(|_| {
                work.tick(room, palettes);
                work.shown.unwrap()
            })
            .collect()
    }

    /// `obj_model_set(.., 0x82, 4, 7, ..)`, the water of the sewers: mode 2
    /// goes round its seven steps of four ticks, and with four palettes
    /// made (`Marni_color_change` makes no more) the steps past the fourth
    /// start again.
    #[test]
    fn a_looping_change_goes_round_its_steps_over_at_most_four_palettes() {
        let mut work = ColourChange::new(0, 0x82, 4, 7);
        let shown = shown_over(&mut work, ELSEWHERE, 56);
        let steps: Vec<u8> = shown.iter().step_by(4).copied().collect();
        assert_eq!(steps, [0, 1, 2, 3, 0, 1, 2].repeat(2));
        assert!(
            shown
                .chunks(4)
                .all(|step| step.iter().all(|&p| p == step[0]))
        );
        // Three steps: three palettes, a tick each.
        let mut work = ColourChange::new(0, 0x82, 1, 3);
        assert_eq!(shown_over(&mut work, ELSEWHERE, 7), [0, 1, 2, 0, 1, 2, 0]);
    }

    /// Room 615's machine: placed with mode 0 and no steps, it holds palette
    /// 0 of the four made for it; `col_chg_set(1, 0, 20, 7)` then counts its
    /// seven steps of 20 ticks once, the palette every second step (the
    /// room halves the step), and stays on the last.
    #[test]
    fn room_615s_machine_counts_up_once_at_half_pace() {
        let mut work = ColourChange::new(6, 0x80, 20, 0);
        assert_eq!(shown_over(&mut work, LAB_MACHINE, 3), [0, 0, 0]);
        work.set(1, 0, 20, 7);
        assert_eq!(work.mode, 0x81);
        let shown = shown_over(&mut work, LAB_MACHINE, 200);
        let steps: Vec<u8> = shown.iter().step_by(20).copied().collect();
        assert_eq!(steps, [0, 0, 1, 1, 2, 2, 3, 3, 3, 3]);
        assert_eq!(work.count, 139, "it stops a tick short of its span");
        assert_eq!(
            work.shown(LAB_MACHINE),
            Some(Shown::Palette {
                palette: 3,
                palettes: 4,
                apart: 32,
                adds: false
            })
        );
        // Another object of the room, or the same one elsewhere, is as any.
        assert_eq!(ColourChange::new(5, 0x80, 20, 0).makes(LAB_MACHINE), 0);
        let mut elsewhere = ColourChange::new(6, 0x82, 4, 7);
        elsewhere.tick(ELSEWHERE, 4);
        assert!(matches!(
            elsewhere.shown(ELSEWHERE),
            Some(Shown::Palette { apart: 16, .. })
        ));
    }

    /// Modes 3 and 4 hand over to each other: up to the last step, back down
    /// to the first, and up again, the ends shown once each way.
    #[test]
    fn modes_3_and_4_count_up_and_back_down() {
        let mut work = ColourChange::new(0, 0x83, 2, 3);
        let shown = shown_over(&mut work, ELSEWHERE, 16);
        assert_eq!(shown, [0, 0, 1, 1, 2, 2, 1, 1, 0, 0, 1, 1, 2, 2, 1, 1]);
    }

    /// `Marni_color_change` makes palettes only for the object a texture is
    /// of, by its first work, and all that share it draw with those. Room
    /// D00's lower floor places object 1 alone, whose texture is object 0's:
    /// its water stands still.
    #[test]
    fn the_palettes_are_made_for_the_object_the_texture_is_of() {
        let water = |object, steps| ColourChange::new(object, 0x82, 4, steps);
        let owners = [0, 0, 2, 2];
        let made = |works: &mut [ColourChange]| make_palettes(works, ELSEWHERE, &owners);
        assert_eq!(made(&mut [water(1, 4)]), [0; 4]);
        assert_eq!(made(&mut [water(1, 4), water(0, 3)]), [3, 3, 0, 0]);
        assert_eq!(made(&mut [water(2, 2), water(2, 4)]), [0, 0, 2, 2]);
        assert_eq!(made(&mut [water(9, 4)]), [0; 4], "past the room's objects");
        let mut still = water(1, 4);
        for _ in 0..8 {
            still.tick(ELSEWHERE, 0);
            assert_eq!(still.shown, Some(0));
        }
    }

    /// The rows made to go round are known from the texture's own, and from
    /// room 615's.
    #[test]
    fn the_rows_made_to_go_round_are_known() {
        for (apart, round) in [(16, true), (32, false)] {
            let mut asset = asset(2);
            let palettes = Shown::Palette {
                palette: 1,
                palettes: 4,
                apart,
                adds: false,
            };
            show(&mut asset, palettes);
            let rows: Vec<bool> = (0..7)
                .map(|row| is_round_row(&asset.texture, row))
                .collect();
            assert_eq!(rows, [false, false, round, round, round, false, false]);
        }
    }

    /// A texture change (`0x40`) draws nothing of its own.
    #[test]
    fn a_texture_change_shows_nothing() {
        let mut texture = ColourChange::new(0, 0x42, 4, 4);
        assert_eq!(make_palettes(&mut [texture], ELSEWHERE, &[0]), [0]);
        texture.tick(ELSEWHERE, 0);
        assert_eq!((texture.count, texture.shown(ELSEWHERE)), (0, None));
    }

    fn pictures(object: u8, steps: u8, room: StageRoom, ticks: usize) -> Vec<Picture> {
        let mut work = ColourChange::new(object, 0x82, 1, steps);
        let mut last = None;
        (0..ticks)
            .map(|_| {
                work.tick(room, 4);
                match work.shown(room) {
                    Some(Shown::Screen { screen, striped }) => {
                        assert_eq!(striped, room == WALL_OF_SCREENS);
                        // Off, it keeps the last piece it had.
                        if let Picture::Cut { row, uv } = screen.picture {
                            last = Some((row, uv));
                        }
                        assert_eq!(screen.last, last);
                        screen.picture
                    }
                    other => panic!("{object}: {other:?}"),
                }
            })
            .collect()
    }

    /// Room 507's static: dark, then on, and the other way up next time. Its
    /// other objects are no screens.
    #[test]
    fn room_507s_monitor_flickers_between_dark_and_static() {
        let shown = pictures(3, 8, POWER_MONITOR, 9);
        let up = Picture::Cut {
            row: 0,
            uv: [[0x7E, 0xFE], [0, 0xFE], [0x7C, 0], [0, 0]],
        };
        let down = Picture::Cut {
            row: 0,
            uv: [[0, 0], [0x7C, 0], [0, 0xFE], [0x7E, 0xFE]],
        };
        let off = Picture::Off;
        assert_eq!(shown, [off, up, off, down, off, up, off, down, off]);
        assert_eq!(screen(POWER_MONITOR, 2, 0x10), None);
        assert_eq!(screen(POWER_MONITOR, 6, 0x10), None);
        assert_eq!(screen(WALL_OF_SCREENS, 11, 0x10), None);
    }

    /// Room 612's: the lines roll a texel a step for fifteen steps, and the
    /// static goes through its three pieces between dark ones.
    #[test]
    fn room_612s_screens_roll_and_flicker() {
        let corner = |picture| match picture {
            Picture::Cut { row, uv } => {
                let [low, right, far, top] = uv;
                assert_eq!([low[0], low[1]], [top[0], top[1] + 0x1F]);
                assert_eq!([right[0], right[1]], [top[0] + 0x40, top[1]]);
                assert_eq!([far[0], far[1]], [top[0] + 0x40, top[1] + 0x1F]);
                Some((row, top))
            }
            Picture::Off => None,
        };
        let lines: Vec<_> = pictures(5, 15, WALL_OF_SCREENS, 16)
            .into_iter()
            .map(corner)
            .collect();
        for (step, line) in lines.into_iter().enumerate() {
            assert_eq!(line, Some((0, [0, step as u8 % 15])));
        }
        let noise: Vec<_> = pictures(6, 15, WALL_OF_SCREENS, 8)
            .into_iter()
            .map(corner)
            .collect();
        let [first, second, third] =
            [[0, 0x60], [0x40, 0x20], [0x40, 0x60]].map(|at| Some((1, at)));
        assert_eq!(noise, [None, first, None, second, None, third, None, first]);
    }

    /// The flames of room 60A are the only ones added.
    #[test]
    fn room_60as_flames_are_added() {
        for (room, added) in [(FLAMES, true), (ELSEWHERE, false)] {
            let mut work = ColourChange::new(0, 0x82, 7, 3);
            work.tick(room, 3);
            let shown = work.shown(room).unwrap();
            assert!(matches!(shown, Shown::Palette { adds, .. } if adds == added));
            let mut asset = asset(1);
            show(&mut asset, shown);
            assert_eq!(asset.model.objects[0].prims[0].mix, PacketMix::Weighted);
            asset.model.objects[0].prims[1].blend = true;
            show(&mut asset, shown);
            let mix = asset.model.objects[0].prims[1].mix;
            assert_eq!(mix == PacketMix::Add, added);
        }
    }

    /// A screen's quad takes the piece's corners by its vertices, and the
    /// dark row, added once, when it is off.
    #[test]
    fn a_screen_shows_its_piece_or_a_dark_row() {
        let mut asset = asset(2);
        asset.model.objects[0].prims[1].vertices = [2, 1, 3];
        let uv = [[1, 2], [3, 4], [5, 6], [7, 8]];
        let cut = Picture::Cut { row: 1, uv };
        for picture in [Picture::Off, cut, Picture::Off, cut] {
            let screen = Screen {
                picture,
                corners: [0, 1, 2, 3],
                half: false,
                last: None,
            };
            let striped = false;
            show(&mut asset, Shown::Screen { screen, striped });
            assert_eq!(asset.model.objects[0].screen, Some(screen));
            assert_eq!(asset.texture.palettes.len(), 3 * PALETTE_ROW_LEN);
            let row = if picture == cut { 481 } else { 482 };
            for prim in &asset.model.objects[0].prims {
                assert_eq!(prim.clut, 0x8000 | (row << 6) | 5);
            }
        }
        let prims = &asset.model.objects[0].prims;
        assert_eq!(prims[0].uv, [[1, 2], [3, 4], [5, 6]]);
        assert_eq!(prims[1].uv, [[5, 6], [3, 4], [7, 8]]);
        assert_eq!(asset.texture.palette(2, 77), DARK);
        assert_eq!(asset.texture.stp.len(), 3 * PALETTE_ROW_LEN);
    }

    /// Room 612's texture is painted over once: fifteen lines from the top,
    /// and the static at five more places, each `0x20` entries on.
    #[test]
    fn room_612s_texture_is_painted_over_once() {
        let mut asset = asset(2);
        asset.texture.width = 128;
        asset.texture.height = 128;
        asset.texture.indices = vec![3; 128 * 128];
        asset.texture.indices[0x41 * 128 + 2] = 9;
        let shown = Shown::Screen {
            screen: Screen {
                picture: Picture::Off,
                corners: [0, 3, 2, 1],
                half: true,
                last: None,
            },
            striped: true,
        };
        show(&mut asset, shown);
        show(&mut asset, shown);
        let at = |x: usize, y: usize| asset.texture.indices[y * 128 + x];
        assert_eq!([at(0, 0), at(63, 14), at(5, 15), at(5, 63)], [1, 15, 1, 4]);
        assert_eq!([at(2, 0x41), at(3, 0x41)], [9, 3]);
        let copies = [
            (2, 0x61),
            (0x42, 1),
            (0x42, 0x21),
            (0x42, 0x41),
            (0x42, 0x61),
        ];
        assert_eq!(
            copies.map(|(x, y)| at(x, y)),
            [0x29, 0x49, 0x69, 0x89, 0xA9]
        );
        assert_eq!(at(0x43, 0x61), 0xA3);
    }

    fn asset(rows: usize) -> ObjectAsset {
        let prim = crate::model::TmdPrim {
            vertices: [0, 1, 2],
            normals: [0; 3],
            uv: [[0; 2]; 3],
            clut: 0x8000 | (480 << 6) | 5,
            tsb: 0,
            textured: true,
            blend: false,
            mix: crate::model::PacketMix::default(),
            raw_y: false,
            flat_color: None,
            quad: None,
            uv_nudge: [0; 3],
        };
        let entries = rows * PALETTE_ROW_LEN;
        ObjectAsset {
            pair_index: 0,
            hd_name: None,
            turned_cells: 0,
            divided_cells: Vec::new(),
            colour_rows: None,
            model: crate::model::Tmd {
                objects: vec![crate::model::TmdObject {
                    prims: vec![prim.clone(), prim],
                    ..Default::default()
                }],
            },
            texture: crate::model::Texture8 {
                width: 0,
                height: 0,
                indices: Vec::new(),
                palettes: (0..entries)
                    .map(|entry| [(entry % 256) as u8, (entry / 256) as u8, 0, 255])
                    .collect(),
                stp: (0..entries).map(|entry| entry % 256 == 17).collect(),
            },
        }
    }

    /// The palettes are the texture's first row begun 16 entries further on
    /// each, added after its own rows once; the polygons name the row, and
    /// keep the rest of their `clut` word.
    #[test]
    fn the_shown_palette_is_the_first_row_begun_further_on() {
        let mut asset = asset(2);
        let shown = |palette| Shown::Palette {
            palette,
            palettes: 4,
            apart: 16,
            adds: false,
        };
        show(&mut asset, shown(2));
        let texture = &asset.texture;
        assert_eq!(texture.palettes.len(), 5 * PALETTE_ROW_LEN);
        assert_eq!(texture.stp.len(), 5 * PALETTE_ROW_LEN);
        // Palette 2 is row 3: entry 0 is the first row's 32, entry 250 its 26.
        assert_eq!(texture.palette(3, 0), [32, 0, 0, 255]);
        assert_eq!(texture.palette(3, 250), [26, 0, 0, 255]);
        assert_eq!(texture.palette(2, 1), [17, 0, 0, 255]);
        assert!(texture.palette_stp(2, 1) && !texture.palette_stp(2, 17));
        // The texture's own second row is where it was.
        assert_eq!(texture.palette(1, 9), [9, 1, 0, 255]);
        let clut = |asset: &ObjectAsset| asset.model.objects[0].prims[1].clut;
        assert_eq!(clut(&asset), 0x8000 | (483 << 6) | 5);
        show(&mut asset, shown(0));
        assert_eq!(clut(&asset), 0x8000 | (480 << 6) | 5);
        assert_eq!(
            asset.texture.palettes.len(),
            5 * PALETTE_ROW_LEN,
            "made once"
        );
        // Room 615's: 32 apart, in place of the rows made before.
        show(
            &mut asset,
            Shown::Palette {
                palette: 3,
                palettes: 4,
                apart: 32,
                adds: false,
            },
        );
        assert_eq!(asset.texture.palettes.len(), 5 * PALETTE_ROW_LEN);
        assert_eq!(asset.texture.palette(4, 0), [96, 0, 0, 255]);
        assert_eq!(clut(&asset), 0x8000 | (484 << 6) | 5);
    }
}
