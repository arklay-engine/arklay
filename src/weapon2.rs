//! RE2's shots: `Em_ck`, `hit_scan_ck` and `Weapon_at_ck`.
//!
//! The player's routine finds its target here, from a view of the enemy slots
//! taken before it ran, and leaves a [`Hit`] for `zombie2` to take. The
//! instant hits ported are the handguns', the magnums', the shotguns', the
//! Colt S.A.A.'s and the Beretta's; the launchers' and the bowgun's are their
//! effects'.

use crate::player2::rot_matrix;
use crate::sca::square_root0;
use crate::state::ScaRect;
use crate::zombie2::sca_ck_line;

/// What `Sca_ck_line` is asked for in both.
const LINE_MASK: u16 = 0x80;
const COLT: u8 = crate::player2::COLT;
const BERETTA: u8 = crate::player2::BERETTA;
const SMG: u8 = crate::player2::SMG;
const GATLING: u8 = crate::player2::GATLING;
const SPARK: u8 = crate::player2::SPARK;
/// `Type`'s bits for out of reach, and for someone only aimed at if nobody else is.
const TYPE_UNTARGETED: u16 = 0xC000;
const TYPE_ON_FLOOR: u16 = 0x2000;

/// What the player's routine sees of an enemy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Target {
    pub slot: usize,
    pub id: u8,
    pub be_flg: u32,
    pub kind: u16,
    pub life: i16,
    pub damage_cnt: u8,
    pub pos: [i32; 3],
    /// `Atd[0]`'s `X` and `Z`, and its `At_w`.
    pub at: [i32; 2],
    /// `Atd[0]`'s `Y`, where the spark shot's strike (`Esp_0E`) ends.
    pub at_y: i32,
    pub at_w: u16,
    /// `+0x1EE`: how much wider (a quarter of it) a shot's first box
    /// (`Weapon_at_ck`) and a blast's (`FUN_004d7e30`) are for this body.
    /// Each kind's init sets it; a licker's box sets change it.
    pub widen: u16,
    /// `Workm.t[1]` of its neck.
    pub neck_y: i32,
    /// `Workm.t[1]` of its part 8, the player's own `Neck_no`, where
    /// [`next_target`] looks whatever its neck is: as the last draw left it,
    /// for the player moves before this tick's.
    pub part8_y: i32,
    /// `Atd[0]`'s `Ofs_y` (`+0x98`) and `At_h` (`+0x9e`), and `Cdir_y`, for
    /// what a blast hits.
    pub ofs_y: i16,
    pub at_h: u16,
    pub angle: u16,
}

impl Target {
    fn in_play(&self) -> bool {
        self.be_flg & 1 != 0
    }

    /// Whether the aim would turn to it: alive, in play and within reach,
    /// which leaves out the props.
    pub fn threatens(&self) -> bool {
        self.in_play() && self.life >= 0 && self.kind & TYPE_UNTARGETED == 0
    }
}

/// What `Weapon_at_ck` does to the enemy it hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub slot: usize,
    /// The body's id, whose `Wp_dmg_tbl` entry the damage came from.
    pub id: u8,
    /// `Routine_1`: the player's `Type`.
    pub weapon: u8,
    /// The player's `Be_flg` sign: the shot was aimed up.
    pub high: bool,
    /// Which record of the shot's three: the damage word's field.
    pub band: u8,
    /// Which of `D_life_d`, `D_life_c` and `D_life_u`.
    pub region: u8,
    pub damage: i16,
    /// What the region's count loses.
    pub stun: u8,
    /// `Damage_cnt`'s new count.
    pub count: u8,
    /// `Damage_flg`'s bits for what the shot crossed.
    pub flags: u16,
}

/// `Em_ck`: the slot to aim at, the nearest in view, but one on the floor only
/// when there's nobody else. A `range` of 0 is no limit.
pub fn em_ck(
    targets: &[Target],
    sca: &[ScaRect],
    pos: [i32; 3],
    neck: [i32; 3],
    range: u32,
) -> Option<usize> {
    let mut standing = (if range == 0 { i32::MAX as u32 } else { range }, None);
    let mut floored = (i32::MAX as u32, None);
    for target in targets.iter().filter(|target| target.in_play()) {
        if target.kind & TYPE_UNTARGETED != 0 || target.life < 0 {
            continue;
        }
        let (dx, dz) = (pos[0] - target.pos[0], pos[2] - target.pos[2]);
        let distance = square_root0(dz.wrapping_mul(dz).wrapping_add(dx.wrapping_mul(dx))) as u32;
        let to = [target.at[0], target.neck_y, target.at[1]];
        if sca_ck_line(sca, neck, to, LINE_MASK) {
            continue;
        }
        let best = if target.kind & TYPE_ON_FLOOR == 0 {
            &mut standing
        } else {
            &mut floored
        };
        if distance < best.0 {
            *best = (distance, Some(target.slot));
        }
    }
    standing.1.or(floored.1)
}

/// `0x4D6CC0`: the slot the button that switches target while aiming takes.
/// From the slot after `current` and round again, it looks at each of the
/// `count` enemies (`BYTE_00989eeb`) in `live`, the slots in play in order,
/// and keeps the last that is alive, targeted, within a quarter turn of
/// `angle` and in clear sight: so each press goes back a slot. `current` is
/// looked at last and kept only when nobody else will do.
pub fn next_target(
    targets: &[Target],
    live: &[usize],
    count: usize,
    sca: &[ScaRect],
    (pos, neck, angle): ([i32; 3], [i32; 3], u16),
    current: Option<usize>,
) -> Option<usize> {
    let first = live
        .iter()
        .take(count)
        .position(|&slot| Some(slot) == current)
        .map(|index| index + 1)
        .filter(|&next| next != count)
        .unwrap_or(0);
    let mut last = None;
    let mut before = None;
    for &slot in live.iter().cycle().skip(first).take(count) {
        let Some(target) = targets.iter().find(|target| target.slot == slot) else {
            continue;
        };
        let to = [target.at[0], target.part8_y, target.at[1]];
        if target.life >= 0
            && faces(pos, angle, target.pos, 0x400)
            && !sca_ck_line(sca, neck, to, LINE_MASK)
            && target.kind & TYPE_UNTARGETED == 0
        {
            before = last.replace(slot);
        }
    }
    if last == current && before.is_some() {
        before
    } else {
        last
    }
}

/// `Goto00_ck`: whether `at` is within `reach` of the way `angle` faces.
pub fn faces(pos: [i32; 3], angle: u16, at: [i32; 3], reach: u16) -> bool {
    let to = crate::player2::direction_ck(pos[0], pos[2], at[0], at[2]);
    to.wrapping_sub(angle).wrapping_add(reach) & 0x0FFF < reach * 2
}

/// `hit_scan_data` of a weapon: how far above and below the shoulder a shot is
/// level, and the shoulder's height by `pld_to_player_map`.
const fn hit_scan_data(weapon: u8) -> (i32, i32, [i32; 2]) {
    match weapon {
        5 | 6 => (-200, 300, [-2427, 0]),
        COLT => (-400, 30, [-1850, -1890]),
        SMG => (-400, 200, [-1894, -1809]),
        // The flamethrower's, and the launchers', have no shoulder.
        crate::player2::FLAMETHROWER => (-200, 300, [0, 0]),
        7 => (-500, 150, [-1813, 0]),
        8 => (-500, 200, [-1813, 0]),
        _ => (-200, 300, [-2427, -2120]),
    }
}

/// `pld_to_player_map` (`0x53A3F8`): which of a weapon's two shoulders in
/// `hit_scan_data` a player id takes. Chris (0xB) takes the first, like
/// Leon, and character 0xE the second.
const PLD_TO_PLAYER_MAP: [u8; 15] = [0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 0, 1, 1];

/// `hit_scan_ck`: `Be_flg`'s level of the shot, as `BYTE_0053a520` has it: 0 for
/// low, 1 level and 2 up. `y` is the hand's.
pub fn hit_scan_ck(id: u8, weapon: u8, pos_y: i32, parts0_y: i32, y: i32) -> usize {
    let (low, high, shoulders) = hit_scan_data(weapon);
    // Character 0xE's own shoulder with the Colt (`DAT_0053a3c4`) is -1850,
    // the first row's.
    let row = if id == 0xE && weapon == COLT {
        0
    } else {
        PLD_TO_PLAYER_MAP
            .get(usize::from(id))
            .map_or(usize::from(id & 1), |&row| usize::from(row))
    };
    let shoulder = ((shoulders[row] + pos_y) * parts0_y) >> 12;
    if y < low + shoulder {
        2
    } else if high + shoulder < y {
        0
    } else {
        1
    }
}

/// A record of `At_tbl_top`: what each of its three rectangles may reach, and
/// `Attack_r_ck0`'s `x`, `z`, width and length of each.
struct Record {
    reach: [u8; 3],
    rects: [[i16; 4]; 3],
}

/// A record's three rectangles, from the reaches of each level below.
const fn record(reach: [u8; 3], rects: [[i16; 4]; 3]) -> Record {
    Record { reach, rects }
}

const REACH: [[u8; 3]; 3] = [[0x4, 0x2, 0x1], [0x8, 0x8, 0x8], [0x10, 0x20, 0x40]];

/// `At_tbl_top`'s handguns, by the shot's level.
const HANDGUN: [Record; 3] = [
    record(
        REACH[0],
        [
            [100, 0, 1000, 375],
            [4100, 0, 1000, 500],
            [8100, 0, 2500, 625],
        ],
    ),
    record(
        REACH[1],
        [
            [200, 0, 1000, 375],
            [4200, 0, 1000, 500],
            [8200, 0, 7500, 625],
        ],
    ),
    record(
        REACH[2],
        [
            [100, 0, 1000, 375],
            [4100, 0, 1000, 500],
            [8200, 0, 2500, 625],
        ],
    ),
];

/// The magnums'.
const MAGNUM: [Record; 3] = [
    record(
        REACH[0],
        [
            [100, 0, 1000, 125],
            [4100, 0, 1000, 150],
            [8100, 0, 2500, 175],
        ],
    ),
    record(
        REACH[1],
        [
            [200, 0, 1000, 125],
            [4200, 0, 1000, 150],
            [7200, 0, 7500, 175],
        ],
    ),
    record(
        REACH[2],
        [
            [100, 0, 1000, 125],
            [4100, 0, 1000, 150],
            [8100, 0, 2500, 175],
        ],
    ),
];

/// The shotgun's.
const SHOTGUN: [Record; 3] = [
    record(
        REACH[0],
        [
            [100, 0, 1000, 500],
            [4100, 0, 1000, 750],
            [8100, 0, 2500, 1000],
        ],
    ),
    record(
        REACH[1],
        [
            [200, 0, 1000, 625],
            [4200, 0, 1000, 875],
            [8200, 0, 7500, 1125],
        ],
    ),
    record(
        REACH[2],
        [
            [100, 0, 750, 500],
            [3100, 0, 1500, 750],
            [9100, 0, 2500, 1000],
        ],
    ),
];

/// The custom shotgun's.
const CUSTOM_SHOTGUN: [Record; 3] = [
    record(
        REACH[0],
        [
            [100, 0, 1000, 500],
            [4100, 0, 1000, 875],
            [8100, 0, 2500, 1125],
        ],
    ),
    record(
        REACH[1],
        [
            [200, 0, 1000, 625],
            [4200, 0, 1000, 1000],
            [8200, 0, 7500, 1250],
        ],
    ),
    record(
        REACH[2],
        [
            [100, 0, 750, 500],
            [3100, 0, 1000, 875],
            [7100, 0, 2500, 1125],
        ],
    ),
];

/// The spark shot's (`0x539CB0`): a rectangle at each level, which only
/// finds the body its effect strikes.
const SPARK_RECORDS: [Record; 3] = [
    record([0x4, 0, 0], [[200, 0, 3500, 500], [0; 4], [0; 4]]),
    record([0x8, 0, 0], [[200, 0, 3500, 500], [0; 4], [0; 4]]),
    record([0x10, 0, 0], [[200, 0, 3500, 500], [0; 4], [0; 4]]),
];

/// The gatling gun's (`0x539D68`). `pl_mv05_w5_t2` only ever looks with
/// the level's, one long rectangle of 7500.
const GATLING_RECORDS: [Record; 3] = [
    record(
        REACH[0],
        [
            [100, 0, 1000, 500],
            [4100, 0, 1000, 625],
            [8100, 0, 2500, 625],
        ],
    ),
    record([0x8, 0x4, 0x10], [[200, 0, 7500, 500]; 3]),
    record(
        REACH[2],
        [
            [100, 0, 1000, 375],
            [4100, 0, 1000, 500],
            [8200, 0, 2500, 625],
        ],
    ),
];

/// What a weapon's shot is: its rectangles, and what it does to a zombie.
fn shot_records(weapon: u8) -> Option<&'static [Record; 3]> {
    let records = match weapon {
        SPARK => &SPARK_RECORDS,
        GATLING => &GATLING_RECORDS,
        // The Colt's, the sub-machine gun's and the Beretta's entries point at
        // the handguns' records.
        2..=4 | COLT | SMG | BERETTA => &HANDGUN,
        5 | 6 => &MAGNUM,
        7 => &SHOTGUN,
        8 => &CUSTOM_SHOTGUN,
        _ => return None,
    };
    Some(records)
}

/// `Wp_dmg_tbl`'s entry for a body in play. `Em_34` points its own at the
/// second form's rows as it changes (`FUN_0049bf30`'s `Routine_2` 6, the
/// step after `Type` takes its bit 0, and it can't be hurt between the two):
/// the first form's with a lower fourth height, and less for the gatling
/// gun.
fn target_damage(target: &Target, weapon: u8) -> Option<&'static Damage> {
    if target.id != G4_ID || target.kind & G4_SECOND == 0 {
        return damage_table(target.id, weapon);
    }
    match weapon {
        SMG => Some(&G4_SECOND_SMG),
        GATLING => Some(&G4_SECOND_GATLING),
        SPARK => Some(&G4_SECOND_SPARK),
        COLT | BERETTA => G4_SECOND_DAMAGE.first(),
        _ => G4_SECOND_DAMAGE.get(usize::from(weapon).checked_sub(2)?),
    }
}

/// `Wp_dmg_tbl`'s entry for the target.
fn damage_table(id: u8, weapon: u8) -> Option<&'static Damage> {
    // The Colt's and the Beretta's rows are the handgun's but for `Em_30`'s
    // Colt (`0x5369d0`'s fourteenth) and `Em_3B`'s Beretta, which has the
    // lower heights.
    let weapon = match (id, weapon) {
        (G1_ID, COLT) => return Some(&G1_COLT),
        (LARVA_ID, BERETTA) => return Some(&LARVA_BERETTA),
        (_, SMG) => return smg_damage(id),
        (_, GATLING) => return gatling_damage(id),
        (_, SPARK) => return spark_damage(id),
        (_, COLT | BERETTA) => 2,
        _ => weapon,
    };
    let table = match id {
        LICKER_ID => &LICKER_DAMAGE,
        LICKER_24_ID => &LICKER_24_DAMAGE,
        DOG_ID => &DOG_DAMAGE,
        CROW_ID => &CROW_DAMAGE,
        MRX_ID => &MRX_DAMAGE,
        TYRANT_ID => &TYRANT_DAMAGE,
        G1_ID => &G1_DAMAGE,
        G2_ID => &G2_DAMAGE,
        G3_ID => &G3_DAMAGE,
        G4_ID => &G4_DAMAGE,
        G5_ID => &G5_DAMAGE,
        crate::zombie2::EMBRYO_ID | crate::zombie2::ADULT_ID => &ADULT_DAMAGE,
        // `Em_26` points at `Em_25`'s rows.
        SPIDER_ID | YOUNG_ID => &SPIDER_DAMAGE,
        ALLIGATOR_ID => &ALLIGATOR_DAMAGE,
        IVY_ID | VINE_ID | POISON_IVY_ID => &PLANT_DAMAGE,
        MOTH_ID => &MOTH_DAMAGE,
        LARVA_ID => &LARVA_DAMAGE,
        crate::zombie2::ROACH_ID => &ROACH_DAMAGE,
        crate::zombie2::EM2D_ID => &EM2D_DAMAGE,
        _ => &DAMAGE,
    };
    table.get(usize::from(weapon).checked_sub(2)?)
}

/// `Wp_dmg_tbl`'s entry for a weapon on a zombie: the damages by band, in ten
/// bits each; what the region loses in three bits each from the bottom, and
/// `Damage_cnt` in seven from the ninth; and the heights `Set_MinMax` reads.
#[derive(Clone, Copy)]
struct Damage {
    damage: u32,
    stun: u32,
    heights: [i32; 6],
}

const HANDGUN_HEIGHTS: [i32; 6] = [-5000, -2000, -3000, 2000, -500, 3000];
const SHOTGUN_HEIGHTS: [i32; 6] = [-5000, 500, -3000, 2000, -500, 3000];
/// `Type & 0xFFF` of 2 to 8.
const DAMAGE: [Damage; 7] = [
    Damage {
        damage: 0x00E0_3C10,
        stun: 0x0285_0A14,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x00E0_3C10,
        stun: 0x0285_0A14,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x00E0_3C10,
        stun: 0x0081_0214,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x384E_1384,
        stun: 0x078F_1E0A,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x384E_1384,
        stun: 0x078F_1E0A,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x0280_F0C8,
        stun: 0x078F_1E0A,
        heights: SHOTGUN_HEIGHTS,
    },
    Damage {
        damage: 0x03C1_412C,
        stun: 0x078F_1E0A,
        heights: SHOTGUN_HEIGHTS,
    },
];

