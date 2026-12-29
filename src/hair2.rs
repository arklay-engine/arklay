//! RE 2's hair (`Kami_rot05`, `0x4B3FE0`): the parts past the skeleton that
//! swing as a body moves. `Op_PartsSort05` (`0x4B3E00`) swings Claire's
//! ponytail, a chain of four from her head, and `Op_PartsSort06` (`0x4B3F60`)
//! the one part that hangs from Sherry's waist while `fg_common`'s 0xFF is up.

use crate::anim::Mat4x3;
use crate::player2::{Matrix, NECK_JOINT, catan, mul_matrix, rot_matrix, rsin};

/// The first of the parts, just past the skeleton.
pub const FIRST_PART: usize = 15;

/// Which parts a body has that swing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hair {
    /// Claire's ponytail.
    Ponytail,
    /// Sherry's part 15.
    Waist,
}

/// One part's place on its parent and `Kami_rot05`'s numbers for it.
struct Part {
    /// `Pos_x` to `Pos_z`.
    at: [i16; 3],
    /// The swing about `z` (`Free[0]`), then about `x` (`Free[1]`).
    swings: [Swing; 2],
}

/// How one of the two angles swings.
struct Swing {
    /// The point down the part that lags behind, and how far it falls.
    point: i16,
    fall: i16,
    /// The pull toward the way it hangs, what is left of the last swing's
    /// step (all but one part in `loss`), and the angle it hangs at.
    pull: i32,
    loss: i32,
    rest: i32,
}

const fn swing(point: i16, fall: i16, pull: i32, loss: i32, rest: i32) -> Swing {
    Swing {
        point,
        fall,
        pull,
        loss,
        rest,
    }
}

/// `Pl_init`'s places (and `Spl_in51`'s), and `Op_PartsSort05`'s numbers.
static PONYTAIL: [Part; 4] = [
    Part {
        at: [-40, -0x170, 0],
        swings: [swing(400, 100, 0x28, 2, 0), swing(400, 100, 0x18, 4, 0)],
    },
    Part {
        at: [-48, -32, 0],
        swings: [swing(0x15E, 0, 0x30, 4, 0x96), swing(0x96, 0, 0x18, 6, 0)],
    },
    Part {
        at: [-91, 97, 0],
        swings: [swing(300, 0, 0x30, 4, 0), swing(0x96, 0, 0x18, 6, 0)],
    },
    Part {
        at: [-1, 127, 0],
        swings: [swing(0xFA, 0, 0x30, 4, 0), swing(100, 0, 0x18, 6, 0)],
    },
];

/// `Pl_init`'s and `Spl_in45`'s place, and `Op_PartsSort06`'s numbers.
static WAIST: [Part; 1] = [Part {
    at: [8, -0x1AD, 0],
    swings: [swing(400, 100, 0x30, 4, 0), swing(0x32, 0, 0x30, 6, 0)],
}];

impl Hair {
    /// `Pl_before`'s for the player `id`; `waist` is `fg_common`'s 0xFF.
    pub fn of_player(id: u8, waist: bool) -> Option<Self> {
        match id {
            1 | 3 | 5 | 7 | 9 => Some(Self::Ponytail),
            0xF if waist => Some(Self::Waist),
            _ => None,
        }
    }

    /// `_Spl`'s call for the scene character `id` (the table at `0x53CB58`).
    pub fn of_character(id: u8, waist: bool) -> Option<Self> {
        match id {
            0x51..=0x5B if id & 1 == 1 => Some(Self::Ponytail),
            0x45 | 0x4F if waist => Some(Self::Waist),
            _ => None,
        }
    }

    fn parts(self) -> &'static [Part] {
        match self {
            Self::Ponytail => &PONYTAIL,
            Self::Waist => &WAIST,
        }
    }

    /// The skeleton's part the first one hangs from.
    pub fn parent(self) -> usize {
        match self {
            Self::Ponytail => NECK_JOINT,
            Self::Waist => 0,
        }
    }
}

