//! RE 2's MAP page: which floor's map it shows and what it draws there
//! (`0x4FA990`), from the executable's floor and room tables.
//!
//! A floor (`0x691F7A`) is one map picture, `common\\file\\map<nn>.adt`, and
//! the rooms drawn on it. [`floor_of`] (`0x4FAF80`) finds the player's floor
//! from the stage and the room, and [`record_of`] (`0x4FB1C0`) the room's
//! record on a floor. A room is drawn once it is visited (bank 9, the
//! index [`visited_index`] gives, which the room load raises) or once the
//! player holds the floor's map (bank 33, which only the scripts' map
//! pick-ups set); a visited room gets a translucent fill over its outline,
//! in the colour of its state. The banks are `Flg_addr`'s (`0x53B218`), as
//! the scripts' `ck` and `set` number them.
//!
//! Up and down change the floor shown ([`MAP_UP_FLOOR`],
//! [`MAP_DOWN_FLOOR`]) to one the player has stood on (bank 35), which the
//! page's arrows show, and a floor whose map is held shows its doors that
//! are still locked ([`DOOR_ICONS`]).

use super::super::GameState;

/// The floors in the tables.
pub const FLOORS: usize = 20;
/// `fg_map` (`0x98EC04`, `Flg_addr`'s bank 9): the rooms' visited bits, by
/// [`visited_index`]. The original's is five words long.
pub const VISITED_BANK: u8 = 9;
/// `fg_common`'s bit for an Extreme Battle room not yet visited.
const EXTREME_NEW_ROOM: u8 = 0xFF;
/// `fg_map_c` (`0x98EC18`, bank 32): a room's [`MapRoom::fill`] bit.
pub const FILL_BANK: u8 = 32;
/// `fg_map_i` (`0x98EC1C`, bank 33): a floor's map is held, [`Floor::held`].
pub const HELD_BANK: u8 = 33;
/// `0x98EC00` (bank 35): the floors the player has stood on, by
/// [`floor_of`]. The room load and the scripts set it; the floor change
/// reads it.
pub const FLOOR_BANK: u8 = 35;
/// `fg_common` (`0x98EB4C`, bank 4), which the floor test reads.
const COMMON_BANK: u8 = 4;
use crate::scd2::host::KEY_BANK;

/// `map_up_floor` (`0x53DA28`) and `map_down_floor` (`0x53DA40`): the floor
/// above and below each floor, 0 where there is none. The police station
/// is floor 5 (B1), 2, 3 and 4 from the bottom up.
pub const MAP_UP_FLOOR: [u8; 24] = [
    0, 0, 3, 4, 0, 2, 0, 0, 7, 0, 0, 0, 0, 0, 13, 14, 15, 16, 0, 0, 0, 0, 0, 0,
];
pub const MAP_DOWN_FLOOR: [u8; 24] = [
    0, 0, 5, 2, 3, 0, 0, 8, 0, 0, 0, 0, 0, 14, 15, 16, 17, 0, 0, 0, 0, 0, 0, 0,
];

/// The floor up or down from `floor` that the page can change to
/// (`0x4FA240`'s sub 3, and the arrows' test in `0x4FA990`): the table's
/// entry when it is a floor past 1 that the player has stood on.
fn floor_next(table: &[u8; 24], floor: u8, flag: &impl Fn(u8, u8) -> bool) -> Option<u8> {
    let next = table.get(usize::from(floor)).copied().unwrap_or(0);
    (next > 1 && flag(FLOOR_BANK, next)).then_some(next)
}

/// The floor the MAP page shows after a repeat tick with `up` and `down`
/// held (`0x4FA240`'s sub 3): up first, to the floor above when it is a
/// floor past 1 that the player has stood on, then down from where that
/// left it, by the same test; the page loads a map only when the floor it
/// ends on is another.
/// Floors 0 and 1 have no others.
pub fn floor_after(floor: u8, up: bool, down: bool, flag: impl Fn(u8, u8) -> bool) -> u8 {
    if floor < 2 {
        return floor;
    }
    let mut shown = floor;
    if up {
        shown = floor_next(&MAP_UP_FLOOR, shown, &flag).unwrap_or(shown);
    }
    if down {
        shown = floor_next(&MAP_DOWN_FLOOR, shown, &flag).unwrap_or(shown);
    }
    shown
}

/// A locked door's record (`0x53DA70`, 8 bytes each).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoorRecord {
    /// The door's bit in `fg_key`.
    pub key: u8,
    pub floor: u8,
    /// Bits 0 and 1 pick the icon; `0x40` and `0x80` hide it by scenario.
    pub flags: u8,
    /// Zero picks the icons' second set.
    pub set: u8,
    pub x: i16,
    pub y: i16,
}

const fn door(key: u8, floor: u8, flags: u8, set: u8, x: i16, y: i16) -> DoorRecord {
    DoorRecord {
        key,
        floor,
        flags,
        set,
        x,
        y,
    }
}

/// The locked doors' records in the order `0x4FA710` walks them, from
/// `0x53DAD8` down to `0x53DA70`.
pub const DOOR_ICONS: [DoorRecord; 14] = [
    door(23, 17, 0x00, 0, 71, 60),
    door(21, 16, 0x00, 1, 203, 172),
    door(24, 16, 0x42, 0, 148, 53),
    door(22, 13, 0x01, 0, 176, 125),
    door(22, 13, 0x01, 0, 176, 123),
    door(14, 5, 0x02, 1, 249, 137),
    door(14, 5, 0x02, 1, 247, 137),
    door(9, 3, 0x80, 0, 64, 159),
    door(5, 2, 0x00, 0, 55, 140),
    door(8, 2, 0x01, 0, 101, 108),
    door(13, 2, 0x01, 0, 201, 82),
    door(12, 2, 0x02, 0, 211, 122),
    door(19, 2, 0x02, 1, 244, 91),
    door(4, 2, 0x03, 1, 244, 135),
];

/// The texture slots the map's five pictures load into (`0x4FA240`'s sub
/// 0), in the order of the ADT's TIMs.
pub const OUTLINE: u8 = 0x1D;
pub const OUTLINE_LIT: u8 = 0x21;
pub const FILL: u8 = 0x20;
pub const SIGNS: u8 = 0x1E;
/// The door icons and floor 2's room 0xE's pieces.
pub const PIECES: u8 = 0x1F;
/// The marker's and the floor arrows' picture.
pub const ARROW_TEXTURE: u8 = 0x14;