const CROW_ID: u8 = crate::zombie2::CROW_ID;
const CROW_HEIGHTS: [i32; 6] = [-6000, -3000, -4000, -500, -500, 3000];
/// The same rows for `Em_21`, `Em_21_wp_tbl`.
const CROW_DAMAGE: [Damage; 7] = [
    Damage {
        damage: 0x00F0_3C0F,
        stun: 0x078F_1E0A,
        heights: CROW_HEIGHTS,
    },
    Damage {
        damage: 0x00F0_3C0F,
        stun: 0x078F_1E0A,
        heights: CROW_HEIGHTS,
    },
    Damage {
        damage: 0x00F0_3C0F,
        stun: 0x078F_1E0A,
        heights: CROW_HEIGHTS,
    },
    Damage {
        damage: 0x0C83_20C8,
        stun: 0x078F_1E0A,
        heights: CROW_HEIGHTS,
    },
    Damage {
        damage: 0x12C4_B12C,
        stun: 0x078F_1E0A,
        heights: CROW_HEIGHTS,
    },
    Damage {
        damage: 0x00F0_503C,
        stun: 0x078F_1E0A,
        heights: CROW_HEIGHTS,
    },
    Damage {
        damage: 0x01E0_A078,
        stun: 0x078F_1E0A,
        heights: CROW_HEIGHTS,
    },
];

const MRX_ID: u8 = crate::zombie2::MRX_ID;
const MRX_HANDGUN: [i32; 6] = [-4000, 100, -3000, 2400, -1000, 2600];
const MRX_SHOTGUN: [i32; 6] = [-4500, 800, -3000, 2400, -1000, 2600];
/// The same rows for `Em_2A`.
const MRX_DAMAGE: [Damage; 7] = [
    Damage {
        damage: 0x0100_4010,
        stun: 0x078F_1E0A,
        heights: MRX_HANDGUN,
    },
    Damage {
        damage: 0x0100_4010,
        stun: 0x078F_1E0A,
        heights: MRX_HANDGUN,
    },
    Damage {
        damage: 0x00F0_3C0F,
        stun: 0x0000_000A,
        heights: MRX_HANDGUN,
    },
    Damage {
        damage: 0x04B1_3851,
        stun: 0x078F_1E0A,
        heights: MRX_HANDGUN,
    },
    Damage {
        damage: 0x0641_9064,
        stun: 0x078F_1E0A,
        heights: MRX_HANDGUN,
    },
    Damage {
        damage: 0x0280_B432,
        stun: 0x078F_1E0A,
        heights: MRX_SHOTGUN,
    },
    Damage {
        damage: 0x0461_2C50,
        stun: 0x078F_1FB4,
        heights: MRX_SHOTGUN,
    },
];

const TYRANT_ID: u8 = crate::zombie2::TYRANT_ID;
/// The same rows for `Em_2B` (`0x5366D0`): Mr. X's, but for the magnum's
/// first band.
const TYRANT_DAMAGE: [Damage; 7] = {
    let mut rows = MRX_DAMAGE;
    rows[3].damage = 0x04B1_3850;
    rows
};

const G1_ID: u8 = crate::zombie2::G1_ID;
/// The same rows for `Em_30` (`0x5369d0`).
const G1_DAMAGE: [Damage; 7] = [
    Damage {
        damage: 0x00E0_3C10,
        stun: 0x0285_0A14,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x00E0_3C10,
        stun: 0x0285_0A14,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x00E0_3C10,
        stun: 0x0285_0A14,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x0551_605A,
        stun: 0x078F_1E0A,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x0641_9064,
        stun: 0x078F_1E0A,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x0330_DC3C,
        stun: 0x078F_1E0A,
        heights: SHOTGUN_HEIGHTS,
    },
    Damage {
        damage: 0x0501_545A,
        stun: 0x078F_1E0A,
        heights: SHOTGUN_HEIGHTS,
    },
];

/// `Wp_dmg_tbl`'s sub-machine gun rows (each table's fifteenth).
fn smg_damage(id: u8) -> Option<&'static Damage> {
    const fn row(damage: u32, stun: u32, heights: [i32; 6]) -> Damage {
        Damage {
            damage,
            stun,
            heights,
        }
    }
    const LICKER_HEIGHTS: [i32; 6] = [-5000, -2000, -3500, 500, -500, 2000];
    const ZOMBIE: Damage = row(0x0040_1004, 0x0081_020A, SHOTGUN_HEIGHTS);
    const LICKER: Damage = row(0x00B0_2C0B, 0x0285_0A0A, LICKER_HEIGHTS);
    const DOG: Damage = row(
        0x00A0_280A,
        0x0183_060A,
        [-5000, 50, -2000, 2000, -500, 3000],
    );
    const CROW: Damage = row(
        0x00F0_3C0F,
        0x078F_1E0A,
        [-6000, -3000, -4000, -500, -500, 3000],
    );
    const MRX: Damage = row(
        0x00D0_340D,
        0x0489_120A,
        [-3200, 100, -1000, 1600, -1000, 2600],
    );
    const G1: Damage = row(0x0080_2008, 0x0285_0A0A, SHOTGUN_HEIGHTS);
    const G2: Damage = row(
        0x00A0_280A,
        0x0285_0A0A,
        [-5000, 500, -6000, 2000, -500, 3000],
    );
    const G3: Damage = row(0x00C0_300C, 0x0408_100A, SHOTGUN_HEIGHTS);
    const SPIDER: Damage = row(
        0x00A0_280A,
        0x0285_0A0A,
        [-7000, -2000, -4200, 500, -500, 2000],
    );
    const ALLIGATOR: Damage = row(0x00A0_280A, 0x050A_140A, SHOTGUN_HEIGHTS);
    const PLANT: Damage = row(
        0x0050_1405,
        0x0306_0C0A,
        [-3000, 500, -3000, 2000, -500, 3000],
    );
    // `0x535F50`, `0x536250` and `0x5363D0`'s fifteenth rows.
    const EMBRYO: Damage = row(0x00A0_280A, 0x0285_0A0A, HANDGUN_HEIGHTS);
    // `0x5360D0`'s: the embryo's damage with the shotgun's heights.
    const ADULT: Damage = row(0x00A0_280A, 0x0285_0A0A, SHOTGUN_HEIGHTS);
    const ROACH: Damage = row(
        0x0070_1C07,
        0x0081_020A,
        [-4000, -2800, -3100, -1200, -1200, 100],
    );
    const EM2D: Damage = row(
        0x0070_1C07,
        0x0081_020A,
        [-3000, -2000, -3000, 2000, -500, 3000],
    );
    const MOTH: Damage = row(0x00A0_280A, 0x0285_0A0A, MOTH_HEIGHTS);
    const LARVA: Damage = row(0x0070_1C07, 0x0285_0A0A, LARVA_HEIGHTS);
    Some(match id {
        LICKER_ID | LICKER_24_ID => &LICKER,
        DOG_ID => &DOG,
        CROW_ID => &CROW,
        // `Em_2B`'s row is the same.
        MRX_ID | TYRANT_ID => &MRX,
        G1_ID => &G1,
        G2_ID => &G2,
        G3_ID => &G3,
        G4_ID => &G4_SMG,
        G5_ID => &G5_SMG,
        SPIDER_ID | YOUNG_ID => &SPIDER,
        ALLIGATOR_ID => &ALLIGATOR,
        IVY_ID | VINE_ID | POISON_IVY_ID => &PLANT,
        crate::zombie2::EMBRYO_ID => &EMBRYO,
        crate::zombie2::ADULT_ID => &ADULT,
        crate::zombie2::ROACH_ID => &ROACH,
        crate::zombie2::EM2D_ID => &EM2D,
        MOTH_ID => &MOTH,
        LARVA_ID => &LARVA,
        // The zombies' two tables (`0x535350`, `0x5354D0`) share the row.
        _ => &ZOMBIE,
    })
}

/// `Wp_dmg_tbl`'s gatling gun rows (each table's eighteenth).
fn gatling_damage(id: u8) -> Option<&'static Damage> {
    const fn row(damage: u32, stun: u32, heights: [i32; 6]) -> Damage {
        Damage {
            damage,
            stun,
            heights,
        }
    }
    const LICKER_HEIGHTS: [i32; 6] = [-5000, -2000, -3500, 500, -500, 2000];
    const ZOMBIE: Damage = row(0x0080_2008, 0x0102_040A, SHOTGUN_HEIGHTS);
    const LICKER: Damage = row(0x0140_5014, 0x0285_0A0A, LICKER_HEIGHTS);
    const DOG: Damage = row(
        0x0120_4812,
        0x0183_060A,
        [-5000, 50, -2000, 2000, -500, 3000],
    );
    const CROW: Damage = row(
        0x01E0_781E,
        0x078F_1E0A,
        [-6000, -3000, -4000, -500, -500, 3000],
    );
    const MRX: Damage = row(
        0x0180_6018,
        0x0489_120A,
        [-3200, 100, -1000, 1600, -1000, 2600],
    );
    const G1: Damage = row(0x0100_4010, 0x0285_0A0A, SHOTGUN_HEIGHTS);
    const G2: Damage = row(
        0x0120_4812,
        0x0285_0A0A,
        [-5000, 500, -6000, 2000, -500, 3000],
    );
    const G3: Damage = row(0x0140_5014, 0x0387_0E0A, SHOTGUN_HEIGHTS);
    // The spider's row has -5000 where its sub-machine gun row has -7000.
    const SPIDER: Damage = row(
        0x0120_4812,
        0x0285_0A0A,
        [-5000, -2000, -4200, 500, -500, 2000],
    );
    const ALLIGATOR: Damage = row(0x0120_4812, 0x050A_140A, SHOTGUN_HEIGHTS);
    const PLANT: Damage = row(
        0x00A0_280A,
        0x0306_0C0A,
        [-3000, 500, -3000, 2000, -500, 3000],
    );
    const EMBRYO: Damage = row(
        0x0110_4411,
        0x0285_0A0A,
        [-5000, -2000, -3000, 2000, -500, 3000],
    );
    const EM28: Damage = row(0x0110_4411, 0x0285_0A0A, SHOTGUN_HEIGHTS);
    const ROACH: Damage = row(
        0x0070_1C07,
        0x0081_020A,
        [-4000, -2800, -3100, -1200, -1200, 100],
    );
    const EM2D: Damage = row(
        0x00E0_380E,
        0x0081_020A,
        [-3000, -2000, -3000, 2000, -500, 3000],
    );
    const MOTH: Damage = row(0x0140_5014, 0x0285_0A0A, MOTH_HEIGHTS);
    // The larva's row has 5000 where its others have 500.
    const LARVA: Damage = row(
        0x00E0_380E,
        0x0285_0A0A,
        [-5000, -2000, -4000, 5000, -500, 2000],
    );
    Some(match id {
        LICKER_ID | LICKER_24_ID => &LICKER,
        DOG_ID => &DOG,
        CROW_ID => &CROW,
        // `Em_2B`'s row is the same.
        MRX_ID | TYRANT_ID => &MRX,
        G1_ID => &G1,
        G2_ID => &G2,
        G3_ID => &G3,
        G4_ID => &G4_GATLING,
        G5_ID => &G5_GATLING,
        SPIDER_ID | YOUNG_ID => &SPIDER,
        ALLIGATOR_ID => &ALLIGATOR,
        IVY_ID | VINE_ID | POISON_IVY_ID => &PLANT,
        crate::zombie2::EMBRYO_ID => &EMBRYO,
        0x28 => &EM28,
        crate::zombie2::ROACH_ID => &ROACH,
        crate::zombie2::EM2D_ID => &EM2D,
        MOTH_ID => &MOTH,
        LARVA_ID => &LARVA,
        // The zombies' two tables (`0x535350`, `0x5354D0`) share the row.
        _ => &ZOMBIE,
    })
}

/// The heights of `Wp_dmg_tbl`'s fourteenth rows, the spark shot's: its look
/// for a body (`Weapon_at_ck` with `0x8000`) reads only them, and hurts
/// nothing, so the damage and stun are left out. Its effect's strike reads
/// the rows' damage through [`heavy_rows`].
fn spark_damage(id: u8) -> Option<&'static Damage> {
    const fn row(heights: [i32; 6]) -> Damage {
        Damage {
            damage: 0,
            stun: 0,
            heights,
        }
    }
    const SPARK_HEIGHTS: [i32; 6] = [-4000, -2000, -3000, 2000, -500, 3000];
    const ZOMBIE: Damage = row(SPARK_HEIGHTS);
    const DOG: Damage = row([-3000, -2000, -2000, -1000, -1000, 3000]);
    const CROW: Damage = row([-6000, -3000, -4000, -500, -500, 3000]);
    const LICKER: Damage = row([-5000, -2000, -3500, 500, -500, 2000]);
    const SPIDER: Damage = row([-7000, -2000, -6000, 6000, -500, 500]);
    const MRX: Damage = row([-3200, 100, -2000, 1600, -1000, 2600]);
    const G2: Damage = row([-4000, -2000, -6000, 2000, -500, 3000]);
    const MOTH: Damage = row([-3000, -2000, -4000, -500, -500, 500]);
    const LARVA: Damage = row([-3000, -2000, -2500, -500, -1300, 500]);
    Some(match id {
        DOG_ID | crate::zombie2::ROACH_ID => &DOG,
        CROW_ID => &CROW,
        LICKER_ID | LICKER_24_ID => &LICKER,
        SPIDER_ID | YOUNG_ID => &SPIDER,
        // `Em_2B`'s row is the same.
        MRX_ID | TYRANT_ID => &MRX,
        G2_ID => &G2,
        MOTH_ID => &MOTH,
        LARVA_ID => &LARVA,
        // The zombies', the alligator's, the embryo's, room 205's bodies',
        // the plants', G1's, G3's and G5's.
        _ => &ZOMBIE,
    })
}

const G5_ID: u8 = crate::zombie2::G5_ID;
/// The same rows for `Em_36` (`0x537150`): the handguns take 15 to 17 off
/// it by the band, the magnum 70 to 75 and the custom one 100, the shotgun
/// 45 to 50 and the custom one 65 to 70.
const G5_DAMAGE: [Damage; 7] = {
    const fn row(damage: u32, stun: u32, heights: [i32; 6]) -> Damage {
        Damage {
            damage,
            stun,
            heights,
        }
    }
    [
        row(0x00F0_4011, 0x0285_0A14, HANDGUN_HEIGHTS),
        row(0x00F0_4011, 0x0285_0A14, HANDGUN_HEIGHTS),
        row(0x00F0_4011, 0x0285_0A14, HANDGUN_HEIGHTS),
        row(0x0461_244B, 0x078F_1E0A, HANDGUN_HEIGHTS),
        row(0x0641_9064, 0x078F_1E0A, HANDGUN_HEIGHTS),
        row(0x02D0_C032, 0x078F_1E0A, SHOTGUN_HEIGHTS),
        row(0x0411_1046, 0x078F_1E0A, SHOTGUN_HEIGHTS),
    ]
};
/// Its fifteenth and eighteenth rows, the sub-machine gun's and the gatling
/// gun's.
const G5_SMG: Damage = Damage {
    damage: 0x00A0_280A,
    stun: 0x0285_0A0A,
    heights: SHOTGUN_HEIGHTS,
};
const G5_GATLING: Damage = Damage {
    damage: 0x0110_4411,
    stun: 0x0285_0A0A,
    heights: SHOTGUN_HEIGHTS,
};

const MOTH_ID: u8 = crate::zombie2::MOTH_ID;
const MOTH_HEIGHTS: [i32; 6] = [-5000, -2000, -4000, 500, -500, 2000];
/// The same rows for `Em_3A` (`0x5372d0`).
const MOTH_DAMAGE: [Damage; 7] = [
    Damage {
        damage: 0x0090_280B,
        stun: 0x078F_1E0A,
        heights: MOTH_HEIGHTS,
    },
    Damage {
        damage: 0x0090_280B,
        stun: 0x078F_1E0A,
        heights: MOTH_HEIGHTS,
    },
    Damage {
        damage: 0x0090_280B,
        stun: 0x0081_020A,
        heights: MOTH_HEIGHTS,
    },
    Damage {
        damage: 0x03C0_F03C,
        stun: 0x078F_1E0A,
        heights: MOTH_HEIGHTS,
    },
    Damage {
        damage: 0x0641_9064,
        stun: 0x078F_1E0A,
        heights: MOTH_HEIGHTS,
    },
    Damage {
        damage: 0x0230_9828,
        stun: 0x078F_1E0A,
        heights: MOTH_HEIGHTS,
    },
    Damage {
        damage: 0x03C1_0446,
        stun: 0x078F_1E0A,
        heights: MOTH_HEIGHTS,
    },
];

const LARVA_ID: u8 = crate::zombie2::LARVA_ID;
const LARVA_HEIGHTS: [i32; 6] = [-5000, -2000, -3500, 500, -1300, 2000];
/// The same rows for `Em_3B` (`0x537450`).
const LARVA_DAMAGE: [Damage; 7] = [
    Damage {
        damage: 0x00F0_3C0F,
        stun: 0x078F_1E0A,
        heights: LARVA_HEIGHTS,
    },
    Damage {
        damage: 0x00F0_3C0F,
        stun: 0x078F_1E0A,
        heights: LARVA_HEIGHTS,
    },
    Damage {
        damage: 0x00F0_3C0F,
        stun: 0x078F_1E0A,
        heights: LARVA_HEIGHTS,
    },
    Damage {
        damage: 0x03C0_F03C,
        stun: 0x078F_1E0A,
        heights: LARVA_HEIGHTS,
    },
    Damage {
        damage: 0x0641_9064,
        stun: 0x078F_1E0A,
        heights: LARVA_HEIGHTS,
    },
    Damage {
        damage: 0x01E0_A03C,
        stun: 0x078F_1E0A,
        heights: LARVA_HEIGHTS,
    },
    Damage {
        damage: 0x0320_F050,
        stun: 0x078F_1E0A,
        heights: LARVA_HEIGHTS,
    },
];
/// `Em_3B`'s Beretta row (`0x537450`'s nineteenth).
const LARVA_BERETTA: Damage = Damage {
    damage: 0x00F0_3C0F,
    stun: 0x078F_1E0A,
    heights: [-5000, -2000, -4000, 500, -500, 2000],
};

