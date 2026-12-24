//! The part of a held weapon that RE 2 hangs on the player's hand by itself
//! (`Plw_init_tbl`, `0x53A2B8`): the grenade launcher's barrel, which swings
//! open after a shot (`G_rot`), and the gatling gun's, which spin (`Gat_rot`).
//! Both turn in `Player_move`, after the bolts and before `Mag_down`.

use crate::player2::{Matrix, rot_matrix};

/// `Type & 0xFFF` of the grenade launcher with each of its rounds.
const LAUNCHER: std::ops::RangeInclusive<u8> = 9..=0xB;
/// The gatling gun's.
const GATLING: u8 = 0x12;
/// `0x4D3050`: the launcher's barrel on the hand.
const LAUNCHER_PLACE: [i32; 3] = [0x40, 0x3C0, 0];
/// `0x4D3330`: the gatling gun's, in Leon's hand and in a woman's.
const GATLING_PLACE: [i32; 3] = [-0xC5, 0x18B, -1];
const GATLING_PLACE_HERS: [i32; 3] = [-0xD6, 0x188, 0];
/// `WORD_0053a438`: how far the launcher's barrel hangs open, tick by tick,
/// after which it rests at 0.
const OPEN: [i16; 19] = [
    0, 67, 134, 201, 268, 268, 268, 268, 268, 268, 268, 268, 268, 268, 268, 201, 134, 67, 0,
];
/// `Gat_rot`'s: what the spin gains on a tick that drives it, up to its
/// fastest, and what it loses on another.
const SPIN_UP: i16 = 0x20;
const SPIN_FULL: i16 = 0x200;
const SPIN_DOWN: i16 = 8;

/// The barrel in the hand of the character `id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Barrel {
    id: u8,
    weapon: u8,
    /// `M`: where it hangs on the hand, and how it is turned there.
    local: Matrix,
    /// The launcher's `+0x7a`, where in [`OPEN`] it is; none once it rests
    /// (`+0x86` 0xFF).
    opening: Option<usize>,
    /// The gatling gun's `+0x6a`, `+0x86` and `+0x7a`: its angle, its speed
    /// and whether this tick's move drives it.
    angle: i16,
    speed: i16,
    driven: bool,
}

impl Barrel {
    /// `Plw_init_tbl`'s set-up as `id` takes up `weapon`; none for a weapon
    /// that has no such part.
    pub(crate) fn of(id: u8, weapon: u8) -> Option<Self> {
        let place = if LAUNCHER.contains(&weapon) {
            LAUNCHER_PLACE
        } else if weapon != GATLING {
            return None;
        } else if id & 1 != 0 && id < 10 || id == 0xE {
            GATLING_PLACE_HERS
        } else {
            GATLING_PLACE
        };
        Some(Self {
            id,
            weapon,
            local: Matrix {
                m: rot_matrix([0; 3]),
                t: place,
            },
            opening: None,
            angle: 0,
            speed: 0,
            driven: false,
        })
    }

    /// The barrel of what is held: `held`, or a new one once `id` or `weapon`
    /// is another (`Pl_weapon_ch`).
    pub(crate) fn held(held: Option<Self>, id: u8, weapon: u8) -> Option<Self> {
        held.filter(|barrel| (barrel.id, barrel.weapon) == (id, weapon))
            .or_else(|| Self::of(id, weapon))
    }

    /// `FUN_004d4820`: the launcher breaks open to throw out its case.
    pub(crate) fn open(&mut self) {
        self.opening = Some(0);
    }

    /// `FUN_004d48d0`: the gatling gun is driven this tick.
    pub(crate) fn drive(&mut self) {
        self.driven = true;
    }

    /// `G_rot` or `Gat_rot`: one tick.
    pub(crate) fn turn(&mut self) {
        if self.weapon == GATLING {
            self.speed = if std::mem::take(&mut self.driven) {
                (self.speed + SPIN_UP).min(SPIN_FULL)
            } else {
                (self.speed - SPIN_DOWN).max(0)
            };
            self.angle = self.angle.wrapping_add(self.speed);
            self.local.m = rot_matrix([0, self.angle, 0]);
        } else if let Some(step) = self.opening {
            // The table's end only stops it: the last turn, 0, stays.
            let angle = OPEN.get(step).copied();
            self.opening = angle.map(|_| step + 1);
            if let Some(angle) = angle {
                self.local.m = rot_matrix([0, 0, angle]);
            }
        }
    }

    /// Whether it has been set going since it last turned.
    #[cfg(test)]
    pub(crate) fn is_set_going(&self) -> bool {
        self.driven || self.opening == Some(0)
    }