/// A room on a floor's map (16 bytes in the executable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapRoom {
    /// Its rectangle in the map's pictures.
    pub u: u8,
    pub v: u8,
    pub w: u8,
    pub h: u8,
    /// Where it is drawn.
    pub x: i16,
    pub y: i16,
    /// The player's marker's origin in this room: the marker is drawn at
    /// this plus the player's position over 450.
    pub marker: [i16; 2],
    /// Its visited bit in [`VISITED_BANK`].
    pub visit: u8,
    /// Its bit in [`FILL_BANK`], which lights its outline and its fill.
    pub fill: u8,
    /// The scenario bits that hide it while unvisited (`+E` for the A
    /// scenario, `+F` for the B one): `1` outside, `2` inside the state
    /// `0x989ED0 & 0x40000000` names.
    pub scenario: [u8; 2],
}

/// A floor's map (`8` bytes a floor).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Floor {
    pub rooms: &'static [MapRoom],
    /// Its bit in [`HELD_BANK`]: the player holds the floor's map.
    pub held: u8,
    /// Its picture, `map<nn>`.
    pub map: u16,
}

#[allow(clippy::too_many_arguments)]
const fn room(
    u: u8,
    v: u8,
    w: u8,
    h: u8,
    x: i16,
    y: i16,
    mx: i16,
    my: i16,
    visit: u8,
    fill: u8,
    a: u8,
    b: u8,
) -> MapRoom {
    MapRoom {
        u,
        v,
        w,
        h,
        x,
        y,
        marker: [mx, my],
        visit,
        fill,
        scenario: [a, b],
    }
}

include!("map_data.rs");

/// The state the floor and room tests read besides the flags:
/// [`GameState::re2_map_context`] builds it from the game.
/// [`MapContext::default`] is a new game's.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MapContext {
    /// The player's `Floor` (`0x989FF6`, `pPl+0x106`).
    pub player: u8,
    /// `fg_status` (`0x989ED0`, bank 1's first word): bit 31 is Claire, which
    /// picks the floor table, bit 30 the B scenario, which picks which of
    /// [`MapRoom::scenario`]'s bits hide a room.
    pub status: u32,
    /// `fg_system`'s `0x1000000`: Extreme Battle's game.
    pub extreme: bool,
    /// Bit 0 of the player's `pld` (`0x989EF8`), which picks the column of
    /// [`MapRoom::scenario`].
    pub pld_odd: bool,
    /// `scd_var_last_rdt` (`0x98EB1A`, script variable 27): the room the
    /// last door left, its 1-based stage times 0x100 plus its room.
    pub word: u16,
    /// `0x692FAC` ([`crate::scd2::host::Re2State::status_cut`]): the cut
    /// the last status task opened on.
    pub cut: u8,
}

impl MapContext {
    /// Whether `0x5018B0` takes its branch for the extra modes: an extra
    /// mode's game (`fg_status`'s `0x2000000`), Extreme Battle's, or
    /// Claire's B scenario.
    fn opens_station_floors(&self) -> bool {
        self.extreme || self.status & 0x0200_0000 != 0 || self.status & 0xC000_0000 == 0xC000_0000
    }
}

/// The floor tables `0x509CA0` picks between.
pub fn floors(context: &MapContext) -> &'static [Floor; FLOORS] {
    if context.status & 0x8000_0000 == 0 {
        &LEON_FLOORS
    } else {
        &OTHER_FLOORS
    }
}

/// `0x4E4040`: room `room`'s visited bit, from its stage (0-based).
pub fn visited_index(stage: u8, room: u8) -> u8 {
    const BASES: [u8; 7] = [0, 0x1E, 0x3A, 0x48, 0x59, 0x63, 0x7B];
    BASES
        .get(usize::from(stage))
        .map_or(stage, |&base| base)
        .wrapping_add(room)
}

/// `0x4FAF80`: the floor of room `room` of stage `stage` (0-based).
pub fn floor_of(stage: u8, room: u8, context: &MapContext, flag: impl Fn(u8, u8) -> bool) -> u8 {
    let player = context.player;
    let scenario = context.status & 0x4000_0000 != 0;
    match stage {
        0 => match room {
            0x11 | 0x17 => 4,
            0x12 if player == 3 => 4,
            0x12 => 3,
            0..=3 => 0,
            4..=7 => 1,
            8..=0x15 => 3,
            0x16 => 2 + u8::from(player == 4),
            _ => 0,
        },
        1 => match room {
            0x1B => 3,
            0..=0x10 => 2,
            _ => 5,
        },
        2 => {
            if room <= 1 || room == 8 {
                5
            } else {
                6
            }
        }
        3 => match room {
            0 | 1 | 3 => {
                if player < 4 {
                    8
                } else {
                    7
                }
            }
            2 | 9 | 0xB => 7,
            _ => 8,
        },
        4 => match room {
            0..=2 | 8 => 9,
            3 if scenario => {
                if flag(COMMON_BANK, 0x62) {
                    10
                } else {
                    11
                }
            }
            5 => {
                if flag(COMMON_BANK, 0xBE) {
                    if scenario { 0xD } else { 0x10 }
                } else if flag(COMMON_BANK, 0x63) {
                    0xC
                } else {
                    0xA
                }
            }
            0..=4 => 0xA,
            _ => 0xB + u8::from(room == 9),
        },
        5 => match room {
            1 => {
                if context.word == 0x602 {
                    0xD
                } else {
                    0x10
                }
            }
            3 => {
                if player >= 3 {
                    0xD
                } else {
                    0xE
                }
            }
            0xE if context.cut == 1 => 0x11,
            0xE => 0x10,
            0..=4 => 0xD,
            5 => 0xF,
            0x12.. => 0x11,
            _ => 0x10,
        },
        6 => 0x12 + u8::from(flag(COMMON_BANK, 0x89)),
        _ => 0,
    }
}