/// `Em_30`'s Colt row, harder than its handgun's.
const G1_COLT: Damage = Damage {
    damage: 0x00F0_4011,
    stun: 0x0285_0A14,
    heights: HANDGUN_HEIGHTS,
};

const G2_ID: u8 = crate::zombie2::G2_ID;
const G2_HANDGUN: [i32; 6] = [-5000, -2000, -6000, 2000, -500, 3000];
const G2_SHOTGUN: [i32; 6] = [-5000, 500, -6000, 2000, -500, 3000];
/// The same rows for `Em_31` (`0x536b50`).
const G2_DAMAGE: [Damage; 7] = [
    Damage {
        damage: 0x0130_5015,
        stun: 0x0285_0A14,
        heights: G2_HANDGUN,
    },
    Damage {
        damage: 0x0130_5015,
        stun: 0x0285_0A14,
        heights: G2_HANDGUN,
    },
    Damage {
        damage: 0x0130_5015,
        stun: 0x0000_0014,
        heights: G2_HANDGUN,
    },
    Damage {
        damage: 0x0551_605A,
        stun: 0x078F_1E0A,
        heights: G2_HANDGUN,
    },
    Damage {
        damage: 0x0691_A469,
        stun: 0x078F_1E0A,
        heights: G2_HANDGUN,
    },
    Damage {
        damage: 0x03C1_0446,
        stun: 0x078F_1E0A,
        heights: G2_SHOTGUN,
    },
    Damage {
        damage: 0x0501_545A,
        stun: 0x078F_1E0A,
        heights: G2_SHOTGUN,
    },
];

/// The G embryos' rows for weapons 2 to 8, `Em_27`'s (`0x535f50`), which `Em_28`'s (`0x5360d0`) repeat for the G adult:
/// every weapon's heights are the handgun's.
const ADULT_DAMAGE: [Damage; 7] = [
    Damage {
        damage: 0x0120_4C14,
        stun: 0x0285_0A14,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x0120_4C14,
        stun: 0x0285_0A14,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x0120_4C14,
        stun: 0x0285_0A14,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x05F1_9069,
        stun: 0x078F_1E0A,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x0781_E078,
        stun: 0x078F_1E0A,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x0370_F041,
        stun: 0x078F_1E0A,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x0461_2C50,
        stun: 0x078F_1E0A,
        heights: HANDGUN_HEIGHTS,
    },
];

/// The same rows for `Em_2D` (`0x5363d0`), room 205's bodies in the walls: a shot
/// aimed up reaches less far down than a zombie's lets it, so it passes over them.
const EM2D_DAMAGE: [Damage; 7] = {
    const fn row(damage: u32, stun: u32, up: i32) -> Damage {
        Damage {
            damage,
            stun,
            heights: [-5000, up, -3000, 2000, -500, 3000],
        }
    }
    [
        row(0x00E0_3C10, 0x0285_0A14, -3000),
        row(0x00E0_3C10, 0x0285_0A14, -3000),
        row(0x00E0_3C10, 0x0285_0A14, -3000),
        row(0x12C4_B12C, 0x078F_1E0A, -3000),
        row(0x12C4_B12C, 0x078F_1E0A, -3000),
        row(0x0140_792C, 0x078F_1E0A, -2500),
        row(0x01E0_C92C, 0x078F_1E0A, -2500),
    ]
};

const G3_ID: u8 = crate::zombie2::G3_ID;
const G3_HANDGUN: [i32; 6] = [-5000, -2000, -3000, 2000, -500, 3000];
const G3_SHOTGUN: [i32; 6] = [-5000, 500, -3000, 2000, -500, 3000];
/// The same rows for `Em_33` (`0x536cd0`).
const G3_DAMAGE: [Damage; 7] = [
    Damage {
        damage: 0x0190_681B,
        stun: 0x0285_0A14,
        heights: G3_HANDGUN,
    },
    Damage {
        damage: 0x0190_681B,
        stun: 0x0285_0A14,
        heights: G3_HANDGUN,
    },
    Damage {
        damage: 0x0190_681B,
        stun: 0x0000_0014,
        heights: G3_HANDGUN,
    },
    Damage {
        damage: 0x05F1_8865,
        stun: 0x078F_1E0A,
        heights: G3_HANDGUN,
    },
    Damage {
        damage: 0x0781_E078,
        stun: 0x078F_1E0A,
        heights: G3_HANDGUN,
    },
    Damage {
        damage: 0x03C1_0446,
        stun: 0x078F_1E0A,
        heights: G3_SHOTGUN,
    },
    Damage {
        damage: 0x05A1_7C64,
        stun: 0x078F_1E0A,
        heights: G3_SHOTGUN,
    },
];

const G4_ID: u8 = crate::zombie2::G4_ID;
/// `Type`'s bit that `Em_34` has once it has changed.
const G4_SECOND: u16 = 1;
/// The heights of the second form's rows: the fourth is 1000.
const G4_SECOND_HANDGUN: [i32; 6] = [-5000, -2000, -3000, 1000, -500, 3000];
const G4_SECOND_SHOTGUN: [i32; 6] = [-5000, 500, -3000, 1000, -500, 3000];

/// `Em_34`'s rows for weapons 2 to 8, on `heights` for the handguns and the
/// magnums and `shotgun` for the shotguns.
const fn g4_rows(heights: [i32; 6], shotgun: [i32; 6]) -> [Damage; 7] {
    const fn row(damage: u32, stun: u32, heights: [i32; 6]) -> Damage {
        Damage {
            damage,
            stun,
            heights,
        }
    }
    [
        row(0x01B0_701D, 0x0285_0A14, heights),
        row(0x01B0_701D, 0x0285_0A14, heights),
        row(0x01B0_701D, 0x0000_0014, heights),
        row(0x05F1_8865, 0x078F_1E0A, heights),
        row(0x0781_E078, 0x078F_1E0A, heights),
        row(0x03C1_0446, 0x078F_1E0A, shotgun),
        row(0x05A1_7C64, 0x078F_1E0A, shotgun),
    ]
}

/// The same rows for `Em_34` (`0x536e50`), and for its second form
/// (`0x536fd0`).
const G4_DAMAGE: [Damage; 7] = g4_rows(HANDGUN_HEIGHTS, SHOTGUN_HEIGHTS);
const G4_SECOND_DAMAGE: [Damage; 7] = g4_rows(G4_SECOND_HANDGUN, G4_SECOND_SHOTGUN);
/// Their fifteenth and eighteenth rows, the sub-machine gun's and the gatling
/// gun's.
const G4_SMG: Damage = Damage {
    damage: 0x0090_2409,
    stun: 0x0285_0A0A,
    heights: SHOTGUN_HEIGHTS,
};
const G4_SECOND_SMG: Damage = Damage {
    heights: G4_SECOND_SHOTGUN,
    ..G4_SMG
};
const G4_GATLING: Damage = Damage {
    damage: 0x0140_5014,
    stun: 0x0285_0A0A,
    heights: SHOTGUN_HEIGHTS,
};
/// The second form's spark shot row: the zombies' heights, the fourth 1000.
const G4_SECOND_SPARK: Damage = Damage {
    damage: 0,
    stun: 0,
    heights: [-4000, -2000, -3000, 1000, -500, 3000],
};
/// The second form's rows from the grenade launcher on (`0x536fd0`): more
/// from the grenade, flame and acid rounds and the spark shot, less from the
/// rocket and the gatling gun.
const G4_SECOND_HEAVY: HeavyRows = [
    [0x0641_9064, 0x078F_1E0A],
    [0x0051_4050, 0x078F_1E0A],
    [0x00A1_1846, 0x078F_1E0A],
    [0x0130_4C13, 0x0000_000A],
    [0x01B0_701D, 0x0285_0A14],
    [0x0461_1846, 0x078F_1E0A],
    [0x0090_2409, 0x0285_0A0A],
    [0x0050_1405, 0x0102_040A],
    [0x12C4_B12C, 0x078F_1E0A],
    [0x0110_4411, 0x0285_0A0A],
    [0x01B0_701D, 0x0285_0A14],
];
const G4_SECOND_GATLING: Damage = Damage {
    damage: 0x0110_4411,
    stun: 0x0285_0A0A,
    heights: G4_SECOND_SHOTGUN,
};

const IVY_ID: u8 = crate::zombie2::IVY_ID;
const VINE_ID: u8 = crate::zombie2::VINE_ID;
const POISON_IVY_ID: u8 = crate::zombie2::POISON_IVY_ID;
const PLANT_HANDGUN: [i32; 6] = [-4000, -2000, -3000, 2000, -500, 3000];
const PLANT_SHOTGUN: [i32; 6] = [-3000, 500, -3000, 2000, -500, 3000];
/// The same rows for the plants, `Em_2E` and `Em_2F` (`0x536850`).
const PLANT_DAMAGE: [Damage; 7] = [
    Damage {
        damage: 0x0070_1C07,
        stun: 0x0285_0A14,
        heights: PLANT_HANDGUN,
    },
    Damage {
        damage: 0x0070_1C07,
        stun: 0x0285_0A14,
        heights: PLANT_HANDGUN,
    },
    Damage {
        damage: 0x0070_1C07,
        stun: 0x0081_0214,
        heights: PLANT_HANDGUN,
    },
    Damage {
        damage: 0x02D0_C032,
        stun: 0x078F_1E0A,
        heights: PLANT_HANDGUN,
    },
    Damage {
        damage: 0x0641_9064,
        stun: 0x078F_1E0A,
        heights: PLANT_HANDGUN,
    },
    Damage {
        damage: 0x01C0_741E,
        stun: 0x078F_1E0A,
        heights: PLANT_SHOTGUN,
    },
    Damage {
        damage: 0x03A0_EC3C,
        stun: 0x078F_1E0A,
        heights: PLANT_SHOTGUN,
    },
];

const SPIDER_ID: u8 = crate::zombie2::SPIDER_ID;
const ALLIGATOR_ID: u8 = crate::zombie2::ALLIGATOR_ID;
/// The same rows for `Em_23`, `Em_23_wp_tbl` (`0x535C50`): a few units of
/// its 25300 a shot.
const ALLIGATOR_DAMAGE: [Damage; 7] = [
    Damage {
        damage: 0x00F0_4011,
        stun: 0x0285_0A14,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x00F0_4011,
        stun: 0x0285_0A14,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x00F0_4011,
        stun: 0x0102_0414,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x01F0_7C1F,
        stun: 0x078F_1E0A,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x0320_C832,
        stun: 0x078F_1E0A,
        heights: HANDGUN_HEIGHTS,
    },
    Damage {
        damage: 0x0180_641B,
        stun: 0x078F_1E0A,
        heights: SHOTGUN_HEIGHTS,
    },
    Damage {
        damage: 0x0280_B432,
        stun: 0x078F_1E0A,
        heights: SHOTGUN_HEIGHTS,
    },
];
const ROACH_HEIGHTS: [i32; 6] = [-4000, -2800, -3100, -1200, -1200, 100];
/// The same rows for `Em_29` (`0x536250`): the zombies' damages for the
/// handguns, the custom handgun's heights a hundred apart, and the
/// shotguns' their own.
const ROACH_DAMAGE: [Damage; 7] = [
    Damage {
        damage: 0x00E0_3C10,
        stun: 0x078F_1E14,
        heights: ROACH_HEIGHTS,
    },
    Damage {
        damage: 0x00E0_3C10,
        stun: 0x078F_1E14,
        heights: ROACH_HEIGHTS,
    },
    Damage {
        damage: 0x00E0_3C10,
        stun: 0x078F_1E14,
        heights: [-4000, -2900, -3000, -1200, -1100, 100],
    },
    Damage {
        damage: 0x0C83_20C8,
        stun: 0x078F_1E0A,
        heights: ROACH_HEIGHTS,
    },
    Damage {
        damage: 0x12C4_B12C,
        stun: 0x078F_1E0A,
        heights: ROACH_HEIGHTS,
    },
    Damage {
        damage: 0x0140_A12C,
        stun: 0x078F_1E0A,
        heights: [-4000, -2300, -3200, -700, -1500, 100],
    },
    Damage {
        damage: 0x0280_F12C,
        stun: 0x078F_1E0A,
        heights: [-4000, -2200, -3400, -600, -1600, 100],
    },
];
const YOUNG_ID: u8 = crate::zombie2::YOUNG_ID;
const SPIDER_HEIGHTS: [i32; 6] = [-7000, -2000, -4200, 500, -500, 2000];
/// The same rows for `Em_25` and `Em_26` (`0x535dd0`).
const SPIDER_DAMAGE: [Damage; 7] = [
    Damage {
        damage: 0x00F0_4011,
        stun: 0x078F_1E0A,
        heights: SPIDER_HEIGHTS,
    },
    Damage {
        damage: 0x00F0_4011,
        stun: 0x078F_1E0A,
        heights: SPIDER_HEIGHTS,
    },
    Damage {
        damage: 0x00F0_4011,
        stun: 0x0000_000A,
        heights: SPIDER_HEIGHTS,
    },
    Damage {
        damage: 0x0822_0882,
        stun: 0x078F_1E0A,
        heights: SPIDER_HEIGHTS,
    },
    Damage {
        damage: 0x0962_5896,
        stun: 0x078F_1E0A,
        heights: SPIDER_HEIGHTS,
    },
    Damage {
        damage: 0x0280_B437,
        stun: 0x078F_1E0A,
        heights: SPIDER_HEIGHTS,
    },
    Damage {
        damage: 0x05A1_9082,
        stun: 0x078F_1E0A,
        heights: SPIDER_HEIGHTS,
    },
];

const DOG_ID: u8 = crate::zombie2::DOG_ID;
const DOG_HANDGUN: [i32; 6] = [-4000, -2000, -3000, 2000, -500, 3000];
const DOG_SHOTGUN: [i32; 6] = [-3000, 500, -3000, 2000, -500, 3000];
/// The same rows for `Em_20`.
const DOG_DAMAGE: [Damage; 7] = [
    Damage {
        damage: 0x00F0_4012,
        stun: 0x078F_1E0A,
        heights: DOG_HANDGUN,
    },
    Damage {
        damage: 0x00F0_4012,
        stun: 0x078F_1E0A,
        heights: DOG_HANDGUN,
    },
    Damage {
        damage: 0x00F0_4012,
        stun: 0x0000_000A,
        heights: DOG_HANDGUN,
    },
    Damage {
        damage: 0x0C83_20C8,
        stun: 0x078F_1E0A,
        heights: DOG_HANDGUN,
    },
    Damage {
        damage: 0x12C4_B12C,
        stun: 0x078F_1E0A,
        heights: DOG_HANDGUN,
    },
    Damage {
        damage: 0x01E0_A03B,
        stun: 0x078F_1E0A,
        heights: DOG_SHOTGUN,
    },
    Damage {
        damage: 0x0411_2D2C,
        stun: 0x078F_1E0A,
        heights: DOG_SHOTGUN,
    },
];
const LICKER_ID: u8 = 0x22;
const LICKER_HEIGHTS: [i32; 6] = [-5000, -2000, -3500, 500, -500, 2000];
/// The same rows for `Em_22`.
const LICKER_DAMAGE: [Damage; 7] = [
    Damage {
        damage: 0x00C0_340E,
        stun: 0x078F_1E0A,
        heights: LICKER_HEIGHTS,
    },
    Damage {
        damage: 0x00C0_340E,
        stun: 0x078F_1E0A,
        heights: LICKER_HEIGHTS,
    },
    Damage {
        damage: 0x00C0_340E,
        stun: 0x0000_000A,
        heights: LICKER_HEIGHTS,
    },
    Damage {
        damage: 0x0C83_20C8,
        stun: 0x078F_1E0A,
        heights: LICKER_HEIGHTS,
    },
    Damage {
        damage: 0x12C4_B12C,
        stun: 0x078F_1E0A,
        heights: LICKER_HEIGHTS,
    },
    Damage {
        damage: 0x0280_B432,
        stun: 0x078F_1E0A,
        heights: LICKER_HEIGHTS,
    },
    Damage {
        damage: 0x0501_7C6E,
        stun: 0x078F_1E0A,
        heights: LICKER_HEIGHTS,
    },
];
const LICKER_24_ID: u8 = 0x24;
/// The same rows for `Em_24`: weaker to the magnum and the shotguns.
const LICKER_24_DAMAGE: [Damage; 7] = [
    LICKER_DAMAGE[0],
    LICKER_DAMAGE[1],
    LICKER_DAMAGE[2],
    Damage {
        damage: 0x0501_4050,
        stun: 0x078F_1E0A,
        heights: LICKER_HEIGHTS,
    },
    Damage {
        damage: 0x0641_9064,
        stun: 0x078F_1E0A,
        heights: LICKER_HEIGHTS,
    },
    Damage {
        damage: 0x01E0_8423,
        stun: 0x078F_1E0A,
        heights: LICKER_HEIGHTS,
    },
    Damage {
        damage: 0x0320_DC3C,
        stun: 0x078F_1E0A,
        heights: LICKER_HEIGHTS,
    },
];

/// `W_at_ck`, read at three offsets: what a body's height band can be hit in.
const W_AT_CK: [u8; 0x14] = [4, 2, 1, 2, 1, 4, 1, 2, 4, 4, 2, 0, 2, 0, 0, 1, 2, 0, 0, 0];