/// Ada's pendant (`Pl_init`, `0x4D9940`, and `Spl_in41`, `0x4EFC70`): where
/// it hangs from her part 0. It doesn't swing.
const PENDANT: Matrix = Matrix {
    m: IDENTITY,
    t: [0x42, -0x28E, 0],
};

/// Ada's pendant as her part `part`, after those `joints` has. The ones between
/// hang nowhere: the model's spare hand, which isn't drawn.
pub(crate) fn hang_pendant(joints: &mut Vec<Mat4x3>, part: usize) {
    let Some(body) = joints.first().map(Matrix::of_drawn) else {
        return;
    };
    if joints.len() <= part {
        joints.resize(part, Mat4x3::default());
        joints.push(body.comp(&PENDANT).drawn());
    }
}

/// What a part keeps from one swing to the next.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Strand {
    /// `Cdir_x` to `Cdir_z`.
    turn: [i16; 3],
    /// `Free[0]` and `Free[1]`: the last step about `z` and about `x`.
    step: [i16; 2],
    /// `Workm`.
    world: Matrix,
}

/// A body's swinging parts, with none until the first swing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Strands {
    hair: Option<Hair>,
    parts: Vec<Strand>,
}

impl Strands {
    /// `Pl_init`: the parts stop, and the ponytail's lose the way they face,
    /// Sherry's its whole turn. Where they hang stays.
    pub fn init(&mut self) {
        for part in &mut self.parts {
            part.step = [0; 2];
            match self.hair {
                Some(Hair::Waist) => part.turn = [0; 3],
                _ => part.turn[1] = 0,
            }
        }
    }

    /// `Op_PartsSort05` or `Op_PartsSort06`: every part swings on the one
    /// before it, the first on `parent`, all of them turned to face `yaw`. A
    /// body without `hair` loses its parts, as `PartsWork_link` starts them
    /// again for another's model.
    pub(crate) fn swing(&mut self, hair: Option<Hair>, parent: Option<Matrix>, yaw: i16) {
        if self.hair != hair {
            self.hair = hair;
            self.parts = vec![Strand::default(); hair.map_or(0, |hair| hair.parts().len())];
        }
        let (Some(hair), Some(mut parent)) = (hair, parent) else {
            return;
        };
        for (strand, part) in self.parts.iter_mut().zip(hair.parts()) {
            strand.swing(part, &parent, yaw);
            parent = strand.world;
        }
    }

    /// The parts' places for the draw.
    pub fn worlds(&self) -> impl Iterator<Item = Mat4x3> + '_ {
        self.parts.iter().map(|part| part.world.drawn())
    }
}

const IDENTITY: [[i16; 3]; 3] = [[0x1000, 0, 0], [0, 0x1000, 0], [0, 0, 0x1000]];

/// `ApplyMatrix`.
fn apply_matrix(m: &[[i16; 3]; 3], v: [i16; 3]) -> [i32; 3] {
    m.map(|row| {
        let sum: i32 = (0..3).map(|k| i32::from(row[k]) * i32::from(v[k])).sum();
        sum >> 12
    })
}

/// `RotMatrixY` and `RotMatrixZ`: `m` turned.
fn turn_y(angle: i16, m: &[[i16; 3]; 3]) -> [[i16; 3]; 3] {
    mul_matrix(&rot_matrix([0, angle, 0]), m)
}

fn turn_z(angle: i16, m: &[[i16; 3]; 3]) -> [[i16; 3]; 3] {
    mul_matrix(&rot_matrix([0, 0, angle]), m)
}

/// `RotMatrixYXZ`, then `RotMatrixY`: a part's turn, facing `yaw`.
fn hang(x: i16, z: i16, yaw: i16) -> [[i16; 3]; 3] {
    let tilted = mul_matrix(&rot_matrix([x, 0, 0]), &turn_z(z, &IDENTITY));
    turn_y(yaw, &tilted)
}