/// `0x4FB1C0`: room `room`'s record on floor `floor`, which may be past the
/// floor's rooms.
pub fn record_of(floor: u8, room: u8) -> u8 {
    let room = room as u32;
    let record = match floor {
        0 => {
            if room < 0x18 {
                room
            } else {
                room.wrapping_sub(0x14)
            }
        }
        1 => room.wrapping_sub(4),
        2 => {
            if room == 0x16 {
                0x11
            } else {
                room
            }
        }
        3 => match room {
            0x1B => 0xE,
            0x12.. => room - 9,
            _ => room.wrapping_sub(8),
        },
        4 => {
            if room == 0x17 {
                0
            } else {
                room.wrapping_sub(0x10)
            }
        }
        5 => match room {
            8 => 2,
            0x19.. => room - 0x10,
            0..=0x10 => room,
            _ => room - 0xE,
        },
        6 => {
            if room < 9 {
                room.wrapping_sub(2)
            } else {
                room - 3
            }
        }
        7 => match room {
            9 => 4,
            0xB => 5,
            _ => room,
        },
        8 => match room {
            0..=1 => room,
            2..=5 => room - 1,
            6..=8 => room - 2,
            9..=0xA => room - 3,
            0xB..=0x10 => room - 4,
            _ => room,
        },
        9 => {
            if room == 8 {
                3
            } else {
                room
            }
        }
        10 => room.wrapping_sub(3),
        11 => {
            if room == 3 {
                0
            } else {
                room.wrapping_sub(5)
            }
        }
        12 => u32::from(room != 9),
        13 | 18 => room,
        16 => match room {
            5 => 0xC,
            1 => 0xB,
            0x11 => 2,
            _ => room.wrapping_sub(6),
        },
        17 => {
            if room == 0xE {
                6
            } else {
                room.wrapping_sub(0x12)
            }
        }
        19 => u32::from(room != 3),
        _ => 0,
    };
    record as u8
}

/// One sprite of the map, from a picture's slot (see [`OUTLINE`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapSprite {
    pub texture: u8,
    pub u: u8,
    pub v: u8,
    pub clut: u8,
}

/// A room as the page draws it: its fill, translucent, then its outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrawnRoom {
    /// Its record on the floor: the rooms are drawn in record order.
    pub record: u8,
    pub x: i16,
    pub y: i16,
    pub w: u8,
    pub h: u8,
    pub fill: Option<MapSprite>,
    pub outline: MapSprite,
}

/// The player's marker: a 12x12 cell of texture 0x14, translucent, its
/// colour the page's blink plus 40.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Marker {
    pub x: i16,
    pub y: i16,
    pub u: u8,
    pub v: u8,
}

/// A floor arrow: a 14x12 cell of texture 0x14 at `u`, row 0x18, opaque,
/// at full colour while the blink rises and half while it falls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arrow {
    pub x: i16,
    pub y: i16,
    pub u: u8,
}

/// The arrows' cell row and size.
pub const ARROW_V: u8 = 0x18;
pub const ARROW_SIZE: [u8; 2] = [14, 12];

/// A locked door's icon: an 8x8 cell of [`PIECES`] at `u`, row 0x38,
/// opaque, at colour 0x50 while the blink rises and 0x80 while it falls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoorIcon {
    pub x: i16,
    pub y: i16,
    pub u: u8,
}

/// The door icons' cell row and size.
pub const DOOR_ICON_V: u8 = 0x38;
pub const DOOR_ICON_SIZE: u8 = 8;

/// What the MAP page draws on floor `floor`: its rooms in the draw order,
/// the player's marker when the player is on it, the arrows to the floors
/// it can change to and the locked doors' icons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapView {
    pub floor: u8,
    pub map: u16,
    pub rooms: Vec<DrawnRoom>,
    pub marker: Option<Marker>,
    /// In the order the page adds them: down, then up. The original draws
    /// the last added first; they never overlap.
    pub arrows: Vec<Arrow>,
    /// In the order `0x4FA710` adds them; the last added is drawn first.
    pub doors: Vec<DoorIcon>,
}

/// `0x4FA990`'s arrows on floor `floor`: none below floor 2, else the down
/// arrow at the foot of the map and the up arrow at its head, each when
/// the page could change to that floor.
fn arrows(floor: u8, flag: &impl Fn(u8, u8) -> bool) -> Vec<Arrow> {
    if floor < 2 {
        return Vec::new();
    }
    let mut arrows = Vec::new();
    if floor_next(&MAP_DOWN_FLOOR, floor, flag).is_some() {
        arrows.push(Arrow {
            x: 0x98,
            y: 0xC2 + 0x14,
            u: 14,
        });
    }
    if floor_next(&MAP_UP_FLOOR, floor, flag).is_some() {
        arrows.push(Arrow {
            x: 0x98,
            y: 0x14,
            u: 0,
        });
    }
    arrows
}

/// `0x4FA710`: the icons of floor `floor`'s doors that are still locked,
/// once the floor's map is held. The held test reads the floor's own
/// number in `fg_map_i`, not [`Floor::held`]. In the A scenario a record
/// with `0x40` is hidden; in the B scenario one with `0x80` is, and
/// Claire's B hides `0x40` too. `fg_status`'s `0x2000000` (the extra
/// modes) hides them all.
fn door_icons(floor: u8, context: &MapContext, flag: &impl Fn(u8, u8) -> bool) -> Vec<DoorIcon> {
    if context.status & 0x0200_0000 != 0 || !flag(HELD_BANK, floor) {
        return Vec::new();
    }
    let scenario_b = context.status & 0x4000_0000 != 0;
    let claire = context.status & 0x8000_0000 != 0;
    DOOR_ICONS
        .iter()
        .filter(|record| record.floor == floor && !flag(KEY_BANK, record.key))
        .filter(|record| {
            let hidden = if scenario_b {
                (claire && record.flags & 0x40 != 0) || record.flags & 0x80 != 0
            } else {
                record.flags & 0x40 != 0
            };
            !hidden
        })
        .map(|record| DoorIcon {
            x: record.x,
            y: record.y,
            u: ((record.flags & 3) + if record.set == 0 { 4 } else { 0 }) << 3,
        })
        .collect()
}