/// `Set_MinMax`: the heights of a reach's lowest bit, and a third of them.
fn set_min_max(heights: &[i32; 6], reach: u8) -> (i32, i32, i32) {
    let bit = reach.trailing_zeros();
    let third = |low: i32, high: i32| (low - high) / 3;
    let [a, b, c, d, e, f] = *heights;
    match bit {
        1 => {
            let step = third(e, f);
            (e - step, f - step, step)
        }
        2 => (e, f, third(e, f)),
        3 => (c, d, third(c, d)),
        4 => (a, b, third(a, b)),
        5 => {
            let step = third(a, b);
            (a + step, b + step, step)
        }
        6 => {
            let step = third(a, b);
            (a + step * 2, b + step * 2, step)
        }
        _ => {
            let step = third(e, f);
            (e - step * 2, f - step * 2, step)
        }
    }
}

/// `Attack_r_ck0`: `at` is inside the rectangle of `rect`, which turns with the
/// shooter. The original scales by four to fit the GTE's sixteen bits.
fn attack_r_ck0(pos: [i32; 3], turn: &[[i16; 3]; 3], rect: [i16; 4], at: [i32; 2]) -> bool {
    let rotate = |x: i32, z: i32| {
        let row =
            |[a, _, c]: [i16; 3]| i32::from(((i32::from(a) * x + i32::from(c) * z) >> 12) as i16);
        (row(turn[0]), row(turn[2]))
    };
    let [x, z, width, length] = rect.map(i32::from);
    let (ox, oz) = rotate(x, -(z + length * 4));
    let (origin_x, origin_z) = ((ox + pos[0]) >> 2, (oz + pos[2]) >> 2);
    let (wide_x, wide_z) = rotate(width, 0);
    let (long_x, long_z) = rotate(0, length * 2);
    let clamp = |value: i32| value.clamp(-0x8000, 0x7FFF);
    let (ex, ez) = (at[0] >> 2, at[1] >> 2);
    let corners = [
        (ex - origin_x, ez - origin_z),
        (ex - (origin_x + wide_x), ez - (origin_z + wide_z)),
        (ex - (origin_x + long_x), ez - (origin_z + long_z)),
    ];
    let along =
        |axis: (i32, i32), corner: (i32, i32)| clamp((axis.0 * corner.0 + axis.1 * corner.1) >> 12);
    let width_axis = (wide_x, wide_z);
    let length_axis = (long_x, long_z);
    (along(width_axis, corners[0]) ^ along(width_axis, corners[1])) < 0
        && (along(length_axis, corners[0]) ^ along(length_axis, corners[2])) < 0
}

/// A `FUN_004d7e30`: a search for the bodies in a rectangle at `at`, turned
/// by `dir`. `word` is its last argument: the weapon's row of `Wp_dmg_tbl` in
/// the low half, `0x10000` for every body in it rather than the first,
/// `0x20000` for the band by the height, and the damage word's field in the
/// top four bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blast {
    pub at: [i32; 3],
    pub dir: i16,
    pub word: u32,
}

/// What a blast did to a body, as `FUN_004d7e30` writes it straight to the
/// enemy's work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlastEffect {
    /// A body it tested: `Damage_flg` (`+0x1d0`) starts again at 0.
    Tested(usize),
    Hit(BlastHit),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlastHit {
    pub slot: usize,
    pub weapon: u8,
    pub damage: i16,
    /// `Damage_no` (`+0x1d2`).
    pub damage_no: u8,
    /// `Damage_cnt`'s new count.
    pub count: u8,
    /// `Damage_flg`'s low byte.
    pub flags: u8,
    /// Whether the search was for every body (`0x10000`), which decides the
    /// routines the hit leaves at `+0x1fc`.
    pub every: bool,
}

/// `FUN_004d7e30`. Each body hit loses its life on `targets` at once, as the
/// original does, so a later search the same tick passes it by.
///
/// `rect` is the caller's `x`, `z`, width and length, as `attack_r_ck0`
/// takes them. Each body tested widens it by its `+0x1ee`, and only a miss
/// takes that back: a hit leaves it wider for the bodies after, and for the
/// caller's next search.
///
/// The search for the first body only (no `0x10000`) leaves out `0x40000`'s
/// test of the floor, which is the knife's alone
/// ([`crate::player2::Slash::low`]).
pub fn blast_ck(blast: &Blast, rect: &mut [i16; 4], targets: &mut [Target]) -> Vec<BlastEffect> {
    let mut effects = Vec::new();
    let band = (blast.word >> 28) as u8;
    let every = blast.word & 0x10000 != 0;
    let weapon = blast.word as u8;
    let y = blast.at[1];
    let turn = rot_matrix([0, blast.dir, 0]);
    for target in targets.iter_mut() {
        if !target.in_play()
            || target.damage_cnt != 0
            || target.life < 0
            || target.kind & TYPE_UNTARGETED != 0
        {
            continue;
        }
        effects.push(BlastEffect::Tested(target.slot));
        let h = u32::from(target.at_h);
        let above = (i32::from(target.ofs_y) - y) as u32;
        if above
            .wrapping_add(h + 100)
            .wrapping_add(target.pos[1] as u32)
            >= h * 2 + 200
        {
            continue;
        }
        let wide = (target.widen as i16) >> 2;
        rect[2] = rect[2].wrapping_add(wide);
        rect[3] = rect[3].wrapping_add(wide);
        if !attack_r_ck0(blast.at, &turn, *rect, target.at) {
            rect[2] = rect[2].wrapping_sub(wide);
            rect[3] = rect[3].wrapping_sub(wide);
            continue;
        }
        let Some([damage, stun]) = blast_row(target, weapon) else {
            continue;
        };
        let damage = (damage >> (u32::from(band) * 10) & 0x3FF) as i16;
        target.life = target.life.wrapping_sub(damage);
        let mut damage_no = 1u8;
        if blast.word & 0x20000 != 0 {
            let half = i32::from(target.ofs_y) >> 1;
            if target.pos[1] + half < y {
                damage_no = 0;
            }
            if target.be_flg & 0x1000_0000 != 0 && y < target.pos[1] + half * 3 {
                damage_no = 2;
            }
        }
        let count = (stun >> 9 & 0x7F) as u8;
        target.damage_cnt = (target.damage_cnt & 0x80) | count;
        let direction = i32::from(crate::player2::direction_ck(
            blast.at[0],
            blast.at[2],
            target.pos[0],
            target.pos[2],
        ) as i16);
        let side = direction - i32::from(target.angle as i16);
        let mut flags = 1u8;
        if (side + 0x400) & 0xFFF < 0x800 {
            flags |= 0x20;
        }
        if (side + 0x600) & 0xFFF < 0x400 {
            flags |= 0x40;
        }
        if (side - 0x200) & 0xFFF < 0x400 {
            flags |= 0x80;
        }
        effects.push(BlastEffect::Hit(BlastHit {
            slot: target.slot,
            weapon,
            damage,
            damage_no: damage_no.wrapping_add(band * 3),
            count,
            flags,
            every,
        }));
        if !every {
            break;
        }
    }
    effects
}

/// `Wp_dmg_tbl`'s rows from the grenade launcher on, `Type & 0xFFF` of 9 to
/// 0x13: each the damage word and the stun word, as [`Damage`] has them.
type HeavyRows = [[u32; 2]; 11];

/// `Type & 0xFFF` of the knife, the first row.
const KNIFE: u8 = 1;

/// A body's row of `Wp_dmg_tbl` for what a `FUN_004d7e30` is done with.
fn blast_row(target: &Target, weapon: u8) -> Option<[u32; 2]> {
    if weapon == KNIFE {
        return knife_row(target.id);
    }
    let rows = target_heavy_rows(target)?;
    rows.get(usize::from(weapon).checked_sub(9)?).copied()
}

/// `Wp_dmg_tbl`'s first row, the knife's: the damage word and the stun word.
fn knife_row(id: u8) -> Option<[u32; 2]> {
    Some(match id {
        0x10..=0x1F | 0x2C | 0x37 | 0x38 | 0x3C..=0x4F | 0x5C => [0x0000_0003, 0x078F_1E14],
        0x20 | 0x3A | 0x50 => [0x0000_000A, 0x078F_1E0A],
        0x21 | 0x25 | 0x26 | 0x3B | 0x51 | 0x55 | 0x56 => [0x0000_000F, 0x078F_1E0A],
        0x22 | 0x24 | 0x52 => [0x0000_0008, 0x078F_1E0A],
        0x54 => [0x0000_0006, 0x078F_1E0A],
        0x23 | 0x53 => [0x0000_000A, 0x078F_1E14],
        0x27 | 0x28 | 0x29 | 0x30 | 0x32 | 0x35 | 0x36 | 0x57..=0x59 => [0x0000_000F, 0x078F_1E14],
        0x2A | 0x2B | 0x5A | 0x5B => [0x00A0_280A, 0x078F_1E0A],
        0x2D | 0x5D => [0x0000_0005, 0x078F_1E14],
        0x5E | 0x5F => [0x0000_0004, 0x078F_1E14],
        0x2E | 0x2F | 0x39 => [0x0000_0007, 0x078F_1E14],
        0x31 => [0x0000_0012, 0x078F_1E14],
        0x33 | 0x34 => [0x0000_0014, 0x078F_1E14],
        _ => return None,
    })
}

/// [`heavy_rows`] for a body in play: `Em_34`'s second form has its own
/// ([`target_damage`]).
fn target_heavy_rows(target: &Target) -> Option<&'static HeavyRows> {
    if target.id == G4_ID && target.kind & G4_SECOND != 0 {
        return Some(&G4_SECOND_HEAVY);
    }
    heavy_rows(target.id)
}

fn heavy_rows(id: u8) -> Option<&'static HeavyRows> {
    let rows = match id {
        // 0x535350.
        0x10..=0x14 | 0x18..=0x1F | 0x2C | 0x37 | 0x38 | 0x3C..=0x3F => &[
            [0x00A0_C8C8, 0x078F_1E0A],
            [0x0050_C8C8, 0x078F_1E0A],
            [0x00A0_C8C8, 0x078F_1E0A],
            [0x01E0_781E, 0x0000_000A],
            [0x00E0_3C10, 0x0285_0A14],
            [0x03C0_F03C, 0x078F_1E0A],
            [0x0040_1004, 0x0081_020A],
            [0x00F0_3C0F, 0x0285_0A0A],
            [0x384E_1384, 0x078F_1E0A],
            [0x0080_2008, 0x0102_040A],
            [0x00E0_3C10, 0x0285_0A14],
        ],
        // 0x5354D0.
        0x15..=0x17 => &[
            [0x00A0_C8C8, 0x078F_1E0A],
            [0x0050_C8C8, 0x078F_1E0A],
            [0x00A0_C8C8, 0x078F_1E0A],
            [0x01E0_781E, 0x0000_000A],
            [0x00E0_3C10, 0x0285_0A14],
            [0x03C0_F03C, 0x078F_1E0A],
            [0x0040_1004, 0x0081_020A],
            [0x00F0_3C0F, 0x0285_0A0A],
            [0x384E_1384, 0x078F_1E0A],
            [0x0080_2008, 0x0102_040A],
            [0x00E0_3C10, 0x0285_0A14],
        ],
        // 0x535650.
        0x20 => &[
            [0x00A0_C92C, 0x078F_1E0A],
            [0x0050_C92C, 0x078F_1E0A],
            [0x00A0_C92C, 0x078F_1E0A],
            [0x01A0_681A, 0x0000_000A],
            [0x00F0_4012, 0x078F_1E0A],
            [0x0411_0441, 0x078F_1E0A],
            [0x00A0_280A, 0x0183_060A],
            [0x00C0_300C, 0x0285_0A0A],
            [0x12C4_B12C, 0x078F_1E0A],
            [0x0120_4812, 0x0183_060A],
            [0x00F0_4012, 0x078F_1E0A],
        ],
        // 0x5357D0.
        0x21 => &[
            [0x00F0_F03C, 0x078F_1E0A],
            [0x00F0_F03C, 0x078F_1E0A],
            [0x00F0_F03C, 0x078F_1E0A],
            [0x00F0_3C0F, 0x0000_000A],
            [0x00F0_3C0F, 0x078F_1E0A],
            [0x03C0_F03C, 0x078F_1E0A],
            [0x00F0_3C0F, 0x078F_1E0A],
            [0x00F0_3C0F, 0x078F_1E0A],
            [0x12C4_B12C, 0x078F_1E0A],
            [0x01E0_781E, 0x078F_1E0A],
            [0x00F0_3C0F, 0x078F_1E0A],
        ],
        // 0x535950.
        0x22 => &[
            [0x0140_F03C, 0x078F_1E0A],
            [0x0050_F055, 0x078F_1E0A],
            [0x00A0_F082, 0x078F_1E0A],
            [0x0140_5014, 0x0000_000A],
            [0x00C0_340E, 0x078F_1E0A],
            [0x0461_1846, 0x078F_1E0A],
            [0x00B0_2C0B, 0x0285_0A0A],
            [0x00C0_300C, 0x0387_0E0A],
            [0x0C83_20C8, 0x078F_1E0A],
            [0x0140_5014, 0x0285_0A0A],
            [0x00C0_340E, 0x078F_1E0A],
        ],
        // 0x535C50.
        0x23 => &[
            [0x01E0_781E, 0x078F_1E0A],
            [0x0050_7C1F, 0x078F_1E0A],
            [0x0190_6419, 0x078F_1E0A],
            [0x0140_5014, 0x0000_000A],
            [0x00F0_4011, 0x0285_0A14],
            [0x01E0_781E, 0x078F_1E0A],
            [0x00A0_280A, 0x050A_140A],
            [0x00A0_280A, 0x050A_140A],
            [0x06E1_B86E, 0x078F_1E0A],
            [0x0120_4812, 0x050A_140A],
            [0x00F0_4011, 0x0285_0A14],
        ],
        // 0x535AD0.
        0x24 => &[
            [0x00A0_F03C, 0x078F_1E0A],
            [0x0050_F050, 0x078F_1E0A],
            [0x00F1_9064, 0x078F_1E0A],
            [0x0140_5014, 0x0000_000A],
            [0x00C0_340E, 0x078F_1E0A],
            [0x0320_C832, 0x078F_1E0A],
            [0x00B0_2C0B, 0x0285_0A0A],
            [0x00B0_2C0B, 0x0387_0E0A],
            [0x0C83_20C8, 0x078F_1E0A],
            [0x0140_5014, 0x0285_0A0A],
            [0x00C0_340E, 0x078F_1E0A],
        ],
        // 0x535DD0.
        0x25 | 0x26 => &[
            [0x0140_F03C, 0x078F_1FB4],
            [0x0052_0882, 0x078F_1F68],
            [0x00A0_F05A, 0x078F_1F68],
            [0x0140_5014, 0x0000_000A],
            [0x00F0_4011, 0x078F_1E0A],
            [0x0461_1846, 0x078F_1E0A],
            [0x00A0_280A, 0x0285_0A0A],
            [0x00A0_280A, 0x0285_0A0A],
            [0x0C83_20C8, 0x078F_1E0A],
            [0x0120_4812, 0x0285_0A0A],
            [0x00F0_4011, 0x078F_1E0A],
        ],
        // 0x535F50.
        0x27 => &[
            [0x03C0_F03C, 0x078F_1E0A],
            [0x0051_4050, 0x078F_1E0A],
            [0x00A1_E479, 0x078F_1E0A],
            [0x0120_4812, 0x0000_000A],
            [0x0120_4C14, 0x0285_0A14],
            [0x03C0_F03C, 0x078F_1E0A],
            [0x00A0_280A, 0x0285_0A0A],
            [0x0030_0C03, 0x0081_020A],
            [0x0C93_24C9, 0x078F_1E0A],
            [0x0110_4411, 0x0285_0A0A],
            [0x0120_4C14, 0x0285_0A14],
        ],
        // 0x5360D0.
        0x28 => &[
            [0x03C0_F03C, 0x078F_1E0A],
            [0x0051_4050, 0x078F_1E0A],
            [0x00A1_E479, 0x078F_1E0A],
            [0x0120_4812, 0x0000_000A],
            [0x0120_4C14, 0x0285_0A14],
            [0x03C0_F03C, 0x078F_1E0A],
            [0x00A0_280A, 0x0285_0A0A],
            [0x0030_0C03, 0x0081_020A],
            [0x0C93_24C9, 0x078F_1E0A],
            [0x0110_4411, 0x0285_0A0A],
            [0x0120_4C14, 0x0285_0A14],
        ],
        // 0x536250.
        0x29 => &[
            [0x00F0_F03C, 0x078F_1E0A],
            [0x00A0_F03C, 0x078F_1E0A],
            [0x00A0_F03C, 0x078F_1E0A],
            [0x00F0_3C0F, 0x0000_000A],
            [0x00E0_3C10, 0x078F_1E14],
            [0x0280_A028, 0x078F_1E0A],
            [0x0070_1C07, 0x0081_020A],
            [0x0280_A028, 0x078F_1E0A],
            [0x12C4_B12C, 0x078F_1E0A],
            [0x0070_1C07, 0x0081_020A],
            [0x00E0_3C10, 0x078F_1E14],
        ],
        // 0x536550.
        0x2A => &[
            [0x0320_C832, 0x078F_1E0A],
            [0x0050_F03C, 0x078F_1EDA],
            [0x00A1_4451, 0x078F_1EDA],
            [0x0100_4010, 0x0000_000A],
            [0x0100_4010, 0x078F_1E0A],
            [0x0461_1846, 0x078F_1E0A],
            [0x00D0_340D, 0x0489_120A],
            [0x0140_5014, 0x078F_1E0A],
            [0x1F47_D1F4, 0x078F_1E0A],
            [0x0180_6018, 0x0489_120A],
            [0x0100_4010, 0x078F_1E0A],
        ],
        // 0x5366D0.
        0x2B => &[
            [0x0320_C832, 0x078F_1E0A],
            [0x0050_F03C, 0x078F_1EDA],
            [0x00A1_9465, 0x078F_1EDA],
            [0x0100_4010, 0x0000_000A],
            [0x0100_4010, 0x078F_1E0A],
            [0x03C0_F03C, 0x078F_1E0A],
            [0x00D0_340D, 0x0489_120A],
            [0x0140_5014, 0x078F_1E0A],
            [0x1F47_D1F4, 0x078F_1E0A],
            [0x0180_6018, 0x0489_120A],
            [0x0100_4010, 0x078F_1E0A],
        ],
        // 0x5363D0.
        0x2D => &[
            [0x0140_F03C, 0x078F_1E0A],
            [0x00A0_F03C, 0x078F_1E0A],
            [0x00A0_F03C, 0x078F_1E0A],
            [0x00F0_4414, 0x0000_000A],
            [0x00E0_3C10, 0x0285_0A14],
            [0x0280_A028, 0x078F_1E0A],
            [0x0070_1C07, 0x0081_020A],
            [0x0280_A028, 0x0387_0E0A],
            [0x0280_A028, 0x078F_1E0A],
            [0x00E0_380E, 0x0081_020A],
            [0x00E0_3C10, 0x0285_0A14],
        ],
        // 0x536850.
        0x2E | 0x2F | 0x39 => &[
            [0x0280_A028, 0x078F_1E0A],
            [0x00A1_B92C, 0x078F_1E0A],
            [0x00A1_1846, 0x078F_1E0A],
            [0x00A0_280A, 0x0000_000A],
            [0x0070_1C07, 0x0285_0A14],
            [0x0320_C832, 0x078F_1E0A],
            [0x0050_1405, 0x0306_0C0A],
            [0x00F0_3C0F, 0x0183_060A],
            [0x12C4_B12C, 0x078F_1E0A],
            [0x00A0_280A, 0x0306_0C0A],
            [0x0070_1C07, 0x0285_0A14],
        ],
        // 0x5369D0.
        0x30 | 0x32 | 0x35 => &[
            [0x03C0_F03C, 0x078F_1E0A],
            [0x0051_1846, 0x078F_1E0A],
            [0x00A1_9465, 0x078F_1E0A],
            [0x0110_4411, 0x0000_000A],
            [0x00F0_4011, 0x0285_0A14],
            [0x0501_4050, 0x078F_1E0A],
            [0x0080_2008, 0x0285_0A0A],
            [0x0040_1004, 0x0102_040A],
            [0x0C83_20C8, 0x078F_1E0A],
            [0x0100_4010, 0x0285_0A0A],
            [0x00E0_3C10, 0x0285_0A14],
        ],
        // 0x536B50.
        0x31 => &[
            [0x03C0_F03C, 0x078F_1E0A],
            [0x0051_9064, 0x078F_1E0A],
            [0x00A1_4050, 0x078F_1E0A],
            [0x0110_4411, 0x0000_000A],
            [0x0130_5015, 0x0285_0A14],
            [0x0461_1846, 0x078F_1E0A],
            [0x00A0_280A, 0x0285_0A0A],
            [0x0050_1405, 0x0102_040A],
            [0x12C4_B12C, 0x078F_1E0A],
            [0x0120_4812, 0x0285_0A0A],
            [0x0130_5015, 0x0285_0A14],
        ],
        // 0x536CD0.
        0x33 => &[
            [0x03C0_F03C, 0x078F_1E0A],
            [0x0051_9465, 0x078F_1E0A],
            [0x00A1_4050, 0x078F_1E0A],
            [0x0130_4C13, 0x0000_000A],
            [0x0190_681B, 0x0285_0A14],
            [0x0501_4050, 0x078F_1E0A],
            [0x00C0_300C, 0x0408_100A],
            [0x0080_2008, 0x0204_080A],
            [0x1906_4190, 0x078F_1E0A],
            [0x0140_5014, 0x0387_0E0A],
            [0x0190_681B, 0x0285_0A14],
        ],
        // 0x536E50.
        0x34 => &[
            [0x05A1_685A, 0x078F_1E0A],
            [0x0051_1846, 0x078F_1E0A],
            [0x00A0_F03C, 0x078F_1E0A],
            [0x0130_4C13, 0x0000_000A],
            [0x01B0_701D, 0x0285_0A14],
            [0x03C0_F03C, 0x078F_1E0A],
            [0x0090_2409, 0x0285_0A0A],
            [0x0050_1405, 0x0102_040A],
            [0x12D4_B52D, 0x078F_1E0A],
            [0x0140_5014, 0x0285_0A0A],
            [0x01B0_701D, 0x0285_0A14],
        ],
        // 0x537150.
        0x36 => &[
            [0x0501_4050, 0x078F_1E0A],
            [0x0051_1846, 0x078F_1E0A],
            [0x00A1_1846, 0x078F_1E0A],
            [0x0140_5014, 0x0000_000A],
            [0x00F0_4011, 0x0285_0A14],
            [0x03C0_F03C, 0x078F_1E0A],
            [0x00A0_280A, 0x0285_0A0A],
            [0x0050_1405, 0x0102_040A],
            [0x0C83_20C8, 0x078F_1E0A],
            [0x0110_4411, 0x0285_0A0A],
            [0x00F0_4011, 0x0285_0A14],
        ],
        // 0x5372D0.
        0x3A => &[
            [0x0320_C832, 0x078F_1E0A],
            [0x0051_9465, 0x078F_1E0A],
            [0x00A0_F03C, 0x078F_1E0A],
            [0x00A0_280A, 0x0000_000A],
            [0x0090_280B, 0x078F_1E0A],
            [0x0280_A028, 0x078F_1E0A],
            [0x00A0_280A, 0x0285_0A0A],
            [0x00C0_300C, 0x0285_0A0A],
            [0x12C4_B12C, 0x078F_1E0A],
            [0x0140_5014, 0x0285_0A0A],
            [0x0090_280B, 0x078F_1E0A],
        ],
        // 0x537450.
        0x3B => &[
            [0x0280_A028, 0x078F_1E0A],
            [0x00A0_A028, 0x078F_1E0A],
            [0x00A0_A028, 0x078F_1E0A],
            [0x00F0_4014, 0x0000_000A],
            [0x00F0_3C0F, 0x078F_1E0A],
            [0x0280_A028, 0x078F_1E0A],
            [0x0070_1C07, 0x0285_0A0A],
            [0x0070_1C07, 0x0285_0A0A],
            [0x12C4_B12C, 0x078F_1E0A],
            [0x00E0_380E, 0x0285_0A0A],
            [0x00F0_3C0F, 0x078F_1E0A],
        ],
        _ => return None,
    };
    Some(rows)
}