/// An `SVECTOR` whose `vx` and `vy` the original shifts as one dword, so that
/// `vx`'s top bits come into `vy`.
fn shifted([x, y, z]: [i16; 3], by: u32) -> [i16; 3] {
    [x << by, (y << by) | (x as u16 >> (16 - by)) as i16, z << by]
}

/// `W_rot` (`0x4B4400`) and `W_rot_x` (`0x4B4440`): the way from a point
/// `across` and `down` to where it hangs, about `z` and about `x`.
fn way_z(across: i16, down: i16) -> i32 {
    let up = -i32::from(down);
    if up == 0 {
        return if across < 0 { 0xC00 } else { 0x1400 };
    }
    catan((i32::from(across) << 12) / up) + if up < 0 { 0x800 } else { 0 }
}

fn way_x(across: i16, down: i16) -> i32 {
    let up = -i32::from(down);
    if up == 0 {
        return if across < 0 { 0x400 } else { 0xC00 };
    }
    let way = catan((i32::from(across) << 12) / up);
    if up < 0 { -way } else { way }
}

impl Swing {
    /// The next step from the last, for a part that hangs at `way`.
    fn step(&self, last: i16, way: i16) -> i16 {
        let pull = (rsin(i32::from(way) - self.rest) * self.pull) >> 12;
        let step = (i32::from(last) - i32::from(last) / self.loss - pull) & 0xFFF;
        (if step & 0x800 != 0 {
            step - 0x1000
        } else {
            step
        }) as i16
    }
}