impl GameState {
    /// What the floor and room tests read from the game: `fg_status`, the
    /// player's `Floor` and the `pld`'s bit 0, `pPl.Id & 1`: Claire's ids are
    /// odd, Leon's, Ada's (0xE) and Sherry's (0xF, odd) as their ids are.
    pub fn re2_map_context(&self) -> MapContext {
        MapContext {
            player: self.re2.player.floor,
            status: self.re2.banks[usize::from(crate::scd2::host::STATUS_BANK)][0],
            extreme: self.re2.flag(0, crate::scd2::host::FG_SYSTEM_EXTREME),
            pld_odd: self.re2.pl_id & 1 != 0,
            word: self.re2.vars[crate::scd2::host::VAR_LAST_RDT],
            cut: self.re2.status_cut,
        }
    }

    /// `St_room_set` (`0x5023D0`), the room load's last step: the room is
    /// visited (bank 9) and its floor stood on (bank 35). The original runs
    /// it after `Em_init_move`, which arklay runs at the top of the room's
    /// first script tick, so the bits are set a little earlier here; nothing
    /// in `Em_init_move` reads either bank.
    pub fn re2_room_set(&mut self) {
        let stage = self.id.re2_stage().saturating_sub(1);
        let room = self.id.room;
        let context = self.re2_map_context();
        let floor = floor_of(stage, room, &context, |bank, index| {
            self.re2.flag(bank, index)
        });
        self.re2
            .set_flag(VISITED_BANK, visited_index(stage, room), 1);
        self.re2.set_flag(FLOOR_BANK, floor, 1);
    }

    /// `0x5018B0`'s flags, which it raises at each new game and load: the
    /// extras word's lowest bit in ARRANGE MODE, and
    /// `fg_map_c`'s 4 in an extra mode's game, Extreme Battle's and Claire's
    /// B scenario, and its 1 in Extreme Battle's. A cleared game raises
    /// neither (`fg_system`'s `0x200000`).
    pub fn re2_map_start(&mut self) {
        self.re2.extras |= u32::from(self.re2.censorship_off);
        if self.re2.flag(0, crate::scd2::host::FG_SYSTEM_RESULT) {
            return;
        }
        let context = self.re2_map_context();
        if context.opens_station_floors() {
            self.re2.set_flag(FILL_BANK, 4, 1);
        }
        if context.extreme {
            self.re2.set_flag(FILL_BANK, 1, 1);
        }
    }

    /// `Sce_scheduler_set` (`0x4E40D0`) under Extreme Battle (`fg_system`'s
    /// `0x1000000`): `fg_common`'s 0xFF up while this room's visited bit
    /// is down, and down once it is up.
    pub fn re2_extreme_new_room(&mut self) {
        if !self.re2.flag(0, crate::scd2::host::FG_SYSTEM_EXTREME) {
            return;
        }
        let visited = self.re2_room_visited();
        self.re2
            .set_flag(COMMON_BANK, EXTREME_NEW_ROOM, u8::from(!visited));
    }

    /// This room's `fg_map` bit (`Flg_ck(fg_map, Sce_get_map_flg(stage,
    /// room))`, with `scd_var_stage`'s stage).
    pub fn re2_room_visited(&self) -> bool {
        let stage = self.id.re2_stage().saturating_sub(1);
        self.re2
            .flag(VISITED_BANK, visited_index(stage, self.id.room))
    }