/// What `Weapon_at_ck` needs of the shooter.
pub struct Shooter {
    pub pos: [i32; 3],
    pub neck: [i32; 3],
    /// The turn of `M` (`+0x24`), which `Attack_r_ck0` lays the shot's
    /// rectangles out with: the last draw's, not this tick's `Cdir`.
    pub turn: [[i16; 3]; 3],
    /// `Type & 0xFFF`, from 2 to 8.
    pub weapon: u8,
    /// [`hit_scan_ck`]'s level.
    pub level: usize,
}

/// `Weapon_at_ck`, for one frame of a shot: the nearest enemy the shot
/// reaches. Its three rectangles run out from the gun and take in a body by
/// its width, once the height of the body picks a line of `W_AT_CK`.
pub fn weapon_at_ck(shooter: &Shooter, targets: &[Target], sca: &[ScaRect]) -> Option<Hit> {
    let records = shot_records(shooter.weapon)?;
    let record = records.get(shooter.level)?;
    let mut nearest = i32::MAX as u32;
    let mut found = None;
    let mut region = 0;
    for target in targets.iter().filter(|target| target.in_play()) {
        if target.damage_cnt != 0 || target.life < 0 || target.kind & TYPE_UNTARGETED != 0 {
            continue;
        }
        let Some(table) = target_damage(target, shooter.weapon) else {
            continue;
        };
        let to = [target.at[0], target.neck_y, target.at[1]];
        if sca_ck_line(sca, shooter.neck, to, LINE_MASK) {
            continue;
        }
        let height = target.pos[1] - shooter.pos[1];
        let stance = (target.be_flg >> 26 & 7) as u8;
        let mut result = 0u8;
        if stance != 0 {
            for (index, (&reach, rect)) in record.reach.iter().zip(&record.rects).enumerate() {
                if reach == 0 {
                    continue;
                }
                let (low, high, step) = set_min_max(&table.heights, reach);
                if (height.wrapping_sub(low) as u32) > (high.wrapping_sub(low) as u32) {
                    continue;
                }
                let mut line = 6;
                if high + step * 2 <= height {
                    line = 3;
                }
                if high + step <= height {
                    line = 0;
                }
                let line = line + usize::from(reach & 8 != 0) * 9;
                let mut rect = *rect;
                rect[3] += (target.at_w >> 2) as i16;
                if index == 0 {
                    rect[2] += (target.widen >> 2) as i16;
                }
                if !attack_r_ck0(shooter.pos, &shooter.turn, rect, target.at) {
                    continue;
                }
                result = 0;
                for offset in [2, 1, 0] {
                    let bits = W_AT_CK[line + offset];
                    if stance & bits != 0 {
                        region = bits >> 1;
                        result = region * 8 + (1 << index);
                    }
                }
            }
        }
        if result != 0 {
            let (dx, dz) = (shooter.pos[0] - target.at[0], shooter.pos[2] - target.at[1]);
            let distance =
                square_root0(dz.wrapping_mul(dz).wrapping_add(dx.wrapping_mul(dx))) as u32;
            if distance < nearest {
                nearest = distance;
                found = Some((target.slot, target.id, table, result, region));
            }
        }
    }
    let (slot, id, table, result, region) = found?;
    let band = if result & 4 != 0 {
        2
    } else {
        u8::from(result & 2 != 0)
    };
    let mut hit = Hit {
        slot,
        id,
        weapon: shooter.weapon,
        high: shooter.level == 2,
        band,
        region,
        damage: 0,
        stun: 0,
        count: 0,
        flags: u16::from(result),
    };
    hit.take_row(table);
    Some(hit)
}

impl Hit {
    /// The damage, the region's loss and the count from `table`'s word for
    /// the band.
    fn take_row(&mut self, table: &Damage) {
        let band = u32::from(self.band);
        self.damage = (table.damage >> (band * 10) & 0x3FF) as i16;
        self.stun = (table.stun >> (band * 3) & 7) as u8;
        self.count = (table.stun >> (band * 7 + 9) & 0x7F) as u8;
    }
}

/// Room 103 (`scd_var_stage` 0, `scd_var_room` 3), where `hard_mode`'s roll is
/// drawn like anywhere else and then changes nothing.
const HARD_HIT_SPARED_ROOM: u16 = 0x103;

/// The end of `Weapon_at_ck`, after the body is found: the `Rnd` it draws
/// and what they make of the hit. `hit.weapon` is `(W_no >> 16) + 1`
/// throughout, the player's `Type` on the way in and the body's `Routine_1`
/// on the way out. Each roll is two draws, `r1` then `r2`, and comes up one
/// time in sixteen or so (`(r2 >> (r1 & 3)) & 0xF == 0`).
///
/// A Beretta hit (`W_no` 0x120000) rolls first. If it comes up the damage row
/// steps back 14 rows, to the magnum's (weapon 5), and the hit lands as
/// weapon 6; otherwise 17, to the handgun's (weapon 2), and it lands as
/// weapon 3. So no body sees 0x13.
///
/// Under `hard_mode` (`hard`) a hit that is by then weapon 2, 3, 4 or the
/// Colt's rolls, a Beretta's that became weapon 3 included. If it comes up,
/// anywhere but in room 103 (`room_code`), the row steps on by 5 less
/// `W_no >> 16` and the hit lands as weapon 6: the custom magnum's row for
/// the handguns and the Colt, whose row is their weapon's, and the magnum's
/// for the Beretta, whose row is one short of the weapon it became.
pub fn hit_rolls(hit: &mut Hit, rnd: &mut crate::zombie2::Rnd, hard: bool, room_code: u16) {
    let mut roll = || {
        let shift = rnd.draw() & 3;
        (rnd.draw() >> shift) & 0xF == 0
    };
    let fired = hit.weapon;
    let mut row = fired;
    if fired == BERETTA {
        (row, hit.weapon) = if roll() { (5, 6) } else { (2, 3) };
    }
    if hard && matches!(hit.weapon, 2..=4 | COLT) && roll() && room_code != HARD_HIT_SPARED_ROOM {
        row = row + 6 - hit.weapon;
        hit.weapon = 6;
    }
    if row != fired
        && let Some(table) = damage_table(hit.id, row)
    {
        hit.take_row(table);
    }
}

/// `Shoot_camera` does nothing with this many enemies in the room.
pub const SHOOT_CAMERA_ENEMIES: usize = 3;

/// `Shoot_camera`'s table at 0x53A878: each weapon's row, plus one, of
/// [`SHOOT_CAMERA_ROWS`], or none.
const SHOOT_CAMERA_ROW: [u8; 20] = [0, 0, 1, 1, 1, 1, 1, 2, 3, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1];

/// The table at 0x53A88C: half the width of the target around the camera, the
/// gun's axis in its hand, and how far below the camera the target's centre is.
const SHOOT_CAMERA_ROWS: [(i32, [i32; 2], i32); 3] = [
    (100, [0, 4096], 120),
    (400, [0, 4096], 150),
    (400, [3120, 5320], 0),
];

/// The part of the hand's matrix `Shoot_camera` works from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShotLine {
    pub from: [i32; 3],
    pub matrix: [[i16; 3]; 3],
}

fn outer_product0(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    [
        b[2].wrapping_mul(a[1])
            .wrapping_sub(b[1].wrapping_mul(a[2])),
        b[0].wrapping_mul(a[2])
            .wrapping_sub(a[0].wrapping_mul(b[2])),
        a[0].wrapping_mul(b[1])
            .wrapping_sub(b[0].wrapping_mul(a[1])),
    ]
}

/// `VectorNormal`, which works in floating point and truncates.
pub(crate) fn vector_normal(v: [i32; 3]) -> [i32; 3] {
    let square: f64 = v
        .iter()
        .map(|&axis| f64::from(axis) * f64::from(axis))
        .sum();
    let scale = 1.0 / square.sqrt();
    v.map(|axis| (f64::from(axis) * 4096.0 * scale) as i32)
}