impl Strand {
    /// `Kami_rot05` on one part, under `parent`.
    fn swing(&mut self, part: &Part, parent: &Matrix, yaw: i16) {
        let [z, x] = [
            self.step[0].wrapping_add(self.turn[2]),
            self.step[1].wrapping_add(self.turn[0]),
        ];
        // Where the part's two points would be had it swung on from its last
        // place, and fallen.
        let on = hang(x, z, self.turn[1]);
        let points = [0, 1].map(|axis| {
            let swing = &part.swings[axis];
            let [px, py, pz] = apply_matrix(&on, [0, swing.point, 0]);
            let [tx, ty, tz] = self.world.t;
            [
                px.wrapping_add(tx),
                py.wrapping_add(i32::from(swing.fall)).wrapping_add(ty),
                pz.wrapping_add(tz),
            ]
        });
        let at = apply_matrix(&parent.m, shifted(part.at, 4));
        self.world.t = std::array::from_fn(|axis| (at[axis] >> 4).wrapping_add(parent.t[axis]));
        // The way from each to where the part hangs now is where it points.
        let from = |point: [i32; 3]| {
            let by = |axis: usize| (self.world.t[axis] as i16).wrapping_sub(point[axis] as i16);
            shifted([by(0), by(1), by(2)], 2)
        };
        let level = turn_y(self.turn[1].wrapping_neg(), &IDENTITY);
        let [across, down, _] = apply_matrix(&level, from(points[0]));
        let way = way_z(across as i16, down as i16) as i16;
        let level = turn_z(z.wrapping_neg(), &level);
        let [_, down, across] = apply_matrix(&level, from(points[1]));
        let lean = way_x(across.wrapping_neg() as i16, down as i16) as i16;
        self.step = [
            part.swings[0].step(self.step[0], way),
            part.swings[1].step(self.step[1], lean),
        ];
        self.turn = [lean, yaw, way];
        self.world.m = hang(lean, way, yaw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A part's `Cdir`, `Free[0]` and `Free[1]`, and `Workm`'s place.
    type Seen = ([i16; 3], [i16; 2], [i32; 3]);

    /// Tick `k` of a body that walks, turns and nods, and stops turning.
    fn parent(k: i32) -> (Matrix, i16) {
        let at = [1000 + k * 90, -2600 - (k % 7) * 15, -3000 + k * k * 4];
        let m = rot_matrix([(k * 12 % 200) as i16, 0, 0]);
        let yaw = if k < 20 { 300 + k as i16 * 70 } else { -900 };
        (Matrix { m, t: at }, yaw)
    }

    fn check(hair: Hair, seen: &[(i32, &[Seen])], last: [[i16; 3]; 3]) {
        let mut strands = Strands::default();
        for k in 0..40 {
            let (parent, yaw) = parent(k);
            strands.swing(Some(hair), Some(parent), yaw);
            let Some((_, expected)) = seen.iter().find(|(tick, _)| *tick == k) else {
                continue;
            };
            let parts: Vec<Seen> = strands
                .parts
                .iter()
                .map(|part| (part.turn, part.step, part.world.t))
                .collect();
            assert_eq!(parts, *expected, "tick {k}");
        }
        assert_eq!(strands.parts.last().unwrap().world.m, last);
    }

    /// The pendant goes with part 0, turned as it is, and takes the place it
    /// has in the model.
    #[test]
    fn the_pendant_hangs_from_the_body() {
        let body = Matrix {
            m: rot_matrix([0, 0x400, 0]),
            t: [100, 200, 300],
        };
        let mut joints = vec![body.drawn(); FIRST_PART];
        hang_pendant(&mut joints, FIRST_PART + 1);
        assert_eq!(joints.len(), FIRST_PART + 2);
        let hung = Matrix::of_drawn(&joints[FIRST_PART + 1]);
        assert_eq!(hung, body.comp(&PENDANT));
        assert_eq!(hung.m, body.m);
        assert_eq!(hung.t, [100, 200 - 0x28E, 300 - 0x42]);
        hang_pendant(&mut joints, FIRST_PART + 1);
        assert_eq!(joints.len(), FIRST_PART + 2);
        hang_pendant(&mut Vec::new(), FIRST_PART);
    }

    /// What the executable's own `Op_PartsSort05` leaves in Claire's parts,
    /// run on the same ticks.
    #[test]
    fn the_ponytail_swings_as_the_originals() {
        check(
            Hair::Ponytail,
            &[
                (
                    0,
                    &[
                        ([465, 300, 176], [-10, -15], [960, -2968, -3000]),
                        ([497, 300, 173], [-1, -16], [913, -3001, -3009]),
                        ([492, 300, 163], [-11, -16], [832, -2950, -2915]),
                        ([497, 300, 172], [-12, -16], [840, -2860, -2825]),
                    ],
                ),
                (
                    7,
                    &[
                        ([-373, 790, 159], [-21, 22], [1590, -2965, -2852]),
                        ([-819, 790, 825], [-107, 63], [1597, -3001, -2808]),
                        ([-871, 790, 861], [-127, 64], [1605, -3019, -2676]),
                        ([-996, 790, 742], [-112, 61], [1533, -3012, -2571]),
                    ],
                ),
                (
                    21,
                    &[
                        ([248, -900, -186], [41, -4], [2850, -2966, -1266]),
                        ([864, -900, -319], [145, 10], [2845, -2982, -1321]),
                        ([-67, -900, -630], [142, 30], [2715, -2951, -1331]),
                        ([-178, -900, -989], [102, 41], [2742, -2878, -1230]),
                    ],
                ),
                (
                    39,
                    &[
                        ([39, -900, 712], [-71, -7], [4470, -3026, 3045]),
                        ([57, -900, 815], [-164, -17], [4474, -3083, 3049]),
                        ([56, -900, 828], [-181, -17], [4455, -3139, 2928]),
                        ([58, -900, 860], [-183, -17], [4428, -3103, 2808]),
                    ],
                ),
            ],
            [[-153, -838, -4007], [3951, 1016, -364], [1068, -3879, 770]],
        );
    }

    /// The same of `Op_PartsSort06`.
    #[test]
    fn the_waists_part_swings_as_the_originals() {
        check(
            Hair::Waist,
            &[
                (0, &[([503, 300, 181], [-13, -33], [1008, -3029, -3000])]),
                (7, &[([-781, 790, 390], [-81, 158], [1638, -3026, -2860])]),
                (21, &[([384, -900, -84], [102, 5], [2898, -3028, -1271])]),
                (39, &[([85, -900, 610], [-155, -49], [4518, -3087, 3039])]),
            ],
            [[37, -934, -3988], [3268, 2409, -533], [2467, -3178, 767]],
        );
    }

    /// `Pl_init` stops the parts where they hang.
    #[test]
    fn an_init_stops_the_swing() {
        let mut strands = Strands::default();
        for k in 0..10 {
            let (parent, yaw) = parent(k);
            strands.swing(Some(Hair::Ponytail), Some(parent), yaw);
        }
        let before = strands.clone();
        strands.init();
        for (now, was) in strands.parts.iter().zip(&before.parts) {
            assert_eq!(now.step, [0; 2]);
            assert_eq!(now.turn, [was.turn[0], 0, was.turn[2]]);
            assert_eq!(now.world, was.world);
        }
        let mut strands = Strands::default();
        let (body, yaw) = parent(3);
        strands.swing(Some(Hair::Waist), Some(body), yaw);
        let was = strands.parts[0];
        strands.init();
        let now = strands.parts[0];
        assert_eq!((now.step, now.turn), ([0; 2], [0; 3]));
        assert_eq!(now.world, was.world);
    }

    /// The draw has a part lean the way the swing did: a joint turned the same
    /// way composes a place down it where the swing's own matrix puts it.
    #[test]
    fn the_draw_leans_as_the_swing_does() {
        let mut strands = Strands::default();
        for k in 0..8 {
            let (parent, yaw) = parent(k);
            strands.swing(Some(Hair::Ponytail), Some(parent), yaw);
        }
        let world = strands.parts[3].world;
        let down = |t| crate::anim::Mat4x3 {
            r: crate::anim::IDENTITY_MATRIX,
            t,
        };
        let drawn = strands.worlds().last().unwrap();
        let tip = crate::anim::compose(&drawn, &down([0, 300, 0])).t;
        let swung = apply_matrix(&world.m, [0, 300, 0]);
        for axis in 0..3 {
            let expected = world.t[axis] + swung[axis];
            assert!((tip[axis] - expected).abs() <= 1, "{tip:?} {swung:?}");
        }
        assert!(swung[0].abs().max(swung[2].abs()) > 100, "it leans");
    }

    /// Without hair there are no parts, and hair that comes back starts anew.
    #[test]
    fn a_body_without_hair_has_no_parts() {
        let mut strands = Strands::default();
        let (body, yaw) = parent(3);
        strands.swing(Some(Hair::Waist), Some(body), yaw);
        assert_eq!(strands.worlds().count(), 1);
        strands.swing(None, Some(body), yaw);
        assert_eq!(strands.worlds().count(), 0);
        strands.swing(Some(Hair::Ponytail), Some(body), yaw);
        let mut anew = Strands::default();
        anew.swing(Some(Hair::Ponytail), Some(body), yaw);
        assert_eq!(strands, anew);
    }

    /// Claire's bodies have the ponytail; Sherry's part hangs only with the
    /// flag.
    #[test]
    fn who_has_hair_that_swings() {
        for id in 0..0x60 {
            let ponytail = matches!(id, 0x51 | 0x53 | 0x55 | 0x57 | 0x59 | 0x5B);
            let waist = matches!(id, 0x45 | 0x4F);
            let of = |on| Hair::of_character(id, on);
            assert_eq!(of(false), ponytail.then_some(Hair::Ponytail), "{id:#x}");
            assert_eq!(of(true) == Some(Hair::Waist), waist, "{id:#x}");
        }
        for id in 0..0x10 {
            let ponytail = id < 10 && id % 2 == 1;
            let of = |on| Hair::of_player(id, on);
            assert_eq!(of(false), ponytail.then_some(Hair::Ponytail), "{id}");
            assert_eq!(of(true) == Some(Hair::Waist), id == 0xF, "{id}");
        }
    }
}