    /// The trace's `mapfg`: `fg_map`'s five words (`0x98EC04` to
    /// `0x98EC14`), then `fg_map_c`'s, `fg_map_i`'s and bank 35's first
    /// words, in hex.
    pub fn re2_map_flags_trace(&self) -> String {
        let banks = &self.re2.banks;
        let visited = &banks[usize::from(VISITED_BANK)][..5];
        let words = [FILL_BANK, HELD_BANK, FLOOR_BANK].map(|bank| banks[usize::from(bank)][0]);
        visited
            .iter()
            .chain(&words)
            .map(|word| format!("{word:08x}"))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// `Check_room_no` (`0x4FAF80`) of the room the player is in.
    pub fn re2_player_floor(&self) -> u8 {
        let context = self.re2_map_context();
        let stage = self.id.re2_stage().saturating_sub(1);
        floor_of(stage, self.id.room, &context, |bank, index| {
            self.re2.flag(bank, index)
        })
    }

    /// The trace's `map`: the floor the map shows (`0x691F7A`), the blink
    /// and its way, while the status screen's page is MAP or the status
    /// task is in the map key's mode (from the key's press to `St_exit`),
    /// else `-`.
    pub fn re2_map_trace(&self) -> String {
        let work = &self.re2_file;
        let page = self
            .re2_items
            .is_some_and(|page| page.page == super::PAGE_MAP);
        let key = self.re2_key_map.is_some_and(|map| !map.exited);
        if page || key {
            format!(
                "{},{},{}",
                work.map_floor,
                work.blink.level,
                u8::from(work.blink.falling)
            )
        } else {
            "-".to_string()
        }
    }

    /// The MAP page's view of the floor it shows (`0x4FA990`). While the
    /// page isn't up that is the floor last chosen, on the page or by a
    /// script's map, which share `map_floor`.
    pub fn re2_map_view(&self) -> MapView {
        let context = self.re2_map_context();
        let room = self.id.room;
        let flag = |bank: u8, index: u8| self.re2.flag(bank, index);
        let floor = self.re2_player_floor();
        let player = &self.entities[0];
        let shown = self.re2_file.map_floor;
        let mut view = map_view(
            shown,
            floor,
            room,
            [player.pos[0], player.pos[2]],
            player.angle,
            &context,
            flag,
        );
        view.arrows = arrows(shown, &flag);
        view
    }
}

/// `0x4FA990`'s drawing of floor `floor` with the player in room `room` of
/// floor `player_floor`, at `(x, z)` facing `angle`: the rooms, the marker
/// and the doors, which the scripts' map (`0x4FB800`) draws too. The arrows
/// are the MAP page's alone ([`GameState::re2_map_view`]).
pub fn map_view(
    floor: u8,
    player_floor: u8,
    room: u8,
    [x, z]: [i32; 2],
    angle: u16,
    context: &MapContext,
    flag: impl Fn(u8, u8) -> bool,
) -> MapView {
    let table = floors(context);
    let Some(entry) = table.get(usize::from(floor)) else {
        return MapView {
            floor,
            map: 0,
            rooms: Vec::new(),
            marker: None,
            arrows: Vec::new(),
            doors: Vec::new(),
        };
    };
    let here = record_of(floor, room);
    let marker = (floor == player_floor)
        .then(|| entry.rooms.get(usize::from(here)))
        .flatten()
        .map(|record| {
            // `(v + 28000) / 450`, rounded toward zero, down the screen for z.
            let x = ((x + 28000) / 450) as i16;
            let y = (-(z + 28000) / 450) as i16;
            let direction = ((u32::from(angle) + 0x100) >> 9) & 7;
            let (u, v) = if direction < 4 {
                (12 * direction, 0)
            } else {
                (12 * direction - 48, 12)
            };
            Marker {
                x: x.wrapping_add(record.marker[0]),
                y: y.wrapping_add(record.marker[1]),
                u: u as u8,
                v,
            }
        });
    let held = flag(HELD_BANK, entry.held);
    let mut rooms = Vec::new();
    for (index, record) in entry.rooms.iter().enumerate() {
        let record = &patched(floor, index, record, context);
        let mut drawn = DrawnRoom {
            record: index as u8,
            x: record.x,
            y: record.y,
            w: record.w,
            h: record.h,
            fill: None,
            outline: MapSprite {
                texture: OUTLINE,
                u: record.u,
                v: record.v,
                clut: 0,
            },
        };
        if floor == 2 && index == 0xE {
            if let Some(room) = special_room(record, room == 0xE, held, &flag) {
                rooms.push(room);
            }
            continue;
        }
        let lit = flag(FILL_BANK, record.fill);
        if lit {
            drawn.outline.texture = OUTLINE_LIT;
        }
        let visited = flag(VISITED_BANK, record.visit);
        if visited {
            let clut =
                2 * u8::from(lit) + u8::from(floor == player_floor && index == usize::from(here));
            drawn.fill = Some(MapSprite {
                texture: FILL,
                u: record.u,
                v: record.v,
                clut,
            });
        } else {
            if !held {
                continue;
            }
            let bits = record.scenario[usize::from(context.pld_odd)];
            let inside = context.status & 0x4000_0000 != 0;
            if (bits & 1 != 0 && !inside) || (bits & 2 != 0 && inside) {
                continue;
            }
        }
        rooms.push(drawn);
    }
    MapView {
        floor,
        map: entry.map,
        rooms,
        marker,
        arrows: Vec::new(),
        doors: door_icons(floor, context, &flag),
    }
}

/// `0x5018B0`'s changes to the tables, which it makes at each new game and
/// load: floor 17's record 4 is narrower in the B scenario. In an extra
/// mode's game, in Extreme Battle's and in Claire's B scenario the odd
/// column's bits of floor 6's records 0, 1, 2 and 9 and floor 5's 1, 9 and
/// 10 are cleared, and Claire's floor 6 record 8 takes Leon's rectangle.
pub(super) fn patched(floor: u8, index: usize, record: &MapRoom, context: &MapContext) -> MapRoom {
    let mut record = *record;
    let scenario_b = context.status & 0x4000_0000 != 0;
    let claire = context.status & 0x8000_0000 != 0;
    let opened = context.opens_station_floors();
    match (floor, index) {
        (17, 4) => record.w = if scenario_b { 0x2C } else { 0x5F },
        (6, 8) if claire && opened => {
            (record.u, record.v, record.w, record.h) = (0x30, 0x48, 0x28, 0x21);
            (record.x, record.y) = (0x67, 0x67);
        }
        (6, 0 | 1 | 2 | 9) | (5, 1 | 9 | 10) if opened => record.scenario[1] = 0,
        _ => {}
    }
    record
}

/// Floor 2's room 0xE (`0x4FAC2C`), drawn from its own pieces by the
/// state of its four bits in [`FILL_BANK`]. Unverified: no recording
/// reaches it.
fn special_room(
    record: &MapRoom,
    inside: bool,
    held: bool,
    flag: &impl Fn(u8, u8) -> bool,
) -> Option<DrawnRoom> {
    let bit = |index: u8| flag(FILL_BANK, index);
    let u = record.u;
    let piece = |texture: u8, u: u8, v: u8, clut: u8| MapSprite {
        texture,
        u,
        v,
        clut,
    };
    let fill = if inside {
        // Without bit 8 or bit 9 the routine draws the primitive as it
        // finds it: the outline's picture and rectangle, its CLUT the
        // player's record.
        let mut fill = piece(OUTLINE, u, record.v, 0xE);
        if bit(8) {
            fill = if bit(0xC) {
                piece(FILL, u, 0x50, 2)
            } else {
                piece(PIECES, 0x20, 0, 2)
            };
        }
        if bit(9) {
            fill = if bit(0xB) {
                piece(FILL, u, 0x98, 2)
            } else {
                piece(PIECES, 0, 0, 2)
            };
        }
        fill
    } else {
        // Not drawn until the room is visited or the floor's map held.
        if !flag(VISITED_BANK, 0x2C) && !held {
            return None;
        }
        if bit(0xB) {
            if bit(0xC) {
                piece(FILL, u, 0x98, 0)
            } else {
                piece(PIECES, 0x20, 0, 1)
            }
        } else if bit(0xC) {
            piece(PIECES, 0, 0, 1)
        } else {
            piece(OUTLINE, u, 0x50, 0)
        }
    };
    Some(DrawnRoom {
        record: 0xE,
        x: record.x,
        y: record.y,
        w: record.w,
        h: record.h,
        fill: Some(fill),
        outline: piece(OUTLINE, u, 0x50, 0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Check_room_no`: room 601 is floor 0xD when the door came from 602,
    /// and 0x10 from anywhere else.
    #[test]
    fn room_601_s_floor_follows_the_room_the_door_left() {
        let room = crate::state::RoomId::parse("6010").unwrap();
        let mut game = GameState::new(room, &crate::state::RoomState::default());
        game.is_re2_room = true;
        game.re2
            .leave_room(crate::state::RoomId::parse("6020").unwrap());
        game.re2_room_set();
        assert!(game.re2.flag(FLOOR_BANK, 0xD));
        assert!(!game.re2.flag(FLOOR_BANK, 0x10));
        let mut game = GameState::new(room, &crate::state::RoomState::default());
        game.is_re2_room = true;
        game.re2
            .leave_room(crate::state::RoomId::parse("6030").unwrap());
        game.re2_room_set();
        assert!(game.re2.flag(FLOOR_BANK, 0x10));
        assert!(!game.re2.flag(FLOOR_BANK, 0xD));
    }

    /// `Check_room_no`: room 60E is floor 0x11 once a status task has opened
    /// on its cut 1 (`Status` keeps `scd_var_cut` in `0x692FAC`), and 0x10
    /// from any other.
    #[test]
    fn room_60e_s_floor_follows_the_cut_the_status_task_opened_on() {
        let floor = |game: &GameState| {
            floor_of(5, 0xE, &game.re2_map_context(), |bank, index| {
                game.re2.flag(bank, index)
            })
        };
        let mut game = re2_game("60E0");
        game.re2.shown_cut = 1;
        assert_eq!(floor(&game), 0x10, "no status task yet");
        game.start_re2_status_task();
        assert_eq!(floor(&game), 0x11);
        // The byte stays as the task left it.
        game.re2.shown_cut = 0;
        assert_eq!(floor(&game), 0x11);
        game.start_re2_status_task();
        assert_eq!(floor(&game), 0x10);
    }

    #[test]
    fn the_visited_bits_count_from_each_stages_base() {
        assert_eq!(visited_index(0, 2), 2);
        assert_eq!(visited_index(1, 0), 0x1E);
        assert_eq!(visited_index(6, 3), 0x7E);
    }

    #[test]
    fn the_route_rooms_are_on_the_citys_floor() {
        let none = |_: u8, _: u8| false;
        let context = MapContext::default();
        for room in 0..=3 {
            assert_eq!(floor_of(0, room, &context, none), 0, "room {room}");
            assert_eq!(record_of(0, room), room);
        }
        assert_eq!(floor_of(0, 0x11, &context, none), 4);
        assert_eq!(
            floor_of(4, 5, &context, |bank, index| (bank, index) == (4, 0x63)),
            0xC
        );
        assert_eq!(record_of(0, 0x18), 4);
        assert_eq!(record_of(1, 4), 0);
    }

    /// `status_map`: room 102, visited with room 100, the marker where the
    /// original drew it.
    #[test]
    fn room_102_fills_the_visited_rooms_and_marks_the_player() {
        let visited = |bank: u8, index: u8| bank == VISITED_BANK && matches!(index, 0 | 2);
        let view = map_view(
            0,
            0,
            2,
            [-11800, -4600],
            0x400,
            &MapContext::default(),
            visited,
        );
        assert_eq!(view.map, 0);
        // Nothing else is drawn: the city's map isn't held.
        assert_eq!(view.rooms.len(), 2);
        let here = view.rooms[1];
        assert_eq!((here.x, here.y), (81, 112));
        assert_eq!(here.fill.map(|fill| fill.clut), Some(1));
        assert_eq!(view.rooms[0].fill.map(|fill| fill.clut), Some(0));
        // Facing 0x400: direction 2, the first row's third cell.
        assert_eq!(
            view.marker,
            Some(Marker {
                x: 111,
                y: 164,
                u: 24,
                v: 0
            })
        );
        // On another floor there's no marker.
        assert_eq!(
            map_view(1, 0, 2, [0, 0], 0, &MapContext::default(), visited).marker,
            None
        );
    }

    fn re2_game(room: &str) -> GameState {
        let mut game = GameState::new(
            crate::state::RoomId::parse(room).unwrap(),
            &crate::state::RoomState::default(),
        );
        game.is_re2_room = true;
        game
    }

    #[test]
    fn extreme_battle_marks_a_room_not_yet_visited_in_fg_common() {
        let mut game = re2_game("F120");
        game.re2_extreme_new_room();
        assert!(!game.re2.flag(COMMON_BANK, EXTREME_NEW_ROOM));
        game.re2
            .set_flag(0, crate::scd2::host::FG_SYSTEM_EXTREME, 1);
        game.re2_extreme_new_room();
        assert!(game.re2.flag(COMMON_BANK, EXTREME_NEW_ROOM));
        // `special_ex_leon_open`'s `mapfg` on `Game_loop`'s first tick:
        // room F12 is stage 5's room 0x12, bit 117.
        game.re2_room_set();
        assert!(game.re2.flag(VISITED_BANK, 117));
        game.re2_extreme_new_room();
        assert!(!game.re2.flag(COMMON_BANK, EXTREME_NEW_ROOM));
    }

    #[test]
    fn the_room_load_marks_fg_map_and_the_floor() {
        let mut game = re2_game("2010");
        game.re2_room_set();
        assert!(game.re2.flag(VISITED_BANK, 0x1F));
        assert!(game.re2.flag(FLOOR_BANK, 2));
        assert_eq!(game.re2.banks[7], [0; 8]);
        let mut game = re2_game("20B0");
        game.re2_room_set();
        assert!(game.re2.flag(9, 0x29));
        assert!(game.re2.flag(35, 2));
        assert_eq!(
            game.re2_map_flags_trace(),
            "00000000,00400000,00000000,00000000,00000000,00000000,00000000,20000000"
        );
    }

    #[test]
    fn floor_of_reads_fg_common() {
        let context = MapContext::default();
        let common = |index: u8| move |bank: u8, i: u8| (bank, i) == (4, index);
        assert_eq!(floor_of(4, 5, &context, common(0x63)), 0xC);
        assert_eq!(
            floor_of(4, 5, &context, |bank, i| (bank, i) == (2, 0x63)),
            0xA
        );
        assert_eq!(floor_of(6, 0, &context, common(0x89)), 0x13);
        assert_eq!(floor_of(6, 0, &context, |_, _| false), 0x12);
    }

    /// Every room of floor `floor` visited: the records in order.
    fn every_room(floor: u8, context: &MapContext) -> Vec<DrawnRoom> {
        let visited = |bank: u8, _: u8| bank == VISITED_BANK;
        map_view(floor, 0, 0, [0, 0], 0, context, visited).rooms
    }

    #[test]
    fn claire_reads_map_info1() {
        let leon = every_room(6, &MapContext::default());
        assert_eq!((leon[8].outline.u, leon[8].outline.v), (48, 72));
        let claire = MapContext {
            status: 0x8000_0000,
            ..MapContext::default()
        };
        let rooms = every_room(6, &claire);
        assert_eq!((rooms[8].outline.u, rooms[8].outline.v), (40, 120));
        assert_eq!((rooms[8].x, rooms[8].y), (123, 102));
        // Claire's B scenario takes Leon's rectangle (`0x5018B0`).
        let claire_b = MapContext {
            status: 0xC000_0000,
            ..MapContext::default()
        };
        let rooms = every_room(6, &claire_b);
        assert_eq!((rooms[8].outline.u, rooms[8].outline.v), (48, 72));
        assert_eq!(
            (rooms[8].w, rooms[8].h, rooms[8].x, rooms[8].y),
            (40, 33, 103, 103)
        );
    }

    #[test]
    fn the_extra_modes_open_the_stations_lower_floors() {
        // Held and not visited, these records are hidden from an odd `pld`
        // in a scenario A but shown in these games.
        let shown = |floor: u8, context: MapContext| {
            let held = move |bank: u8, index: u8| (bank, index) == (HELD_BANK, floor);
            map_view(floor, 0, 0, [0, 0], 0, &context, held).rooms.len()
        };
        let odd = MapContext {
            pld_odd: true,
            ..MapContext::default()
        };
        let tofu = MapContext {
            status: 0x0200_0000,
            ..odd
        };
        let extreme = MapContext {
            extreme: true,
            ..odd
        };
        // Floor 5's records 1, 9 and 10 and floor 6's 0, 1, 2 and 9.
        for (floor, opened) in [(5, 3), (6, 4)] {
            let hidden = shown(floor, odd);
            assert_eq!(shown(floor, tofu), hidden + opened, "floor {floor}");
            assert_eq!(shown(floor, extreme), hidden + opened, "floor {floor}");
        }
        // Claire's floor 6 record 8 takes Leon's rectangle in them too.
        for context in [tofu, extreme] {
            let claire = MapContext {
                status: context.status | 0x8000_0000,
                ..context
            };
            let rooms = every_room(6, &claire);
            assert_eq!((rooms[8].outline.u, rooms[8].outline.v), (48, 72));
            assert_eq!((rooms[8].x, rooms[8].y), (103, 103));
        }
    }

    #[test]
    fn a_new_game_raises_its_modes_fg_map_c() {
        use crate::scd2::host::{
            FG_STATUS_EXTRA, FG_SYSTEM_EXTREME, FG_SYSTEM_RESULT, STATUS_BANK,
        };
        // `mapfg`'s sixth word on `Game_loop`'s first tick of `newgame_leon`,
        // `special_4th_status`, `prologue_claire_b` and
        // `special_ex_leon_open`.
        let start = |flags: &[(u8, u8)]| {
            let mut game = re2_game("2010");
            for &(bank, index) in flags {
                game.re2.set_flag(bank, index, 1);
            }
            game.re2_map_start();
            game.re2.banks[usize::from(FILL_BANK)][0]
        };
        assert_eq!(start(&[]), 0);
        assert_eq!(start(&[(STATUS_BANK, 1)]), 0);
        assert_eq!(start(&[(STATUS_BANK, FG_STATUS_EXTRA)]), 0x0800_0000);
        assert_eq!(start(&[(STATUS_BANK, 0), (STATUS_BANK, 1)]), 0x0800_0000);
        assert_eq!(start(&[(0, FG_SYSTEM_EXTREME)]), 0x4800_0000);
        assert_eq!(start(&[(0, FG_SYSTEM_EXTREME), (0, FG_SYSTEM_RESULT)]), 0);
    }

    #[test]
    fn the_scenario_column_follows_the_pld() {
        // Floor 6's record 0 has `+E` 0 and `+F` 1; its map is held.
        let held = |bank: u8, index: u8| (bank, index) == (HELD_BANK, 6);
        let shown = |pld_odd| {
            let context = MapContext {
                pld_odd,
                ..MapContext::default()
            };
            map_view(6, 0, 0, [0, 0], 0, &context, held)
                .rooms
                .iter()
                .any(|room| (room.x, room.y) == (85, 135))
        };
        assert!(shown(false));
        assert!(!shown(true));
    }

    #[test]
    fn floor_17_record_4_narrows_in_scenario_b() {
        assert_eq!(every_room(17, &MapContext::default())[4].w, 95);
        let b = MapContext {
            status: 0x4000_0000,
            ..MapContext::default()
        };
        assert_eq!(every_room(17, &b)[4].w, 0x2C);
    }

    #[test]
    fn a_held_floor_shows_every_room() {
        let held = |bank: u8, index: u8| (bank, index) == (HELD_BANK, 2);
        let view = map_view(2, 2, 1, [0, 0], 0, &MapContext::default(), held);
        assert_eq!(view.rooms.len(), 18);
        // Without the map only the visited rooms show.
        let visited = |bank: u8, index: u8| (bank, index) == (VISITED_BANK, 0x1F);
        let view = map_view(2, 2, 1, [0, 0], 0, &MapContext::default(), visited);
        let here = view
            .rooms
            .iter()
            .find(|room| (room.x, room.y) == (99, 139))
            .unwrap();
        assert_eq!(here.fill.map(|fill| fill.clut), Some(1));
        assert_eq!(view.rooms.len(), 1);
        let held = map_view(2, 2, 1, [0, 0], 0, &MapContext::default(), |bank, index| {
            held(bank, index) || visited(bank, index)
        });
        assert_eq!(held.rooms.len(), 18);
    }

    /// `0x4FAC2C`'s first test outside the room: floor 2's room 0xE isn't
    /// drawn until it is visited (bank 9's 0x2C) or the floor's map held.
    #[test]
    fn floor_2s_room_0xe_needs_a_visit_or_the_map() {
        let shows = |flag: fn(u8, u8) -> bool| {
            map_view(2, 2, 1, [0, 0], 0, &MapContext::default(), flag)
                .rooms
                .iter()
                .any(|room| room.record == 0xE)
        };
        assert!(!shows(|_, _| false));
        assert!(shows(|bank, index| (bank, index) == (VISITED_BANK, 0x2C)));
        assert!(shows(|bank, index| (bank, index) == (HELD_BANK, 2)));
    }

    /// `0x4FAC2C`: with one half of room 20E seen, the half's piece takes
    /// CLUT 2 while the player is in the room (`0x4FAC6A`, `0x4FACBE`) and 1
    /// from elsewhere.
    #[test]
    fn room_20e_s_seen_half_is_red_with_the_player_in_it() {
        let fill = |room: u8, up: &'static [u8]| {
            map_view(
                2,
                1,
                room,
                [0, 0],
                0,
                &MapContext::default(),
                |bank, index| {
                    (bank, index) == (VISITED_BANK, 0x2C)
                        || (bank == FILL_BANK && up.contains(&index))
                },
            )
            .rooms
            .iter()
            .find(|room| room.record == 0xE)
            .and_then(|room| room.fill)
            .map(|fill| (fill.texture, fill.u, fill.clut))
        };
        assert_eq!(fill(0xE, &[8, 0xB]), Some((PIECES, 0x20, 2)));
        assert_eq!(fill(0xE, &[9, 0xC]), Some((PIECES, 0, 2)));
        assert_eq!(fill(1, &[8, 0xB]), Some((PIECES, 0x20, 1)));
        assert_eq!(fill(1, &[9, 0xC]), Some((PIECES, 0, 1)));
    }

    /// A floor's map held doesn't make it a floor to change to: only
    /// having stood on it does.
    #[test]
    fn a_held_map_is_not_a_floor_stood_on() {
        let held = |bank: u8, _: u8| bank == HELD_BANK;
        assert_eq!(floor_after(2, true, false, held), 2);
        assert_eq!(floor_after(3, false, true, held), 3);
        assert_eq!(floor_after(2, true, true, held), 2);
        assert!(arrows(2, &held).is_empty());
    }

    #[test]
    fn the_arrows_need_the_target_floor() {
        let stood = |floors: &'static [u8]| {
            move |bank: u8, index: u8| bank == FLOOR_BANK && floors.contains(&index)
        };
        assert_eq!(
            arrows(2, &stood(&[3])),
            [Arrow {
                x: 152,
                y: 20,
                u: 0
            }]
        );
        // The down arrow is added first.
        assert_eq!(
            arrows(2, &stood(&[3, 5])),
            [
                Arrow {
                    x: 152,
                    y: 214,
                    u: 14
                },
                Arrow {
                    x: 152,
                    y: 20,
                    u: 0
                }
            ]
        );
        assert_eq!(arrows(4, &stood(&[2, 3, 4, 5])).len(), 1);
        assert!(arrows(2, &stood(&[])).is_empty());
        // Floors 0 and 1 have none, whatever is set.
        assert!(arrows(0, &|_, _| true).is_empty());
        assert!(arrows(1, &|_, _| true).is_empty());
    }

    #[test]
    fn the_door_icons() {
        let leon_a = MapContext::default();
        let held = |floor: u8| move |bank: u8, index: u8| (bank, index) == (HELD_BANK, floor);
        // Floor 2 held, every door locked: its six records as walked.
        let icons = door_icons(2, &leon_a, &held(2));
        assert_eq!(
            icons
                .iter()
                .map(|icon| (icon.x, icon.y, icon.u))
                .collect::<Vec<_>>(),
            [
                (55, 140, 32),
                (101, 108, 40),
                (201, 82, 40),
                (211, 122, 48),
                (244, 91, 16),
                (244, 135, 24)
            ]
        );
        // A door unlocked (`fg_key`'s bit 4) has no icon.
        let unlocked = |bank: u8, index: u8| held(2)(bank, index) || (bank, index) == (KEY_BANK, 4);
        assert_eq!(door_icons(2, &leon_a, &unlocked).len(), 5);
        // Without the floor's map there are none, nor in the extra modes.
        assert!(door_icons(2, &leon_a, &|_, _| false).is_empty());
        let extra = MapContext {
            status: 0x0200_0000,
            ..leon_a
        };
        assert!(door_icons(2, &extra, &held(2)).is_empty());
        // Flags 0x80 (floor 3's door 9): drawn in A, hidden in B.
        let b = MapContext {
            status: 0x4000_0000,
            ..leon_a
        };
        let claire_b = MapContext {
            status: 0xC000_0000,
            ..leon_a
        };
        assert_eq!(door_icons(3, &leon_a, &held(3)).len(), 1);
        assert!(door_icons(3, &b, &held(3)).is_empty());
        // Flags 0x42 (floor 16's door 24): hidden in A and for Claire in B.
        assert_eq!(door_icons(16, &leon_a, &held(16)).len(), 1);
        assert_eq!(door_icons(16, &b, &held(16)).len(), 2);
        assert_eq!(door_icons(16, &claire_b, &held(16)).len(), 1);
    }

    #[test]
    fn the_view_shows_the_shown_floors_doors_and_the_page_its_arrows() {
        let mut game = re2_game("2010");
        game.re2_room_set();
        for floor in [2, 3, 4] {
            game.re2.set_flag(HELD_BANK, floor, 1);
        }
        game.re2.set_flag(FLOOR_BANK, 3, 1);
        game.re2_file.map_floor = 2;
        let view = game.re2_map_view();
        assert_eq!(view.doors.len(), 6);
        assert_eq!(view.arrows.len(), 1);
        assert!(view.marker.is_some());
        // One of its doors unlocked.
        game.re2.set_flag(KEY_BANK, 5, 1);
        assert_eq!(game.re2_map_view().doors.len(), 5);
        // Floor 3: down only until floor 4 is stood on, its one door, and
        // no marker.
        game.re2_file.map_floor = 3;
        let view = game.re2_map_view();
        assert_eq!((view.map, view.arrows.len(), view.doors.len()), (2, 1, 1));
        game.re2.set_flag(FLOOR_BANK, 4, 1);
        assert_eq!(game.re2_map_view().arrows.len(), 2);
        assert!(view.marker.is_none());
    }

    #[test]
    fn the_context_comes_from_the_game() {
        let mut game = re2_game("2010");
        game.re2.banks[1][0] = 0x8000_0000;
        game.re2.player.floor = 3;
        game.id.player_flag = 1;
        game.re2.pl_id = 1;
        let context = game.re2_map_context();
        assert_eq!(context.status, 0x8000_0000);
        assert_eq!(context.player, 3);
        assert!(context.pld_odd);
    }
}