/// `Shoot_camera`: if the gun's line passes between two points beside the
/// camera, where its effects go, drawing `Rnd` for each. The original calls
/// `Esp_call` as it goes, which the caller does with these in turn.
pub fn shoot_camera(
    weapon: u8,
    line: ShotLine,
    eye: [i32; 3],
    look: [i32; 3],
    rnd: &mut crate::zombie2::Rnd,
) -> Vec<[i16; 3]> {
    let row = SHOOT_CAMERA_ROW
        .get(usize::from(weapon))
        .copied()
        .unwrap_or(0);
    if row == 0 {
        return Vec::new();
    }
    let row = usize::from(row - 1);
    let (width, axis, below) = SHOOT_CAMERA_ROWS[row];
    let dir = crate::player2::direction_ck(
        i32::from(eye[0] as i16),
        i32::from(eye[2] as i16),
        i32::from(look[0] as i16),
        i32::from(look[2] as i16),
    );
    let turn = crate::player2::rot_matrix([0, dir.wrapping_add(0x400) as i16, 0]);
    let side_x = (i32::from(turn[0][0]) * width) >> 12;
    let side_z = (i32::from(turn[2][0]) * width) >> 12;
    let [x, y, z] = line.from;
    let near = [
        (eye[0] - x + side_x) >> 4,
        (width - below - y + eye[1]) >> 4,
        (side_z - z + eye[2]) >> 4,
    ];
    let far = [
        (eye[0] - side_x - x) >> 4,
        (eye[1] - width - below - y) >> 4,
        (eye[2] - side_z - z) >> 4,
    ];
    let along = line
        .matrix
        .map(|row| (i32::from(row[0]) * axis[0] + i32::from(row[1]) * axis[1]) >> 12);
    let near = outer_product0(along, near);
    let far = outer_product0(along, far);
    let between = near[1] < 0 && far[1] >= 0 && (far[0] ^ near[0]) < 0 && (far[2] ^ near[2]) < 0;
    if !between {
        return Vec::new();
    }
    let toward = vector_normal([look[0] - eye[0], look[1] - eye[1], look[2] - eye[2]])
        .map(|axis| (axis >> 3) as i16);
    let base: [i16; 3] = std::array::from_fn(|axis| toward[axis].wrapping_add(eye[axis] as i16));
    let mut calls = vec![std::array::from_fn(|axis| {
        base[axis]
            .wrapping_sub(i16::from(rnd.draw()))
            .wrapping_add(0x80)
    })];
    if row != 0 {
        for _ in 0..5 {
            calls.push(std::array::from_fn(|axis| {
                base[axis]
                    .wrapping_add(i16::from(rnd.draw()).wrapping_mul(-2))
                    .wrapping_add(0x100)
            }));
        }
    }
    calls
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dog_takes_each_weapons_own_row() {
        let damage = |weapon| damage_table(DOG_ID, weapon).unwrap().damage & 0x3FF;
        assert_eq!(
            [2, 3, 4, 5, 6, 7, 8].map(damage),
            [18, 18, 18, 200, 300, 59, 300]
        );
    }

    /// `Wp_dmg_tbl`: every body takes the handgun's row from the Colt and
    /// the Beretta, but `Em_30`, whose Colt row does 17 where its handgun's
    /// does 16.
    #[test]
    fn the_colt_and_the_beretta_take_the_handguns_rows() {
        for id in [
            0x10,
            LICKER_ID,
            LICKER_24_ID,
            DOG_ID,
            CROW_ID,
            MRX_ID,
            G2_ID,
            SPIDER_ID,
        ] {
            let handgun = damage_table(id, 2).unwrap();
            for weapon in [COLT, BERETTA] {
                let row = damage_table(id, weapon).unwrap();
                assert_eq!(
                    (row.damage, row.stun, row.heights),
                    (handgun.damage, handgun.stun, handgun.heights),
                    "{id:#x} {weapon:#x}"
                );
            }
        }
        let colt = damage_table(G1_ID, COLT).unwrap();
        assert_eq!((colt.damage, colt.stun), (0x00F0_4011, 0x0285_0A14));
        assert_eq!(colt.damage & 0x3FF, 17);
        assert_eq!(damage_table(G1_ID, BERETTA).unwrap().damage, 0x00E0_3C10);
        for weapon in [COLT, BERETTA] {
            let records = shot_records(weapon).unwrap();
            for (record, handgun) in records.iter().zip(&HANDGUN) {
                assert_eq!((record.reach, record.rects), (handgun.reach, handgun.rects));
            }
        }
    }

    /// The spark shot's records (`0x539CB0`) have one rectangle a level, and
    /// its look reads each body's own fourteenth row's heights; the strike's
    /// damage comes through `heavy_rows`' row for 0xE.
    #[test]
    fn the_spark_shot_looks_with_its_own_records_and_heights() {
        let records = shot_records(SPARK).unwrap();
        for (record, reach) in records.iter().zip([4, 8, 0x10]) {
            assert_eq!(record.reach, [reach, 0, 0]);
            assert_eq!(record.rects, [[200, 0, 3500, 500], [0; 4], [0; 4]]);
        }
        let heights = |id| damage_table(id, SPARK).unwrap().heights;
        assert_eq!(heights(0x10), [-4000, -2000, -3000, 2000, -500, 3000]);
        assert_eq!(heights(0x10), heights(crate::zombie2::EMBRYO_ID));
        assert_eq!(heights(DOG_ID), heights(crate::zombie2::ROACH_ID));
        assert_eq!(heights(LICKER_ID), [-5000, -2000, -3500, 500, -500, 2000]);
        assert_eq!(heights(SPIDER_ID), heights(YOUNG_ID));
        assert_eq!(heights(MRX_ID)[1], 100);
        assert_eq!(heights(G2_ID)[2], -6000);
        assert_eq!(heights(CROW_ID)[0], -6000);
        assert_eq!(
            heavy_rows(0x1F).unwrap()[usize::from(SPARK) - 9],
            [0x03C0_F03C, 0x078F_1E0A]
        );
        // A zombie straight ahead in reach is found; one past it isn't.
        for (x, found) in [(3000, true), (16000, false)] {
            let shooter = Shooter {
                pos: [0, 0, 0],
                neck: [0, -1500, 0],
                turn: rot_matrix([0; 3]),
                weapon: SPARK,
                level: 1,
            };
            let mut body = zombie(4, x, 0);
            body.at_w = 500;
            let hit = weapon_at_ck(&shooter, &[body], &[]);
            assert_eq!(hit.map(|hit| hit.slot), found.then_some(4), "at {x}");
        }
    }

    /// `Em_3A`'s rows (`0x5372d0`): the handgun does 11 in the first band and
    /// the magnum (6) 100, with the moth's heights; `Em_3B`'s (`0x537450`)
    /// do 15, and its Beretta row alone has the lower heights.
    #[test]
    fn the_moth_and_its_larvae_take_their_own_rows() {
        let moth = damage_table(MOTH_ID, 2).unwrap();
        assert_eq!((moth.damage & 0x3FF, moth.heights), (11, MOTH_HEIGHTS));
        assert_eq!(damage_table(MOTH_ID, 6).unwrap().damage & 0x3FF, 100);
        assert_eq!(damage_table(MOTH_ID, COLT).unwrap().damage, moth.damage);
        assert_eq!(damage_table(MOTH_ID, SMG).unwrap().damage, 0x00A0_280A);
        assert_eq!(damage_table(MOTH_ID, GATLING).unwrap().damage, 0x0140_5014);
        let larva = damage_table(LARVA_ID, 2).unwrap();
        assert_eq!((larva.damage & 0x3FF, larva.heights), (15, LARVA_HEIGHTS));
        let beretta = damage_table(LARVA_ID, BERETTA).unwrap();
        assert_eq!(beretta.damage, larva.damage);
        assert_eq!(beretta.heights, MOTH_HEIGHTS);
        assert_eq!(damage_table(LARVA_ID, GATLING).unwrap().heights[3], 5000);
        assert_eq!(damage_table(LARVA_ID, SPARK).unwrap().heights[4], -1300);
    }

    /// `Em_29`'s rows (`0x536250`), byte for byte, for weapons 2 to 8: the
    /// roach's own heights, which pass over the roaches on the floor at a
    /// level aim (#498).
    #[test]
    fn the_roach_takes_its_own_rows() {
        const ROWS: [&str; 7] = [
            "103ce000141e8f0760f010f5e4f350fb50fb6400",
            "103ce000141e8f0760f010f5e4f350fb50fb6400",
            "103ce000141e8f0760f0acf448f450fbb4fb6400",
            "c820830c0a1e8f0760f010f5e4f350fb50fb6400",
            "2cb1c4120a1e8f0760f010f5e4f350fb50fb6400",
            "2ca140010a1e8f0760f004f780f344fd24fa6400",
            "2cf180020a1e8f0760f068f7b8f2a8fdc0f96400",
        ];
        for (weapon, hex) in (2..=8).zip(ROWS) {
            let bytes: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
                .collect();
            let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
            let height =
                |n: usize| i32::from(i16::from_le_bytes([bytes[8 + n * 2], bytes[9 + n * 2]]));
            let row = damage_table(crate::zombie2::ROACH_ID, weapon).unwrap();
            assert_eq!(
                (row.damage, row.stun),
                (word(0), word(4)),
                "weapon {weapon}"
            );
            assert_eq!(row.heights, std::array::from_fn(height), "weapon {weapon}");
        }
        assert_eq!(
            damage_table(crate::zombie2::ROACH_ID, COLT)
                .unwrap()
                .heights,
            ROACH_HEIGHTS
        );
    }

    /// `Wp_dmg_tbl`'s fifteenth rows: the sub-machine gun's, its own for
    /// each body, on the handguns' records.
    /// `Em_27`'s and `Em_28`'s rows (`0x535f50`, `0x5360d0`) are the same, with the
    /// handgun's heights for every weapon.
    #[test]
    fn the_g_embryo_and_the_adult_take_their_own_rows() {
        for id in [crate::zombie2::EMBRYO_ID, crate::zombie2::ADULT_ID] {
            let handgun = damage_table(id, 2).unwrap();
            assert_eq!((handgun.damage, handgun.stun), (0x0120_4C14, 0x0285_0A14));
            let magnum = damage_table(id, 5).unwrap();
            assert_eq!(magnum.damage, 0x05F1_9069);
            let shotgun = damage_table(id, 7).unwrap();
            assert_eq!(
                (shotgun.damage, shotgun.heights),
                (0x0370_F041, HANDGUN_HEIGHTS)
            );
        }
    }

    /// A row of `Wp_dmg_tbl`'s tables as the executable has it: the damage
    /// word, the stun word and six heights, little-endian.
    fn hex_row(row: &Damage) -> String {
        let words = [row.damage, row.stun].map(u32::to_le_bytes);
        let heights = row.heights.map(|height| (height as i16).to_le_bytes());
        let bytes = words.iter().flatten().chain(heights.iter().flatten());
        bytes.map(|byte| format!("{byte:02x}")).collect()
    }

    /// `Wp_dmg_tbl[0x2D]` (`0x5363D0`), room 205's bodies': rows 2 to 8, 0xD
    /// and 0x13 as the executable has them (the Colt's and the Beretta's are
    /// the handgun's).
    #[test]
    fn room_205s_bodies_take_their_own_rows() {
        const HANDGUN: &str = "103ce000140a850278ec48f448f4d0070cfeb80b";
        const MAGNUM: &str = "2cb1c4120a1e8f0778ec48f448f4d0070cfeb80b";
        for (weapon, row) in [
            (2, HANDGUN),
            (3, HANDGUN),
            (4, HANDGUN),
            (5, MAGNUM),
            (6, MAGNUM),
            (7, "2c7940010a1e8f0778ec3cf648f4d0070cfeb80b"),
            (8, "2cc9e0010a1e8f0778ec3cf648f4d0070cfeb80b"),
            (COLT, HANDGUN),
            (BERETTA, HANDGUN),
        ] {
            let table = damage_table(crate::zombie2::EM2D_ID, weapon).unwrap();
            assert_eq!(hex_row(table), row, "weapon {weapon:#x}");
        }
    }

    /// `Wp_dmg_tbl[0x2B]` (`0x5366D0`), the Super Tyrant's rows from weapon 2
    /// to 0x13 as the executable has them: the damage word, the stun word
    /// and six heights, little-endian.
    #[test]
    fn the_super_tyrants_rows_are_the_executables() {
        const ROWS: [&str; 18] = [
            "104000010a1e8f0760f0640048f4600918fc280a",
            "104000010a1e8f0760f0640048f4600918fc280a",
            "0f3cf0000a00000060f0640048f4600918fc280a",
            "5038b1040a1e8f0760f0640048f4600918fc280a",
            "649041060a1e8f0760f0640048f4600918fc280a",
            "32b480020a1e8f076cee200348f4600918fc280a",
            "502c6104b41f8f076cee200348f4600918fc280a",
            "32c820030a1e8f0780f3640030f8400618fc280a",
            "3cf05000da1e8f0780f3640030f8400618fc280a",
            "6594a100da1e8f0780f3640030f8400618fc280a",
            "104000010a00000054f2640048f4600918fc280a",
            "104000010a1e8f0760f0640048f4600918fc280a",
            "3cf0c0030a1e8f0780f3640030f8400618fc280a",
            "0d34d0000a12890480f3640018fc400618fc280a",
            "145040010a1e8f0748f4640030f8400618fc280a",
            "f4d1471f0a1e8f0748f430f830f8400618fc280a",
            "186080010a12890480f3640018fc400618fc280a",
            "104000010a1e8f0760f0640048f4600918fc280a",
        ];
        for (weapon, hex) in (2u8..).zip(ROWS) {
            let bytes: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
                .collect();
            let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
            let heights: [i32; 6] = std::array::from_fn(|n| {
                i32::from(i16::from_le_bytes([bytes[8 + n * 2], bytes[9 + n * 2]]))
            });
            if matches!(weapon, 2..=8 | COLT | BERETTA | SMG | GATLING) {
                let row = damage_table(TYRANT_ID, weapon).unwrap();
                assert_eq!(
                    (row.damage, row.stun, row.heights),
                    (word(0), word(4), heights),
                    "weapon {weapon:#x}"
                );
            }
            if weapon == SPARK {
                assert_eq!(damage_table(TYRANT_ID, weapon).unwrap().heights, heights);
            }
            if weapon >= 9 {
                assert_eq!(
                    heavy_rows(TYRANT_ID).unwrap()[usize::from(weapon) - 9],
                    [word(0), word(4)],
                    "weapon {weapon:#x}"
                );
            }
        }
        // Mr. X's rows but for three: the magnum's, the acid rounds' and
        // the spark shot's damage.
        let differs: Vec<u8> = (2..=8)
            .filter(|&weapon| {
                damage_table(TYRANT_ID, weapon).unwrap().damage
                    != damage_table(MRX_ID, weapon).unwrap().damage
            })
            .collect();
        assert_eq!(differs, [5]);
    }

    /// `Em_36`'s rows (`0x537150`): the damage's three bands for the bullets,
    /// its own rows for the sub-machine gun and the gatling gun, and the
    /// zombies' heights but the shotguns' second.
    #[test]
    fn g5_has_its_own_rows() {
        let bands = |weapon| {
            let damage = damage_table(G5_ID, weapon).unwrap().damage;
            [damage & 0x3FF, (damage >> 10) & 0x3FF, damage >> 20]
        };
        for handgun in [2, 3, 4, COLT, BERETTA] {
            assert_eq!(bands(handgun), [17, 16, 15]);
        }
        assert_eq!(bands(5), [75, 73, 70]);
        assert_eq!(bands(6), [100, 100, 100]);
        assert_eq!(bands(7), [50, 48, 45]);
        assert_eq!(bands(8), [70, 68, 65]);
        assert_eq!(bands(SMG), [10, 10, 10]);
        assert_eq!(bands(GATLING), [17, 17, 17]);
        assert_eq!(damage_table(G5_ID, 4).unwrap().stun, 0x0285_0A14);
        assert_eq!(damage_table(G5_ID, 6).unwrap().stun, 0x078F_1E0A);
        assert_eq!(damage_table(G5_ID, 6).unwrap().heights, HANDGUN_HEIGHTS);
        for shotgun in [7, 8, SMG, GATLING] {
            assert_eq!(
                damage_table(G5_ID, shotgun).unwrap().heights,
                SHOTGUN_HEIGHTS
            );
        }
        assert_eq!(heavy_rows(G5_ID).unwrap()[0][0], 0x0501_4050);
    }

    /// `Em_34`'s rows (`0x536e50`): the handguns' 29, the magnum's 101 and
    /// the shotgun's 70 at the nearest band. Once it has changed (`Type`'s
    /// bit 0) its entry is the second form's (`0x536fd0`): the same damage on
    /// a fourth height of 1000, and the gatling gun's 17 for 20.
    #[test]
    fn g4_takes_its_second_forms_rows_once_it_has_changed() {
        let row = |kind, weapon| {
            let target = Target {
                id: G4_ID,
                kind,
                ..Target::default()
            };
            let row = target_damage(&target, weapon).unwrap();
            (row.damage, row.stun, row.heights)
        };
        assert_eq!(row(0, 2), (0x01B0_701D, 0x0285_0A14, HANDGUN_HEIGHTS));
        assert_eq!(row(0, 4), (0x01B0_701D, 0x0000_0014, HANDGUN_HEIGHTS));
        assert_eq!(row(0, 5), (0x05F1_8865, 0x078F_1E0A, HANDGUN_HEIGHTS));
        assert_eq!(row(0, 5).0 & 0x3FF, 101);
        assert_eq!(row(0, 7), (0x03C1_0446, 0x078F_1E0A, SHOTGUN_HEIGHTS));
        assert_eq!(row(0, 8).0, 0x05A1_7C64);
        assert_eq!(row(0, SMG), (0x0090_2409, 0x0285_0A0A, SHOTGUN_HEIGHTS));
        assert_eq!(row(0, GATLING), (0x0140_5014, 0x0285_0A0A, SHOTGUN_HEIGHTS));
        // The spark shot's look reads the zombies' heights.
        assert_eq!(
            row(0, SPARK),
            (0, 0, [-4000, -2000, -3000, 2000, -500, 3000])
        );
        assert_eq!(
            row(1, SPARK),
            (0, 0, [-4000, -2000, -3000, 1000, -500, 3000])
        );
        for kind in [0, 1] {
            for weapon in [COLT, BERETTA] {
                assert_eq!(row(kind, weapon), row(kind, 2), "{kind} {weapon:#x}");
            }
        }
        // The scene's bits of `Type` don't change the table.
        assert_eq!(row(0x4000, 2), row(0, 2));
        for weapon in 2..=8 {
            let (first, second) = (row(0, weapon), row(1, weapon));
            assert_eq!((first.0, first.1), (second.0, second.1), "{weapon}");
            let mut heights = first.2;
            heights[3] = 1000;
            assert_eq!(second.2, heights, "{weapon}");
        }
        assert_eq!(row(1, SMG), (0x0090_2409, 0x0285_0A0A, G4_SECOND_SHOTGUN));
        assert_eq!(
            row(1, GATLING),
            (0x0110_4411, 0x0285_0A0A, G4_SECOND_SHOTGUN)
        );
        // A blast reads the rows from the grenade launcher on, which the
        // second form has its own of: the grenade round's 90 becomes 100,
        // the spark shot's 60 becomes 70, and the rocket's 301 becomes 300.
        let heavy = |kind, weapon: u8| {
            let target = Target {
                id: G4_ID,
                kind,
                ..Target::default()
            };
            assert!(target_damage(&target, 9).is_none());
            target_heavy_rows(&target).unwrap()[usize::from(weapon) - 9]
        };
        assert_eq!(heavy(0, 9), [0x05A1_685A, 0x078F_1E0A]);
        assert_eq!(heavy(1, 9), [0x0641_9064, 0x078F_1E0A]);
        assert_eq!(
            (heavy(0, 10)[0], heavy(1, 10)[0]),
            (0x0051_1846, 0x0051_4050)
        );
        assert_eq!(
            (heavy(0, 11)[0], heavy(1, 11)[0]),
            (0x00A0_F03C, 0x00A1_1846)
        );
        assert_eq!(
            (heavy(0, SPARK)[0] & 0x3FF, heavy(1, SPARK)[0] & 0x3FF),
            (60, 70)
        );
        assert_eq!(
            (heavy(0, 0x11)[0] & 0x3FF, heavy(1, 0x11)[0] & 0x3FF),
            (301, 300)
        );
        assert_eq!(heavy(0x4000, 9), heavy(0, 9));
        // The bowgun's and the flamethrower's are the same in both.
        assert_eq!((heavy(0, 12), heavy(0, 16)), (heavy(1, 12), heavy(1, 16)));
        // Any other body's entry is its id's.
        let zombie = Target {
            id: 0x10,
            kind: 1,
            ..Target::default()
        };
        assert_eq!(
            target_damage(&zombie, 2).unwrap().damage,
            damage_table(0x10, 2).unwrap().damage
        );
    }

    #[test]
    fn the_smg_takes_each_bodys_fifteenth_row() {
        let row = |id| {
            let row = damage_table(id, SMG).unwrap();
            (row.damage, row.stun, row.heights)
        };
        assert_eq!(row(0x10), (0x0040_1004, 0x0081_020A, SHOTGUN_HEIGHTS));
        assert_eq!(row(0x10).0 & 0x3FF, 4);
        assert_eq!(row(LICKER_ID), row(LICKER_24_ID));
        assert_eq!(row(LICKER_ID).0, 0x00B0_2C0B);
        assert_eq!(row(DOG_ID).1, 0x0183_060A);
        assert_eq!(row(CROW_ID).0, 0x00F0_3C0F);
        assert_eq!(row(MRX_ID).2, [-3200, 100, -1000, 1600, -1000, 2600]);
        assert_eq!(row(G1_ID).0, 0x0080_2008);
        assert_eq!(row(G2_ID).2[2], -6000);
        assert_eq!(row(G3_ID), (0x00C0_300C, 0x0408_100A, SHOTGUN_HEIGHTS));
        assert_eq!(row(SPIDER_ID), row(YOUNG_ID));
        assert_eq!(row(ALLIGATOR_ID).1, 0x050A_140A);
        assert_eq!(row(IVY_ID).0, 0x0050_1405);
        // The embryo's, the cockroach's and room 205's bodies' own rows,
        // not the zombie's: their heights decide what `Set_MinMax` lets hit.
        use crate::zombie2::{EM2D_ID, EMBRYO_ID, ROACH_ID};
        assert_eq!(
            row(EMBRYO_ID),
            (
                0x00A0_280A,
                0x0285_0A0A,
                [-5000, -2000, -3000, 2000, -500, 3000]
            )
        );
        assert_eq!(
            row(ROACH_ID),
            (
                0x0070_1C07,
                0x0081_020A,
                [-4000, -2800, -3100, -1200, -1200, 100]
            )
        );
        assert_eq!(
            row(EM2D_ID),
            (
                0x0070_1C07,
                0x0081_020A,
                [-3000, -2000, -3000, 2000, -500, 3000]
            )
        );
        // The adult's (`0x5360D0`): the embryo's with the shotgun's heights.
        assert_eq!(
            row(crate::zombie2::ADULT_ID),
            (0x00A0_280A, 0x0285_0A0A, SHOTGUN_HEIGHTS)
        );
        assert_eq!(row(0x15), row(0x10));
        let records = shot_records(SMG).unwrap();
        for (record, handgun) in records.iter().zip(&HANDGUN) {
            assert_eq!((record.reach, record.rects), (handgun.reach, handgun.rects));
        }
        // The flamethrower's hits are its flames', not the shot's.
        assert!(shot_records(crate::player2::FLAMETHROWER).is_none());
    }

    #[test]
    fn g1_has_rows_of_its_own() {
        let damage = |weapon| damage_table(G1_ID, weapon).unwrap().damage & 0x3FF;
        assert_eq!(
            [2, 3, 4, 5, 6, 7, 8].map(damage),
            [16, 16, 16, 90, 100, 60, 90]
        );
        assert_eq!(damage_table(G1_ID, 7).unwrap().heights[1], 500);
        assert_eq!(damage_table(G1_ID, 5).unwrap().heights[1], -2000);
    }

    #[test]
    fn the_plants_share_one_row_for_each_weapon() {
        for id in [IVY_ID, VINE_ID, POISON_IVY_ID] {
            let damage = |weapon| damage_table(id, weapon).unwrap().damage & 0x3FF;
            assert_eq!(
                [2, 3, 4, 5, 6, 7, 8].map(damage),
                [7, 7, 7, 50, 100, 30, 60]
            );
            assert_eq!(damage_table(id, 7).unwrap().heights[1], 500);
        }
    }

    /// `Em_23_wp_tbl`: the handgun's 17, 16 and 15 a band, the magnums' 31
    /// and 50, the shotguns' 27 and 50 at their nearest.
    #[test]
    fn the_alligator_takes_a_few_units_a_shot() {
        let damage = |weapon| damage_table(ALLIGATOR_ID, weapon).unwrap().damage;
        assert_eq!(damage(2) & 0x3FF, 17);
        assert_eq!(damage(2) >> 10 & 0x3FF, 16);
        assert_eq!(damage(2) >> 20 & 0x3FF, 15);
        assert_eq!(
            [5, 6, 7, 8].map(|weapon| damage(weapon) & 0x3FF),
            [31, 50, 27, 50]
        );
        assert_eq!(damage_table(ALLIGATOR_ID, 7).unwrap().heights[1], 500);
    }

    #[test]
    fn a_spider_takes_each_weapons_own_row() {
        let row = |weapon| damage_table(SPIDER_ID, weapon).unwrap();
        assert_eq!(
            [2, 3, 4, 5, 6, 7, 8].map(|weapon| row(weapon).damage & 0x3FF),
            [17, 17, 17, 130, 150, 55, 130]
        );
        assert_eq!(row(4).stun, 0xA);
        assert_eq!(row(8).heights, [-7000, -2000, -4200, 500, -500, 2000]);
    }

    #[test]
    fn a_crow_takes_each_weapons_own_row() {
        let damage = |weapon| damage_table(CROW_ID, weapon).unwrap().damage & 0x3FF;
        assert_eq!(
            [2, 3, 4, 5, 6, 7, 8].map(damage),
            [15, 15, 15, 200, 300, 60, 120]
        );
    }

    #[test]
    fn shoot_camera_only_throws_when_the_gun_lines_up() {
        // Leon's hand firing from the street's start, along -X.
        let line = ShotLine {
            from: [18162, -2505, -2675],
            matrix: [[1, -4094, 11], [-4097, -4, 8], [-10, -10, -4094]],
        };
        let look = [22356, -2466, 522];
        let mut rnd = crate::zombie2::Rnd::default();
        let before = rnd;

        // The cut's own camera: the gun passes well beside it.
        let beside = shoot_camera(2, line, [11268, -2664, -3600], look, &mut rnd);
        assert!(beside.is_empty());
        assert_eq!(rnd, before);

        // A camera on the gun's line: a handgun throws one, three draws.
        let eye = [15164, -2388, -2682];
        assert_eq!(shoot_camera(2, line, eye, look, &mut rnd).len(), 1);
        let mut drawn = before;
        for _ in 0..3 {
            drawn.draw();
        }
        assert_eq!(rnd, drawn);

        // The shotgun throws six, and a knife none.
        assert_eq!(shoot_camera(7, line, eye, look, &mut rnd).len(), 6);
        assert!(shoot_camera(1, line, eye, look, &mut rnd).is_empty());
    }

    fn zombie(slot: usize, x: i32, z: i32) -> Target {
        Target {
            slot,
            id: 0x1F,
            be_flg: 1 | 0x400_0000 | 0x800_0000,
            life: 50,
            pos: [x, 0, z],
            at: [x, z],
            at_w: 500,
            neck_y: -1500,
            ..Target::default()
        }
    }

    #[test]
    fn a_licker_takes_its_own_damage_from_a_gun() {
        let licker = damage_table(LICKER_ID, 6).unwrap();
        let zombie = damage_table(0x10, 6).unwrap();
        assert_eq!(licker.damage, 0x12C4_B12C);
        assert_ne!(licker.damage, zombie.damage);
        assert!(damage_table(LICKER_ID, 1).is_none());
        // `Em_24` shares the handgun's rows but not the magnum's.
        let second = |weapon| damage_table(LICKER_24_ID, weapon).unwrap().damage;
        assert_eq!(second(2), 0x00C0_340E);
        assert_eq!(second(6), 0x0641_9064);
    }

    #[test]
    fn the_hand_picks_the_shots_level() {
        assert_eq!(hit_scan_ck(0, 2, 0, 0x1000, -2427), 1);
        assert_eq!(hit_scan_ck(0, 2, 0, 0x1000, -2700), 2);
        assert_eq!(hit_scan_ck(0, 2, 0, 0x1000, -2000), 0);
        assert_eq!(hit_scan_ck(1, 2, 0, 0x1000, -2120), 1);
        // The Colt's level is a lower and narrower band: 400 under Leon's
        // shoulder of -1850 to 30 over it, and Claire's at -1890.
        assert_eq!(hit_scan_ck(0, COLT, 0, 0x1000, -2250), 1);
        assert_eq!(hit_scan_ck(0, COLT, 0, 0x1000, -2251), 2);
        assert_eq!(hit_scan_ck(0, COLT, 0, 0x1000, -1820), 1);
        assert_eq!(hit_scan_ck(0, COLT, 0, 0x1000, -1819), 0);
        assert_eq!(hit_scan_ck(1, COLT, 0, 0x1000, -1859), 0);
        assert_eq!(hit_scan_ck(0, BERETTA, 0, 0x1000, -2000), 0);
        // The sub-machine gun's: 400 under Leon's shoulder of -1894 to 200
        // over it, and Claire's at -1809.
        assert_eq!(hit_scan_ck(0, SMG, 0, 0x1000, -2294), 1);
        assert_eq!(hit_scan_ck(0, SMG, 0, 0x1000, -2295), 2);
        assert_eq!(hit_scan_ck(0, SMG, 0, 0x1000, -1694), 1);
        assert_eq!(hit_scan_ck(0, SMG, 0, 0x1000, -1693), 0);
        assert_eq!(hit_scan_ck(1, SMG, 0, 0x1000, -1608), 0);
        // `pld_to_player_map`: Chris (0xB) aims his custom shotgun from the
        // first shoulder (-1813), not the second's 0, and character 0xE its
        // handgun from the second (-2120) but for the Colt.
        assert_eq!(hit_scan_ck(0xB, 8, 0, 0x1000, -2313), 1);
        assert_eq!(hit_scan_ck(0xB, 8, 0, 0x1000, -2314), 2);
        assert_eq!(hit_scan_ck(0xB, 8, 0, 0x1000, -1613), 1);
        assert_eq!(hit_scan_ck(0xB, 8, 0, 0x1000, -1612), 0);
        assert_eq!(hit_scan_ck(0xE, 2, 0, 0x1000, -2320), 1);
        assert_eq!(hit_scan_ck(0xE, 2, 0, 0x1000, -2321), 2);
        assert_eq!(hit_scan_ck(0xE, COLT, 0, 0x1000, -2250), 1);
        assert_eq!(hit_scan_ck(0xE, COLT, 0, 0x1000, -2251), 2);
        // The shotguns aim from their own height.
        assert_eq!(hit_scan_ck(0, 7, 0, 0x1000, -1813), 1);
        assert_eq!(hit_scan_ck(0, 7, 0, 0x1000, -2400), 2);
    }

    /// The switch keeps the last slot that will do on its way round from the
    /// one after the target's, so it goes back a slot; the target itself, the
    /// last it looks at, only when nobody else will do.
    #[test]
    fn the_target_switches_back_a_slot_and_round() {
        let targets = [
            zombie(0, 2000, 0),
            zombie(2, 2000, 500),
            zombie(5, 2000, -500),
        ];
        let live = [0, 2, 5];
        let from = ([0; 3], [0; 3], 0);
        let switch = |targets: &[Target], current| {
            next_target(targets, &live, live.len(), &[], from, current)
        };
        assert_eq!(switch(&targets, Some(0)), Some(5));
        assert_eq!(switch(&targets, Some(5)), Some(2));
        assert_eq!(switch(&targets, Some(2)), Some(0));
        assert_eq!(
            switch(&targets, None),
            Some(5),
            "from nobody, the last slot"
        );

        // Dead, untargeted or more than a quarter turn off: passed over.
        type Spoil = fn(&mut Target);
        let spoilers: [Spoil; 4] = [
            |body| body.life = -1,
            |body| body.kind = 0x4000,
            |body| body.kind = 0x8000,
            |body| body.pos = [-2000, 0, 0],
        ];
        for spoil in spoilers {
            let mut bodies = targets;
            spoil(&mut bodies[2]);
            assert_eq!(switch(&bodies, Some(0)), Some(2));
            assert_eq!(switch(&bodies, Some(2)), Some(0));
            spoil(&mut bodies[1]);
            assert_eq!(switch(&bodies, Some(0)), Some(0), "alone, it stays");
            spoil(&mut bodies[0]);
            assert_eq!(switch(&bodies, Some(0)), None);
        }
        // One on the floor will do, unlike for the raise.
        let mut floored = targets;
        floored[2].kind = TYPE_ON_FLOOR;
        assert_eq!(switch(&floored, Some(0)), Some(5));
        assert_eq!(next_target(&[], &[], 0, &[], from, Some(3)), None);
    }

    /// The line of sight goes to part 8, not to the neck: a wall no higher
    /// than 1000 hides the body whose part 8 is down behind it.
    #[test]
    fn the_target_switches_over_a_low_wall_to_a_part_8_in_sight() {
        let wall = ScaRect {
            x: 1000,
            z: -5000,
            width: 100,
            depth: 10000,
            id: LINE_MASK,
            kind: 10 << 11,
            ..ScaRect::default()
        };
        let body = |slot, z, neck_y, part8_y| Target {
            neck_y,
            part8_y,
            ..zombie(slot, 2000, z)
        };
        let up = body(0, 500, -200, -1500);
        let down = body(2, -500, -1500, -200);
        let from = ([0; 3], [0, -1500, 0], 0);
        let switch = |sca: &[ScaRect]| next_target(&[up, down], &[0, 2], 2, sca, from, Some(0));
        assert_eq!(switch(&[]), Some(2));
        assert_eq!(switch(&[wall]), Some(0));
    }

    /// `Goto00_ck`'s range takes its near end and leaves its far one.
    #[test]
    fn facing_is_within_the_reach_either_side() {
        let ahead = |angle| faces([0; 3], angle, [1000, 0, 0], 0x400);
        assert!(ahead(0) && ahead(0x400) && ahead(0x0C01));
        assert!(!ahead(0x401) && !ahead(0x0C00) && !ahead(0x800));
    }

    #[test]
    fn aiming_prefers_who_stands_and_then_who_is_nearest() {
        let targets = [zombie(0, 0, 3000), zombie(1, 0, 2000)];
        assert_eq!(em_ck(&targets, &[], [0; 3], [0; 3], 0), Some(1));
        let mut floored = targets;
        floored[1].kind = TYPE_ON_FLOOR;
        assert_eq!(em_ck(&floored, &[], [0; 3], [0; 3], 0), Some(0));
        floored[0].life = -1;
        assert_eq!(em_ck(&floored, &[], [0; 3], [0; 3], 0), Some(1));
        assert_eq!(em_ck(&targets, &[], [0; 3], [0; 3], 1000), None);
    }

    #[test]
    fn a_shot_finds_the_nearest_in_front_and_skips_who_is_recovering() {
        let shooter = Shooter {
            pos: [0; 3],
            neck: [0, -2000, 0],
            // Facing +x.
            turn: rot_matrix([0; 3]),
            weapon: 2,
            level: 1,
        };
        let mut targets = [zombie(0, 1600, 200), zombie(1, 900, 200)];
        let hit = weapon_at_ck(&shooter, &targets, &[]).expect("a hit");
        assert_eq!(hit.slot, 1);
        targets[1].damage_cnt = 3;
        assert_eq!(
            weapon_at_ck(&shooter, &targets, &[]).map(|hit| hit.slot),
            Some(0)
        );
        targets[0].pos[0] = -1600;
        targets[0].at[0] = -1600;
        assert_eq!(weapon_at_ck(&shooter, &targets, &[]), None);
    }

    #[test]
    fn the_first_box_of_a_shot_is_wider_by_a_bodys_widen() {
        let shooter = Shooter {
            pos: [0; 3],
            neck: [0, -2000, 0],
            turn: rot_matrix([0; 3]),
            weapon: 5,
            level: 0,
        };
        let hits = |widen: u16| {
            (0..8000)
                .step_by(100)
                .flat_map(|x| (-4000..4000).step_by(50).map(move |z| (x, z)))
                .filter(|&(x, z)| {
                    let target = Target {
                        widen,
                        ..zombie(0, x, z)
                    };
                    weapon_at_ck(&shooter, &[target], &[]).is_some()
                })
                .count()
        };
        assert!(hits(500) > hits(0));
    }

    fn standing(slot: usize, x: i32, z: i32) -> Target {
        Target {
            ofs_y: -1000,
            at_h: 1000,
            ..zombie(slot, x, z)
        }
    }

    fn hits(effects: &[BlastEffect]) -> Vec<BlastHit> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                BlastEffect::Hit(hit) => Some(*hit),
                BlastEffect::Tested(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_grenade_in_flight_hurts_every_body_in_reach() {
        let mut targets = [
            standing(1, -700, 0),
            standing(2, -600, 300),
            standing(3, 4000, 0),
        ];
        let blast = Blast {
            at: [0, -1000, 0],
            dir: 0,
            word: 0x3_0009,
        };
        let effects = blast_ck(&blast, &mut [-1400, 0, 350, 250], &mut targets);
        let hits = hits(&effects);
        assert_eq!(hits.iter().map(|hit| hit.slot).collect::<Vec<_>>(), [1, 2]);
        // `Em_10`'s row for weapon 9: 200 in the first field.
        assert!(hits.iter().all(|hit| hit.damage == 200 && hit.weapon == 9));
        assert_eq!(targets[0].life, 50 - 200);
        assert_ne!(targets[0].damage_cnt, 0);
        assert_eq!(targets[2].life, 50, "out of reach");
        // Each body it looked at starts its `Damage_flg` again.
        assert_eq!(effects.len(), 5);
    }

    #[test]
    fn a_burst_hurts_only_the_first_body_and_from_its_second_field() {
        let mut targets = [standing(1, -700, 0), standing(2, -600, 300)];
        let blast = Blast {
            at: [0, -1000, 0],
            dir: 0,
            word: 0x1002_0009,
        };
        let hits = hits(&blast_ck(&blast, &mut [-2000, 0, 1000, 500], &mut targets));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].slot, 1);
        assert_eq!(hits[0].damage, 50);
        // The second field's `Damage_no`s are 3 to 5.
        assert!((3..=5).contains(&hits[0].damage_no));
    }

    /// The knife's row, `Wp_dmg_tbl`'s first: the first body in the box alone
    /// takes it, whichever band its height gives.
    #[test]
    fn a_knife_hits_the_first_body_for_its_own_row() {
        for (id, damage) in [
            (0x1F, 3),
            (0x23, 10),
            (0x2B, 10),
            (0x31, 18),
            (0x34, 20),
            (0x40, 3),
        ] {
            let mut targets = [standing(1, 0, 0), standing(2, 100, 0)];
            targets[0].id = id;
            let blast = Blast {
                at: [0, -1000, 0],
                dir: 0,
                word: 0x2_0001,
            };
            let hits = hits(&blast_ck(&blast, &mut [-200, 0, 250, 125], &mut targets));
            assert_eq!(hits.len(), 1);
            assert_eq!((hits[0].slot, hits[0].damage), (1, damage), "{id:#x}");
            assert!(hits[0].count != 0 && !hits[0].every);
        }
    }

    #[test]
    fn a_body_just_hit_is_passed_by_and_the_box_stays_wide() {
        let mut targets = [Target {
            widen: 400,
            ..standing(1, -700, 0)
        }];
        let blast = Blast {
            at: [0, -1000, 0],
            dir: 0,
            word: 0x3_0009,
        };
        let mut rect = [-1400, 0, 350, 250];
        assert_eq!(hits(&blast_ck(&blast, &mut rect, &mut targets)).len(), 1);
        assert_eq!(rect, [-1400, 0, 450, 350], "a hit leaves the box widened");
        assert!(blast_ck(&blast, &mut rect, &mut targets).is_empty());
    }

    #[test]
    fn a_shotgun_spreads_wider_than_a_magnum() {
        let hits = |weapon: u8, side: i32| {
            let shooter = Shooter {
                pos: [0; 3],
                neck: [0, -2000, 0],
                turn: rot_matrix([0; 3]),
                weapon,
                level: 1,
            };
            weapon_at_ck(&shooter, &[zombie(0, 1600, side)], &[]).is_some()
        };
        for weapon in [2, 5, 6, 7, 8] {
            assert!(hits(weapon, 0), "weapon {weapon} misses straight ahead");
        }
        assert!(!hits(5, 1500));
        assert!(hits(7, 1500));
        // The rest aren't ported.
        assert!(!hits(9, 0));
    }

    /// `Wp_dmg_tbl`'s row 0x12 (weapon 0x12 less one, at `+0x154` of each
    /// body's table) as the executable has it: the damage word, the stun
    /// word and six heights, little-endian. Each id arklay ports reads its own.
    #[test]
    fn the_gatling_guns_damage_is_the_executables_row() {
        const ROWS: [(u8, &str); 23] = [
            (0x10, "082080000a04020178ecf40148f4d0070cfeb80b"),
            (0x15, "082080000a04020178ecf40148f4d0070cfeb80b"),
            (0x1F, "082080000a04020178ecf40148f4d0070cfeb80b"),
            (0x20, "124820010a06830178ec320030f8d0070cfeb80b"),
            (0x21, "1e78e0010a1e8f0790e848f460f00cfe0cfeb80b"),
            (0x22, "145040010a0a850278ec30f854f2f4010cfed007"),
            (0x23, "124820010a140a0578ecf40148f4d0070cfeb80b"),
            (0x24, "145040010a0a850278ec30f854f2f4010cfed007"),
            (0x25, "124820010a0a850278ec30f898eff4010cfed007"),
            (0x26, "124820010a0a850278ec30f898eff4010cfed007"),
            (0x27, "114410010a0a850278ec30f848f4d0070cfeb80b"),
            (0x28, "114410010a0a850278ecf40148f4d0070cfeb80b"),
            (0x29, "071c70000a02810060f010f5e4f350fb50fb6400"),
            (0x2A, "186080010a12890480f3640018fc400618fc280a"),
            (0x2D, "0e38e0000a02810048f430f848f4d0070cfeb80b"),
            (0x2E, "0a28a0000a0c060348f4f40148f4d0070cfeb80b"),
            (0x2F, "0a28a0000a0c060348f4f40148f4d0070cfeb80b"),
            (0x30, "104000010a0a850278ecf40148f4d0070cfeb80b"),
            (0x31, "124820010a0a850278ecf40190e8d0070cfeb80b"),
            (0x33, "145040010a0e870378ecf40148f4d0070cfeb80b"),
            (0x39, "0a28a0000a0c060348f4f40148f4d0070cfeb80b"),
            (0x17, "082080000a04020178ecf40148f4d0070cfeb80b"),
            (0x1C, "082080000a04020178ecf40148f4d0070cfeb80b"),
        ];
        for (id, hex) in ROWS {
            let bytes: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
                .collect();
            let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
            let height =
                |n: usize| i32::from(i16::from_le_bytes([bytes[8 + n * 2], bytes[9 + n * 2]]));
            let row = gatling_damage(id).unwrap();
            assert_eq!(row.damage, word(0), "id {id:#x}'s damage");
            assert_eq!(row.stun, word(4), "id {id:#x}'s stun");
            assert_eq!(
                row.heights,
                std::array::from_fn(height),
                "id {id:#x}'s heights"
            );
            assert_eq!(damage_table(id, GATLING).unwrap().damage, word(0));
        }
    }

    /// `At_tbl_top`'s gatling records (`0x539D68`) as the executable has them:
    /// three levels of 28 bytes, a byte, the three reaches and three
    /// rectangles of four shorts each.
    #[test]
    fn the_gatling_guns_records_are_the_executables() {
        const BYTES: &str = concat!(
            "0004020164000000e803f40104100000e8037102a41f0000c4097102",
            "00080410c80000004c1df401c80000004c1df401c80000004c1df401",
            "0010204064000000e803770104100000e803f40108200000c4097102",
        );
        let bytes: Vec<u8> = (0..BYTES.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&BYTES[at..at + 2], 16).unwrap())
            .collect();
        let records = shot_records(GATLING).unwrap();
        for (level, record) in records.iter().enumerate() {
            let at = &bytes[level * 28..level * 28 + 28];
            assert_eq!(record.reach, [at[1], at[2], at[3]], "level {level}'s reach");
            let short = |n: usize| i16::from_le_bytes([at[4 + n * 2], at[5 + n * 2]]);
            let rects: [[i16; 4]; 3] =
                std::array::from_fn(|rect| std::array::from_fn(|n| short(rect * 4 + n)));
            assert_eq!(record.rects, rects, "level {level}'s rectangles");
        }
    }

    /// `Weapon_at_ck`'s end for a Beretta hit (#651): two `Rnd`s choose the
    /// magnum's row as weapon 6, when `(r2 >> (r1 & 3)) & 0xF` is 0, or else
    /// the handgun's as weapon 3, each read at the hit's band. Without
    /// `hard_mode` any other weapon's hit draws nothing and stays as it is.
    #[test]
    fn a_beretta_hit_lands_as_a_magnums_or_a_handguns() {
        use crate::zombie2::Rnd;
        let beretta = |id| Hit {
            slot: 1,
            id,
            weapon: BERETTA,
            high: false,
            band: 1,
            region: 2,
            damage: 0,
            stun: 0,
            count: 0,
            flags: 0x12,
        };
        let outcome = |seed: u16| {
            let mut replay = Rnd(seed);
            let shift = replay.draw() & 3;
            (replay.draw() >> shift) & 0xF == 0
        };
        // Literal draws: from 0x1234, 88 then 160 (0xA0 >> 0 & 0xF is 0), the
        // magnum's row as weapon 6; from 0x2679, 197 then 94 (0x5E >> 1 & 0xF
        // is 15), the handgun's as weapon 3. A zombie at band 1.
        for (seed, weapon, damage, stun, count, after) in [
            (0x1234, 6, 900, 1, 15, 0x48A0),
            (0x2679, 3, 15, 2, 5, 0x995E),
        ] {
            let mut rnd = Rnd(seed);
            let mut hit = beretta(0x10);
            hit_rolls(&mut hit, &mut rnd, false, 0x118);
            assert_eq!(
                (hit.weapon, hit.damage, hit.stun, hit.count, rnd.0),
                (weapon, damage, stun, count, after),
                "from {seed:#x}"
            );
        }
        let magnum_seed = (0..=u16::MAX).find(|&seed| outcome(seed)).unwrap();
        let handgun_seed = (0..=u16::MAX).find(|&seed| !outcome(seed)).unwrap();
        for id in [0x10, LICKER_ID, G3_ID] {
            for (seed, row, weapon) in [(magnum_seed, 5, 6), (handgun_seed, 2, 3)] {
                let mut rnd = Rnd(seed);
                let mut hit = beretta(id);
                hit_rolls(&mut hit, &mut rnd, false, 0x118);
                let mut want = Hit {
                    weapon,
                    ..beretta(id)
                };
                want.take_row(damage_table(id, row).unwrap());
                assert_eq!(hit, want, "id {id:#x}, row {row}");
                assert_ne!(hit.damage, 0);
                let mut two = Rnd(seed);
                two.draw();
                two.draw();
                assert_eq!(rnd.0, two.0, "two draws");
            }
        }
        let mut rnd = Rnd(magnum_seed);
        let mut hit = Hit {
            weapon: 2,
            ..beretta(0x10)
        };
        hit_rolls(&mut hit, &mut rnd, false, 0x118);
        assert_eq!((hit.weapon, hit.damage, rnd.0), (2, 0, magnum_seed));
    }

    fn shot(id: u8, weapon: u8) -> Hit {
        let mut hit = Hit {
            slot: 1,
            id,
            weapon,
            high: false,
            band: 1,
            region: 2,
            damage: 0,
            stun: 0,
            count: 0,
            flags: 0x12,
        };
        hit.take_row(damage_table(id, weapon).unwrap());
        hit
    }

    /// Whether a roll from `seed` comes up, and `Rnd` after its two draws.
    fn roll(seed: u16) -> (bool, u16) {
        let mut rnd = crate::zombie2::Rnd(seed);
        let shift = rnd.draw() & 3;
        ((rnd.draw() >> shift) & 0xF == 0, rnd.0)
    }

    /// `Weapon_at_ck`'s end under `hard_mode` (#500): a hit by Leon's or
    /// Claire's handgun, the custom handgun or the Colt (`W_no >> 16` of 1,
    /// 2, 3 or 0xC) draws two `Rnd`s, and when `(r2 >> (r1 & 3)) & 0xF` is 0
    /// it takes the body's custom magnum row at its band and lands as weapon
    /// 6. A roll that doesn't come up still draws its two.
    #[test]
    fn a_handguns_hard_mode_hit_is_one_time_in_sixteen_the_custom_magnums() {
        use crate::zombie2::Rnd;
        // Literal draws, as the Beretta's above: from 0x1234 the roll comes
        // up, from 0x2679 it doesn't. A zombie at band 1 takes 15 from a
        // handgun and 900 from the custom magnum.
        let mut rnd = Rnd(0x1234);
        let mut hit = shot(0x10, 2);
        assert_eq!((hit.damage, hit.stun, hit.count), (15, 2, 5));
        hit_rolls(&mut hit, &mut rnd, true, 0x118);
        assert_eq!(
            (hit.weapon, hit.damage, hit.stun, hit.count, rnd.0),
            (6, 900, 1, 15, 0x48A0)
        );
        let mut rnd = Rnd(0x2679);
        let mut hit = shot(0x10, 2);
        hit_rolls(&mut hit, &mut rnd, true, 0x118);
        assert_eq!((hit, rnd.0), (shot(0x10, 2), 0x995E));

        let up = (0..=u16::MAX).find(|&seed| roll(seed).0).unwrap();
        let down = (0..=u16::MAX).find(|&seed| !roll(seed).0).unwrap();
        // `Em_30` has a Colt row of its own, which the roll leaves like any
        // other for the custom magnum's.
        for id in [0x10, LICKER_ID, DOG_ID, CROW_ID, SPIDER_ID, G1_ID] {
            for weapon in [2, 3, 4, COLT] {
                let mut rnd = Rnd(up);
                let mut hit = shot(id, weapon);
                hit_rolls(&mut hit, &mut rnd, true, 0x118);
                let want = Hit {
                    weapon: 6,
                    ..shot(id, 6)
                };
                assert_eq!((hit, rnd.0), (want, roll(up).1), "{id:#x} by {weapon}");

                let mut rnd = Rnd(down);
                let mut hit = shot(id, weapon);
                hit_rolls(&mut hit, &mut rnd, true, 0x118);
                assert_eq!(
                    (hit, rnd.0),
                    (shot(id, weapon), roll(down).1),
                    "{id:#x} by {weapon}, no luck"
                );
            }
        }
        // A dog's and a crow's custom magnum rows aren't their magnum rows.
        assert_ne!(shot(DOG_ID, 6).damage, shot(DOG_ID, 5).damage);
        assert_ne!(shot(CROW_ID, 6).damage, shot(CROW_ID, 5).damage);
    }

    /// Without `hard_mode` those hits draw nothing, and under it no other
    /// weapon's does: the magnums', the shotguns', the bursts' and the spark
    /// shot's stay as they are.
    #[test]
    fn only_a_handguns_hit_rolls_and_only_in_hard_mode() {
        use crate::zombie2::Rnd;
        let up = (0..=u16::MAX).find(|&seed| roll(seed).0).unwrap();
        for weapon in [2, 3, 4, COLT] {
            let mut rnd = Rnd(up);
            let mut hit = shot(0x10, weapon);
            hit_rolls(&mut hit, &mut rnd, false, 0x118);
            assert_eq!((hit, rnd.0), (shot(0x10, weapon), up), "weapon {weapon}");
        }
        for weapon in [5, 6, 7, 8, SMG, GATLING, SPARK] {
            let mut rnd = Rnd(up);
            let mut hit = shot(0x10, weapon);
            hit_rolls(&mut hit, &mut rnd, true, 0x118);
            assert_eq!((hit, rnd.0), (shot(0x10, weapon), up), "weapon {weapon}");
        }
    }

    /// In room 103 (`scd_var_stage` 0, `scd_var_room` 3) the roll is drawn
    /// and, when it comes up, changes nothing; room 203 and room 104 are like
    /// anywhere else.
    #[test]
    fn room_103_draws_the_hard_mode_roll_and_keeps_the_handguns_hit() {
        use crate::zombie2::Rnd;
        let up = (0..=u16::MAX).find(|&seed| roll(seed).0).unwrap();
        for weapon in [2, 3, 4, COLT] {
            let mut rnd = Rnd(up);
            let mut hit = shot(0x10, weapon);
            hit_rolls(&mut hit, &mut rnd, true, 0x103);
            assert_eq!(
                (hit, rnd.0),
                (shot(0x10, weapon), roll(up).1),
                "weapon {weapon}"
            );
            for room in [0x203, 0x104, 0x100] {
                let mut hit = shot(0x10, weapon);
                hit_rolls(&mut hit, &mut Rnd(up), true, room);
                assert_eq!(hit.weapon, 6, "weapon {weapon} in room {room:#x}");
            }
        }
    }

    /// A Beretta's hit under `hard_mode`: its own roll first, and a hit that
    /// became the handgun's (weapon 3, on weapon 2's row) rolls again. That
    /// one coming up steps the row on by three, to the magnum's (weapon 5),
    /// not the custom magnum's, and lands as weapon 6. A Beretta hit that
    /// became the magnum's draws no more.
    #[test]
    fn a_berettas_hit_rolls_twice_in_hard_mode() {
        use crate::zombie2::Rnd;
        let seeds = |first: bool, second: bool| {
            (0..=u16::MAX)
                .find(|&seed| {
                    let (up, after) = roll(seed);
                    up == first && roll(after).0 == second
                })
                .unwrap()
        };
        let beretta = |id| Hit {
            weapon: BERETTA,
            ..shot(id, BERETTA)
        };
        for id in [0x10, DOG_ID, CROW_ID] {
            // The handgun's, then `hard_mode`'s roll comes up.
            let seed = seeds(false, true);
            let mut rnd = Rnd(seed);
            let mut hit = beretta(id);
            hit_rolls(&mut hit, &mut rnd, true, 0x118);
            let want = Hit {
                weapon: 6,
                ..shot(id, 5)
            };
            assert_eq!((hit, rnd.0), (want, roll(roll(seed).1).1), "id {id:#x}");

            // The handgun's, and no luck: four draws all the same.
            let seed = seeds(false, false);
            let mut rnd = Rnd(seed);
            let mut hit = beretta(id);
            hit_rolls(&mut hit, &mut rnd, true, 0x118);
            let want = Hit {
                weapon: 3,
                ..shot(id, 2)
            };
            assert_eq!((hit, rnd.0), (want, roll(roll(seed).1).1), "id {id:#x}");

            // The magnum's: two draws, though the next two would come up.
            let seed = seeds(true, true);
            let mut rnd = Rnd(seed);
            let mut hit = beretta(id);
            hit_rolls(&mut hit, &mut rnd, true, 0x118);
            let want = Hit {
                weapon: 6,
                ..shot(id, 5)
            };
            assert_eq!((hit, rnd.0), (want, roll(seed).1), "id {id:#x}");

            // In room 103 the second roll is drawn and the handgun's row stays.
            let seed = seeds(false, true);
            let mut rnd = Rnd(seed);
            let mut hit = beretta(id);
            hit_rolls(&mut hit, &mut rnd, true, 0x103);
            let want = Hit {
                weapon: 3,
                ..shot(id, 2)
            };
            assert_eq!((hit, rnd.0), (want, roll(roll(seed).1).1), "id {id:#x}");
        }
    }
}