    /// It once it has been set going and has turned `ticks` times.
    #[cfg(test)]
    pub(crate) fn going(mut self, ticks: usize) -> Self {
        for tick in 0..ticks {
            if self.weapon == GATLING {
                self.drive();
            } else if tick == 0 {
                self.open();
            }
            self.turn();
        }
        self
    }

    /// `Workm`, on the hand as it is drawn.
    pub(crate) fn world(&self, hand: &Matrix) -> Matrix {
        hand.comp(&self.local)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turns(barrel: &mut Barrel, ticks: usize) -> Vec<[[i16; 3]; 3]> {
        let mut turn = || {
            barrel.turn();
            barrel.local.m
        };
        (0..ticks).map(|_| turn()).collect()
    }

    /// `G_rot`: open over four ticks, held for eleven and closed over four;
    /// a second shot starts it again.
    #[test]
    fn the_launchers_barrel_swings_open_and_closes_again() {
        let mut barrel = Barrel::of(1, 9).unwrap();
        let rest = rot_matrix([0; 3]);
        assert_eq!(turns(&mut barrel, 2), [rest; 2]);
        for _ in 0..2 {
            barrel.open();
            let swing = turns(&mut barrel, 22);
            let open = |angle| rot_matrix([0, 0, angle]);
            assert_eq!(swing[..5], [0, 67, 134, 201, 268].map(open));
            assert!(swing[4..15].iter().all(|&m| m == open(268)));
            assert_eq!(swing[15..19], [201, 134, 67, 0].map(open));
            assert!(swing[19..].iter().all(|&m| m == rest));
        }
        assert_eq!(barrel.opening, None);
    }

    /// `Gat_rot`: 0x20 more a tick up to 0x200 while it is driven, 8 less a
    /// tick to a stop after, wherever it then points.
    #[test]
    fn the_gatling_guns_barrels_spin_up_and_run_down() {
        let mut barrel = Barrel::of(0, 0x12).unwrap();
        for tick in 1..=20 {
            barrel.drive();
            barrel.turn();
            assert_eq!(barrel.speed, (tick * 0x20).min(0x200));
        }
        let angle = barrel.angle;
        assert_eq!(barrel.local.m, rot_matrix([0, angle, 0]));
        barrel.turn();
        assert_eq!((barrel.speed, barrel.angle), (0x1F8, angle + 0x1F8));
        turns(&mut barrel, 70);
        assert_eq!(barrel.speed, 0);
        let stopped = barrel.local;
        barrel.turn();
        assert_eq!(barrel.local, stopped);
        assert_ne!(stopped.m, rot_matrix([0; 3]));
    }

    /// `Pl_weapon_ch`: another weapon or another character sets the part up
    /// again; the same one keeps its turn.
    #[test]
    fn a_barrel_is_the_weapons_and_the_characters() {
        assert_eq!(Barrel::of(1, 9).unwrap().local.t, [0x40, 0x3C0, 0]);
        assert_eq!(Barrel::of(0, 0x12).unwrap().local.t, [-0xC5, 0x18B, -1]);
        for her in [1, 9, 0xE] {
            let barrel = Barrel::of(her, 0x12).unwrap();
            assert_eq!(barrel.local.t, [-0xD6, 0x188, 0], "{her:#x}");
        }
        for him in [0, 0xA, 0xB, 0xD] {
            let barrel = Barrel::of(him, 0x12).unwrap();
            assert_eq!(barrel.local.t, [-0xC5, 0x18B, -1], "{him:#x}");
        }
        for weapon in (0..9).chain(0xC..0x12).chain([0x13]) {
            assert_eq!(Barrel::of(1, weapon), None, "{weapon:#x}");
        }
        let mut spun = Barrel::of(0, 0x12).unwrap();
        spun.drive();
        spun.turn();
        assert_eq!(
            Barrel::held(Some(spun.clone()), 0, 0x12),
            Some(spun.clone())
        );
        assert_eq!(
            Barrel::held(Some(spun.clone()), 1, 0x12),
            Barrel::of(1, 0x12)
        );
        assert_eq!(Barrel::held(Some(spun.clone()), 1, 0xA), Barrel::of(1, 0xA));
        assert_eq!(Barrel::held(Some(spun), 0, 2), None);
        assert_eq!(Barrel::held(None, 1, 9), Barrel::of(1, 9));
    }

    /// `CompM`: it goes where the hand goes, and turns with it.
    #[test]
    fn a_barrel_hangs_on_the_hand() {
        let hand = Matrix {
            m: rot_matrix([0, 0, 0x400]),
            t: [1000, -1200, 500],
        };
        let barrel = Barrel::of(1, 9).unwrap();
        let world = barrel.world(&hand);
        assert_eq!(world.t, [1000 - 0x3C0, -1200 + 0x40, 500]);
        assert_eq!(world.m, hand.m);
    }
}
