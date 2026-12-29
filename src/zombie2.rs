//! RE2's zombies: `Em_Zombie`, which runs ids 0x10 to 0x1F in the enemy slots.
//!
//! Their behaviour (`Em10_Init`, `Em10_Move`, `Em10_Damage`, `Em10_Die`) is the
//! script `lib/zombie.lua`, behind a thin `enemy/{id:02x}/enemy.lua` for each id.
//! This is what the scripts stand on: the routing and sight of `Root_ck`, the
//! pushes and walls at the end of a tick, and the parts that come off the body.

use crate::anim::Mat4x3;
use crate::model::{DrawSize, Tmd};
use crate::objects::SuperParent;
use crate::player2::{self, Bank, Mover, Tick, Work, direction_ck, goto};
use crate::scd2::host::Character;
use crate::state::{Guide, ScaRect};

/// `Rnd`, the stream everything random in the game shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rnd(pub u16);

/// The low word of what `Player_set` seeds it with: at a new game, and at a door
/// only when the player's model changes.
pub const RND_SEED: u16 = 0x6CA4;

impl Default for Rnd {
    fn default() -> Self {
        Self(RND_SEED)
    }
}

impl Rnd {
    pub fn draw(&mut self) -> u8 {
        let high = ((u32::from(self.0) * 2) >> 8) as u8;
        let low = (self.0 as u8).wrapping_add(high);
        self.0 = u16::from(high) << 8 | u16::from(low);
        low
    }
}

/// The colour `Em10_Scenario` gives the shadow under a body.
pub const POOL_COLOR: u32 = 0x00BF_BF10;
/// `Type`'s bits.
const TYPE_STRAIGHT: u16 = 0x1000;
pub const TYPE_HELD: u16 = 0x4000;
/// `Be_flg`'s bits: it's hit low, it's hit high.
pub const BE_LOW: u32 = 0x400_0000;
pub const BE_HIGH: u32 = 0x800_0000;
pub const BE_NO_SCA: u32 = 8;
/// `Sca_ck_em` pushed the body along z.
const BE_PUSHED_Z: u32 = 0x4000;
/// `Be_flg`'s bit on both bodies of a grab.
pub const BE_HOLDING: u32 = 0x1000;
/// `At_em_no` when nothing's touching, and the player's number.
pub const NO_BODY: u8 = 0xFF;
pub const PLAYER_BODY: u8 = 0xFE;

/// Whether a body's slot is one of `enemy_work`'s, the part of `player_work`
/// after the player and `splayer_work`.
fn in_enemy_work(slot: u8) -> bool {
    usize::from(slot) < crate::scd2::host::SPLAYER_SLOT
}
/// The word at `+0x21a`.
const FLAG_LEGS_WALK: u16 = 1;
const FLAG_DOWN: u16 = 2;
const FLAG_THROWN: u16 = 8;
const FLAG_NECK_STILL: u16 = 0x200;
/// Claire's stomp has kicked the crawler's head off (`FUN_00453510`), and
/// `FUN_0045b870` sends it flying on the next move.
const FLAG_HEAD_LEFT: u16 = 0x80;
/// `FUN_0045b870`'s head is in the air.
const FLAG_HEAD_FLYING: u16 = 0x100;
/// The head, `pSin_parts_ptr[8]`.
const HEAD_PART: u8 = 8;
/// `Status_flg`'s bit: `Root_ck`'s line to the player is clear.
pub(crate) const STATUS_IN_SIGHT: u16 = 0x800;
/// `Now_seq`'s bit.
const SEQ_SOUND: u32 = 0x800_0000;

pub mod licker;
mod script;
pub mod surface;

/// A collision body, `AT_DATA`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Atd {
    pub ofs_x: i16,
    pub ofs_y: i16,
    pub at_w: u16,
    pub at_h: u16,
    pub w: u16,
    /// `X`, `Y` and `Z`, which `Oba_set_ofs` leaves.
    pub at: [i32; 3],
}

/// What another body shows `Oba_ck_hit`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Oba {
    pub slot: u8,
    pub be_flg: u32,
    pub atd: Atd,
    pub pos: [i32; 3],
}

/// `Oba_ck_only` (`0x4CC4C0`): whether the box `atd` of a body, put where it
/// would go, meets `other`'s.
pub fn oba_ck_only(other: &Oba, be_flg: u32, atd: &Atd) -> bool {
    if (be_flg | other.be_flg) & 2 != 0 || be_flg & other.be_flg & 0x1000 != 0 {
        return false;
    }
    let reach = i32::from(atd.at_w) + i32::from(other.atd.at_w);
    let (dx, dz) = (other.atd.at[0] - atd.at[0], other.atd.at[2] - atd.at[2]);
    if ((dx + reach) as u32) > (reach * 2) as u32 || ((dz + reach) as u32) > (reach * 2) as u32 {
        return false;
    }
    let height = i32::from(atd.at_h) + i32::from(other.atd.at_h);
    let dy = other.atd.at[1] - atd.at[1];
    reach > square_root0(dz * dz + dx * dx) && -height < dy && dy < height
}

/// `Oba_ck_hit`: the push out of `other`.
///
/// `old` is the body's place before this tick. A body that comes down onto
/// another, from clear of its height, goes through to the far side of it.
pub fn oba_hit(
    other: &Oba,
    be_flg: u32,
    atd: &mut Atd,
    pos: &mut [i32; 3],
    old: Option<[i32; 3]>,
) -> bool {
    if (be_flg | other.be_flg) & 2 != 0 || be_flg & other.be_flg & 0x1000 != 0 || be_flg & 4 != 0 {
        return false;
    }
    let reach = i32::from(atd.at_w) + i32::from(other.atd.at_w);
    let (dx, dz) = (atd.at[0] - other.atd.at[0], atd.at[2] - other.atd.at[2]);
    if ((dx + reach) as u32) > (reach * 2) as u32 || ((dz + reach) as u32) > (reach * 2) as u32 {
        return false;
    }
    let distance = square_root0(dz * dz + dx * dx);
    let over = reach - distance;
    if over <= 0 {
        return false;
    }
    let height = i32::from(atd.at_h) + i32::from(other.atd.at_h);
    let dy = atd.at[1] - other.atd.at[1];
    if dy <= -height || dy >= height {
        return false;
    }
    let mut push_x = (dx * over) / (distance + 1);
    let mut push_z = (dz * over) / (distance + 1);
    if let Some(old) = old {
        let was = i32::from(atd.ofs_y) + old[1] - other.atd.at[1];
        if was <= -height || was >= height {
            let through = i32::from(other.atd.at_w) * 2;
            let crossed =
                |old: i32, now: i32, at: i32| (old < at && at < now) || (at < old && now < at);
            let beyond = |push: i32| {
                if push >= 0 {
                    push - through
                } else {
                    push + through
                }
            };
            if crossed(old[0], pos[0], other.pos[0]) {
                push_x = beyond(push_x);
            }
            if crossed(old[2], pos[2], other.pos[2]) {
                push_z = beyond(push_z);
            }
        }
    }
    if other.be_flg & 0x10_0000 != 0 {
        if push_x.abs() > 100 {
            if push_x < 0 {
                push_x = -100;
            } else {
                push_z = 100;
            }
        }
        if push_z.abs() > 100 {
            push_z = if push_z < 0 { -100 } else { 100 };
        }
    }
    pos[0] += push_x;
    pos[2] += push_z;
    atd.at[0] += push_x;
    atd.at[2] += push_z;
    true
}

fn square_root0(value: i32) -> i32 {
    crate::sca::square_root0(value)
}

/// A part of [`Zombie::own_hung`]: the part, the one it hangs on, and its
/// place and its turn there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OwnHung {
    pub part: u8,
    pub on: u8,
    pub at: [i32; 3],
    pub turn: [i16; 3],
}

impl OwnHung {
    /// Its `M`.
    fn local(&self) -> player2::Matrix {
        player2::Matrix {
            m: player2::rot_matrix(self.turn),
            t: self.at,
        }
    }
}

/// A part with `Be_flg`'s `0x40` and nothing else of `ko_joint_trans2`'s:
/// its `Workm` is no longer composed from the skeleton, and stays what its
/// owner's move writes there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoosePart {
    pub part: u8,
    pub(crate) matrix: player2::Matrix,
    /// `+0x68`: the angles `matrix` is `RotMatrix` of, once the owner turns it.
    angles: [i16; 3],
}

/// Part 0's turn and height on a frame of the torn legs' clip.
#[derive(Debug, Clone, Copy, Default)]
struct LegsChest {
    rotation: [i16; 3],
    height: i32,
}

/// The legs of a body torn in two, which `FUN_0045b330` has walk on without
/// it: a few steps, a stumble, and then a kick now and again where they fell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TornLegs {
    /// `+0x219`.
    state: u8,
    /// `J_seq_hokan`'s clip, frame and blend: `+0x21c`, `+0x21d`, `+0x21e`.
    clip: u8,
    frame: u8,
    hokan: u8,
    /// `+0x21f`: how many ticks the state has left.
    left: u8,
    /// `+0x220`: which way they walk.
    facing: u16,
    /// Their shadow as the move's `MulKage` left it: its `Pos_y`, or none with
    /// the body's `Be_flg` 0x400. The move stops short of it on some ticks.
    shadow: Option<i32>,
}

/// A part off the body. `Joint_trans2` gives it to `Parts_down` every tick: it
/// takes its children with it, turns to lie flat, and bleeds where it lands. It
/// isn't drawn after its second landing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThrownPart {
    pub part: u8,
    /// `Workm`, no longer following the skeleton.
    pub(crate) matrix: player2::Matrix,
    velocity: [i16; 3],
    gravity: i16,
    /// `Timer3`.
    bounces: u8,
    /// The rotation it turns to, and `Hokan_flg`: how far it has to go.
    rest: [[i16; 3]; 3],
    turning: i8,
    /// `Be_flg`'s `0x4A`: it goes to `Parts_bomb` instead.
    blown: Option<BlownPart>,
    /// `Be_flg`'s `0x10`, which `Parts_ryu` leaves on a part it drops: it
    /// has gone at its first landing.
    melted: bool,
    /// The parts under it, which `ko_joint_trans2` turns off when it has gone.
    pub(crate) below: Vec<u8>,
}

/// A part `Parts_ryu` has (`Be_flg`'s 0x10, the acid rounds'): it runs down
/// for as many draws as `+0x9e`'s low 15 bits count, then falls where it is
/// if its `0x8000` is up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeltingPart {
    pub part: u8,
    /// `+0x9e & 0x7fff`: the draws left.
    left: u16,
    /// `+0x9e`'s `0x8000` is clear: it stays on the body, as far down as it ran.
    stays: bool,
    /// The parts under it, which go with it when it falls.
    below: Vec<u8>,
}

/// How far a part with `Be_flg`'s 0x10 has run down, which `Ryu_Parts_SortGT`
/// draws it by for as long as it is there, its fall included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RunningPart {
    part: u8,
    /// `+0x98`, and what this tick's draw had of it: `Parts_ryu` adds the
    /// step after the part is drawn.
    run: i16,
    drawn: i16,
    /// `+0x9c`: what it runs in a draw.
    step: i8,
}

/// What `Parts_bomb` reads: `FUN_00461f40`'s fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BlownPart {
    /// `+0x98`.
    dir: u16,
    /// `+0x9c`, which `+0xa4` takes down to nothing.
    speed: i16,
    /// `+0xa4`'s fall in the speed a tick.
    slowing: i16,
    /// `+0xa0`'s low 15 bits, and its top one: it bursts six times as wide.
    count: u16,
    wide: bool,
    /// The counts it was drawn at in the cut's view, a bit for each.
    pushes: u32,
}

/// A part as this tick's draw had it, where that isn't as the tick leaves it:
/// `ko_joint_trans2` draws a part and only then has `Parts_bomb` move it, and
/// one that `Parts_down` or `Parts_bomb` ends this tick is drawn once more.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LastDraw {
    part: u8,
    matrix: player2::Matrix,
    burst: Option<Burst>,
    /// Its `Be_flg`'s `0x4000` and `0x8000`, which the draw went by, where
    /// the tick has put 0 in it since.
    unseen: bool,
    own_view: bool,
    /// And its `0x1000`: the room lights it from where it is.
    own_light: bool,
}

/// A part off a body in the room's mirror, which `Mirror_trans` draws after
/// `Parts_down` has moved it once more.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReflectedDraw {
    part: u8,
    /// Where the mirror has it, or `None` for one gone since the first draw.
    to: Option<player2::Matrix>,
}

/// What `Bomb_Parts_SortGT` has done to a blown part by this tick's draw.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Burst {
    /// The counts (`+0xa0`) it has pushed the part's triangles at, a bit for
    /// each: none in a tick that has the part out of the cut's view.
    pub pushes: u32,
    /// It goes by the second row of `0x52da48`.
    pub wide: bool,
}

/// What `Joint_trans2` knows of the body whose parts it draws.
#[derive(Debug, Clone, Copy, Default)]
pub struct DrawnBody {
    pub slot: u8,
    pub be_flg: u32,
    pub facing: u16,
    /// The body itself is out of the cut's view.
    pub out_of_view: bool,
    /// The cut's view, if it has one.
    pub view: Option<crate::state::Zone>,
}

impl DrawnBody {
    /// Whether `ko_joint_trans2` gets as far as drawing the part, whose
    /// `Workm` is at `at`: one with `Be_flg`'s `0x8000` goes by its own place.
    /// (`0x1000`, a part already falling, has it drawn wherever the body is,
    /// but no script blows one of those.)
    fn shows(&self, work: &player2::Work, part: u8, at: [i32; 3]) -> bool {
        let bit = 1 << part;
        if work.unseen_parts & bit != 0 {
            false
        } else if work.own_view_parts & bit != 0 {
            self.view
                .is_none_or(|view| view.contains_signed(at[0], at[2]))
        } else {
            !self.out_of_view
        }
    }
}

/// `FUN_0045bd20`'s arm: the player has pulled it off the zombie that was on
/// them. It stays in their hands, shaking and bleeding, until it's thrown down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PulledArm {
    part: u8,
    /// `+0x23d`: which of the arms, and whether it was pulled from behind.
    behind: bool,
    /// `+0x23b`.
    left: u8,
    /// `+0x23c`'s 3: it goes next.
    done: bool,
    /// `Workm`, and the hand's `Workm` as the pull found it.
    world: player2::Matrix,
    hand: player2::Matrix,
    /// The two parts below the arm's `M`, once the clip has let them go;
    /// until then `+0x23c` is still 1.
    below: Option<(player2::Matrix, player2::Matrix)>,
    /// `M` under the player's first part, and where the hand is kept there.
    local: player2::Matrix,
    hold: [i32; 3],
    /// Its `Be_flg` has 0x1062 from elsewhere (`FUN_00458d40`): `Parts_down`
    /// has its `Workm`, and the hands' `M` places it no more.
    torn: bool,
}

impl PulledArm {
    /// `FUN_0045bd20`'s tick in the hands: `M` takes the hand back to where
    /// it's kept and turns about z by `shake`. `Workm` isn't touched: the
    /// draw composes it ([`Zombie::compose_pulled`]).
    fn shake(&mut self, hand: &player2::Matrix, shake: i16) {
        for axis in 0..3 {
            self.local.t[axis] += self.hold[axis] - hand.t[axis];
        }
        self.local = self.local.turned([0, 0, shake]);
    }
}

/// `FUN_0045b870`'s head: off the body after Claire's stomp, it spins, falls
/// and bounces three times, bleeding and knocking (the zombie's sound 7) on
/// each, and is gone after the third.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KickedHead {
    /// The part's `Workm`, no longer following the skeleton (`Be_flg`'s
    /// `0x8040`).
    matrix: player2::Matrix,
    /// The part's `+0x38`.
    speed: [i16; 3],
    /// `+0x79`: the bounces left after the next.
    bounces: u8,
}

/// A part a script takes off a body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptThrow {
    Down(ScriptDrop),
    Bomb(ScriptBomb),
}

/// What `Sce_parts_bomb` asks of `Parts_bomb`: `+0x98`, `+0x9c`, `+0xa4`,
/// `+0x9a` and `+0x9e` of the part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptBomb {
    pub part: u8,
    pub dir: i16,
    pub speed: i16,
    /// What the speed gains a tick.
    pub gain: i16,
    pub up: i16,
    pub gravity: i16,
}

/// What `Sce_parts_down` asks of `Parts_down`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptDrop {
    pub part: u8,
    pub angle: i16,
    pub along: i16,
    pub up: i16,
    pub gravity: u8,
    pub rest: [i16; 3],
}

impl ThrownPart {
    /// The parts under it in the skeleton go with it.
    fn take_below(&mut self, children: &[Vec<u8>]) {
        let mut next = vec![usize::from(self.part)];
        while let Some(part) = next.pop() {
            for &child in children.get(part).into_iter().flatten() {
                self.below.push(child);
                next.push(usize::from(child));
            }
        }
    }

    fn new(
        part: u8,
        matrix: player2::Matrix,
        facing: u16,
        (along, up): (i16, i16),
        gravity: i16,
        rest: [i16; 3],
    ) -> Self {
        let (x, z) = player2::rotate(facing.wrapping_add(0x800), i32::from(along), 0);
        Self {
            part,
            matrix,
            velocity: [x as i16, up, z as i16],
            gravity,
            bounces: 3,
            rest: player2::rot_matrix(rest),
            turning: 0xF,
            blown: None,
            melted: false,
            below: Vec::new(),
        }
    }

    /// `FUN_00461f40`: on its way to `Parts_bomb`.
    fn blown(part: u8, matrix: player2::Matrix, dir: u16, speed: i16, up: i16) -> Self {
        Self {
            part,
            matrix,
            velocity: [0, up, 0],
            gravity: 10,
            bounces: 0,
            rest: player2::rot_matrix([0; 3]),
            turning: -1,
            blown: Some(BlownPart {
                dir,
                speed,
                slowing: 100,
                count: 0,
                wide: false,
                pushes: 0,
            }),
            melted: false,
            below: Vec::new(),
        }
    }

    /// `Sce_parts_bomb`'s, from its `Workm`.
    fn bombed(matrix: player2::Matrix, bomb: ScriptBomb) -> Self {
        let mut thrown = Self::blown(bomb.part, matrix, bomb.dir as u16, bomb.speed, bomb.up);
        thrown.gravity = bomb.gravity;
        if let Some(blown) = &mut thrown.blown {
            blown.slowing = bomb.gain.wrapping_neg();
        }
        thrown
    }

    /// Whether the parts under it go when it does. `Parts_bomb` clears all of
    /// its own `Be_flg`, so `ko_joint_trans2` doesn't see its `0x20`.
    pub fn takes_below(&self) -> bool {
        self.blown.is_none()
    }

    /// `Parts_bomb`, and whether it's still there. It draws no `Rnd`.
    fn blow(&mut self, mut blown: BlownPart) -> bool {
        let there = blown.count < 0x1D;
        if there {
            blown.count += 1;
        }
        self.velocity[1] = self.velocity[1].wrapping_add(self.gravity);
        self.matrix.t[1] += i32::from(self.velocity[1]);
        blown.speed = blown.speed.wrapping_sub(blown.slowing).max(0);
        let (x, z) = player2::rotate(blown.dir, i32::from(blown.speed), 0);
        self.matrix.t[0] += x;
        self.matrix.t[2] += z;
        self.blown = Some(blown);
        there
    }

    /// `Parts_down`, and whether it's still there. `slot` is the body's,
    /// whose part the bounce's blood is on, and `row` that blood's.
    pub fn fall(
        &mut self,
        slot: u8,
        row: u8,
        rnd: &mut Rnd,
        effects: &mut crate::esp2::Effects,
        sca: Option<&crate::state::Sca>,
        body: [i32; 2],
    ) -> bool {
        if let Some(blown) = self.blown {
            return self.blow(blown);
        }
        let before = self.matrix.t;
        let ground = sca.map_or(0, |sca| {
            crate::sca::ground_at(sca, before, 100, PARTS_MASK).height
        });
        let [x, y, z] = &mut self.matrix.t;
        *x += i32::from(self.velocity[0]);
        self.velocity[1] = self.velocity[1].wrapping_add(self.gravity);
        *y += i32::from(self.velocity[1]);
        *z += i32::from(self.velocity[2]);
        if ground < *y {
            self.bounces -= 1;
            *y = ground;
            self.velocity[0] >>= 2;
            self.velocity[2] >>= 2;
            self.velocity[1] = (-self.velocity[1]) >> 2;
            let dir = u16::from(rnd.draw()) << 4;
            // On the part's `Workm` (`Esp_call` with no vector), which it
            // follows as the part falls.
            let anchor = crate::esp2::Anchor {
                body: crate::esp2::Body::Enemy(slot),
                part: self.part,
            };
            effects.call_on_part(0, row, 2000, dir as i16, anchor, self.matrix, [0; 3]);
            if self.melted {
                self.bounces = 1;
            }
        }
        // The last landing still checks the walls and turns the part on to
        // its rest this tick.
        let landed = self.bounces == 1;
        // `Sca_ck_info` pushes nothing: it says whether a wall's record is
        // within 100 of the part (a box, or shapes 9 to 12), or for the
        // triangles, the diamond and the circle, whether `body` (the zombie's
        // `Atd[0]`) is, and the part comes back off it.
        if let Some(sca) = sca {
            let floor = (-self.matrix.t[1] / 1800).clamp(0, 31) as u8;
            let [x, _, z] = self.matrix.t;
            if crate::sca::info_flags_for(sca, PARTS_MASK, [x, z], body, 100, floor) != 0 {
                self.velocity[0] = -(self.velocity[0] >> 2);
                self.velocity[2] = -(self.velocity[2] >> 2);
            }
        }
        if self.turning >= 0 {
            let weight = 0x1000 - i32::from(self.turning) * 0x100;
            self.matrix.m = player2::blend_matrix(&self.matrix.m, &self.rest, weight);
            self.turning -= 1;
        }
        !landed
    }
}

/// What `Parts_down` looks for in the room's collision records.
const PARTS_MASK: u16 = 0x2000;

/// How many of the work's fields the script keeps for itself.
const VARS: usize = 160;
/// The dog, whose script is `enemy/20/enemy.lua`.
pub const DOG_ID: u8 = 0x20;
/// The crow, whose script is `enemy/21/enemy.lua`.
pub const CROW_ID: u8 = 0x21;
/// Mr. X, Tyrant 1, whose script is `enemy/2a/enemy.lua`.
pub const MRX_ID: u8 = 0x2A;
/// Where `Game_loop`'s `Joint_trans` left Mr. X's parts 12 and 15 between
/// ticks: x, y and z of each.
pub(crate) const MRX_HANDS: usize = 14;
/// Mr. X's `Neck_no` (`+0x1c1`).
const MRX_NECK: usize = 9;
/// `+0x230`, which `Em_20` counts up while the dog is stuck.
const DOG_STUCK: usize = 18;
/// `Ground`, which `Game_loop` finds under each body between ticks.
pub(crate) const DOG_GROUND: usize = 20;
/// Part 4's place, which `Game_loop`'s `Joint_trans2` left there between ticks.
pub(crate) const DOG_JAW: usize = 21;
/// The alligator, `Em_23`, whose script is `enemy/23/enemy.lua`.
pub const ALLIGATOR_ID: u8 = 0x23;
/// The part `Em_23`'s boxes follow (`pSuper`, `+0x4fc` of its parts).
const ALLIGATOR_HEAD: usize = 7;
/// A zombie's part under its chest, and that with the legs' three each, by bit.
const WAIST_PART: usize = 1;
pub(crate) const LOWER_PARTS: u32 = 0xFE;
/// `Em10_Init`'s first byte at `+0x218`, the clip the zombie walks by, and
/// `Ground` as `Em10Dm02` started (`+0x232`), both kept by its script.
const ZOMBIE_WALK: usize = 0;
const ZOMBIE_BLAST_GROUND: usize = 6;
/// `Kage_work_set`'s halves for the shadow under the legs that walk off.
pub const TORN_LEGS_SHADOW: (i32, i32) = (0x1F4, 0x2BC);
/// One of the room's objects as an enemy's script moves it.
#[derive(Debug, Clone, Copy, Default)]
pub struct RoomObject {
    /// `Pos` and `Cdir`, offsets on `parent`'s matrix.
    pub pos: [i32; 3],
    pub rotation: [i16; 3],
    /// `pSuper`.
    pub parent: SuperParent,
    /// `Workm`, as the last draw left it.
    pub(crate) work_m: player2::Matrix,
    /// `Parts.Be_flg`'s 8: it is blown up.
    pub blown_up: bool,
}

impl RoomObject {
    /// Off its parent, where the last draw left it. `Rot_add_matrix` takes its
    /// `Cdir` from `Workm`, and leaves that normalised for what is placed on
    /// it before the next draw.
    fn free(&mut self) {
        let (turned, cdir) = crate::game::objects2::rot_add_matrix(&self.work_m.m, [0; 3]);
        self.work_m.m = turned;
        self.pos = self.work_m.t;
        self.rotation = cdir;
        self.parent = SuperParent::World;
    }
}

/// `FUN_00468a10`'s `Atd[0]` to `Atd[2]`: `Ofs` and `At_w` (each `W` and
/// `At_d` the same, `At_h` 2000).
const ALLIGATOR_BOXES: [([i16; 3], u16); 3] = [
    ([3000, 0, 0], 600),
    ([0x1C2, 0, 0], 0x5AA),
    ([0x76C, 0, 0], 0x3B6),
];
/// The `Atd[1]` that `FUN_0046a430`'s dive leaves at the corridor's end.
const ALLIGATOR_END_BOX: ([i16; 3], u16) = ([-150, 0, 0x12C0], 0x157C);
/// The alligator script's field that says it's gone from there.
const ALLIGATOR_AT_END: usize = 24;
/// The giant spider, `Em_25`, whose script is `enemy/25/enemy.lua`.
pub const SPIDER_ID: u8 = 0x25;
/// G1, William Birkin's first form, `Em_30`, whose script is
/// `enemy/30/enemy.lua`.
pub const G1_ID: u8 = 0x30;
/// G2, William Birkin's second form, `Em_31`, whose script is
/// `enemy/31/enemy.lua`.
pub const G2_ID: u8 = 0x31;
/// G3, William Birkin's third form, `Em_33`, whose script is
/// `enemy/33/enemy.lua`.
pub const G3_ID: u8 = 0x33;
/// G4, William Birkin's fourth form, `Em_34`, whose script is
/// `enemy/34/enemy.lua`.
pub const G4_ID: u8 = 0x34;
/// G5, William Birkin's last form, `Em_36`, whose script is
/// `enemy/36/enemy.lua`: the body, which room 704 puts in its first work.
pub const G5_ID: u8 = 0x36;
/// G5's four tentacles, `Em_37`, whose script is `enemy/37/enemy.lua`:
/// they ride on the body in the first work.
pub const G5_ARM_ID: u8 = 0x37;
/// The `Type` of the work a tentacle makes for its outer boxes.
const G5_ARM_BOXES: u16 = 8;
/// The script variables of `enemy/34/enemy.lua` that start as the memory
/// under G4's work held them (`heap2::Held::g4_counts` and `g4_spurt`):
/// `LEDGE` takes `+0x236`, the high byte of `COUNTS` `+0x23b`, and `SPURT`,
/// `SPURT_N` (which the spurt reads signed) and `SPURT_DIR` `+0x220` on. A
/// byte nobody knows is 0.
pub fn g4_held_vars(
    counts: [Option<u8>; 2],
    spurt: Option<[u8; 4]>,
) -> impl Iterator<Item = (usize, i32)> {
    const SPURT: usize = 3;
    const SPURT_N: usize = 4;
    const SPURT_DIR: usize = 5;
    const LEDGE: usize = 37;
    const COUNTS: usize = 39;
    let [step, drops, low, high] = spurt.unwrap_or_default();
    let dir = i16::from_le_bytes([low, high]);
    [
        spurt.map(|_| (SPURT, i32::from(step))),
        spurt.map(|_| (SPURT_N, i32::from(drops as i8))),
        spurt.map(|_| (SPURT_DIR, i32::from(dir))),
        counts[0].map(|leaps| (LEDGE, i32::from(leaps))),
        counts[1].map(|pounces| (COUNTS, i32::from(pounces) << 8)),
    ]
    .into_iter()
    .flatten()
}

/// The script variables of `enemy/36/enemy.lua` that start as the memory under
/// G5's work held them (`heap2::Held::g5`): `K_SPEED` (a signed word),
/// `K_INDEX`, `STAGGER_CNT`, `STAGGER` and `HELD_FLAGS`.
pub fn g5_held_vars(held: [Option<u8>; 10]) -> impl Iterator<Item = (usize, i32)> {
    let one = |at: usize| held[at].map(i32::from);
    let word = |at: usize| Some([held[at]?, held[at + 1]?]);
    [
        (4, word(0).map(|speed| i32::from(i16::from_le_bytes(speed)))),
        (16, one(2)),
        (5, one(3)),
        (6, one(4)),
        (
            24,
            word(8).map(|flags| i32::from(u16::from_le_bytes(flags))),
        ),
    ]
    .into_iter()
    .filter_map(|(var, value)| Some((var, value?)))
}

/// The script variables of three props' that start as the memory under the work
/// held what their inits leave: `Life` in the first for all of them, and the
/// frame and blend room 603's arm poses from. Nothing for another id; a word
/// nobody knows is left at 0.
pub fn prop_held_vars(
    id: u8,
    life: Option<i16>,
    motion: Option<[u8; 2]>,
) -> impl Iterator<Item = (usize, i32)> {
    const ARM: u8 = 0x2C;
    let life = life.filter(|_| matches!(id, ARM | 0x3E | 0x3F));
    let [frame, blend] = motion
        .filter(|_| id == ARM)
        .map_or([None; 2], |held| held.map(Some));
    [
        life.map(|life| (0, i32::from(life))),
        frame.map(|frame| (1, i32::from(frame))),
        blend.map(|blend| (2, i32::from(blend))),
    ]
    .into_iter()
    .flatten()
}

/// The two variables a run's setup gives a dog's `Move_cnt` and `Hokan_flg`
/// by, for what the memory under its work held; its script has no use for
/// them.
pub const DOG_HELD_MOTION: [usize; 2] = [25, 26];

/// The script variable of `enemy/2f/enemy.lua` that starts as the memory under
/// a grown vine's work held it (`heap2::Held::vine_turn`): nothing for another
/// id, or where nobody knows it.
pub fn vine_held_vars(id: u8, turn: Option<i16>) -> impl Iterator<Item = (usize, i32)> {
    const YAW: usize = 5;
    turn.filter(|_| id == VINE_ID)
        .map(|turn| (YAW, i32::from(turn)))
        .into_iter()
}

/// A zombie's script variable for its wait before it may spit (`+0x23E`).
const SPIT_WAIT: usize = 2;

/// The script variables that start as the memory under an enemy's work held
/// them, where that is known: a zombie's wait before its next spit
/// (`heap2::Held::spit_wait`) and an embryo's last six turns (`follow` and
/// `last_turns`), which its crawl goes by.
pub fn held_vars(id: u8, held: &crate::heap2::Held) -> Vec<(usize, i32)> {
    let words = |from: usize, words: &[i16]| -> Vec<(usize, i32)> {
        let words = words.iter().map(|&word| i32::from(word));
        words
            .enumerate()
            .map(|(at, word)| (from + at, word))
            .collect()
    };
    match id {
        0x10..=0x1F => {
            let wait = held.spit_wait.map(|wait| (SPIT_WAIT, i32::from(wait)));
            wait.into_iter().collect()
        }
        0x27 => {
            let mut vars = held
                .follow
                .map(|turns| words(0, &turns))
                .unwrap_or_default();
            vars.extend(held.last_turns.iter().flat_map(|turns| words(4, turns)));
            vars
        }
        _ => Vec::new(),
    }
}

/// A zombie's wait before it may spit, for the memory its work leaves.
pub fn spit_wait(id: u8, zombie: &Zombie) -> Option<u8> {
    matches!(id, 0x10..=0x1F).then(|| zombie.vars[SPIT_WAIT] as u8)
}

/// `Em_34`'s `Neck_no`, the part its second box (`Atd[1]`) follows.
const G4_NECK: usize = 0x1A;
/// `Atd[1]`'s `At_w`, `At_d`, `W` and `D`, as `FUN_0049b920` sizes it.
const G4_HEAD_WIDTH: u16 = 1000;
/// `Atd[0]`'s `At_w`, `At_d`, `W` and `D` grow by 10 a tick up to this
/// (`Em_34`, after `Sca_ck_em`).
const G4_BOX_FULL: u16 = 0x578;
/// `+0x21a`'s bits that `Em_34` itself reads: `Sca_ck_em` takes `0x600` for a
/// tick, and the body box stops growing.
const G4_SCA_WIDE: u16 = 0x40;
const G4_BOX_HELD: u16 = 0x1000;
/// G3's script field for `+0x225`, which `Em_33` keeps.
pub(crate) const G3_STUCK: usize = 19;
/// G5's script fields for its core's box, `Atd[1]`: `Ofs_x`, which the
/// core's lunge moves, and the `X` and `Z` `Oba_set_ofs` leaves it.
const G5_CORE_OFS: usize = 21;
const G5_CORE_X: usize = 22;
const G5_CORE_Z: usize = 23;
/// G3's script field for its frame's grip (`pNow_seq`'s bits 20 to 23),
/// which the player's knock-back reads.
const G3_GRIP: usize = 31;
/// `BYTE_0052a817`: the part each grip holds the player at.
const G3_GRIP_PARTS: [usize; 5] = [0, 9, 6, 0x15, 0xF];
/// G1's script fields that `Em_30`'s `Root_ck` reads: `+0x21c`, and the
/// point of `+0x21b`.
const G1_FLAGS: usize = 3;
const G1_ROOT_X: usize = 7;
const G1_ROOT_Z: usize = 8;
/// Where leg 1's foot, part 12, was as the last tick ended: the `+0x5C`
/// that `Game_loop`'s `Joint_trans` left there, x and z.
pub(crate) const SPIDER_FOOT: usize = 32;
/// `Em_25`'s `Neck_no`.
const SPIDER_NECK: usize = 8;
/// `Ground`, which `Game_loop` finds under the spider between ticks.
pub(crate) const SPIDER_GROUND: usize = 30;
/// `+0x23f`, which the spider's script (its `F23F`) sets once its body floats.
pub(crate) const SPIDER_FLOATS: usize = 19;
/// `+0x225`, `FUN_004727e0`'s state, which the spider's script (its `T225`)
/// sets: 0 on the floor, 1 on a wall or the ceiling, 2 once dead.
pub(crate) const SPIDER_SHADOW: usize = 20;
/// The colour `FUN_004727e0` gives a dead spider's shadow, its pool of blood.
pub const SPIDER_POOL_COLOR: u32 = 0x00BF_10BF;
/// `Be_flg`'s bit that `MulKage` leaves a work's shadow undrawn for.
pub const BE_NO_SHADOW: u32 = 0x400;
/// `Em_25`'s `Sca_ck_em` mask.
const SPIDER_MASK: u16 = 0x600;
/// The young spiders, `Em_26`, whose script is `enemy/26/enemy.lua`.
pub const YOUNG_ID: u8 = 0x26;
/// `Em_26`'s `Sca_ck_em` mask.
const YOUNG_MASK: u16 = 0x400;
/// `Ground`, which `Game_loop`'s pass after the moves finds under it.
pub(crate) const YOUNG_GROUND: usize = 30;
/// The cockroaches, `Em_29`, whose script is `enemy/29/enemy.lua`.
pub const ROACH_ID: u8 = 0x29;
/// The G embryos, `Em_27`, whose script is `enemy/27/enemy.lua`.
pub const EMBRYO_ID: u8 = 0x27;
/// The G adult, `Em_28`, whose script is `enemy/28/enemy.lua`.
pub const ADULT_ID: u8 = 0x28;
/// `Em_28`'s `Neck_no`, which its init sets.
const ADULT_NECK: usize = 4;
/// The parts `Atd[1]` and `Atd[2]` follow.
const ADULT_BOXES: [usize; 2] = [3, 0x12];
/// The var where the adult's death counts the ticks its boxes have shrunk:
/// `Atd[1]` and `Atd[2]` lose 3 of their width a tick.
const ADULT_SHRINK: usize = 27;
/// `Sca_ck_em`'s mask for `Em_28`.
const ADULT_MASK: u16 = 0x400;

/// `Atd[1]`'s and `Atd[2]`'s width (800 from the init) after `shrunk` ticks
/// of the death's shrink.
fn adult_box_width(shrunk: i32) -> u16 {
    (800 - 3 * shrunk.clamp(0, 0xFF)) as u16
}

/// `Atd[1]` and `Atd[2]` of the adult at height `y`, on parts 3 and 0x12 as
/// the last draw left them: while it is born their places go by their
/// parents' sizes ([`PartSizes::placed`]), which the pose alone hasn't. The
/// rest of the boxes is the init's, and `Oba_set_ofs` puts their `Y` at
/// `Pos_y + Ofs_y`.
fn adult_boxes(zombie: &Zombie, y: i32) -> Vec<Atd> {
    let w = adult_box_width(zombie.vars[ADULT_SHRINK]);
    ADULT_BOXES
        .map(|part| {
            let posed = || zombie.parts.get(part).copied().flatten();
            let part = zombie.drawn_part(part).or_else(posed);
            let t = part.map_or([0; 3], |matrix| matrix.t);
            Atd {
                ofs_x: 0,
                ofs_y: -1500,
                at_w: w,
                at_h: 1500,
                w,
                at: [t[0], y - 1500, t[2]],
            }
        })
        .to_vec()
}

/// `Em_27`'s `Sca_ck_em` mask.
const EMBRYO_MASK: u16 = 0x400;
/// `Ground`, which `Game_loop`'s pass after the moves finds under it.
pub(crate) const EMBRYO_GROUND: usize = 30;
/// The ivy, `Em_2E`, whose script is `enemy/2e/enemy.lua`.
pub const IVY_ID: u8 = 0x2E;
/// The vines, `Em_2F` (`enemy/2f/enemy.lua`): the ivy's, which it grows from a
/// room's template, and those a room places alone.
pub const VINE_ID: u8 = 0x2F;
/// Room 603's arm out of the pool, `Em_2C`, whose script is
/// `enemy/2c/enemy.lua`: the tyrant's burning arm, a prop of scenario B's
/// scene there.
pub const EM2C_ID: u8 = 0x2C;
/// The bodies in room 205's walls, `Em_2D`, whose script is
/// `enemy/2d/enemy.lua`.
pub const EM2D_ID: u8 = 0x2D;
/// The arm of room 60D's fuse machine, `Em_3E`, whose script is
/// `enemy/3e/enemy.lua`: a prop the room's script moves, turns and plays.
pub const EM3E_ID: u8 = 0x3E;
/// The machine in the middle of rooms 608 and 611, `Em_3F`, whose script is
/// `enemy/3f/enemy.lua`: the power unit that takes the main fuse, a prop the
/// rooms' scripts shut.
pub const EM3F_ID: u8 = 0x3F;

/// The ids whose routine puts its own parts somewhere else under their
/// parents (`Em_3F`'s shutting), which the trace's `zo` lists.
pub fn places_own_parts(id: u8) -> bool {
    id == EM3F_ID
}
/// The Super Tyrant, `Em_2B`, whose script is `enemy/2b/enemy.lua`.
pub const TYRANT_ID: u8 = 0x2B;
/// The giant moth, `Em_3A`, whose script is `enemy/3a/enemy.lua`.
pub const MOTH_ID: u8 = 0x3A;
/// The moth's larvae, `Em_3B`, whose script is `enemy/3b/enemy.lua`.
pub const LARVA_ID: u8 = 0x3B;
/// `0x529c24 + kind * 7`: `Em_2D`'s `Neck_no` by `Type & 1`.
const EM2D_NECK: [usize; 2] = [1, 8];
/// The poison ivy, which runs `Em_2E`'s code.
pub const POISON_IVY_ID: u8 = 0x39;
/// `Em_2E`'s `Neck_no`, whose yaw its `Rot_neck_em` turns.
const IVY_NECK: usize = 9;
/// The parts `FUN_004886f0` composes into their `Workm`s as `Em_2E` ends.
const IVY_COMPOSED: [usize; 9] = [0, 1, 5, 9, 10, 14, 15, 20, 21];
/// `+0x22d`: the ticks `Em_2E` has ended where it began.
pub(crate) const PLANT_STUCK: usize = 31;
/// `+0x21a`: `Em_2E` checks the others with `FUN_00488980`, not `Oba_ck_em`.
pub(crate) const PLANT_OBA: usize = 30;

/// The ivy's `Neck_no` is 0, as it hangs, and not 9.
const PLANT_NECK_ZERO: usize = 35;

/// `+0x231`: which side of its clips the ivy is on, 0 or 1.
pub(crate) const PLANT_SIDE: usize = 29;

/// `Em_25`'s and `Em_26`'s `nFloor`: the height over -1800, toward 0.
fn spider_floor(y: i32) -> u8 {
    let high = ((i64::from(y) * 0x6E5D_4C3B) >> 32) as i32 - y;
    ((high >> 10) - (high >> 31)) as u8
}

/// Where `Em_25` puts a floating body on a tick `fg_stop` holds the enemies:
/// 0x46 under the water's `level`, without its bob, and no lower than `Ground`.
fn spider_float_stopped(level: i32, ground: i32) -> i32 {
    (level + 0x46).min(ground)
}

/// The ivy and the vines.
pub fn is_plant(id: u8) -> bool {
    matches!(id, IVY_ID | VINE_ID | POISON_IVY_ID)
}

/// `FUN_004887d0`'s turn for an ivy: `Cdir_y`, its neck's turn and its pose
/// there, less its side.
pub fn plant_aim(character: &Character) -> u16 {
    let Some(zombie) = character.zombie.as_ref() else {
        return 0;
    };
    let pose = zombie
        .rotations
        .get(IVY_NECK)
        .map_or(0, |rotation| rotation[1]);
    let side = (zombie.vars[PLANT_SIDE] as i16).wrapping_mul(0x800);
    (character.work.neck.turn[0])
        .wrapping_sub(side)
        .wrapping_add(pose)
        .wrapping_add(character.body.angle as i16) as u16
        & 0xFFF
}

/// The script's fields: an array too long to derive `Default`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Vars([i32; VARS]);

impl Default for Vars {
    fn default() -> Self {
        Self([0; VARS])
    }
}

impl std::ops::Deref for Vars {
    type Target = [i32; VARS];
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for Vars {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// What a zombie keeps beyond a character's [`Work`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Zombie {
    /// `Em_22`'s state: this isn't a zombie but a licker.
    pub licker: Option<Box<licker::Licker>>,
    /// `Parts_num`: how many parts its model has (`PartsWork_set`: the
    /// mesh's objects, a licker's tongue and a zombie's two extra parts
    /// included), once it has run.
    pub parts_num: u8,
    /// `Atd[1]` and up, which the others are pushed out of after `Atd[0]`:
    /// the alligator's.
    pub more_atd: Vec<Atd>,
    /// Parts it has thrown that are still falling.
    pub thrown: Vec<ThrownPart>,
    /// Parts an acid round is melting off it.
    pub melting: Vec<MeltingPart>,
    /// The parts its acid has had, drawn run down until they have gone.
    running: Vec<RunningPart>,
    /// The thrown parts this tick's draw had elsewhere, or for the last time.
    thrown_draws: Vec<LastDraw>,
    /// The parts off the skeleton as the room's mirror shows them this tick
    /// ([`Self::reflected_parts_down`]); none for a body it doesn't show.
    reflected_draws: Vec<ReflectedDraw>,
    /// [`Self::left_below`], a bit for each.
    left_below: u32,
    /// Those of them that had `Be_flg`'s `0x8000`.
    left_own_view: u32,
    /// And its `0x1000`.
    left_own_light: u32,
    /// The parts `Parts_ryu` has dropped in this tick's draw, a bit for each:
    /// that drew them on the body.
    just_dropped: u32,
    /// Parts off the skeleton that a script places itself (`Be_flg`'s
    /// `0x40` alone): the Super Tyrant's, blown apart.
    pub loose: Vec<LoosePart>,
    /// `Sce_parts_down`s and `Sce_parts_bomb`s since it last ran.
    pub script_drops: Vec<ScriptThrow>,
    pulled: Option<PulledArm>,
    head: Option<KickedHead>,
    pub life: i16,
    /// The last shot was aimed up, which `Em10Dm02` and `FUN_00458d40` read
    /// off the player.
    shot_high: bool,
    /// The script's fields (`e:var`), which only it reads.
    vars: Vars,
    at_em_no: u8,
    /// `FUN_00459ef0` took hold of its body this tick, from this base.
    pub grabbed: Option<[i16; 3]>,
    /// `+0x21a`.
    pub flags: u16,
    /// `Timer0` to `Timer3`.
    pub(crate) timers: (u16, u16, u8, i8),
    pub damage_cnt: u8,
    /// `D_life_u`, `D_life_c` and `D_life_d`: how much more each region takes.
    d_life: [u8; 3],
    /// `Damage_no`: the shot's band times three and its region.
    damage_no: u8,
    /// `Damage_flg`: the shot's record and side.
    damage_flg: u16,
    /// `+0x1fc`: the routines the last hit found, and until one lands, the
    /// ones its last update left.
    last_routine: [u8; 4],
    /// `Em_set_flg`: the flag that stops it coming back.
    pub dead_flag: u8,
    /// `Em_dead_flg_on` ran this tick.
    pub died: bool,
    /// How far the blood pool's `Half_x` and `Half_z` have grown.
    pub pool: u16,
    /// `+0x150`: `Root_ck`'s turn, one tick in eight.
    sight_turn: u8,
    /// `Status_flg`.
    status: u16,
    /// `Sca_info`.
    sca_info: u32,
    /// What `pSca_hit_data` points at: the first record's place and size.
    sca_hit: Option<[i32; 4]>,
    /// `Cdir_x` and `Cdir_z`, which only a crow turns.
    pub tilt: [u16; 2],
    /// `Size` once `Be_flg`'s `0x800` has the draw scale the body by it
    /// (0x1000 the whole of it).
    pub size: Option<i16>,
    /// `pKage_work`'s `Half_x` and `Half_z` for a body that sizes its own
    /// shadow, or one a script's `kage_set` has.
    pub shadow_half: Option<i32>,
    /// `pKage_work`'s `Be_flg` taken down (or its bit 8 raised): the shadow
    /// isn't drawn, whatever its sizes, until the body sizes it again.
    pub shadow_off: bool,
    /// `Half_z` where it isn't `Half_x`.
    pub shadow_half_z: Option<i32>,
    /// Where `Kage_work_set` put the shadow, for a body whose init doesn't
    /// put it under `Pos`: the part whose `Workm.t` `MulKage` reads (`pPos`;
    /// none is `Pos`), and `Off_x` and `Off_z`, turned with the body.
    pub shadow_place: Option<(Option<u8>, i16, i16)>,
    /// The shadow's colour, once something has changed it: a dead spider's
    /// pool ([`SPIDER_POOL_COLOR`]).
    pub shadow_color: Option<u32>,
    /// `Floor` at `sce_em_set`.
    pub floor: u8,
    pub atd: Atd,
    /// `Atd[0]`'s `D`, where it isn't its `W`: the giant moth's.
    pub atd_d: Option<u16>,
    /// `nOba` is 0: `Oba_set_ofs` leaves `Atd[0]` where it was, so
    /// `Sca_ck_em` tests it there, and the others have no box of it.
    pub no_oba: bool,
    /// `Atd[0]`'s `Atw_x` and `Atw_z`: `Ofs_x` turned with the body, as
    /// `Oba_set_ofs` last left it, which `Sca_hit_hishi` adds to the point
    /// it tests (`Em::sca_ck_stored`).
    pub atw: [i32; 2],
    /// `Model_type`.
    pub model_type: u8,
    /// `Em10_Init`'s skin (`Texture_Move`), one more than what the model
    /// cache's `get_skinned` takes; 0 before any is chosen.
    pub skin: u8,
    /// `Em_Zombie`'s moans and the like this tick, as `Snd_se_enem` plays them:
    /// each slot (`Em::snd_se_enem`) with the body's position at the call,
    /// since `Snd_se_3D` pans it there and then, before `Oba_ck_em` and
    /// `Sca_ck_em` push the body.
    pub sounds: Vec<(u8, [i32; 3])>,
    /// `Snd_se_on`'s words this tick, each with the body's position at the
    /// call: the alligator's blast plays the room bank's 0xF.
    pub se_on: Vec<(u32, [i32; 3])>,
    /// `pEnemy_ptr`: the slot of the ivy a vine grew from.
    pub parent: Option<u8>,
    /// Where G3's frame grips a knocked-back player (`0x49a890`): the part
    /// its frame names, as the last draw left it, x and z.
    grip: Option<[i32; 2]>,
    /// The parts' `Workm` that the ivy's `FUN_004886f0` left, for its vines.
    pub(crate) parts: Vec<Option<player2::Matrix>>,
    /// The parts' own rotations on that pose (`+0x68`).
    pub rotations: Vec<[i16; 3]>,
    /// The parts' `Workm` as this tick's move left them for the draw, which
    /// the effects on a part (`Esp_call`'s matrix) read on this tick's
    /// `Esp_move` and the next tick's calls.
    pub(crate) drawn: Vec<Option<player2::Matrix>>,
    /// `drawn` as the last draw pass left it, which the player's aim, shots and
    /// bolts read: they come after the bodies have run and before the draw.
    last_draw: Vec<Option<player2::Matrix>>,
    /// `Old_x`, `Old_y` and `Old_z` as `Game_loop`'s draw pass last wrote
    /// them: where the body was drawn, which a script's `pos_set` before the
    /// next move leaves alone. `Oba_ck_hit` reads them.
    pub(crate) old_drawn: Option<[i32; 3]>,
    /// The pose `drawn` is composed from, for the parts down that move after it.
    pub(crate) pose_tree: player2::PoseTree,
    /// The model's parts at rest, which are drawn until a clip poses them:
    /// before the body's first run, and by a run that plays none (a young
    /// spider's init, a vine's).
    rest: player2::PoseTree,
    /// Parts whose place on their parent the draw scales (`ko_joint_trans2`
    /// for a part with `Be_flg`'s `0x800`: by its parent's `Size_x`,
    /// `Size_y` and `Size_z`, 0x1000 the whole of it), and by what.
    pub(crate) stretch: Vec<(u8, [i32; 3])>,
    /// Those parts of [`Self::pose_tree`], with where they are on their
    /// parents scaled and unscaled ([`Self::place_by_size`]).
    placed: Vec<(u8, [[i32; 3]; 2])>,
    /// The parts' own sizes, and which of them the draw reads.
    pub sizes: PartSizes,
    /// The parts a draw has sent to `MarniSortEmdGallery`, which fills their
    /// packets, since the body was placed, by bit.
    pub(crate) sent_parts: u32,
    /// `Super_matrix` once the waist (part 1) hangs from it and no longer
    /// from the chest: where `Em10Dm02` tore the body in two. The waist and
    /// the legs under it stay there as what's left of the body crawls off.
    pub(crate) waist: Option<player2::Matrix>,
    /// Those legs, once `+0x21a`'s bit 1 has them walk on by themselves.
    pub(crate) legs: Option<TornLegs>,
    /// Parts off the skeleton that hang on other parts of this body
    /// (`pSuper` and `pOya_parts` on one of its own, as `Em36_Init` gives
    /// G5's parts 2 to 6), in the order the draw composes them: the part,
    /// the part it hangs on, and its place there (`Pos_x`, `Pos_y` and
    /// `Pos_z`) and its turn (`Cdir_x`, `Cdir_y` and `Cdir_z`).
    pub(crate) own_hung: Vec<OwnHung>,
    /// Where each part hangs from its parent, for the trace's `zo`: kept
    /// for the ids [`places_own_parts`] names.
    pub(crate) part_places: Vec<[i16; 3]>,
    /// `pDamage_work`'s `+0x99`: the part the last bolt stuck in.
    pub bolt_part: u8,
    /// Its `+0x9a`: the way it flew.
    pub bolt_yaw: i16,
    /// A part off the skeleton that the draw composes on another work's
    /// part (its `+0x94` pointing into that work's parts): G1's part 0x12
    /// on `enemy_work[0]`'s part 8.
    pub hung: Option<Hung>,
}

/// The parts' `Size_x`, `Size_y` and `Size_z`, and the flags of their
/// `Be_flg` that have the draw read them, by bit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartSizes {
    /// The sizes a script has set; the rest are whole (0x1000 each).
    sizes: Vec<(u8, [i16; 3])>,
    /// `0x400`: the part is drawn at its size, along its own axes.
    pub drawn: u32,
    /// `0x2000`: it is drawn at its size along the room's axes, however it is
    /// turned. `ko_joint_trans2` tests it after `0x400` and starts again.
    pub squashed: u32,
    /// `0x800`: its place on its parent is scaled by the parent's size.
    pub placed: u32,
}

impl PartSizes {
    /// One part's `Size_x`, `Size_y` and `Size_z`.
    pub fn of(&self, part: u8) -> [i16; 3] {
        let own = self.sizes.iter().find(|(other, _)| *other == part);
        own.map_or([0x1000; 3], |&(_, size)| size)
    }

    /// Set them.
    pub fn set(&mut self, part: u8, size: [i16; 3]) {
        match self.sizes.iter_mut().find(|(other, _)| *other == part) {
            Some((_, own)) => *own = size,
            None => self.sizes.push((part, size)),
        }
    }

    /// The parts the draw gives another size than their mesh's: the part, its
    /// size, and whether that is along the room's axes.
    fn resized(&self) -> impl Iterator<Item = (u8, [i16; 3], bool)> + '_ {
        self.sizes.iter().filter_map(|&(part, size)| {
            let bit = 1_u32.checked_shl(part.into()).unwrap_or(0);
            let squashed = self.squashed & bit != 0;
            let read = squashed || self.drawn & bit != 0;
            (read && size != [0x1000; 3]).then_some((part, size, squashed))
        })
    }

    /// The size `ko_joint_trans2` (and `Jh_sort`, for a skin's part) draws
    /// `part` at.
    pub fn drawn_at(&self, part: u8) -> DrawSize {
        let mut resized = self.resized();
        resized
            .find(|&(other, _, _)| other == part)
            .map_or(DrawSize::Whole, |(_, size, squashed)| {
                DrawSize::new(size, squashed)
            })
    }

    /// `mesh` with the size of each part on its object. `None` where every
    /// part has its own size.
    pub fn sized(&self, mesh: &Tmd) -> Option<Tmd> {
        let mut sized: Option<Tmd> = None;
        for (part, size, squashed) in self.resized() {
            let at = usize::from(part);
            if at < mesh.objects.len() {
                let mesh = sized.get_or_insert_with(|| mesh.clone());
                mesh.objects[at].size = DrawSize::new(size, squashed);
            }
        }
        sized
    }
}

/// A part hung on another work's part, at `at` there and unturned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hung {
    pub part: u8,
    pub on_slot: u8,
    pub on_part: u8,
    pub at: [i32; 3],
    /// Bit 0 of the part's `Be_flg`: `Joint_trans2` composes only a part in
    /// play.
    pub in_play: bool,
}

impl Zombie {
    fn loose_mut(&mut self, part: usize) -> Option<&mut LoosePart> {
        let mut loose = self.loose.iter_mut();
        loose.find(|loose| usize::from(loose.part) == part)
    }

    /// A loose part's `Workm.t`, its turn left as it was.
    fn move_loose(&mut self, part: usize, at: [i32; 3]) {
        if let Some(loose) = self.loose_mut(part) {
            loose.matrix.t = at;
        }
    }

    /// `MulMatrix0(&parts[on].Workm, parts[part].M, &parts[part].Workm)` on a
    /// loose part: its turn alone, from where the last draw left `on`, and
    /// `own`, the part's `M`.
    fn turn_loose(&mut self, part: usize, on: usize, own: &[[i16; 3]; 3]) {
        let on = self.drawn.get(on).copied().flatten();
        if let (Some(on), Some(loose)) = (on, self.loose_mut(part)) {
            loose.matrix.m = player2::mul_matrix(&on.m, own);
        }
    }

    /// A loose part's `Workm` turned on by `turn`: about its own axes
    /// (`MulMatrix`), or the room's (`MulMatrix2`). It stays where it is.
    fn spin_loose(&mut self, part: usize, turn: [i16; 3], room: bool) {
        if let Some(loose) = self.loose_mut(part) {
            let turn = player2::rot_matrix(turn);
            loose.matrix.m = if room {
                player2::mul_matrix(&turn, &loose.matrix.m)
            } else {
                player2::mul_matrix(&loose.matrix.m, &turn)
            };
        }
    }

    /// A loose part's `Be_flg &= ~0x40`: the skeleton composes it again.
    fn join_loose(&mut self, part: usize) {
        self.loose.retain(|loose| usize::from(loose.part) != part);
    }

    /// `Init_Parts_work`'s `Be_flg` of 1 on every part, and 0 in the words of
    /// its fall and melting (`+0x98` to `+0xa2`), for what this keeps of it:
    /// none is loose, falls or melts, is off its parent, or is placed by its
    /// parent's size, or where the last life left it. And the shadow is the
    /// init's own again (`Kage_work_set`).
    pub(crate) fn start_parts_again(&mut self) {
        self.loose.clear();
        self.stretch.clear();
        self.thrown.clear();
        self.thrown_draws.clear();
        self.reflected_draws.clear();
        self.left_below = 0;
        self.left_own_view = 0;
        self.left_own_light = 0;
        self.just_dropped = 0;
        self.melting.clear();
        self.running.clear();
        self.sizes = PartSizes::default();
        self.pose_tree = self.rest.clone();
        self.placed.clear();
        self.drawn.clear();
        self.last_draw.clear();
        self.shadow_half = None;
        self.shadow_half_z = None;
        self.shadow_color = None;
        self.pool = 0;
        self.shadow_off = false;
        self.shadow_place = None;
        (self.waist, self.legs) = (None, None);
    }

    /// `Joint_trans2`'s `CompM` for a pulled arm, whose `Super` is the
    /// player's part 0: its `Workm` this tick, from the player's part 0 as
    /// the player's move left it and the arm's `M` as this tick's hold and
    /// shake left it. The arm's blood and the draw read it.
    pub(crate) fn compose_pulled(&mut self, root: Option<player2::Matrix>) {
        if let (Some(arm), Some(root)) = (self.pulled.as_mut(), root)
            && !arm.torn
        {
            arm.world = root.comp(&arm.local);
        }
    }

    /// `Be_flg |= 0x1062` on a part, with the fall's words written: a part
    /// has one of each, so one already falling starts again from where it
    /// is, and an arm in the player's hands falls from there. One a bomb has
    /// keeps the bomb's flight: the original has `Parts_down` move it as well,
    /// until the bomb ends.
    fn throw(&mut self, mut thrown: ThrownPart) {
        let bombed = |other: &ThrownPart| other.part == thrown.part && other.blown.is_some();
        if thrown.blown.is_none() && self.thrown.iter().any(bombed) {
            return;
        }
        let falls = |other: &&mut ThrownPart| {
            other.part == thrown.part && other.blown.is_none() && thrown.blown.is_none()
        };
        if let Some(falling) = self.thrown.iter_mut().find(falls) {
            thrown.matrix = falling.matrix;
            thrown.melted = falling.melted;
            *falling = thrown;
            return;
        }
        if let Some(arm) = self.pulled.as_mut()
            && arm.part == thrown.part
        {
            arm.torn = true;
            thrown.matrix = arm.world;
        }
        // `Parts_bomb` ends in a `Be_flg` of 0, which ends the part's fall too.
        // Until then the original's part has both motions; here the bomb's.
        if thrown.blown.is_some() {
            self.thrown.retain(|other| other.part != thrown.part);
        }
        // `Be_flg`'s 0x10 is up on a melting part: its first landing ends it.
        thrown.melted |= self.melting.iter().any(|part| part.part == thrown.part);
        self.thrown.push(thrown);
    }

    /// `FUN_0045bd20`'s 3: the hands let the arm go, by the same flags and
    /// words. An arm that has gone from them already (`hidden`: `Be_flg`'s
    /// bit 0 is clear) doesn't fall again.
    fn let_arm_go(&mut self, thrown: ThrownPart, hidden: u32) {
        if hidden & (1 << thrown.part) == 0 {
            self.throw(thrown);
        }
    }

    /// A pulled arm on `part`, with `M` under the player's part 0, as a
    /// shove leaves it.
    #[cfg(test)]
    pub(crate) fn test_pull(&mut self, part: u8, local: player2::Matrix) {
        self.pulled = Some(PulledArm {
            part,
            behind: false,
            left: 0x38,
            done: false,
            world: player2::Matrix::default(),
            hand: player2::Matrix::default(),
            below: None,
            local,
            hold: [0; 3],
            torn: false,
        });
    }

    /// The pulled arm's `Workm`, as the draw composed it.
    #[cfg(test)]
    pub(crate) fn test_pulled_world(&self) -> Option<player2::Matrix> {
        self.pulled.as_ref().map(|arm| arm.world)
    }

    /// The body's turn as it's drawn: `Cdir_x` and `Cdir_z` are the tilt a
    /// crow turns. It's scaled by [`Self::size`].
    fn drawn_turn(&self, angle: u16, surface: Option<[[i16; 3]; 3]>) -> [[i16; 3]; 3] {
        let [pitch, roll] = self.tilt.map(|axis| axis as i16);
        let turn = player2::rot_matrix([pitch, angle as i16, roll]);
        let turn = surface.map_or(turn, |surface| player2::mul_matrix(&surface, &turn));
        // `ScaleMatrix`, which divides toward zero.
        let size = self.size.map_or(0x1000, i32::from);
        turn.map(|row| row.map(|value| (i32::from(value) * size / 0x1000) as i16))
    }

    /// The parts whose place on their parent the draw scales, and by what
    /// ([`Self::stretch`], [`PartSizes::placed`]). `children` is the
    /// skeleton's.
    fn stretches(&self, children: &[Vec<u8>]) -> Vec<(u8, [i32; 3])> {
        let mut stretches = self.stretch.clone();
        for (parent, children) in (0_u8..).zip(children) {
            for &part in children.iter().filter(|&&part| part < 32) {
                if self.sizes.placed & 1 << part != 0 {
                    stretches.push((part, self.sizes.of(parent).map(i32::from)));
                }
            }
        }
        stretches
    }

    /// `Self::stretches` on the pose a frame draws.
    pub fn stretch_locals(&self, children: &[Vec<u8>], local: &mut [Mat4x3]) {
        for (part, by) in self.stretches(children) {
            if let Some(local) = local.get_mut(usize::from(part)) {
                for (axis, by) in local.t.iter_mut().zip(by) {
                    *axis = by.wrapping_mul(*axis) >> 12;
                }
            }
        }
    }

    /// The parts hung on the body's own ([`Self::own_hung`]) on the pose a
    /// frame draws, where [`Self::redraw`] composes them: they have no joint
    /// of the skeleton's. One off the body is where that left it.
    pub(crate) fn hang_joints(&self, joints: &mut Vec<Mat4x3>) {
        for own in &self.own_hung {
            let part = usize::from(own.part);
            let hung = if let Some((_, loose)) = self.loose_parts().find(|&(p, _)| p == own.part) {
                loose
            } else if self.detached().any(|(off, _)| off == own.part) {
                continue;
            } else if let Some(parent) = joints.get(usize::from(own.on)) {
                crate::anim::Arithmetic::Re2.compose(parent, &own.local().drawn())
            } else {
                continue;
            };
            if joints.len() <= part {
                joints.resize(part + 1, Mat4x3::default());
            }
            joints[part] = hung;
        }
        // The one on another body's part, or on this one's own, is where
        // [`Self::draw_hung`] left it.
        if let Some(hung) = self.hung.filter(|hung| hung.in_play)
            && let Some(at) = self.drawn_part(hung.part.into())
        {
            let part = usize::from(hung.part);
            if joints.len() <= part {
                joints.resize(part + 1, Mat4x3::default());
            }
            joints[part] = at.drawn();
        }
    }

    /// The body's turn as the last draw left it in `M`, if one has.
    pub(crate) fn last_turn(&self) -> Option<[[i16; 3]; 3]> {
        (!self.drawn.is_empty()).then(|| self.pose_tree.turn())
    }

    /// The draw's `RotMatrix` and `M.t`: the pose goes where the body is now,
    /// which a script may have moved since its run.
    pub(crate) fn place_drawn(&mut self, body: &crate::player::PlayerState, work: &player2::Work) {
        let turn = self.drawn_turn(body.angle, work.super_matrix);
        self.pose_tree.place(turn, body.pos);
    }

    /// `Parts_down` on each thrown part, then the redraw. A part that
    /// lands for the last time this tick is drawn there once more: the
    /// original leaves its `Workm` where it landed, for the blood that
    /// follows it, as `Be_flg` hides it. `of` is the body's, whose `be_flg`'s
    /// `0xC00000` picks the row of the landings' blood.
    ///
    /// `Parts_ryu` comes after `Parts_down` in `ko_joint_trans2`, on each
    /// part that is drawn: a part whose count ends this tick gets `Be_flg |=
    /// 0x1062` there, with no speed, a fall of `0x1e` and the body's facing
    /// to turn to, so `Parts_down` first moves it on the next tick.
    pub fn parts_down(
        &mut self,
        work: &mut player2::Work,
        of: &DrawnBody,
        rnd: &mut Rnd,
        effects: &mut crate::esp2::Effects,
        sca: Option<&crate::state::Sca>,
    ) {
        let hidden = work.hidden_parts;
        let body = [self.atd.at[0], self.atd.at[2]];
        let row = (of.be_flg >> 19 & 0x18) as u8;
        let mut off = Vec::new();
        let mut kept = Vec::with_capacity(self.thrown.len());
        self.thrown_draws.clear();
        self.reflected_draws.clear();
        self.left_below = 0;
        self.left_own_view = 0;
        self.left_own_light = 0;
        self.just_dropped = 0;
        for thrown in &mut self.thrown {
            if off.contains(&thrown.part) {
                kept.push(false);
                continue;
            }
            let drawn = thrown.matrix;
            let shown = of.shows(work, thrown.part, drawn.t);
            let burst = thrown.blown.as_mut().map(|blown| {
                blown.pushes |= u32::from(shown) << blown.count;
                Burst {
                    pushes: blown.pushes,
                    wide: blown.wide,
                }
            });
            let falling = thrown.fall(of.slot, row, rnd, effects, sca, body);
            if burst.is_some() || !falling {
                self.thrown_draws.push(LastDraw {
                    part: thrown.part,
                    matrix: if burst.is_some() {
                        drawn
                    } else {
                        thrown.matrix
                    },
                    burst,
                    unseen: !falling && work.unseen_parts & 1 << thrown.part != 0,
                    own_view: !falling && work.own_view_parts & 1 << thrown.part != 0,
                    own_light: !falling && work.own_light_parts & 1 << thrown.part != 0,
                });
            }
            if !falling {
                player2::set_part_flags(work, thrown.part, 0);
                if thrown.takes_below() {
                    for &part in &thrown.below {
                        player2::set_part_flags(work, part, 0);
                        off.push(part);
                    }
                }
            }
            if let Some(arm) = self.pulled.as_mut()
                && arm.torn
                && arm.part == thrown.part
            {
                arm.world = thrown.matrix;
            }
            kept.push(falling);
        }
        self.redraw(hidden);
        let mut kept = kept.into_iter();
        self.thrown.retain(|_| kept.next().unwrap_or(true));
        self.parts_ryu(work.hidden_parts, of.facing);
        let last = &self.thrown_draws;
        self.running.retain(|running| {
            work.hidden_parts & (1 << running.part) == 0
                || last.iter().any(|draw| draw.part == running.part)
        });
    }

    /// [`Self::parts_down`] once more, from `Mirror_trans`' `Joint_trans2` of
    /// a body in the room's mirror. The room's own view keeps its parts where
    /// the first pass drew them, but in the shape the second leaves: a burst
    /// or a melt (`Bomb_Parts_SortGT`, `Ryu_Parts_SortGT`) is in the part's
    /// one packet, which Marni draws from when both passes are done. The
    /// mirror has them where the second drew them ([`Self::in_mirror`]).
    pub(crate) fn reflected_parts_down(
        &mut self,
        work: &mut player2::Work,
        of: &DrawnBody,
        rnd: &mut Rnd,
        effects: &mut crate::esp2::Effects,
        sca: Option<&crate::state::Sca>,
    ) {
        // One that stays where it melted is still behind by its last step.
        let ran = self.running.iter().any(|part| part.drawn != part.run);
        if self.thrown.is_empty() && self.melting.is_empty() && self.thrown_draws.is_empty() && !ran
        {
            return;
        }
        let mut draws = std::mem::take(&mut self.thrown_draws);
        for thrown in &self.thrown {
            // One that `Parts_ryu` has only just dropped was drawn on the
            // body.
            if draws.iter().all(|draw| draw.part != thrown.part) {
                draws.push(LastDraw {
                    part: thrown.part,
                    matrix: thrown.matrix,
                    burst: None,
                    unseen: work.unseen_parts & 1 << thrown.part != 0,
                    own_view: work.own_view_parts & 1 << thrown.part != 0,
                    own_light: work.own_light_parts & 1 << thrown.part != 0,
                });
            }
        }
        let running = self.running.clone();
        let undrawn = work.hidden_parts | work.unseen_parts;
        let (own_view, own_light) = (work.own_view_parts, work.own_light_parts);
        let just_dropped = self.just_dropped;
        self.parts_down(work, of, rnd, effects, sca);
        self.just_dropped |= just_dropped;
        let own = draws.iter().fold(0, |own, draw| own | 1 << draw.part);
        self.left_below = work.hidden_parts & !undrawn & !own;
        self.left_own_view = self.left_below & own_view;
        self.left_own_light = self.left_below & own_light;
        for draw in &mut draws {
            let mut again = self.thrown_draws.iter();
            let again = again.find(|again| again.part == draw.part);
            draw.burst = again.map_or(draw.burst, |again| again.burst);
            let mut thrown = self.thrown.iter();
            let thrown = thrown.find(|thrown| thrown.part == draw.part);
            self.reflected_draws.push(ReflectedDraw {
                part: draw.part,
                to: again
                    .map(|again| again.matrix)
                    .or(thrown.map(|thrown| thrown.matrix)),
            });
        }
        // One gone since the first pass is still in the room's view.
        for drawn in running {
            if self.running.iter().all(|now| now.part != drawn.part)
                && draws.iter().any(|draw| draw.part == drawn.part)
            {
                self.running.push(drawn);
            }
        }
        self.thrown_draws = draws;
    }

    /// `Be_flg |= 0x10` on a part, with `+0x9e` of `0x8000 | ticks`, `+0x98`
    /// of 0 and `+0x9c` of `step`. A part already off the body keeps falling
    /// with the flag, so it too is gone at its first landing.
    fn melt(&mut self, part: u8, (ticks, step): (u16, i8), stays: bool, below: Vec<u8>) {
        self.melting.retain(|melting| melting.part != part);
        self.running.retain(|running| running.part != part);
        if ticks == 0 {
            return;
        }
        self.melting.push(MeltingPart {
            part,
            left: ticks,
            stays,
            below,
        });
        self.running.push(RunningPart {
            part,
            run: 0,
            drawn: 0,
            step,
        });
        for thrown in &mut self.thrown {
            if thrown.part == part && thrown.blown.is_none() {
                thrown.melted = true;
            }
        }
    }

    /// `Parts_ryu` on each melting part that is drawn. A part still falling
    /// when its count ends starts its fall again from where it is, as the
    /// same words of the part are written again.
    fn parts_ryu(&mut self, hidden: u32, facing: u16) {
        let mut fallen = Vec::new();
        for running in &mut self.running {
            running.drawn = running.run;
        }
        self.melting.retain_mut(|melting| {
            if hidden & (1 << melting.part) != 0 {
                return true;
            }
            if let Some(running) = self
                .running
                .iter_mut()
                .find(|running| running.part == melting.part)
            {
                running.run = running.run.wrapping_add(i16::from(running.step));
            }
            melting.left -= 1;
            if melting.left != 0 {
                return true;
            }
            if !melting.stays {
                fallen.push((melting.part, std::mem::take(&mut melting.below)));
            }
            false
        });
        for (part, below) in fallen {
            let rest = [0, facing as i16, 0x400];
            let falling = self.thrown.iter().position(|thrown| thrown.part == part);
            if falling.is_some_and(|at| self.thrown[at].blown.is_some()) {
                continue;
            }
            let matrix = match falling {
                Some(at) => self.thrown[at].matrix,
                None => match self.drawn.get(usize::from(part)).copied().flatten() {
                    Some(matrix) => matrix,
                    None => continue,
                },
            };
            let mut thrown = ThrownPart::new(part, matrix, facing, (0, 0), 0x1E, rest);
            thrown.melted = true;
            thrown.below = below;
            match falling {
                Some(at) => self.thrown[at] = thrown,
                None => {
                    self.just_dropped |= 1 << part;
                    self.thrown.push(thrown);
                }
            }
        }
    }

    /// `Sce_parts_down`'s parts, which the scripts asked for since the last
    /// move, go to `Parts_down`, each with the parts under it (`children`),
    /// and `Sce_parts_bomb`'s to `Parts_bomb`. The script's flag stops
    /// `ko_joint_trans2` composing the part, so it starts from the `Workm` the
    /// last draw left ([`Self::drawn`]), wherever the body has gone since; a
    /// part with none starts where `pose` has it, and one without a pose is
    /// dropped. One already off the body goes on from where it is, and one that
    /// is gone (`hidden`: `Be_flg`'s bit 0 is clear) isn't drawn again.
    pub(crate) fn take_script_drops(
        &mut self,
        children: &[Vec<u8>],
        hidden: u32,
        pose: impl Fn(usize) -> Option<player2::Matrix>,
    ) {
        for thrown in std::mem::take(&mut self.script_drops) {
            let part = usize::from(match thrown {
                ScriptThrow::Down(drop) => drop.part,
                ScriptThrow::Bomb(bomb) => bomb.part,
            });
            let flying = self
                .thrown
                .iter()
                .position(|thrown| usize::from(thrown.part) == part);
            if flying.is_none() && hidden.checked_shr(part as u32).unwrap_or(0) & 1 != 0 {
                continue;
            }
            let from = flying.map(|at| self.thrown[at].matrix);
            let drawn = || self.drawn.get(part).copied().flatten();
            let Some(matrix) = from.or_else(drawn).or_else(|| pose(part)) else {
                continue;
            };
            let drop = match thrown {
                ScriptThrow::Down(drop) => drop,
                ScriptThrow::Bomb(bomb) => {
                    // A second bomb writes over the first's words. A drop's
                    // are others, and the original goes on with both; here the
                    // bomb takes the part from the drop.
                    self.throw(ThrownPart::bombed(matrix, bomb));
                    continue;
                }
            };
            let mut thrown = ThrownPart::new(
                drop.part,
                matrix,
                (drop.angle as u16).wrapping_sub(0x800),
                (drop.along, drop.up),
                i16::from(drop.gravity as i8),
                drop.rest,
            );
            thrown.take_below(children);
            self.throw(thrown);
        }
    }

    /// Whether `Parts_down` had this part in this tick's draw.
    pub fn flung(&self, part: u8) -> bool {
        if self.just_dropped & 1 << part != 0 {
            return false;
        }
        let mut falling = self.thrown.iter().filter(|thrown| thrown.takes_below());
        let mut landed = self.thrown_draws.iter().filter(|d| d.burst.is_none());
        falling.any(|thrown| thrown.part == part) || landed.any(|draw| draw.part == part)
    }

    /// [`Self::drawn`] again, from the run's pose and where the parts off the
    /// skeleton are now: `Joint_trans2` draws the parts down after
    /// `Parts_down` has moved them.
    /// A part that isn't drawn (`hidden`) keeps the `Workm` it had.
    pub(crate) fn redraw(&mut self, hidden: u32) {
        let pulled = self.pulled.iter().map(|arm| (arm.part, arm.world));
        let thrown = self.thrown.iter().map(|part| (part.part, part.matrix));
        let head = self.head.iter().map(|head| (HEAD_PART, head.matrix));
        let loose = self.loose.iter().map(|part| (part.part, part.matrix));
        let detached: Vec<_> = pulled.chain(thrown).chain(head).chain(loose).collect();
        let drawn = self.pose_tree.compose_drawn(&detached, hidden, &self.drawn);
        // What the parts hung on the body's own had: a hidden one keeps it.
        let own_last: Vec<_> = self
            .own_hung
            .iter()
            .map(|hung| self.drawn.get(usize::from(hung.part)).copied().flatten())
            .collect();
        // A hung part is off the skeleton: [`Self::draw_hung`] draws it.
        let hung = self.hung.and_then(|hung| {
            let part = usize::from(hung.part);
            Some((part, self.drawn.get(part).copied().flatten()?))
        });
        self.drawn = drawn;
        if let Some((part, matrix)) = hung {
            if self.drawn.len() <= part {
                self.drawn.resize(part + 1, None);
            }
            self.drawn[part] = Some(matrix);
        }
        for (hung, last) in self.own_hung.iter().zip(own_last) {
            let (part, on) = (hung.part, hung.on);
            // One off the body is where that left it.
            if detached.iter().any(|&(off, _)| off == part) {
                continue;
            }
            let (part, on) = (usize::from(part), usize::from(on));
            let matrix = if part < 32 && hidden & (1 << part) != 0 {
                last
            } else {
                let parent = self.drawn.get(on).copied().flatten();
                parent.map(|parent| parent.comp(&hung.local()))
            };
            let Some(matrix) = matrix else {
                continue;
            };
            if self.drawn.len() <= part {
                self.drawn.resize(part + 1, None);
            }
            self.drawn[part] = Some(matrix);
        }
    }

    /// The draw's place for the parts their parents' sizes move. With the body
    /// out of the cut's view (`Hit_ck_point4`, or its `Be_flg`'s 0x80000)
    /// `Joint_trans2` leaves them to `ko_joint_trans3`, which composes a part
    /// as the pose has it, but for those with 0x8000 or 0x1000 of their own.
    /// `id` is the enemy's: G1 and G2 read their parts as the last draw left
    /// them from [`Self::parts`].
    pub(crate) fn place_by_size(&mut self, id: u8, out_of_view: bool, work: &player2::Work) {
        let own = work.own_view_parts | work.own_light_parts;
        let mut moved = false;
        for &(part, [sized, posed]) in &self.placed {
            let by_pose = out_of_view && own & 1_u32.checked_shl(part.into()).unwrap_or(0) == 0;
            let t = if by_pose { posed } else { sized };
            moved |= self.pose_tree.put(usize::from(part), t);
        }
        if moved {
            self.redraw(work.hidden_parts);
        }
        // Moved or not: a stopped tick draws the body, and doesn't run it.
        if !self.placed.is_empty() && matches!(id, G1_ID | G2_ID) {
            self.parts.clone_from(&self.drawn);
        }
    }

    /// The skeleton moves `by` with the body before the draw, as an object's
    /// push does after the body's own move.
    pub(crate) fn move_parts(&mut self, by: [i32; 3], hidden: u32) {
        self.pose_tree.move_root(by);
        self.redraw(hidden);
    }

    /// `nOba`: 0 leaves `Atd[0]` where it was. Where it was is the work's
    /// memory, which arklay doesn't keep: as `nOba` turns 0 it is put where
    /// `Oba_set_ofs` would put it for a body at `pos`, `ahead` its `Ofs_x`
    /// turned, and a later 0 leaves it.
    /// A part's `Workm` as the last draw left it, if it has drawn one.
    pub(crate) fn drawn_part(&self, part: usize) -> Option<player2::Matrix> {
        self.drawn.get(part).copied().flatten()
    }

    /// The draw pass is done with the body: what [`Self::last_draw`] has until
    /// the next one.
    pub(crate) fn keep_draw(&mut self) {
        self.last_draw.clone_from(&self.drawn);
    }

    /// `PartsWork_link`: the model's parts, once. A body that has never run
    /// nor been drawn is drawn on them.
    pub(crate) fn rest_on(&mut self, skeleton: &crate::model::Skeleton) {
        if !self.rest.is_empty() {
            return;
        }
        self.rest = player2::PoseTree::at_rest(skeleton);
        if self.drawn.is_empty() && self.pose_tree.is_empty() {
            self.pose_tree.clone_from(&self.rest);
        }
    }

    /// `PartsWork_link`, for a new work given `model`'s parts: the last work
    /// of its id, which `Set_enemy_work` copies the model of.
    pub(crate) fn link_parts(&mut self, model: &Self) {
        self.rest.clone_from(&model.rest);
        self.pose_tree.clone_from(&model.rest);
    }

    /// The last draw of the body was as the scene character it was until now,
    /// whose `M` it left `turn`ed.
    pub(crate) fn take_draw(
        &mut self,
        parts: &[Option<player2::Matrix>],
        turn: [[i16; 3]; 3],
        pos: [i32; 3],
    ) {
        self.drawn = parts.to_vec();
        self.pose_tree.place(turn, pos);
        self.keep_draw();
    }

    /// A part's `Workm.t` as the player's aim and shots and a partner's list
    /// read it, before the draw ([`Self::aimed_part`]).
    pub(crate) fn shot_part(&self, part: usize) -> Option<[i32; 3]> {
        self.aimed_part(part).map(|drawn| drawn.t)
    }

    /// `Neck_no` (`+0x1C1`) as an `id` of this `Type` has it once it has run:
    /// the part whose height `Em_ck` and `Weapon_at_ck` look at. `Em_2C`
    /// never sets it: the 0 is assumed.
    pub(crate) fn neck_no(&self, id: u8, kind: u16) -> usize {
        match id {
            DOG_ID => player2::DOG_NECK[0],
            // Its head turns by part 5, and each run of it ends with 6.
            ALLIGATOR_ID => 6,
            ADULT_ID => ADULT_NECK,
            MRX_ID => MRX_NECK,
            TYRANT_ID => 5,
            EM2D_ID => EM2D_NECK[usize::from(kind & 1)],
            IVY_ID | POISON_IVY_ID if self.vars[PLANT_NECK_ZERO] == 0 => IVY_NECK,
            G1_ID | G2_ID | G3_ID | G5_ARM_ID => 3,
            G4_ID => G4_NECK,
            G5_ID => 1,
            YOUNG_ID | EMBRYO_ID | ROACH_ID | EM2C_ID | IVY_ID | POISON_IVY_ID | VINE_ID
            | MOTH_ID | LARVA_ID | EM3E_ID | EM3F_ID => 0,
            _ => player2::NECK_JOINT,
        }
    }

    /// A part's `Workm` for what runs after the bodies and before the draw,
    /// which is still last tick's: [`Self::drawn`] is this tick's once the
    /// body has run. The parts the body's own move composes there are this
    /// tick's ([`Self::write_workm`]).
    pub(crate) fn last_draw(&self, part: usize) -> Option<player2::Matrix> {
        self.last_draw.get(part).copied().flatten()
    }

    /// [`Self::last_draw`] for the player's aim, shots and bolts
    /// (`FUN_004d83a0`) and a partner's list, which take the zeroed `Workm`
    /// of a body no draw has placed yet as it is: one at the room's origin.
    /// None if the body has a pose without the part.
    pub(crate) fn aimed_part(&self, part: usize) -> Option<player2::Matrix> {
        let posed = self.drawn.is_empty() || self.drawn_part(part).is_some();
        self.last_draw(part)
            .or_else(|| posed.then(player2::Matrix::default))
    }

    /// A move that composes a part into its `Workm` itself, before the draw:
    /// what runs after it this tick reads `matrix` there. No `matrix` (a part
    /// the model doesn't have) writes nothing.
    fn write_workm(&mut self, part: usize, matrix: Option<player2::Matrix>) {
        if matrix.is_none() {
            return;
        }
        if self.last_draw.len() <= part {
            self.last_draw.resize(part + 1, None);
        }
        self.last_draw[part] = matrix;
    }

    /// [`Self::write_workm`] of every part in [`Self::parts`].
    fn write_parts(&mut self) {
        for part in 0..self.parts.len() {
            self.write_workm(part, self.parts[part]);
        }
    }

    /// `Old_x` to `Old_z` as `Oba_ck_hit` reads them: where the last draw
    /// left the body, or before any draw where its move `began`.
    pub(crate) fn oba_old(&self, began: [i32; 3]) -> [i32; 3] {
        self.old_drawn.unwrap_or(began)
    }

    pub(crate) fn set_oba_count(&mut self, count: u8, pos: [i32; 3], [ahead_x, ahead_z]: [i32; 2]) {
        if count == 0 && !self.no_oba {
            self.atd.at = [
                pos[0] + ahead_x,
                pos[1] + i32::from(self.atd.ofs_y),
                pos[2] + ahead_z,
            ];
        }
        self.no_oba = count == 0;
    }

    /// `Joint_trans2` on [`Self::hung`]: the part's `Workm` is the part it
    /// hangs on (`on`, or this body's own when it hangs on its own slot)
    /// with the offset, hidden or not: room 219's first drop of blood, on
    /// the tick part 0x12 shows, starts from Ben's part.
    /// A part out of play isn't composed: its `Workm` stays as it was.
    pub(crate) fn draw_hung(&mut self, slot: usize, on: Option<player2::Matrix>) {
        let Some(hung) = self.hung.filter(|hung| hung.in_play) else {
            return;
        };
        let part = usize::from(hung.part);
        let parent = if usize::from(hung.on_slot) == slot {
            self.drawn.get(usize::from(hung.on_part)).copied().flatten()
        } else {
            on
        };
        let Some(parent) = parent else {
            return;
        };
        let local = player2::Matrix {
            m: [[0x1000, 0, 0], [0, 0x1000, 0], [0, 0, 0x1000]],
            t: hung.at,
        };
        if self.drawn.len() <= part {
            self.drawn.resize(part + 1, None);
        }
        self.drawn[part] = Some(parent.comp(&local));
    }

    /// `FUN_0045bb80`'s `CompM` and the two places it rings the water at.
    /// It composes part 0 on `M` as they are then: `M`'s place is where the
    /// routine has just moved the body and part 0's `M` is this tick's
    /// `Joint_move`'s, while `M`'s turn is what the last draw's `RotMatrix`
    /// left ([`Mover::root_on_drawn_turn`]). The `Workm` it writes stays
    /// until the next draw. The last draw's part 0 isn't read here: rooms 400
    /// and 402 rang a tick's move behind while it was.
    ///
    /// `FUN_0045b330` has rebuilt `M` at the turn its legs walk by
    /// ([`Em::walk_legs`]). `Em10Dm02` runs `RotMatrix(Cdir, M)` itself from
    /// `Move_cnt` 0x14 of `Routine_2` 1, before the rings too; that state
    /// doesn't turn the body, so the last draw's turn is the same one.
    pub(crate) fn ring_places(
        &mut self,
        mover: &Mover<'_, '_>,
        water: i16,
    ) -> ([i16; 3], [i16; 3]) {
        let (root, turn) = mover.root_on_drawn_turn();
        if let Some(part) = self.drawn.first_mut() {
            *part = Some(root);
        }
        self.write_workm(0, Some(root));
        player2::ring_places(&root, &turn, water)
    }

    /// Which of its parts the shadow of a body of `id` and `Type` `kind` is
    /// under (`Kage_work_set`'s `pPos`, its `Workm.t`), or none, for one under
    /// `Pos`: the part a script names ([`Self::shadow_place`]), or its init's.
    pub(crate) fn kage_part(&self, id: u8, kind: u16) -> Option<usize> {
        if let Some((part, ..)) = self.shadow_place {
            return part.map(usize::from);
        }
        match id {
            0x10..=0x1F | EMBRYO_ID | EM2D_ID | G1_ID | G2_ID | G4_ID | G5_ID | G5_ARM_ID => {
                Some(0)
            }
            0x22 | 0x24 => Some(2),
            // `FUN_00488a70`'s: a vine the room places is under its third
            // part or its first; one the ivy sets out is under `Pos`.
            VINE_ID if kind as u8 == 0 => Some(2),
            VINE_ID if kind as u8 >= 0x20 => Some(0),
            _ => None,
        }
    }

    /// Where `Game_loop` finds the `Ground` of a body at `pos` whose shadow
    /// is under `part` ([`Self::kage_part`]): the part as the last draw left
    /// it, for `Joint_trans2` composes it after. It composes every part shown,
    /// whether the body is in view or not and on a stopped tick too, so only
    /// a hidden one keeps its place, and one no draw has composed is at 0
    /// (`Init_Parts_work`).
    pub(crate) fn ground_place(&self, part: Option<usize>, pos: [i32; 3]) -> [i32; 3] {
        let Some(part) = part else {
            return pos;
        };
        self.last_draw(part).map_or([0; 3], |part| part.t)
    }

    /// Where `Parts_bomb` starts a part from. Neither `FUN_00461f40` nor the
    /// crawler's stomp moves it: it stays at the `Workm` `Joint_trans2` last
    /// drew it at, not at this tick's `pose` (the stomp's blood comes from
    /// there). A part never drawn takes the pose.
    pub(crate) fn bomb_start(
        &self,
        part: usize,
        pose: Option<player2::Matrix>,
    ) -> Option<player2::Matrix> {
        self.drawn.get(part).copied().flatten().or(pose)
    }

    /// `FUN_0045b870`'s first tick: the head leaves the body at
    /// `(300, -300, 0)` turned by the facing and a half turn, with two
    /// bounces left. It leaves from its `Workm` as it is then, which
    /// `Be_flg`'s `0x40` stops `Joint_trans2` composing from there on: where
    /// the last draw left it ([`Self::bomb_start`]), not this tick's `pose`.
    /// `false` with no head to kick.
    fn kick_head(&mut self, pose: Option<player2::Matrix>, angle: u16) -> bool {
        let Some(matrix) = self.bomb_start(usize::from(HEAD_PART), pose) else {
            return false;
        };
        let (x, z) = player2::rotate(angle.wrapping_add(0x800), 300, 0);
        self.head = Some(KickedHead {
            matrix,
            speed: [x as i16, -300, z as i16],
            bounces: 2,
        });
        true
    }

    /// `FUN_0045b870`'s end: the part goes out of play (`Be_flg` 0) with its
    /// `Workm` where this last move left it, and no draw composes it again.
    /// That is turned, moved and set on the ground after its last bounce, or
    /// turned and back where it was when a wall ends the flight. The blood
    /// that follows the part (the bounce's own too) is on that matrix from
    /// then on, not on the one the tick before drew.
    fn rest_head(&mut self, head: &KickedHead) {
        self.flags &= !FLAG_HEAD_FLYING;
        self.head = None;
        let part = usize::from(HEAD_PART);
        if self.drawn.len() <= part {
            self.drawn.resize(part + 1, None);
        }
        self.drawn[part] = Some(head.matrix);
    }

    /// The parts no longer on the skeleton, and where they are. An arm torn
    /// from the player's hands is `Parts_down`'s, and gone once it has landed.
    pub fn detached(&self) -> impl Iterator<Item = (u8, crate::anim::Mat4x3)> + '_ {
        let pulled = self
            .pulled
            .iter()
            .filter(|arm| !arm.torn)
            .map(|arm| (arm.part, arm.world.drawn()));
        let last = &self.thrown_draws;
        let thrown = self
            .thrown
            .iter()
            .filter(|thrown| last.iter().all(|draw| draw.part != thrown.part))
            .map(|part| (part.part, part.matrix.drawn()));
        let last = last.iter().map(|draw| (draw.part, draw.matrix.drawn()));
        let head = self
            .head
            .iter()
            .map(|head| (HEAD_PART, head.matrix.drawn()));
        pulled.chain(thrown).chain(last).chain(head)
    }

    /// The parts this tick drew for the last time with `Be_flg`'s `0x4000`,
    /// and those with its `0x8000`, by bit: the body's work has neither now.
    /// Those that went with a part that ended in the mirror's pass are among the
    /// second.
    pub fn last_draw_flags(&self) -> (u32, u32) {
        self.thrown_draws
            .iter()
            .fold((0, self.left_own_view), |(unseen, own_view), draw| {
                (
                    unseen | u32::from(draw.unseen) << draw.part,
                    own_view | u32::from(draw.own_view) << draw.part,
                )
            })
    }

    /// The parts this tick drew for the last time with `Be_flg`'s `0x1000`,
    /// those that went with one that ended in the mirror's pass among them.
    pub(crate) fn last_own_light(&self) -> u32 {
        let last = self.thrown_draws.iter().filter(|draw| draw.own_light);
        last.fold(self.left_own_light, |parts, draw| parts | 1 << draw.part)
    }

    /// `Bomb_Parts_SortGT`'s parts, each with what it has done to it, this
    /// draw included.
    pub fn bursting_parts(&self) -> impl Iterator<Item = (u8, Burst)> + '_ {
        self.thrown_draws
            .iter()
            .filter_map(|draw| Some((draw.part, draw.burst?)))
    }

    /// Where the room's mirror has `part`, if it has moved it on since the
    /// room's own view.
    pub(crate) fn in_mirror(&self, part: u8) -> Option<Mat4x3> {
        let mut draws = self.reflected_draws.iter();
        let draw = draws.find(|draw| draw.part == part)?;
        Some(draw.to?.drawn())
    }

    /// The parts the room's own view has and its mirror doesn't, or `None`
    /// where the mirror shows the body as that view does.
    pub(crate) fn gone_from_mirror(&self) -> Option<u32> {
        if self.reflected_draws.is_empty() {
            return None;
        }
        let ended = self.reflected_draws.iter().filter(|draw| draw.to.is_none());
        Some(ended.fold(self.left_below, |gone, draw| gone | 1 << draw.part))
    }

    /// The parts that went with one that ended in the mirror's pass, which the
    /// room's own view had drawn by then.
    pub(crate) fn left_below(&self) -> u32 {
        self.left_below
    }

    /// `Ryu_Parts_SortGT`'s parts: each with how far it has run in this draw,
    /// towards the body's `Ground`.
    pub fn running_parts(&self) -> impl Iterator<Item = (u8, i32)> + '_ {
        let running = self.running.iter();
        running.map(|running| (running.part, i32::from(running.drawn)))
    }

    /// A body whose last draw had a part run down `run`, or one bursting.
    #[cfg(test)]
    pub(crate) fn test_loose(running: Option<(u8, i16)>, bursting: Option<(u8, Burst)>) -> Self {
        let running = running.map(|(part, run)| RunningPart {
            part,
            run,
            drawn: run,
            step: 0,
        });
        let last = bursting.map(|(part, burst)| LastDraw {
            part,
            matrix: player2::Matrix {
                m: player2::rot_matrix([0; 3]),
                t: [0; 3],
            },
            burst: Some(burst),
            unseen: false,
            own_view: false,
            own_light: false,
        });
        Self {
            running: running.into_iter().collect(),
            thrown_draws: last.into_iter().collect(),
            ..Self::default()
        }
    }

    /// `part` on its way down with the parts under it.
    #[cfg(test)]
    pub(crate) fn test_thrown(part: u8, children: &[Vec<u8>]) -> Self {
        let matrix = player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [1000, -3000, 2000],
        };
        let mut thrown = ThrownPart::new(part, matrix, 0, (0, 100), 0x32, [0, 0x400, 0]);
        thrown.take_below(children);
        Self {
            pose_tree: player2::PoseTree::chain(children.len()),
            thrown: vec![thrown],
            ..Self::default()
        }
    }

    /// [`Self::parts_down`], or the mirror's pass of it.
    #[cfg(test)]
    pub(crate) fn test_parts_down(&mut self, mirror: bool) {
        let (work, of) = (&mut player2::Work::default(), &DrawnBody::default());
        let (rnd, effects) = (&mut Rnd::default(), &mut crate::esp2::Effects::default());
        if mirror {
            self.reflected_parts_down(work, of, rnd, effects, None);
        } else {
            self.parts_down(work, of, rnd, effects, None);
        }
    }

    /// `part` is blown off, where it stands.
    #[cfg(test)]
    pub(crate) fn test_blow(&mut self, part: u8) {
        let from = player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [0; 3],
        };
        self.pose_tree = player2::PoseTree::chain(usize::from(part) + 1);
        self.throw(ThrownPart::blown(part, from, 0, 0, 0));
    }

    /// The waist of a body torn in two and where it is, which takes the legs
    /// along.
    pub fn torn_waist(&self) -> Option<(u8, crate::anim::Mat4x3)> {
        self.waist?;
        // Once the legs have fallen it is one of [`Self::loose_parts`].
        if self.legs_down() {
            return None;
        }
        let drawn = self.drawn_part(WAIST_PART)?;
        Some((WAIST_PART as u8, drawn.drawn()))
    }

    /// A body torn in two whose waist and legs were drawn at `at` and walk
    /// the way `facing` says, for the tests.
    #[cfg(test)]
    pub(crate) fn leave_legs(&mut self, at: [i32; 3], facing: u16) {
        let waist = player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: at,
        };
        self.flags |= FLAG_LEGS_WALK;
        self.waist = Some(waist);
        self.legs = Some(TornLegs {
            state: 1,
            facing,
            shadow: Some(at[1]),
            ..TornLegs::default()
        });
        self.drawn = vec![Some(waist); 15];
    }

    /// Whether the waist has `Be_flg`'s `0x40`: it lies where it fell.
    fn legs_down(&self) -> bool {
        let waist = WAIST_PART as u8;
        self.loose.iter().any(|part| part.part == waist)
    }

    /// The shadow of the legs that walk off (`+0x224`'s): where, which way it
    /// is turned, and its colour, a pool of blood's once they have fallen. It
    /// lies on the ground their move had from the body.
    pub fn legs_shadow(&self) -> Option<([i32; 3], u16, u32)> {
        let (legs, waist) = (self.legs?, self.waist?);
        let color = if self.legs_down() {
            POOL_COLOR
        } else {
            crate::shadow::PLAYER_COLOR
        };
        Some(([waist.t[0], legs.shadow?, waist.t[2]], legs.facing, color))
    }

    /// The parts that left the skeleton with a `Workm` of their own
    /// (`Be_flg`'s `0x40`), and where they are.
    pub fn loose_parts(&self) -> impl Iterator<Item = (u8, crate::anim::Mat4x3)> + '_ {
        self.loose
            .iter()
            .map(|part| (part.part, part.matrix.drawn()))
    }
}

/// `FUN_00456780`'s colours for a burning body (`Routine_1`, byte +5, not
/// 0x10): each
/// part's `Poly_rgb`, which scales what lights it. The parts it leaves keep
/// theirs.
pub const BURNT_PART_RGB: [(usize, u32); 11] = [
    (0, 0x40_4040),
    (1, 0x48_4848),
    (2, 0x70_7070),
    (5, 0x70_7070),
    (8, 0x50_5050),
    (9, 0x50_5050),
    (10, 0x48_4848),
    (11, 0x40_4040),
    (12, 0x50_5050),
    (13, 0x40_4040),
    (14, 0x40_4040),
];

/// `FUN_00456780`'s writes to the parts' `Poly_rgb`.
pub fn burn_parts(part_rgb: &mut [u32; 32]) {
    for (part, rgb) in BURNT_PART_RGB {
        part_rgb[part] = rgb;
    }
}

/// `Em10_Scenario`'s charring, every fourth tick of a burnt body's: the
/// first 15 parts' `Poly_rgb` each down by `0x10101`, until the first part's
/// red is `0x10`.
pub fn char_parts(part_rgb: &mut [u32; 32]) {
    if part_rgb[0] & 0xFF == 0x10 {
        return;
    }
    for rgb in &mut part_rgb[..15] {
        *rgb = rgb.wrapping_sub(0x1_0101);
    }
}

/// `Weapon_at_ck`'s end: what a shot does to the zombie it found. `from` is the
/// shooter's position.
pub fn take_hit(
    character: &mut Character,
    zombie: &mut Zombie,
    hit: &crate::weapon2::Hit,
    from: [i32; 3],
) {
    zombie.life = zombie.life.wrapping_sub(hit.damage);
    zombie.shot_high = hit.high;
    let dead = zombie.life < 0;
    // `Tmp_routine = Routine` (`0x4D3BA1`), at each hit: a second one before
    // the body's move saves the first's.
    zombie.last_routine = character.work.routine;
    character.work.routine = [if dead { 3 } else { 2 }, hit.weapon, 0, 0];
    let region = usize::from(2 - hit.region.min(2));
    let left = zombie.d_life[region].wrapping_sub(hit.stun);
    zombie.d_life[region] = if (left as i8) < 0 { 0xFF } else { left };
    let body = &character.body;
    let direction = i32::from(direction_ck(from[0], from[2], body.pos[0], body.pos[2]));
    let side = direction - i32::from(body.angle as i16);
    let mut flags = hit.flags;
    if (side + 0x400) & 0xFFF < 0x800 {
        flags |= 0x20;
    }
    if (side + 0x600) & 0xFFF < 0x400 {
        flags |= 0x40;
    }
    if (side - 0x200) & 0xFFF < 0x400 {
        flags |= 0x80;
    }
    zombie.damage_flg = flags;
    zombie.damage_no = hit.band * 3 + hit.region;
    zombie.damage_cnt = (zombie.damage_cnt & 0x80) | hit.count;
}

/// The routines of a body the bowgun hit (`0xc02`) and killed (`0xc03`),
/// which a `FUN_004d7e30` doesn't keep.
const BOLT_HIT: [u8; 4] = [2, 0xC, 0, 0];
const BOLT_KILL: [u8; 4] = [3, 0xC, 0, 0];

/// What a `FUN_004d7e30` writes to a body it tested or hit.
pub fn take_blast(
    character: &mut Character,
    zombie: &mut Zombie,
    blast: &crate::weapon2::BlastEffect,
) {
    let hit = match blast {
        crate::weapon2::BlastEffect::Tested(_) => {
            zombie.damage_flg &= 0xFF00;
            return;
        }
        crate::weapon2::BlastEffect::Hit(hit) => hit,
    };
    zombie.life = zombie.life.wrapping_sub(hit.damage);
    let dead = zombie.life < 0;
    // `0x4D810A`, as `Weapon_at_ck`'s, unless what the blast found is a
    // bolt's hit (and, for a search that stops at the first body, a bolt's
    // kill).
    let found = character.work.routine;
    if found != BOLT_HIT && (hit.every || found != BOLT_KILL) {
        zombie.last_routine = found;
    }
    character.work.routine = [if dead { 3 } else { 2 }, hit.weapon, 0, 0];
    zombie.damage_flg = zombie.damage_flg & 0xFF00 | u16::from(hit.flags);
    zombie.damage_no = hit.damage_no;
    zombie.damage_cnt = (zombie.damage_cnt & 0x80) | hit.count;
}

impl Zombie {
    /// The script's fields, for another work that reads them.
    pub fn vars(&self) -> [i32; VARS] {
        self.vars.0
    }

    /// Set one of the script's fields from outside its run.
    pub fn set_var(&mut self, index: usize, value: i32) {
        if let Some(var) = self.vars.get_mut(index) {
            *var = value;
        }
    }

    /// `+0x150`, which `Set_enemy_work` starts at the room's enemy count.
    pub fn set_sight_turn(&mut self, turn: u8) {
        self.sight_turn = turn;
    }

    /// Whether its last look found the player.
    #[cfg(test)]
    pub(crate) fn in_sight(&self) -> bool {
        self.status & STATUS_IN_SIGHT != 0
    }

    /// `+0x150`, `Root_ck`'s turn.
    #[cfg(test)]
    pub fn sight_turn(&self) -> u8 {
        self.sight_turn
    }

    /// `+0x150`, `Root_ck`'s turn, for the trace's `rc`.
    pub fn root_turn(&self) -> u8 {
        self.sight_turn
    }
}

/// The slot's first state: what `Sce_em_set` leaves.
pub fn spawned(slot: u8, floor: u8, model_type: u8) -> Zombie {
    Zombie {
        sight_turn: slot.wrapping_add(2) & 7,
        floor,
        model_type,
        ..Zombie::default()
    }
}

impl Zombie {
    /// G3's grip on a knocked-back player (`0x49a890`): where the part its
    /// frame names was drawn, x and z.
    pub(crate) fn g3_grip(&self) -> Option<[i32; 2]> {
        self.grip
    }

    /// The grip from the parts as the last draw left them, on this tick's
    /// frame.
    fn g3_grip_from_drawn(&self) -> Option<[i32; 2]> {
        let part = *G3_GRIP_PARTS.get(usize::try_from(self.vars[G3_GRIP]).ok()?)?;
        if part == 0 {
            return None;
        }
        let matrix = self.parts.get(part).copied().flatten()?;
        Some([matrix.t[0], matrix.t[2]])
    }

    /// What `FUN_00453510` and `FUN_0045a880` check of a zombie before they throw
    /// it back: alive, standing, with no hit's count or lock running
    /// (`+0x1D3`), not thrown already. `Type`'s `0x2000` is a zombie on the
    /// floor.
    pub fn can_be_knocked(&self, kind: u16) -> bool {
        self.life >= 0
            && kind & 1 == 0
            && self.damage_cnt == 0
            && self.flags & FLAG_THROWN == 0
            && kind & 0x2000 == 0
    }

    /// `+0x16b`: which way the zombie goes.
    pub fn knocked(&mut self, back: bool) {
        self.timers.3 = i8::from(back);
    }
}

/// What a script called to the others of its id.
#[derive(Debug, Clone, Copy)]
pub struct KinCall {
    /// The field to read and to add to, and the bits there that keep one out.
    pub flags: usize,
    pub skip: i32,
    pub bits: i32,
    /// Fields that go to 0.
    pub clear: [usize; 2],
}

impl Zombie {
    /// Hear what another of its id called.
    pub fn hear(&mut self, call: &KinCall) {
        if self.vars[call.flags] & call.skip == 0 {
            self.vars[call.flags] |= call.bits;
            for field in call.clear {
                self.vars[field] = 0;
            }
        }
    }
}

/// The ivy a vine grew from, as it stood after its own run this tick.
#[derive(Debug, Clone)]
pub struct ParentView {
    pub vars: [i32; VARS],
    pub pos: [i32; 3],
    pub angle: u16,
    pub life: i16,
    pub kind: u16,
    pub routine: [u8; 4],
    /// [`player2::Work::ground`].
    pub ground: i16,
    pub(crate) parts: Vec<Option<player2::Matrix>>,
    /// Each part's own rotation this tick (`+0x68`).
    pub rotations: Vec<[i16; 3]>,
    pub be_flg: u32,
}

/// What a script reads of `enemy_work[0]`, whoever is in it (a scene
/// character, such as Ben, or an enemy).
#[derive(Debug, Clone, Default)]
pub struct Work0View {
    pub(crate) parts: Vec<Option<player2::Matrix>>,
    /// `Cdir_y`.
    pub angle: u16,
    /// `Pos_x`, `Pos_y` and `Pos_z`.
    pub pos: [i32; 3],
    /// `Life`.
    pub life: i16,
}

/// What a script wrote in another work (`enemy_work[slot]`), in the order
/// it wrote: G5's body starts its tentacles' routines, and they answer in
/// its fields. Each is done when the script's run is over, before the next
/// work runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotWrite {
    /// `Routine_0` to `Routine_3`, the dword at `+4`.
    Routines { slot: usize, routines: [u8; 4] },
    /// One of `Routine_0` to `Routine_3`.
    Routine {
        slot: usize,
        index: usize,
        value: u8,
    },
    /// One of its script's fields.
    Var {
        slot: usize,
        index: usize,
        value: i32,
    },
    /// Bits of one of its script's fields: `clear` dropped, then `set` raised.
    VarBits {
        slot: usize,
        index: usize,
        clear: i32,
        set: i32,
    },
    /// Bits of its `Be_flg`: `clear` dropped, then `set` raised.
    BeBits { slot: usize, clear: u32, set: u32 },
}

impl SlotWrite {
    pub fn slot(&self) -> usize {
        match *self {
            SlotWrite::Routines { slot, .. }
            | SlotWrite::Routine { slot, .. }
            | SlotWrite::Var { slot, .. }
            | SlotWrite::VarBits { slot, .. }
            | SlotWrite::BeBits { slot, .. } => slot,
        }
    }

    /// Do the write on the work it names.
    pub fn apply(&self, be_flg: &mut u32, work: &mut player2::Work, zombie: &mut Zombie) {
        match *self {
            SlotWrite::BeBits { clear, set, .. } => *be_flg = (*be_flg & !clear) | set,
            SlotWrite::Routines { routines, .. } => work.routine = routines,
            SlotWrite::Routine { index, value, .. } => {
                if let Some(routine) = work.routine.get_mut(index) {
                    *routine = value;
                }
            }
            SlotWrite::Var { index, value, .. } => zombie.set_var(index, value),
            SlotWrite::VarBits {
                index, clear, set, ..
            } => {
                let value = zombie.vars().get(index).copied().unwrap_or(0);
                zombie.set_var(index, (value & !clear) | set);
            }
        }
    }
}

/// A work `Set_enemy_work` gave a script: its slot, and what the script set
/// in it before its first run.
#[derive(Debug, Clone)]
pub struct Spawn {
    pub slot: usize,
    pub id: u8,
    pub kind: u16,
    pub vars: Vec<(usize, i32)>,
    /// A dead work of the id taken back, rather than a copy of the last.
    pub reused: bool,
    /// Where it goes and which way it faces, if the script said.
    pub place: Option<([i32; 3], u16)>,
    /// The id's routine runs on it at once, before the rest of the tick:
    /// `FUN_004732a0`'s call of `Em_26` on each young spider it sends.
    pub run_now: bool,
    /// `Be_flg` bits the caller ORs into the new work as it takes it: the
    /// larvae's nest gives its own 0x2000 (`FUN_004b11a0`).
    pub be_flg: u32,
    /// `nFloor` the caller writes into the new work, where the copy's would
    /// be the last of the id's: the ivy gives its vines its own.
    pub floor: Option<u8>,
}

/// The new game's choice as play reads it: the title's HARD (`hard_mode`,
/// `0x6805B1`) and ARRANGE MODE's `censorship_off` (`0x6805B3`), and
/// Extreme Battle's level (`WORD_0098EB22`, script variable 31), 0 in the
/// other games.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Difficulty {
    pub hard: bool,
    pub uncensored: bool,
    pub level: i16,
}

/// The rest of the game, as a zombie sees it.
pub struct World<'a> {
    /// `Ck_em_id`: how many others of this id are in the room.
    pub same_id: u8,
    pub room_enemy: &'a mut u8,
    /// `Em30_me_tate` (`0x68961C`): the shots the vines alone have taken.
    pub vine_hits: &'a mut u32,
    /// Where a script faced the player.
    pub turn_player: Option<u16>,
    pub player: [i32; 3],
    pub player_neck: Option<[i32; 3]>,
    pub player_floor: u8,
    pub slot: usize,
    pub pl: &'a mut Work,
    pub player_angle: u16,
    pub player_life: &'a mut i16,
    /// `Gacha_ch`: a button mashed this tick.
    pub gacha: bool,
    /// `Key_trg` (`0x988608`): the keys that rose this tick.
    pub key_trg: u16,
    /// The raw pad's buttons that rose this tick (`0x9885FE`), START too.
    pub pad_trg: u16,
    /// `Key`: the keys held, as `Pad_set` maps them.
    pub key: u16,
    /// `Id`, which picks how a crawler's end looks.
    pub player_id: u8,
    /// The slots this zombie's stumble ran into, each with where its sound
    /// lies in [`Zombie::sounds`].
    pub knocks: Vec<(u8, usize)>,
    /// `WORD_00989eee`: the noises the player made.
    pub noise: u16,
    pub rnd: &'a mut Rnd,
    /// `splayer_work` is in play.
    pub partner: bool,
    /// `fg_system`'s easy bit.
    pub easy: bool,
    /// `hard_mode` and `censorship_off`, which `Em10_Init` and
    /// `Pl_life_down` read.
    pub difficulty: Difficulty,
    /// `BYTE_00989eeb`: how many enemies the room has.
    pub enemies: u8,
    pub stopped: bool,
    /// Every other body in play, `player_work`'s order.
    pub bodies: &'a [Oba],
    pub guides: &'a [Guide],
    /// The rows past them that a route search reads.
    pub guides_past: &'a [(u8, Guide)],
    /// What `kara_rootck2`'s frame holds before it runs.
    pub root_stack: RootStack,
    pub sca: &'a [ScaRect],
    pub effects: &'a mut crate::esp2::Effects,
    /// `DAT_00989ffe`: the player's weapon.
    pub weapon: u8,
    /// `IsScenarioClaire`.
    pub claire: bool,
    /// What this tick's script told the others of its id.
    pub kin: Vec<KinCall>,
    /// `DWORD_006894f8`: the `Work_no` of the licker whose tongue is out.
    pub tongue_owner: &'a mut u8,
    /// The weights in the data of the lickers' two models, `Em_22`'s and
    /// `Em_24`'s.
    pub tongue_weights: &'a mut [licker::TongueWeights; 2],
    /// `BYTE_00689610`: `Em_2D`'s wait before the next wake groan.
    pub em2d_groan: &'a mut u8,
    /// The cockroaches' globals (`Re2State::swarm`).
    pub swarm: &'a mut [u32; 4],
    /// `fg_common`'s `0xa4`, which takes some life off a licker.
    pub common_a4: bool,
    /// The cut whose view quad `DWORD_00988630` holds: the one the last tick's
    /// `Swap_Cbuff` loaded (`Bg_loadPC`), not one this tick changed to.
    pub shown_cut: usize,
    /// `DWORD_009888d8`'s low byte: which draw buffer this frame fills.
    pub draw_buffer: u8,
    /// `(scd_var_stage + 1) * 0x100 + scd_var_room`.
    pub room_code: u16,
    /// A script moved `player` along the floor.
    pub player_moved: bool,
    /// A script set the height of `player` too.
    pub player_lifted: bool,
    /// `Key`'s bits an enemy's move raised and dropped: `Player_move`, which
    /// `Game_loop` runs after the enemies, reads them so.
    pub key_or: u16,
    pub key_clear: u16,
    /// `Tama_ck_i` of the weapon in hand: it has a round.
    pub loaded: bool,
    /// `Tama_ck_i` also raises `fg_status`'s `0x800000` for it: a count that
    /// never runs out.
    pub endless: bool,
    /// `Xa_play(0, no)`: the stage's voice an enemy's move started.
    pub xa: Option<u8>,
    /// Bits a script set in `fg_status`'s first word.
    pub status_or: u32,
    /// Where the body a script's `Sce_free3` names stands.
    pub scene_target: [i32; 3],
    /// The pack the behaviour scripts come from, and their VM. `None` parks them.
    pub pack: &'a crate::pack::Pack,
    pub lua: Option<&'a mut crate::enemy::LuaEnemyHost>,
    /// The ivy this vine grew from.
    pub parent: Option<ParentView>,
    /// The `Workm` of the part [`Zombie::hung`] hangs on, when it is
    /// another work's, as this frame draws it.
    pub(crate) hung_on: Option<player2::Matrix>,
    /// `enemy_work[0]` for the G embryo, which rides on it (`FUN_00474b80`),
    /// and for G5's tentacles, which ride on its body there: its parts as
    /// the last draw left them, its facing and its place.
    pub work0: Option<Work0View>,
    /// `Routine_0` to `Routine_2` a script wrote in `enemy_work[0]`.
    pub work0_routines: Option<[u8; 3]>,
    /// What a script wrote in other works, in order.
    pub slot_writes: Vec<SlotWrite>,
    /// The works `Set_enemy_work` walks, in `player_work`'s order of the enemy
    /// slots: each one's id and whether it's in play.
    pub works: Vec<(usize, Option<u8>, bool)>,
    /// What `Set_enemy_work` gave out this tick.
    pub spawns: Vec<Spawn>,
    /// The slots whose `Be_flg` this tick's script cleared outright
    /// (`*(undefined4 *)enemy_work[n] = 0`), taking them out of play.
    pub freed: Vec<usize>,
    /// The script took its own work out of play (`Kill_enemy_work`).
    pub killed: bool,
    /// The bodies `Em10_Die` counted this tick (`0x98E9B8`, the kills).
    pub kills: u16,
    /// The room's water areas, for `Water_ck`. Only a spider's world has them.
    pub water: Vec<WaterArea>,
    /// The flag banks as the enemy's turn began. Only the worlds of the
    /// alligator, the ivies, the Super Tyrant, the giant spider and the larva
    /// have them.
    pub banks: Vec<[u32; 8]>,
    /// Flags a script set or cleared: bank, index and `set`'s operation.
    pub flag_ops: Vec<(u8, u8, u8)>,
    /// Bits a script cleared in `fg_status`'s first word.
    pub status_and_not: u32,
    /// `BYTE_0098F07A`, the frames' rate, as a script set it: slowed or back
    /// at play's.
    pub slow_frames: Option<bool>,
    /// `Cut_change`: the camera cut a script switched to.
    pub cut: Option<u8>,
    /// `BYTE_0098f07b = 1`: the cut's load, which `Swap_Cbuff` runs even
    /// while the aim holds the view.
    pub cut_load: bool,
    /// What a script wrote to a light of the camera in use: the light's index
    /// and the change.
    pub lights: Vec<(u8, crate::scd2::host::LightChange)>,
    /// The room's objects (`obj_model_set`). Only the alligator's world has
    /// them.
    pub objects: Vec<RoomObject>,
    /// A script pointed the player's `pSub1_kan_t_ptr` at this body's
    /// model's clips (its second bank), for `Pl_damage`'s falls.
    pub sub1: bool,
    /// `scd_var_cut` as the characters' pass reads it.
    pub camera_cut: u8,
    /// Room objects a script took away.
    pub hidden_objects: Vec<usize>,
    /// Where `Em_Zombie`'s `Root_ck` heads: the partner when she has this
    /// zombie first on her list, else the player.
    pub root_target: [i32; 3],
    /// `L_spl` and `Dir_spl`, as the partner's `Spl_enemy_ck` left them.
    pub l_spl: u32,
    pub dir_spl: u16,
    /// `splayer_work`, with a character in it.
    pub splayer: Option<Splayer>,
}

/// What an enemy reads of `splayer_work` and writes to it, which goes back to
/// the partner's character after the enemy's tick.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Splayer {
    /// `fg_status`'s `0x10000000`: the partner is with the player.
    pub with_player: bool,
    pub pos: [i32; 3],
    /// `Cdir_y`.
    pub angle: u16,
    /// `nFloor`.
    pub floor: u8,
    /// `Atd[0]`'s `At_w`.
    pub at_w: u16,
    pub be_flg: u32,
    /// `Routine_0` to `Routine_3`.
    pub routine: [u8; 4],
    /// `+0x1D3`, whose `0x80` holds off another bite.
    pub damage_cnt: u8,
    /// `Life` (`+0x156`).
    pub life: i16,
    /// `saved_splayer_health`.
    pub saved_life: i16,
}

impl Splayer {
    /// `Cdir_ck` of a body facing `angle` on the partner.
    pub fn cdir_ck(&self, angle: u16) -> bool {
        self.angle.wrapping_sub(angle).wrapping_add(0x400) & 0xFFF < 0x800
    }

    /// `Spl_life_down` (`0x4F5FE0`) by a body facing `angle`: nothing while
    /// her `+0x1D3` is set at all, else `down` off her life and the saved one,
    /// and her stagger. `mode`'s 1 keeps the life at 0, and its 2 takes the
    /// staggers of the lower table and gives `Cdir_ck`; with neither, a life
    /// below 0 starts her death and gives 2.
    pub fn life_down(&mut self, angle: u16, down: i16, mode: u8) -> u8 {
        if self.damage_cnt != 0 {
            return 0;
        }
        self.life = self.life.wrapping_sub(down);
        self.saved_life = self.saved_life.wrapping_sub(down);
        let behind = u8::from(self.cdir_ck(angle));
        let low = if mode & 2 != 0 { 2 } else { 0 };
        self.routine = [2, low + behind, 0, 0];
        if mode & 1 != 0 {
            if self.life < 0 {
                self.life = 0;
                self.saved_life = 0;
            }
            return 0;
        }
        if mode != 0 {
            return behind;
        }
        if self.life < 0 {
            self.routine = [3, 0, 0, 0];
            return 2;
        }
        0
    }

    /// The end of `FUN_00473100` with 1 (the giant spider's bite) and of
    /// `FUN_004AFF20` (the moth's blow, whose `down` is 0): `Spl_life_down`,
    /// then `Routine_0` 3 (`FUN_004B0050`) if it gives 2, or the low stagger
    /// and `+0x1D3`'s `0x80` (`FUN_0045FB00`).
    pub fn bitten(&mut self, angle: u16, down: i16) {
        if self.life_down(angle, down, 0) == 2 {
            self.routine = [3, 0, 0, 0];
        } else {
            self.routine = [2, 2 + u8::from(self.cdir_ck(angle)), 0, 0];
            self.damage_cnt |= 0x80;
        }
    }
}

/// A water area (`aot_set` kind 7) as `Water_ck` reads it from `aot_table`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaterArea {
    /// The box: `x`, `z`, `width`, `depth`.
    pub zone: [i16; 4],
    /// A four-point area's corners, which replace the box.
    pub quad: Option<[[i16; 2]; 4]>,
    /// The water's level, the area's first word.
    pub level: i16,
}

/// `FUN_004727e0`, which `Em_25` runs after its collision checks: the
/// spider's shadow, by its state (`+0x225`). `wet` is whether `Water_ck`
/// finds water at its `x` and `z`. On the floor (0) `Be_flg`'s 0x400, which
/// hides the shadow (`MulKage`), is up over water and down otherwise; on a
/// wall or the ceiling (1) it is up. A dead spider (2) keeps what it had
/// while it is over water; out of it the shadow shows again as its pool of
/// blood (3), `Timer3` (`+0x16b`) counting 0x5A ticks in which each half
/// grows by 8, and then it is done (4).
fn spider_shadow(z: &mut Zombie, be_flg: &mut u32, wet: bool) {
    match z.vars[SPIDER_SHADOW] {
        0 if !wet => *be_flg &= !BE_NO_SHADOW,
        0 | 1 => *be_flg |= BE_NO_SHADOW,
        2 if !wet => {
            z.vars[SPIDER_SHADOW] = 3;
            z.shadow_color = Some(SPIDER_POOL_COLOR);
            z.timers.3 = 0x5A;
            *be_flg &= !BE_NO_SHADOW;
            spider_pool_grow(z);
        }
        3 => spider_pool_grow(z),
        _ => {}
    }
}

/// `FUN_004727e0`'s state 3: the pool's halves grow by 8, and `Timer3`
/// counts down to the state's end.
fn spider_pool_grow(z: &mut Zombie) {
    for half in [&mut z.shadow_half, &mut z.shadow_half_z]
        .into_iter()
        .flatten()
    {
        *half += 8;
    }
    z.timers.3 = z.timers.3.wrapping_sub(1);
    if z.timers.3 == 0 {
        z.vars[SPIDER_SHADOW] = 4;
    }
}

/// `Water_ck`: the level of the first water area over `(x, z)`, or 0. A box
/// is `Hit_ck_box`'s unsigned test, a four-point area `Hit_ck_point4`'s.
pub fn water_ck(areas: &[WaterArea], x: i32, z: i32) -> i16 {
    for area in areas {
        let inside = match area.quad {
            Some(corners) => crate::state::Zone {
                corners,
                ..crate::state::Zone::default()
            }
            .contains_signed(x, z),
            None => {
                let [left, near, width, depth] = area.zone;
                (x.wrapping_sub(i32::from(left)) as u32) <= u32::from(width as u16)
                    && (z.wrapping_sub(i32::from(near)) as u32) <= u32::from(depth as u16)
            }
        };
        if inside {
            return area.level;
        }
    }
    0
}

impl World<'_> {
    /// The player's `Cdir_y` as this body reads it: what it has itself
    /// written this tick ([`Self::turn_player`]), which the original stores
    /// at once, or the facing it found.
    pub(crate) fn player_facing(&self) -> u16 {
        self.turn_player.unwrap_or(self.player_angle)
    }

    /// [`Self::bodies`] with the works this body's own routine has just grown,
    /// which `Oba_ck_em` finds in play. `Set_enemy_work` copied the boxes of the
    /// last of the id, from where that one's `Oba_set_ofs` put it, and gave
    /// them a `Be_flg` of 1: until its own init a vine pushes its ivy out of
    /// where the vine it's a copy of hangs (room D09's). One run at once has
    /// its own box by now, and `Em37_Set_enemy_work` copies its maker, whose
    /// box pushes nothing off itself.
    fn bodies_now(&self) -> Vec<Oba> {
        let mut bodies = self.bodies.to_vec();
        let grown = |slot: usize| self.spawns.iter().any(|spawn| spawn.slot == slot);
        for spawn in &self.spawns {
            if spawn.reused || spawn.run_now || spawn.id == G5_ARM_ID {
                continue;
            }
            let last = self
                .works
                .iter()
                .rev()
                .find(|&&(slot, id, in_play)| in_play && id == Some(spawn.id) && !grown(slot));
            let Some(&(copied, ..)) = last else {
                continue;
            };
            let slot = spawn.slot as u8;
            let boxes = self
                .bodies
                .iter()
                .filter(|body| usize::from(body.slot) == copied)
                .map(|body| Oba {
                    slot,
                    be_flg: 1 | spawn.be_flg,
                    pos: spawn.place.map_or(body.pos, |(pos, _)| pos),
                    ..*body
                });
            let after = bodies
                .iter()
                .rposition(|body| !in_enemy_work(body.slot) || body.slot < slot);
            let at = after.map_or(0, |index| index + 1);
            bodies.splice(at..at, boxes);
        }
        bodies
    }

    /// `Set_enemy_work(id)`: a dead work of the id, else a new one past the last
    /// in play, copied from the last of the id. `None` with neither.
    pub fn set_enemy_work(&mut self, id: u8) -> Option<(usize, bool)> {
        let mut template = false;
        for entry in &mut self.works {
            if entry.1 == Some(id) {
                template = true;
                if !entry.2 {
                    entry.2 = true;
                    return Some((entry.0, true));
                }
            }
        }
        if !template {
            return None;
        }
        let entry = self.works.iter_mut().find(|entry| !entry.2)?;
        entry.1 = Some(id);
        entry.2 = true;
        Some((entry.0, false))
    }
}

/// `ApplyMatrixSV` of `point` (shorts) on `matrix`'s turn, plus its place:
/// where the G embryo sits on its host's part.
pub(crate) fn point_on(matrix: &player2::Matrix, point: [i16; 3]) -> [i32; 3] {
    let mut turn = *matrix;
    turn.t = [0; 3];
    let turned = crate::esp2::apply_matrix(&turn, point);
    std::array::from_fn(|axis| i32::from(turned[axis]) + matrix.t[axis])
}

/// Where `Sca_ck_em` tests a body at `pos`: `Atd[0]`'s `X` and `Z`, which
/// `Oba_set_ofs` puts `ahead` of it, or where they were when `nOba` is 0.
fn sca_point(z: &Zombie, pos: [i32; 3], [ahead_x, ahead_z]: [i32; 2]) -> [i32; 2] {
    if z.no_oba {
        [z.atd.at[0], z.atd.at[2]]
    } else {
        [pos[0] + ahead_x, pos[2] + ahead_z]
    }
}

/// `Sca_ck_hit` with the room's objects at `at`, with `0x400` and no radius,
/// as `Game_loop` finds an enemy's `Ground`.
fn enemy_ground(
    sca: Option<&crate::state::Sca>,
    objects: &[crate::objects::ObjectRecord],
    at: [i32; 3],
) -> i32 {
    crate::objects::sca_ck_hit(sca, objects, at, 0, MASK).height
}

/// `Em_34`'s `Atd[1]`: `FUN_0049b920`'s box, 1000 wide, at part 0x1a's
/// `Workm.t` as the last draw left it (the body's place before any draw),
/// with `Oba_set_ofs`'s `Y`. Its `Ofs_y` and `At_h` are the body box's:
/// -2000 and 2000 from the init, -1500 and 1500 once it changes
/// (`FUN_0049bf30`).
fn g4_head_box(pos: [i32; 3], head: Option<[i32; 3]>, body: &Atd) -> Atd {
    let (ofs_y, at_w, at_h) = (body.ofs_y, G4_HEAD_WIDTH, body.at_h);
    let at = head.unwrap_or(pos);
    Atd {
        ofs_x: 0,
        ofs_y,
        at_w,
        at_h,
        w: at_w,
        at: [at[0], pos[1] + i32::from(ofs_y), at[2]],
    }
}

/// `Em_36`'s `Atd[1]`, the core's box (`Em36_Init`, `0x4a4760`): 1300 wide
/// and 1500 high, `ofs_x` ahead of the body the way it faces and 1500 up,
/// where `Oba_set_ofs` puts it.
fn g5_core_box(pos: [i32; 3], angle: u16, ofs_x: i16) -> Atd {
    let along = i32::from(ofs_x);
    let angle = i32::from(angle);
    Atd {
        ofs_x,
        ofs_y: -1500,
        at_w: 1300,
        at_h: 1500,
        w: 1300,
        at: [
            pos[0] + ((along * player2::rcos(angle)) >> 12),
            pos[1] - 1500,
            pos[2] + ((-along * player2::rsin(angle)) >> 12),
        ],
    }
}

/// Where `Em_34` reads `Atd[1]`'s `X` and `Z`: part 0x1a's `Workm.t`, which
/// is the last draw's ([`Zombie::drawn`]), not this tick's pose; the pose
/// before any draw.
fn g4_head(z: &Zombie) -> Option<[i32; 3]> {
    let pose = z.parts.get(G4_NECK).copied().flatten();
    z.bomb_start(G4_NECK, pose).map(|matrix| matrix.t)
}

/// `Em_34`'s `Sca_ck_em`: the zombies' `0x400`, or `0x600` on a tick its
/// routine raised `+0x21a`'s `0x40`.
fn g4_sca_mask(flags: u16) -> u16 {
    if flags & G4_SCA_WIDE != 0 {
        0x600
    } else {
        MASK
    }
}

/// `Em_34` after `Sca_ck_em`: `+0x21a`'s `0x40` clears, the body box's
/// `At_w`, `At_d`, `W` and `D` grow by 10 toward 0x578 unless `+0x21a`'s
/// `0x1000`, and `Be_flg`'s `0x400` ([`BE_NO_SHADOW`]) is whether `Ground`
/// isn't 0.
fn g4_after_sca(z: &mut Zombie, be_flg: &mut u32, ground: i32) {
    z.flags &= !G4_SCA_WIDE;
    if z.flags & G4_BOX_HELD == 0 && z.atd.at_w < G4_BOX_FULL {
        z.atd.at_w += 10;
        z.atd.w += 10;
    }
    *be_flg &= !BE_NO_SHADOW;
    if ground as i16 != 0 {
        *be_flg |= BE_NO_SHADOW;
    }
}

/// One tick's zombie: the state the original keeps in the work and globals.
struct Em<'a, 'b, 'c> {
    mover: Mover<'a, 'b>,
    z: &'a mut Zombie,
    be_flg: &'a mut u32,
    world: &'a mut World<'c>,
    distance: i32,
    /// Where the body was when its move began.
    old_pos: [i32; 3],
    /// `FUN_00458d40`'s two arms, as they stood before its clip.
    kept_arms: [Option<player2::Matrix>; 2],
}

/// `Em_Zombie`. The caller has set `L_pl`'s position; `init` is `Em_init_move`'s
/// call, which comes before anyone has moved.
pub fn em_zombie(
    character: &mut Character,
    zombie: &mut Zombie,
    tick: &Tick<'_>,
    world: &mut World<'_>,
) {
    let Character {
        work, body, be_flg, ..
    } = character;
    let distance = square_root0(
        (body.pos[2] - world.player[2]).wrapping_mul(body.pos[2] - world.player[2])
            + (body.pos[0] - world.player[0]).wrapping_mul(body.pos[0] - world.player[0]),
    );
    let old_pos = body.pos;
    let mut em = Em {
        mover: Mover::new(work, body, tick),
        z: zombie,
        be_flg,
        world,
        distance,
        kept_arms: [None; 2],
        old_pos,
    };
    em.z.rest_on(tick.skeleton);
    // The scripts run first, and `Workm` stops following the skeleton from
    // what the last tick left there. `Sce_parts_down` is the script's on
    // whichever work it has: room 500's shoots a claw off G2.
    let mover = &em.mover;
    let hidden = mover.work.hidden_parts;
    em.z.take_script_drops(&mover.tick.skeleton.children, hidden, |part| {
        mover.part_matrix(part)
    });
    if let Some(mut body) = em.z.licker.take() {
        licker::run(&mut em, &mut body);
        em.z.licker = Some(body);
    } else {
        em.run();
    }
    em.z.placed = em.sized_places();
    em.z.pose_tree = em.drawn_tree();
    let hidden = em.mover.work.hidden_parts;
    em.z.redraw(hidden);
    let own = em.world.slot;
    let hung_on = em.world.hung_on;
    em.z.draw_hung(own, hung_on);
}

impl Em<'_, '_, '_> {
    /// The ground at `at` ([`enemy_ground`]).
    fn ground_at(&self, at: [i32; 3]) -> i32 {
        let tick = &self.mover.tick;
        enemy_ground(tick.room.sca.as_ref(), tick.objects, at)
    }

    /// `Ground`, as the last tick's draw left it.
    fn ground(&self) -> i32 {
        i32::from(self.mover.work.ground)
    }

    fn work(&mut self) -> &mut Work {
        self.mover.work
    }

    /// `Snd_se_enem(slot, self)`: the second enemy type's half of the bank
    /// while `Be_flg` has 0x2000, as it stands at the call.
    fn snd_se_enem(&mut self, slot: u8) {
        let second = if *self.be_flg & 0x2000 != 0 { 0x10 } else { 0 };
        self.z
            .sounds
            .push((slot.wrapping_add(second), self.mover.player.pos));
    }

    /// `Em_20`, which leaves the rest to its script.
    fn run_dog(&mut self) {
        if self.world.stopped {
            return;
        }
        if self.z.damage_cnt & 0x7F != 0 {
            self.z.damage_cnt -= 1;
        }
        let before = self.mover.player.pos;
        self.old_pos = before;
        self.z.vars[DOG_GROUND] = self.ground();
        // Its `Workm`: the jaw hangs from the neck, whose turn the draw gives it
        // and `part_point` leaves out, and what moved the dog since that draw
        // didn't take the jaw along.
        let drawn = self.z.drawn_part(4).map(|jaw| jaw.t);
        if let Some([x, _, z]) = drawn.or_else(|| self.mover.part_point(4, [0, 0, 0])) {
            self.z.vars[DOG_JAW] = x;
            self.z.vars[DOG_JAW + 1] = z;
        }
        self.script();
        self.oba_ck_em();
        self.sca_ck_em();
        let body = self.mover.player.pos;
        if (body[0] == before[0] && body[2] == before[2]) || self.z.at_em_no != NO_BODY {
            self.z.vars[DOG_STUCK] = (self.z.vars[DOG_STUCK] + 1) & 0xFF;
        } else {
            self.z.vars[DOG_STUCK] = 0;
        }
    }

    /// `Em_21`, which leaves the rest to its script.
    fn run_crow(&mut self) {
        if self.world.stopped {
            return;
        }
        if self.z.damage_cnt & 0x7F != 0 {
            self.z.damage_cnt -= 1;
        }
        let before = self.mover.player.pos;
        self.old_pos = before;
        if self.work().routine[0] == 0 {
            // `FUN_0045fd50`, the init, finds its own under the body, with a
            // reach, and the shadow is sized by it before any draw.
            const REACH: i32 = 0xFA;
            let tick = &self.mover.tick;
            let sca = tick.room.sca.as_ref();
            let found = crate::objects::sca_ck_hit(sca, tick.objects, before, REACH, 0x400);
            self.work().ground = found.height as i16;
        }
        self.z.vars[DOG_GROUND] = self.ground();
        self.script();
        self.oba_ck_em();
        self.sca_ck_em();
    }

    /// `Em_2A`, which leaves the rest to its script.
    fn run_mrx(&mut self) {
        self.root_ck();
        if self.world.stopped {
            return;
        }
        if self.z.damage_cnt & 0x7F != 0 {
            self.z.damage_cnt -= 1;
        }
        let before = self.mover.player.pos;
        self.old_pos = before;
        self.z.vars[DOG_GROUND] = self.ground();
        for (hand, part) in [12, 15].into_iter().enumerate() {
            if let Some(point) = self.mover.part_point(part, [0, 0, 0]) {
                let at = MRX_HANDS + hand * 3;
                self.z.vars[at..at + 3].copy_from_slice(&point);
            }
        }
        self.script();
        // `+0x1fc` for a hit that lands by a way that doesn't keep it.
        self.z.last_routine = self.work().routine;
        self.oba_ck_em();
        self.sca_ck_em();
    }

    /// `Em_2B`, which leaves the rest to its script: `Root_ck` to the player
    /// on every tick, then, unless the room is stopped, `Damage_cnt`, the
    /// move, `Oba_ck_em` and `Sca_ck_em` (`0x400`).
    fn run_tyrant(&mut self) {
        self.root_ck();
        if self.world.stopped {
            return;
        }
        if self.z.damage_cnt & 0x7F != 0 {
            self.z.damage_cnt -= 1;
        }
        self.old_pos = self.mover.player.pos;
        // The parts' `Workm` as the last draw left them, after the player's
        // push: the claws' sweeps and the effects on them start there.
        self.z.parts = self.mover.posed_parts();
        self.script();
        // `+0x1fc`, the routines a shot finds, which a hit it shrugs off goes
        // back to.
        self.z.last_routine = self.work().routine;
        self.oba_ck_em();
        self.sca_ck_em();
    }

    /// `Em_25`, which leaves the rest to its script, then finds `nFloor` from
    /// its height and checks the others and the room with `0x600`.
    fn run_spider(&mut self) {
        // `Neck_no` 8 (`FUN_0046f0c0`), the joint its yaw turns.
        self.work().neck.joint = Some(SPIDER_NECK as u8);
        if self.world.stopped {
            if self.z.vars[SPIDER_FLOATS] != 0 {
                let [x, _, z] = self.mover.player.pos;
                let level = i32::from(water_ck(&self.world.water, x, z));
                self.mover.player.pos[1] = spider_float_stopped(level, self.ground());
            }
            return;
        }
        if self.z.damage_cnt & 0x7F != 0 {
            self.z.damage_cnt -= 1;
        }
        self.old_pos = self.mover.player.pos;
        if let Some([x, _, z]) = self.mover.part_point(12, [0, 0, 0]) {
            self.z.vars[SPIDER_FOOT] = x;
            self.z.vars[SPIDER_FOOT + 1] = z;
        }
        self.z.vars[SPIDER_GROUND] = self.ground();
        // The parts' `+0x5C` that `Game_loop`'s `Joint_trans` left, which a
        // hit's and a death's blood (`FUN_00472df0`) and the ceiling's spit
        // (`FUN_00472f70`) start from.
        self.z.parts = self.mover.posed_parts();
        self.script();
        self.z.floor = spider_floor(self.mover.player.pos[1]);
        self.oba_ck_em();
        self.sca_ck_masked(SPIDER_MASK);
        // `FUN_004727e0` tests the water where the checks left the body.
        let [x, _, z] = self.mover.player.pos;
        let wet = water_ck(&self.world.water, x, z) != 0;
        spider_shadow(self.z, self.be_flg, wet);
    }

    /// `Em_26`, which leaves the rest to its script, then finds `nFloor` from
    /// its height and, unless the script took the work out of play
    /// (`Kill_enemy_work`), checks the others and the room with `0x400`.
    fn run_young(&mut self) {
        if self.world.stopped {
            return;
        }
        if self.z.damage_cnt & 0x7F != 0 {
            self.z.damage_cnt -= 1;
        }
        self.old_pos = self.mover.player.pos;
        self.z.vars[YOUNG_GROUND] = self.ground();
        // Part 0's `+0x5C` as `Game_loop`'s `Joint_trans` left it, which
        // `FUN_00474110`'s effects start from.
        self.z.parts = self.mover.posed_parts();
        self.script();
        self.z.floor = spider_floor(self.mover.player.pos[1]);
        if *self.be_flg != 0 {
            self.oba_ck_em();
            self.sca_ck_masked(YOUNG_MASK);
        }
    }

    /// `Em_29`, which leaves the rest to its script, then places `Atd[0]` on
    /// the body (`Oba_set_ofs`). It runs neither `Oba_ck_em` nor `Sca_ck_em`,
    /// and its `Be_flg`'s `0x2` keeps the others' checks off it.
    fn run_roach(&mut self) {
        // On the player (`Routine_0..2` 1, 3, 1), `Pos` goes back to the
        // attach point's offset before the stop check: the last draw's
        // `Joint_trans2` turned it into the place in the world.
        if self.work().routine[..3] == [1, 3, 1]
            && let Some(local) = self.work().super_local.take()
        {
            self.mover.player.pos = local;
        }
        if self.world.stopped {
            return;
        }
        if self.z.damage_cnt & 0x7F != 0 {
            self.z.damage_cnt -= 1;
        }
        self.old_pos = self.mover.player.pos;
        self.script();
        self.oba_set_ofs();
    }

    /// `Em_27`: `Root_ck` toward the player before the stop test, then the
    /// script (the routine, the history of `Cdir_y` and `Em_seq_sound`), and,
    /// unless the script took the work out of play, `Oba_set_ofs` (it has no
    /// `Oba_ck_em`) and `Sca_ck_em` with `0x400`. `nFloor` stays as
    /// `Sce_em_set` left it: the 3 that one the adult spat is given as it
    /// lands (`0x476285`) is the floor of both the adult's rooms.
    fn run_embryo(&mut self) {
        self.root_ck();
        if self.world.stopped {
            return;
        }
        if self.z.damage_cnt & 0x7F != 0 {
            self.z.damage_cnt -= 1;
        }
        self.old_pos = self.mover.player.pos;
        self.z.vars[EMBRYO_GROUND] = self.ground();
        self.z.parts = self.mover.posed_parts();
        self.script();
        if *self.be_flg != 0 {
            self.oba_set_ofs();
            self.sca_ck_masked(EMBRYO_MASK);
        }
    }

    /// `Em_28`: `Root_ck` toward the player before the stop test, then the
    /// script (the counters, the move and the sound), `Oba_set_ofs`, the boxes
    /// of parts 3 and 0x12, `Oba_ck_hit` of every body against it and
    /// `Sca_ck_em` with `0x400`.
    fn run_adult(&mut self) {
        self.root_ck();
        if self.world.stopped {
            return;
        }
        if self.z.damage_cnt & 0x7F != 0 {
            self.z.damage_cnt -= 1;
        }
        self.old_pos = self.mover.player.pos;
        self.z.vars[DOG_GROUND] = self.ground();
        self.z.parts = self.mover.posed_parts();
        self.work().neck.joint = Some(ADULT_NECK as u8);
        self.work().neck.thirds = true;
        self.script();
        // What a hit while it hurts goes back to: the routines as a hit finds them.
        self.z.last_routine = self.work().routine;
        if *self.be_flg != 0 {
            self.oba_set_ofs();
            self.z.more_atd = adult_boxes(self.z, self.mover.player.pos[1]);
            self.sca_ck_masked(ADULT_MASK);
        }
    }

    /// `Em_23`, which leaves the rest to its script. It doesn't run
    /// `Sca_ck_em` or `Oba_ck_em`: its boxes push the others instead, at its
    /// own turn (`Oba_ck_hit` of each work against it, `0x468760`), where
    /// arklay's others leave its boxes at theirs.
    fn run_alligator(&mut self) {
        if self.world.stopped {
            return;
        }
        if self.z.damage_cnt & 0x7F != 0 {
            self.z.damage_cnt -= 1;
        }
        self.old_pos = self.mover.player.pos;
        // The parts as the last draw left them, which its boxes, its neck and
        // its reach (`FUN_00469750`) start from: a script's `pos_set` since
        // then doesn't move them.
        if self.z.parts.is_empty() {
            self.z.parts = self.mover.posed_parts();
        }
        // The head its blast throws is where `Parts_bomb` has it, and once
        // that is done with it, where it last was: the draw passes a hidden
        // part, whose `Workm` stays.
        for thrown in &self.z.thrown {
            if let Some(part) = self.z.parts.get_mut(usize::from(thrown.part)) {
                *part = Some(thrown.matrix);
            }
        }
        let hidden = self.mover.work.hidden_parts;
        for (part, kept) in self.z.parts.iter_mut().enumerate().take(32) {
            if hidden & 1 << part != 0
                && let Some(drawn) = self.z.drawn.get(part).copied().flatten()
            {
                *kept = Some(drawn);
            }
        }
        self.script();
        // What a hit that it shrugs off (`FUN_00469e20`) goes back to: the
        // original's `+0x1fc`, the routines as a hit finds them.
        self.z.last_routine = self.work().routine;
        self.alligator_atd();
        self.z.parts = if self.z.size.is_some() {
            let turn = self
                .z
                .drawn_turn(self.mover.player.angle, self.mover.work.super_matrix);
            self.mover.pose_tree(turn).compose(&[])
        } else {
            self.mover.posed_parts()
        };
    }

    /// `Em_23`'s `Oba_set_ofs`: its three boxes, each `Ofs` off along
    /// part 7 as the last draw left it (`Be_flg`'s `0x2000000`, with `Cdir`
    /// cleared). The init gives them their sizes.
    fn alligator_atd(&mut self) {
        let Some(Some(part)) = self.z.parts.get(ALLIGATOR_HEAD).copied() else {
            return;
        };
        let mut boxes = ALLIGATOR_BOXES;
        if self.z.vars[ALLIGATOR_AT_END] != 0 {
            boxes[1] = ALLIGATOR_END_BOX;
        }
        let boxes = boxes.map(|(ofs, at_w)| {
            let [ofs_x, ofs_y, _] = ofs;
            let ofs = ofs.map(i32::from);
            let at = std::array::from_fn(|axis| {
                let turned: i32 = (0..3).map(|i| i32::from(part.m[axis][i]) * ofs[i]).sum();
                part.t[axis] + (turned >> 12)
            });
            Atd {
                ofs_x,
                ofs_y,
                at_w,
                at_h: 2000,
                w: at_w,
                at,
            }
        });
        let [first, rest @ ..] = boxes;
        self.z.atd = first;
        self.z.more_atd = rest.to_vec();
    }

    /// `FUN_004697f0`'s bite: object `index` hangs on `part` as the last draw
    /// left both (`MulLMatrix` of their matrices, `pSuper`), its `Cdir` from
    /// `Rot_add_matrix`.
    fn hang_object(&mut self, index: usize, part: u8) {
        let parent = self.z.parts.get(usize::from(part)).copied().flatten();
        let work = self.world.slot as u8 + 2;
        if let (Some(parent), Some(object)) = (parent, self.world.objects.get_mut(index)) {
            let local = object.work_m.relative_to(&parent);
            object.pos = local.t;
            object.rotation = crate::game::objects2::rot_add_matrix(&local.m, [0; 3]).1;
            object.parent = SuperParent::WorkJoint(work, part);
        }
    }

    /// `FUN_00469e90`'s blast: a hung object is back in the world, where the
    /// last draw left it.
    fn free_object(&mut self, index: usize) {
        if let Some(object) = self.world.objects.get_mut(index) {
            object.free();
        }
    }

    /// `Om_explosion_set` on a room object: `Parts.Be_flg |= 8` and `Free[4]`
    /// of 0x8000, by which `Om_trans` draws it bursting.
    fn blow_up_object(&mut self, index: usize) {
        if let Some(object) = self.world.objects.get_mut(index) {
            object.blown_up = true;
        }
    }

    /// `Em_30` and `Em_31`, which leave the rest to their scripts: `Root_ck`
    /// to the player on every tick (G1's to its point while it limps away),
    /// then, unless the room is stopped, `Damage_cnt`, the move, `Oba_ck_em`
    /// and `Sca_ck_em` (`0x400`).
    fn run_g1(&mut self) {
        // `+0x21c`'s 8 sends `Root_ck` to the point its routine 9 chose, which
        // the script keeps in two of its fields.
        if self.mover.tick.id == G1_ID && self.z.vars[G1_FLAGS] & 8 != 0 {
            let [x, z] = [G1_ROOT_X, G1_ROOT_Z].map(|index| self.z.vars[index] as i16);
            self.root_ck_to([x, z], None);
        } else {
            self.root_ck();
        }
        if self.world.stopped {
            return;
        }
        if self.z.damage_cnt & 0x7F != 0 {
            self.z.damage_cnt -= 1;
        }
        self.old_pos = self.mover.player.pos;
        self.script();
        // `+0x1fc`, the routines a shot finds, which the hit goes back to.
        self.z.last_routine = self.work().routine;
        self.oba_ck_em();
        self.sca_ck_em();
        // The parts as this tick's draw leaves them, which the step in's hit
        // (`Workm` of part 6) and G2's neck (part 3's) read on the next. Out of
        // the cut's view [`Zombie::place_by_size`] has them again.
        self.z.parts = self.drawn_tree().compose(&[]);
    }

    /// The parts [`Self::drawn_tree`] scales the place of: scaled, and as the
    /// pose has them.
    fn sized_places(&self) -> Vec<(u8, [[i32; 3]; 2])> {
        let stretches = self.z.stretches(&self.mover.tick.skeleton.children);
        if stretches.is_empty() {
            return Vec::new();
        }
        let (tree, posed) = (self.drawn_tree(), self.mover.pose_tree([[0; 3]; 3]));
        let place = |(part, _): &(u8, _)| {
            let at = |tree: &player2::PoseTree| tree.local(usize::from(*part)).map(|m| m.t);
            Some((*part, [at(&tree)?, at(&posed)?]))
        };
        stretches.iter().filter_map(place).collect()
    }

    /// The pose as the draw places it: turned as the body is drawn, its parts
    /// where their parents' sizes put them ([`Zombie::stretch`],
    /// [`PartSizes::placed`]).
    fn drawn_tree(&self) -> player2::PoseTree {
        let turn = self
            .z
            .drawn_turn(self.mover.player.angle, self.mover.work.super_matrix);
        let mut tree = self.mover.pose_tree(turn);
        if tree.is_empty() {
            tree = self.z.rest.clone();
            tree.place(turn, self.mover.player.pos);
        }
        for (part, by) in self.z.stretches(&self.mover.tick.skeleton.children) {
            tree.stretch(usize::from(part), by);
        }
        if let Some(waist) = self.z.waist {
            tree.hang(WAIST_PART, waist);
        }
        tree
    }

    /// `Em10Dm02` from its clip's frame 0x14: the waist's `pSuper` becomes the
    /// body's `Super_matrix`, whose turn is the body's with part 0's under it
    /// and whose height is part 0's over `floor`. Its place on the floor is
    /// where the body is on that frame (`torn`), and stays.
    fn hold_waist(&mut self, floor: i32, torn: bool) {
        let [pitch, roll] = self.z.tilt.map(|axis| axis as i16);
        let turn = player2::rot_matrix([pitch, self.angle(), roll]);
        let Some(chest) = self.mover.pose_tree(turn).local(0) else {
            return;
        };
        let at = match self.z.waist {
            Some(waist) if !torn => waist.t,
            _ => self.mover.player.pos,
        };
        self.z.waist = Some(player2::Matrix {
            m: player2::mul_matrix(&turn, &chest.m),
            t: [at[0], chest.t[1] + floor, at[2]],
        });
        // `Be_flg |= 0x9000`: the draw goes by where each of them is.
        self.work().own_view_parts |= LOWER_PARTS;
        self.work().own_light_parts |= LOWER_PARTS;
    }

    /// `FUN_0045b330`, with `+0x21a`'s bit 1 (`Em10Dm02`'s crawl): the legs
    /// left behind walk on for 11 to 42 ticks by the zombie's own walk, trip
    /// (the weapon bank's clip 1) and lie kicking (its clip 0x16) at odd
    /// times, until one draw or another has them lie still.
    fn walk_legs(&mut self) {
        if self.z.flags & FLAG_LEGS_WALK == 0 {
            return;
        }
        let Some(mut waist) = self.z.waist else {
            return;
        };
        let mut legs = self.z.legs.unwrap_or_default();
        let step = match legs.state {
            0 | 1 => {
                if legs.state == 0 {
                    legs.clip = self.z.vars[ZOMBIE_WALK] as u8;
                    (legs.frame, legs.hokan, legs.state) = (0, 7, 1);
                    // The waist's `Workm`, as the last draw left it.
                    if let Some(drawn) = self.z.drawn_part(WAIST_PART) {
                        (waist.t[0], waist.t[2]) = (drawn.t[0], drawn.t[2]);
                    }
                    legs.facing = self.mover.player.angle;
                    legs.left = (self.rnd() & 0x1F) + 10;
                }
                let (_, chest) = self.pose_legs(&mut legs, player2::Bank::Pld);
                let along = i16::from(self.rnd() & 7) + 10;
                let left = legs.left;
                legs.left = left.wrapping_sub(1);
                if left == 0 {
                    legs.state = 2;
                }
                Some((along, chest))
            }
            2 | 3 => {
                if legs.state == 2 {
                    (legs.clip, legs.frame, legs.hokan, legs.state) = (1, 0, 7, 3);
                }
                let (ended, chest) = self.pose_legs(&mut legs, player2::Bank::Weapon);
                legs.state += u8::from(ended);
                Some((0x1E, chest))
            }
            4 | 5 => {
                if legs.state == 4 {
                    // `Be_flg |= 0x40`: the waist stays where it was drawn.
                    if let Some(matrix) = self.z.drawn_part(WAIST_PART) {
                        self.z.loose.push(LoosePart {
                            part: WAIST_PART as u8,
                            matrix,
                            angles: [0; 3],
                        });
                    }
                    (legs.clip, legs.frame, legs.hokan, legs.state) = (0x16, 0, 7, 5);
                    legs.left = (self.rnd() & 0x1F) + 10;
                    if self.rnd() & 1 != 0 {
                        legs.state = 8;
                        self.z.legs = Some(legs);
                        return;
                    }
                }
                let (ended, _) = self.pose_legs(&mut legs, player2::Bank::Weapon);
                legs.state += u8::from(ended);
                None
            }
            6 | 7 => {
                if legs.state == 6 {
                    legs.state = 7;
                    legs.left = (self.rnd() & 0x1F) + 0x3C;
                    if self.rnd() & 0xF == 0 {
                        legs.state = 8;
                        self.z.legs = Some(legs);
                        return;
                    }
                }
                self.rest_legs(legs);
                let left = legs.left;
                legs.left = left.wrapping_sub(1);
                if left == 0 {
                    legs.state = 5;
                }
                None
            }
            _ => {
                self.rest_legs(legs);
                None
            }
        };
        if let Some((along, chest)) = step {
            let ahead = player2::rot_matrix([0, legs.facing as i16, 0]);
            for (axis, row) in [(0, ahead[0]), (2, ahead[2])] {
                waist.t[axis] += (i32::from(row[0]) * i32::from(along)) >> 12;
            }
            // The clip's end leaves the turn and the height as they are.
            if legs.state < 4 {
                let [pitch, roll] = self.z.tilt.map(|axis| axis as i16);
                let turn = player2::rot_matrix([pitch, legs.facing as i16, roll]);
                waist.m = player2::mul_matrix(&turn, &player2::rot_matrix(chest.rotation));
                // It builds the turn in the body's own `M`, where the water
                // rings find it, and puts back `Cdir_y` alone.
                self.work().drawn_turn = Some(turn);
                waist.t[1] = self.z.vars[ZOMBIE_BLAST_GROUND] + chest.height;
            }
            self.z.waist = Some(waist);
        }
        // `MulKage` with the body's `Ground`, as the last draw left it.
        let shown = *self.be_flg & BE_NO_SHADOW == 0;
        legs.shadow = shown.then_some(self.z.vars[DOG_GROUND]);
        self.z.legs = Some(legs);
    }

    /// The legs on the clip's first frame.
    fn rest_legs(&mut self, legs: TornLegs) {
        let mut still = TornLegs {
            frame: 0,
            hokan: 0,
            ..legs
        };
        self.pose_legs(&mut still, player2::Bank::Weapon);
    }

    /// `J_seq_hokan` with the parts `0x7e` and 0x200 of what they had kept:
    /// the waist and the legs but for one foot (part 7, which the body's own
    /// clip poses) take the frame's angles. Whether the clip has ended, and
    /// what the frame has the chest do.
    fn pose_legs(&mut self, legs: &mut TornLegs, bank: player2::Bank) -> (bool, LegsChest) {
        let (clips, keyframes) = self.mover.tick.banks.get(bank);
        let frames = clips.get(usize::from(legs.clip)).map(|clip| &clip.frames);
        let pose = frames
            .and_then(|frames| frames.get(usize::from(legs.frame)))
            .and_then(|frame| keyframes.get(usize::from(frame.keyframe)));
        let (Some(frames), Some(pose)) = (frames, pose) else {
            return (true, LegsChest::default());
        };
        let rotations = (WAIST_PART..=6)
            .filter_map(|part| Some((part, *pose.rotations.get(part)?)))
            .collect();
        let kept = if legs.hokan == 0 { 0 } else { 0x200 };
        self.mover.player.anim.pose_over(rotations, kept);
        // A blend counts down once for each part.
        if legs.hokan != 0 {
            legs.hokan = legs.hokan.wrapping_sub(pose.rotations.len() as u8);
        }
        let chest = LegsChest {
            rotation: pose.rotations.first().copied().unwrap_or_default(),
            height: (i32::from(pose.offset[1]) * self.mover.player.anim.y_scale) >> 12,
        };
        legs.frame = legs.frame.wrapping_add(1);
        let ended = usize::from(legs.frame) >= frames.len();
        if ended {
            legs.frame = 0;
        }
        (ended, chest)
    }

    /// `Em_33`, which leaves the rest to its script: unless the room is
    /// stopped, `Damage_cnt`, the move, `Oba_ck_em` and `Sca_ck_em`
    /// (`0x400`). Unlike G1 and G2, it has no `Root_ck`.
    fn run_g3(&mut self) {
        if self.world.stopped {
            return;
        }
        if self.z.damage_cnt & 0x7F != 0 {
            self.z.damage_cnt -= 1;
        }
        self.old_pos = self.mover.player.pos;
        // The parts' `Workm` as the last draw left them: after the player's
        // push, which runs after the enemies.
        self.z.parts = self.mover.posed_parts();
        self.script();
        self.z.last_routine = self.work().routine;
        self.oba_ck_em();
        self.sca_ck_em();
        // `+0x225` counts the ticks a wall has held it within 12 of where the
        // last draw left it (`Old_x` and `Old_z`), which routine 2 turns away
        // from at 20.
        let [x, _, z] = self.mover.player.pos;
        let [old_x, _, old_z] = self.oba_old();
        let stuck = &mut self.z.vars[G3_STUCK];
        if (x - old_x).abs() < 12 && (z - old_z).abs() < 12 && self.z.sca_info & 1 != 0 {
            *stuck = (*stuck + 1) & 0xFF;
        } else {
            *stuck = 0;
        }
        self.z.grip = self.z.g3_grip_from_drawn();
    }

    /// `Em_36` and `Em_37`, which do nothing while the room is stopped and
    /// otherwise count `Damage_cnt` down and leave the rest to their
    /// scripts. Neither has a `Root_ck`, an `Oba_ck_em` or a `Sca_ck_em`.
    /// `Em_36` ends in `Oba_set_ofs`, which places its boxes: the body's,
    /// which the player's pushes and the shots find, and the core's
    /// (`Atd[1]`), which the pushes find too (a shot reads `Atd[0]` alone),
    /// whose `Ofs_x` is the script's and whose place the script reads back
    /// on the next tick. Its `Oba_ck_hit` from the player does nothing, as
    /// its `Be_flg` has 4.
    /// `Em_37` has no `Oba_set_ofs`: its script puts its four boxes on its
    /// parts (`e:set_box`), from their `Workm` as the last draw left them
    /// (`e:drawn_part_point`) or as its routine has composed them since
    /// (`e:compose_parts`), and a tentacle's second work (`Type` 8) pushes
    /// the player out of its own (`e:push_player`).
    fn run_g5(&mut self) {
        if self.world.stopped {
            return;
        }
        let arm = self.mover.tick.id == G5_ARM_ID;
        // `Em_37` runs its `Type` 8 work's boxes before anything else.
        if (!arm || self.kind() != G5_ARM_BOXES) && self.z.damage_cnt & 0x7F != 0 {
            self.z.damage_cnt -= 1;
        }
        self.old_pos = self.mover.player.pos;
        self.z.parts = self.mover.posed_parts();
        // Both read their parts as the last draw left them (`Workm`): a
        // tentacle puts its boxes there, and a round's burst on the body is
        // placed from its part 2, which isn't of its skeleton. A tentacle's
        // part no draw has placed yet keeps its pose's place here, where the
        // original's is still zero: only on the tick of its init, when it has
        // no box (`nOba` 0) and the work with its outer boxes isn't made yet.
        let count = self.z.parts.len().max(self.z.drawn.len());
        self.z.parts.resize(count, None);
        for (posed, drawn) in self.z.parts.iter_mut().zip(&self.z.drawn) {
            if drawn.is_some() {
                *posed = *drawn;
            }
        }
        self.script();
        self.z.last_routine = self.work().routine;
        if arm {
            return;
        }
        self.oba_set_ofs();
        if self.mover.tick.id == G5_ID && !self.z.no_oba {
            let core = g5_core_box(
                self.mover.player.pos,
                self.mover.player.angle,
                self.z.vars[G5_CORE_OFS] as i16,
            );
            self.z.vars[G5_CORE_X] = core.at[0];
            self.z.vars[G5_CORE_Z] = core.at[2];
            self.z.more_atd = vec![core];
        }
    }

    /// `Oba_ck_hit(em, &pPl)`: the player's push out of this body's boxes,
    /// each in turn, from where the last push left the player's own
    /// (`Atd[0]` as its `Oba_ck_em2` left it). `Old_x`, `Old_y` and `Old_z`
    /// are where the last draw found the player.
    pub(crate) fn push_player(&mut self) -> bool {
        let Some(body) = self
            .world
            .bodies
            .iter()
            .find(|body| body.slot == PLAYER_BODY)
        else {
            return false;
        };
        let mut atd = self.world.pl.atd.unwrap_or(body.atd);
        let be_flg = self.world.pl.be_flg;
        let mut pos = self.world.player;
        let old = self
            .world
            .pl
            .old_box
            .map(|[x, y, z]| [x, y - i32::from(atd.ofs_y), z]);
        let count = if self.z.no_oba {
            0
        } else {
            1 + self.z.more_atd.len()
        };
        let boxes = std::iter::once(self.z.atd).chain(self.z.more_atd.iter().copied());
        let mut hit = false;
        for own in boxes.take(count) {
            let other = Oba {
                slot: self.world.slot as u8,
                be_flg: *self.be_flg,
                atd: own,
                pos: self.mover.player.pos,
            };
            hit |= oba_hit(&other, be_flg, &mut atd, &mut pos, old);
        }
        if hit {
            self.world.player = pos;
            self.world.player_moved = true;
            self.world.pl.atd = Some(atd);
        }
        hit
    }

    /// `Em_34`, which leaves the rest to its script: `Root_ck` to the player
    /// on every tick, with `Dest` the player's place while it stands in no
    /// guide area, then, unless the room is stopped, `Damage_cnt`, the move,
    /// `Oba_set_ofs`, its second box on part 0x1a as the last draw left it,
    /// `Oba_ck_hit` against the player alone and `Sca_ck_em` (`0x400`, or
    /// `0x600` on a tick `+0x21a`'s `0x40` asks for). Afterwards the body box
    /// grows by 10 a tick to 0x578 unless `+0x21a`'s `0x1000`, and `Be_flg`'s
    /// `0x400` follows `Ground`. `Ground` is what `Game_loop`'s draw pass
    /// found under part 0 (`e:ground`).
    fn run_g4(&mut self) {
        self.root_ck();
        let [x, _, z] = self.mover.player.pos;
        if guide_check(self.world.guides, x as i16, z as i16).is_none() {
            let [px, _, pz] = self.world.player;
            self.mover.work.dest = [px as i16, pz as i16];
        }
        if self.world.stopped {
            return;
        }
        if self.z.damage_cnt & 0x7F != 0 {
            self.z.damage_cnt -= 1;
        }
        self.old_pos = self.mover.player.pos;
        self.z.vars[DOG_GROUND] = self.ground();
        // The parts' `Workm` as the last draw left them, which the hit's
        // blood and the spurt start from (`e:drawn_part_point`): the pose
        // the tick starts on for a part no draw has placed yet.
        let posed = self.mover.posed_parts();
        self.z.parts = posed
            .into_iter()
            .enumerate()
            .map(|(part, pose)| self.z.bomb_start(part, pose))
            .collect();
        self.script();
        // `+0x1fc`, the routines a shot finds, which the hit goes back to.
        self.z.last_routine = self.work().routine;
        self.oba_set_ofs();
        let pos = self.mover.player.pos;
        let head = g4_head(self.z);
        self.z.more_atd = vec![g4_head_box(pos, head, &self.z.atd)];
        self.z.at_em_no = NO_BODY;
        let old = Some(self.oba_old());
        if !self.z.no_oba
            && let Some(player) = self
                .world
                .bodies
                .iter()
                .find(|body| body.slot == PLAYER_BODY)
        {
            let mut player = *player;
            player.be_flg = self.world.pl.be_flg;
            let body = &mut self.mover.player.pos;
            if oba_hit(&player, *self.be_flg, &mut self.z.atd, body, old) {
                self.z.at_em_no = player.slot;
            }
        }
        self.sca_ck_masked(g4_sca_mask(self.z.flags));
        g4_after_sca(self.z, self.be_flg, self.mover.work.ground.into());
    }

    /// `Em_2D`: `Root_ck` even while the room is stopped, then the script and
    /// `Oba_ck_em`. There's no `Damage_cnt` count-down, `Sca_ck_em`,
    /// `Rot_neck_em` or frame sound.
    fn run_em2d(&mut self) {
        self.root_ck();
        if self.world.stopped {
            return;
        }
        self.old_pos = self.mover.player.pos;
        // The parts' `+0x5C` as the last draw left them, which `FUN_004843d0`
        // and `FUN_00484530` measure from (`e:own_part`).
        self.z.parts = self.mover.posed_parts();
        let neck = EM2D_NECK[usize::from(self.kind() & 1)];
        self.work().neck.joint = Some(neck as u8);
        self.script();
        self.oba_ck_em();
    }

    /// `Em_3A` (`0x4acc70`) and `Em_3B` (`0x4b0370`): the script, then
    /// `Oba_ck_em` and `Sca_ck_em` with `0x400`. `Damage_cnt`'s count down
    /// is the script's, as the moth clears a field when it's already 0, and
    /// so are the moth's own steps (its timers, its parts and its scales'
    /// effects, and `Be_flg`'s bits for the shots). `Ground` (`e:ground`) is
    /// the floor under where the last tick left the body, as `Game_loop`'s
    /// pass after the moves finds it. The parts' `Workm` as the last draw left
    /// them are what the effects start on (`e:own_part`).
    fn run_moth(&mut self) {
        if self.world.stopped {
            return;
        }
        if self.z.parts.is_empty() {
            self.z.parts = self.mover.posed_parts();
        }
        self.old_pos = self.mover.player.pos;
        self.z.vars[DOG_GROUND] = self.ground();
        self.script();
        self.oba_ck_em();
        self.sca_ck_em();
        self.z.parts = self.mover.posed_parts();
        self.work().neck.joint = Some(0);
    }

    /// `Em_2C`, `Em_3E` and `Em_3F`: props a room's script moves and plays,
    /// each its script alone. There's no `Root_ck`, `Damage_cnt` count-down,
    /// `Oba_ck_em` or `Sca_ck_em`. `Em_3E` and `Em_3F` do nothing under
    /// `fg_stop`'s 0x20000000; `Em_2C` has no such test, and runs while the
    /// room's enemies are stopped. The inits of `Em_3E` and `Em_3F` set
    /// `Neck_no` 0, the part the player's head would turn to.
    fn run_prop(&mut self) {
        let id = self.mover.tick.id;
        if places_own_parts(id) {
            self.z.part_places = self.mover.part_places();
        }
        if self.world.stopped && id != EM2C_ID {
            return;
        }
        self.old_pos = self.mover.player.pos;
        self.script();
        self.z.parts = self.mover.posed_parts();
        if places_own_parts(id) {
            self.z.part_places = self.mover.part_places();
        }
        if id != EM2C_ID {
            self.work().neck.joint = Some(0);
        }
    }

    /// `Em_2E` and `Em_2F`, which leave the rest to their scripts. The ivy's
    /// `FUN_004886f0` composes its parts for its vines afterwards, nine of
    /// them ([`IVY_COMPOSED`]) into the `Workm`s the player's bolts read too,
    /// and it counts the ticks it ends where it began.
    fn run_plant(&mut self) {
        if self.world.stopped {
            return;
        }
        let before = self.mover.player.pos;
        self.old_pos = before;
        let vine = self.mover.tick.id == VINE_ID;
        if !vine && !self.z.drawn.is_empty() {
            // What it bleeds from: every part's `Workm` is the draw's until
            // `FUN_004886f0` writes its nine.
            self.z.parts.clone_from(&self.z.drawn);
        }
        self.script();
        self.oba_ck(self.z.vars[PLANT_OBA] == 0);
        self.sca_ck_em();
        if vine {
            // A vine falling with its dead ivy reads its own part 2, turned
            // as it's drawn.
            let [pitch, roll] = self.z.tilt;
            let angle = self.mover.player.angle;
            self.z.parts = self.mover.posed_parts_turned(player2::rot_matrix([
                pitch as i16,
                angle as i16,
                roll as i16,
            ]));
            return;
        }
        let posed = self.mover.posed_parts();
        self.z.rotations = self.mover.posed_rotations();
        self.z.parts.resize(posed.len(), None);
        for part in IVY_COMPOSED {
            if let Some(&matrix) = posed.get(part) {
                self.z.parts[part] = matrix;
                self.z.write_workm(part, matrix);
            }
        }
        self.work().neck.joint = Some(IVY_NECK as u8);
        let after = self.mover.player.pos;
        if after[0] == before[0] && after[2] == before[2] {
            self.z.vars[PLANT_STUCK] = (self.z.vars[PLANT_STUCK] + 1) & 0xFF;
        } else {
            self.z.vars[PLANT_STUCK] = 0;
        }
    }

    /// The body's own part `Neck_no`, where its `Root_ck` looks from and its
    /// `Rot_neck_em` aims from: both come before the draw, which left it there.
    fn own_neck(&mut self) -> Option<[i32; 3]> {
        let kind = self.kind();
        let part = self.z.neck_no(self.mover.tick.id, kind);
        self.z.shot_part(part)
    }

    /// `Root_ck` with its own target: the point, or with `by_area` the middle of
    /// a guide area. 0 finds no way, 1 has its target in this area and 2 is a
    /// tick without a look. The player's sight is still checked.
    fn root_ck_to(&mut self, point: [i16; 2], area: Option<u8>) -> u8 {
        let kind = self.kind();
        let neck = self.own_neck();
        let world = RootWorld {
            guides: self.world.guides,
            past: self.world.guides_past,
            sca: self.world.sca,
            player_neck: self.world.player_neck,
            stack: self.world.root_stack,
        };
        let body = self.mover.player.pos;
        let mut state = RootCk {
            cnt: self.z.sight_turn,
            status: self.z.status,
            dest: self.mover.work.dest,
        };
        let found = root_ck(&mut state, kind, &world, body, neck, point, area);
        self.z.sight_turn = state.cnt;
        self.z.status = state.status;
        self.mover.work.dest = state.dest;
        found
    }

    fn run(&mut self) {
        if self.mover.tick.id == DOG_ID {
            self.run_dog();
            return;
        }
        if self.mover.tick.id == CROW_ID {
            self.run_crow();
            return;
        }
        if self.mover.tick.id == MRX_ID {
            self.run_mrx();
            return;
        }
        if self.mover.tick.id == TYRANT_ID {
            self.run_tyrant();
            return;
        }
        if matches!(self.mover.tick.id, G1_ID | G2_ID) {
            self.run_g1();
            return;
        }
        if self.mover.tick.id == G3_ID {
            self.run_g3();
            return;
        }
        if self.mover.tick.id == G4_ID {
            self.run_g4();
            return;
        }
        if matches!(self.mover.tick.id, G5_ID | G5_ARM_ID) {
            self.run_g5();
            return;
        }
        if is_plant(self.mover.tick.id) {
            self.run_plant();
            return;
        }
        if self.mover.tick.id == SPIDER_ID {
            self.run_spider();
            return;
        }
        if self.mover.tick.id == YOUNG_ID {
            self.run_young();
            return;
        }
        if self.mover.tick.id == ROACH_ID {
            self.run_roach();
            return;
        }
        if self.mover.tick.id == ALLIGATOR_ID {
            self.run_alligator();
            return;
        }
        if self.mover.tick.id == EM2D_ID {
            self.run_em2d();
            return;
        }
        if matches!(self.mover.tick.id, MOTH_ID | LARVA_ID) {
            self.run_moth();
            return;
        }
        if matches!(self.mover.tick.id, EM2C_ID | EM3E_ID | EM3F_ID) {
            self.run_prop();
            return;
        }
        if self.mover.tick.id == EMBRYO_ID {
            self.run_embryo();
            return;
        }
        if self.mover.tick.id == ADULT_ID {
            self.run_adult();
            return;
        }
        self.root_ck_zombie();
        if (0x10..=0x1F).contains(&self.mover.tick.id) {
            self.z.vars[DOG_GROUND] = self.ground();
        }
        if self.world.stopped {
            return;
        }
        if self.kind() & 1 != 0 || self.z.flags & FLAG_DOWN != 0 {
            *self.be_flg |= BE_LOW;
        }
        *self.be_flg = low_side_in_sight(
            *self.be_flg,
            self.world.weapon,
            self.world.pl.status_flg,
            self.world.player[1],
            self.mover.player.pos[1],
        );
        if self.z.damage_cnt & 0x7F != 0 {
            self.z.damage_cnt -= 1;
        }
        // `Em10_Init` gives the head its rate and limit, and no turn.
        if self.work().routine[0] == 0 {
            (self.work().neck.turn, self.work().neck.fixed) = ([0; 2], false);
        }
        self.script();
        self.pull_arm();
        // `Em_Zombie` runs `Rot_neck_em` first, which neither reads nor draws
        // `Rnd` for what follows it here.
        self.walk_legs();
        // It rings the water before `FUN_0045b870`'s bounces draw `Rnd`.
        self.water_rings();
        let kicked = self.z.flags & FLAG_HEAD_LEFT != 0;
        self.kicked_head();
        let held = self.kind() & TYPE_HELD != 0 || self.z.flags & FLAG_NECK_STILL != 0;
        let neck = &mut self.work().neck;
        neck.flags = (neck.flags & !2) | if held { 2 } else { 0 };
        let drawn = self
            .z
            .drawn
            .get(player2::NECK_JOINT)
            .copied()
            .flatten()
            .map(|neck| neck.t);
        self.mover.rot_neck_em(self.world.player_neck, drawn);
        // `FUN_0045b870` stores the whole byte, after this tick's `Rot_neck_em`.
        if kicked {
            self.work().neck.flags = 1;
        }
        self.z.last_routine = self.work().routine;
        let seq = self.mover.now_seq();
        if seq & SEQ_SOUND != 0 {
            self.snd_se_enem((seq >> 28) as u8);
        }
        self.oba_ck_em();
        self.sca_ck_em();
        // The draw's `RotMatrix`, which the next tick's water rings go by.
        let turn = self.mover.work.body_rotation(self.mover.player.angle);
        self.work().drawn_turn = Some(turn);
    }

    /// `Em_Zombie`'s water: in a water area (`Water`, which `Sce_at`'s
    /// `Sce_Water` sets) and while the player's `Life` isn't below 0, a step
    /// of a walk with the body down near the surface (part 0's `Workm` less
    /// than 500 below it, y pointing down: `Workm.t[1] - 500 < Water`;
    /// `Move_cnt` at 1 of every 16 and `Spd_x` over 10) rings
    /// the water, and so does each frame whose `pNow_seq` top bits are `0x08`
    /// or `0x48` (`FUN_0045bb80`).
    fn water_rings(&mut self) {
        let water = self.work().water;
        if water == 0 || *self.world.player_life < 0 {
            return;
        }
        let low = self
            .z
            .drawn
            .first()
            .copied()
            .flatten()
            .map_or(self.mover.player.pos[1], |part| part.t[1]);
        let work = self.work();
        if low - 500 < i32::from(water) && work.move_cnt & 0xF == 1 && work.spd[0] > 10 {
            self.ring_water(water);
        }
        let seq = self.mover.now_seq() & 0xF800_0000;
        if seq == 0x0800_0000 || seq == 0x4800_0000 {
            self.ring_water(water);
        }
    }

    /// `FUN_0045bb80`: four ripples (kind 0x1A) at the water's level, two 300
    /// ahead of part 0 along `M` and two under it, each a quarter turn on from
    /// the last with up to 0x3FC taken off `Cdir_y`, and a size of 0xC00 and
    /// up to 0x3FC more, around part 0 as the function's own `CompM` puts it
    /// ([`Zombie::ring_places`]).
    fn ring_water(&mut self, water: i16) {
        let (under, ahead) = self.z.ring_places(&self.mover, water);
        let angle = self.angle();
        for (quarter, at) in [(0, ahead), (0x400, ahead), (0x800, under), (0xC00, under)] {
            let dir = angle
                .wrapping_sub((u16::from(self.rnd()) * 4) as i16)
                .wrapping_add(quarter);
            let size = u16::from(self.rnd()) * 4 + 0xC00;
            self.world.effects.call(0x1A, 0, size, dir, at, false);
        }
    }

    /// `update` of the id's script. A pack without one leaves the zombie
    /// standing.
    fn script(&mut self) {
        let Some(lua) = self.world.lua.take() else {
            return;
        };
        let pack = self.world.pack;
        let id = self.mover.tick.id;
        let mut api = script::Api::zombie(self);
        lua.update_re2(pack, id, &mut api);
        self.world.lua = Some(lua);
    }

    fn kind(&mut self) -> u16 {
        self.work().kind
    }

    /// `Esp_call` on a part's `Workm`, which is where the last draw left it:
    /// the slot keeps the part, and follows it if its blocks say so.
    fn effect(
        &mut self,
        kind: u8,
        row: u8,
        size: u16,
        dir: i16,
        part: usize,
        point: [i32; 3],
    ) -> Option<usize> {
        // A part with a `Workm` of its own is where this tick's move put it.
        let own = self
            .z
            .loose
            .iter()
            .find(|loose| usize::from(loose.part) == part)
            .map(|loose| loose.matrix);
        let drawn = own.or_else(|| self.z.drawn.get(part).copied().flatten());
        let matrix = drawn.or_else(|| self.mover.part_matrix(part));
        let anchor = self.anchor(part);
        let body = self.mover.player.pos;
        let call = EffectCall {
            kind,
            row,
            size,
            dir,
        };
        part_effect(self.world.effects, call, anchor, matrix, point, body)
    }

    /// `Esp_call` on the work's own `M` (`+0x24`), its place being where the
    /// body is now: the slot keeps the body, and follows it if its blocks
    /// say so.
    fn effect_on_root(&mut self, call: EffectCall, point: [i32; 3]) {
        let pos = self.mover.player.pos;
        let matrix = player2::Matrix {
            m: self.z.pose_tree.turn(),
            t: pos,
        };
        let anchor = crate::esp2::Anchor {
            part: crate::esp2::OWN_M,
            ..self.anchor(0)
        };
        part_effect(self.world.effects, call, anchor, Some(matrix), point, pos);
    }

    /// `Esp_call` on a part's `Workm` that the routine has just written
    /// over with this tick's pose of part `from` (G4's swipe composes its
    /// arm's matrix and copies it into the hand's before the call): the
    /// effect starts on that matrix, and the slot keeps `part`. `at` is where
    /// the routine had moved the matrix first, if it did.
    fn effect_posed(
        &mut self,
        call: EffectCall,
        (part, from): (usize, usize),
        point: [i32; 3],
        at: Option<[i32; 3]>,
    ) {
        let matrix = self.mover.part_matrix(from).map(|pose| player2::Matrix {
            t: at.unwrap_or(pose.t),
            ..pose
        });
        if let Some(matrix) = matrix {
            if self.z.drawn.len() <= part {
                self.z.drawn.resize(part + 1, None);
            }
            self.z.drawn[part] = Some(matrix);
        }
        let anchor = self.anchor(part);
        let body = self.mover.player.pos;
        part_effect(self.world.effects, call, anchor, matrix, point, body);
    }

    fn angle(&self) -> i16 {
        self.mover.player.angle as i16
    }

    /// `FUN_004e2ec0`: which of the sides of `pSca_hit_data`'s record the body
    /// is on. The original hands it a `SVECTOR` where it reads two `VECTOR`
    /// fields, so its x is the short `y` and `x` together and its z is whatever
    /// the stack holds past them: the caller's `return_to`.
    fn wall_side(&self, return_to: i32) -> i32 {
        let Some([x, z, width, depth]) = self.z.sca_hit else {
            return 0;
        };
        if width == 0 {
            return 0;
        }
        let [at_x, at_y, _] = self.mover.player.pos;
        let first = (((at_y as u32 & 0xFFFF) << 16) | (at_x as u32 & 0xFFFF)) as i32;
        let across = first
            .wrapping_sub(x)
            .wrapping_mul(depth)
            .wrapping_div(width);
        let along = return_to.wrapping_sub(z);
        let beyond = along.wrapping_sub(depth);
        if along <= across {
            if beyond.wrapping_neg() == across || across.wrapping_neg() < beyond {
                0
            } else {
                1
            }
        } else if across.wrapping_neg() < beyond {
            3
        } else {
            2
        }
    }

    /// `Be_flg |= 0x1062`: what `Parts_down` then does with the part, moving
    /// `along` the way the body faces away and `up`.
    fn throw_part(&mut self, part: usize, along: i16, up: i16, gravity: i16) {
        let matrix = self.mover.part_matrix(part);
        self.throw_matrix(part, matrix, along, up, gravity);
    }

    fn throw_matrix(
        &mut self,
        part: usize,
        matrix: Option<player2::Matrix>,
        along: i16,
        up: i16,
        gravity: i16,
    ) {
        let facing = self.mover.player.angle;
        let rest = [0, facing as i16, 0x400];
        // `Joint_trans2` skips a part whose `Be_flg`'s bit 0 is clear, and by
        // its 0x20 `ko_joint_trans2` ends the parts under it.
        if self.work().hidden_parts & (1 << part) != 0 {
            let at = player2::Matrix::default();
            let mut gone = ThrownPart::new(part as u8, at, facing, (along, up), gravity, rest);
            gone.take_below(&self.mover.tick.skeleton.children);
            let below = gone.below.iter().fold(0, |parts, part| parts | 1 << part);
            self.work().hidden_parts |= below;
            return;
        }
        if let Some(matrix) = matrix {
            let thrown = ThrownPart::new(part as u8, matrix, facing, (along, up), gravity, rest);
            self.push_thrown(thrown);
        }
    }

    fn push_thrown(&mut self, mut thrown: ThrownPart) {
        thrown.take_below(&self.mover.tick.skeleton.children);
        self.z.throw(thrown);
    }

    /// A part's `Be_flg |= 0x10` with `+0x9e` of `0x8000 | ticks`: `Parts_ryu`
    /// melts it for that many draws, running down `step` more in each, then
    /// lets it fall, or without the `0x8000` leaves it there (`stays`). Asked
    /// again for a part still melting, the count starts again.
    fn melt_part(&mut self, part: usize, ticks: u16, step: i8, stays: bool) {
        let mut below = Vec::new();
        let mut next = vec![part];
        while let Some(at) = next.pop() {
            for &child in self
                .mover
                .tick
                .skeleton
                .children
                .get(at)
                .into_iter()
                .flatten()
            {
                below.push(child);
                next.push(usize::from(child));
            }
        }
        self.z.melt(part as u8, (ticks, step), stays, below);
    }

    /// `FUN_00461f40` sends it at 800 and level, `Em_2E`'s `FUN_00487800`
    /// at 300 and up at 150, both slowing by 100 a tick; `FUN_00458d40` and
    /// `FUN_00459460` send a zombie's head at 400 and up at 100, slowing by 50.
    /// `Em_25`'s `FUN_00472450` lets its body fall at `0xF`.
    /// `rgb`, when given, is the part's `Poly_rgb` from then on: `FUN_00461f40`,
    /// the crawler's stomp and `FUN_00459460` make it `0x101040`,
    /// `FUN_00458d40` the head's `0x101030`. `FUN_0046b700` and
    /// `FUN_00483310`, the alligator's head and the Super Tyrant's parts, have
    /// it burst `wide` (`+0xa0` of `0x8000`).
    fn blow_part(
        &mut self,
        part: usize,
        dir: u16,
        speed: i16,
        (up, gravity): (i16, i16),
        rgb: Option<u32>,
        (slowing, wide): (i16, bool),
    ) {
        let pose = self.mover.part_matrix(part);
        if let Some(matrix) = self.z.bomb_start(part, pose) {
            let mut thrown = ThrownPart::blown(part as u8, matrix, dir, speed, up);
            thrown.gravity = gravity;
            if let Some(blown) = &mut thrown.blown {
                blown.slowing = slowing;
                blown.wide = wide;
            }
            self.push_thrown(thrown);
        }
        if let Some(rgb) = rgb
            && let Some(slot) = self.work().part_rgb.get_mut(part)
        {
            *slot = rgb;
        }
    }

    /// `FUN_00461f90`: what `Parts_down` does with `+0x38` on its first tick.
    /// Its `Be_flg` 0x40 stops the draw composing it, so it leaves from where the
    /// last one left it ([`Zombie::bomb_start`]).
    fn fling_part(&mut self, part: usize, dir: u16, along: i16, gravity: i16, rest: i16) {
        let pose = self.mover.part_matrix(part);
        if let Some(matrix) = self.z.bomb_start(part, pose) {
            self.push_thrown(ThrownPart::new(
                part as u8,
                matrix,
                dir.wrapping_add(0x800),
                (along, 0),
                gravity,
                [0, rest, 0],
            ));
        }
    }

    /// `FUN_00456780`'s fire on a part's `Workm`, which it follows.
    /// With `group` it is `Esp_call2`'s, for `Esp_kill2`.
    fn light_flame(&mut self, size: u16, part: u8, point: [i32; 3], group: Option<u8>) {
        let dir = self.mover.player.angle as i16;
        let first = self.effect(5, 3, size, dir, usize::from(part), point);
        if let (Some(first), Some(group)) = (first, group) {
            self.world.effects.set_group(first, group);
        }
    }

    /// A part's `Be_flg |= 0x40`: it leaves the skeleton where the last draw
    /// left it, and `Rot_add_matrix` with no turn gives the angles its
    /// `Workm` is made of (`+0x68`).
    /// Asked again, it is where the part is now.
    fn loose_part(&mut self, part: usize) -> Option<([i32; 3], [i16; 3])> {
        let found = |loose: &&LoosePart| usize::from(loose.part) == part;
        if let Some(loose) = self.z.loose.iter().find(found) {
            return Some((loose.matrix.t, loose.angles));
        }
        let pose = self.mover.part_matrix(part);
        let matrix = self.z.bomb_start(part, pose)?;
        let (_, angles) = crate::game::objects2::rot_add_matrix(&matrix.m, [0; 3]);
        self.z.loose.push(LoosePart {
            part: part as u8,
            matrix,
            angles,
        });
        Some((matrix.t, angles))
    }

    /// A part's `Be_flg = 0`: it isn't drawn, `Parts_down` no longer flies
    /// it, and it has no `Workm` of its own.
    fn drop_part(&mut self, part: u8) {
        player2::set_part_flags(self.work(), part, 0);
        self.z.thrown.retain(|thrown| thrown.part != part);
        self.z.melting.retain(|melting| melting.part != part);
        self.z.running.retain(|running| running.part != part);
        self.z.loose.retain(|loose| loose.part != part);
        if let Some(arm) = self.z.pulled.as_mut().filter(|arm| arm.part == part) {
            arm.torn = true;
        }
    }

    /// A loose part's `Workm`: `RotMatrix` of its angles, at its place.
    fn set_loose_part(&mut self, part: usize, at: [i32; 3], angles: [i16; 3]) {
        if let Some(loose) = self
            .z
            .loose
            .iter_mut()
            .find(|loose| usize::from(loose.part) == part)
        {
            loose.matrix = player2::Matrix {
                m: player2::rot_matrix(angles),
                t: at,
            };
            loose.angles = angles;
        }
    }

    /// [`Zombie::turn_loose`] by the part's own turn on this tick's pose.
    fn turn_loose_part(&mut self, part: usize, on: usize) {
        if let Some(own) = self.mover.part_local(part) {
            self.z.turn_loose(part, on, &own.m);
        }
    }

    /// `FUN_00453510`'s arm coming off in the shove.
    fn start_pull(&mut self, part: usize, behind: bool) {
        let world = self.mover.part_matrix(part);
        let hand = self.mover.part_matrix(part + 2);
        if let (Some(world), Some(hand)) = (world, hand) {
            self.z.pulled = Some(PulledArm {
                part: part as u8,
                behind,
                left: 0x3C,
                done: false,
                world,
                hand,
                below: None,
                local: world,
                hold: [0; 3],
                torn: false,
            });
        }
    }

    /// `Oba_ck_em`.
    fn oba_ck_em(&mut self) {
        self.oba_ck(true);
    }

    /// `Oba_ck_em`, or with `player` false the ivy's `FUN_00488980`, which
    /// checks only the enemy slots: it starts at `enemy_work`, past the
    /// player and `splayer_work`.
    fn oba_ck(&mut self, player: bool) {
        self.oba_set_ofs();
        self.z.at_em_no = NO_BODY;
        // `Oba_ck_hit` loops over this body's `nOba` boxes too: none, no push.
        if self.z.no_oba {
            return;
        }
        let old = Some(self.oba_old());
        for mut other in self.world.bodies_now() {
            let body = &mut self.mover.player.pos;
            if !player && !in_enemy_work(other.slot) {
                continue;
            }
            if other.slot == PLAYER_BODY {
                other.be_flg = self.world.pl.be_flg;
            }
            if oba_hit(&other, *self.be_flg, &mut self.z.atd, body, old) {
                self.z.at_em_no = other.slot;
            }
        }
    }

    /// `Old_x` to `Old_z` for `Oba_ck_hit`: where the last draw left the
    /// body, or before any draw where its move began.
    fn oba_old(&self) -> [i32; 3] {
        self.z.oba_old(self.old_pos)
    }

    /// `Oba_set_ofs`: `Atd[0]` placed on the body.
    fn oba_set_ofs(&mut self) {
        if self.z.no_oba {
            return;
        }
        let pos = self.mover.player.pos;
        let [ahead_x, ahead_z] = self.atd_ahead();
        self.z.atw = [ahead_x, ahead_z];
        self.z.atd.at = [
            pos[0] + ahead_x,
            pos[1] + i32::from(self.z.atd.ofs_y),
            pos[2] + ahead_z,
        ];
    }

    /// `Oba_set_ofs`: `Ofs_x` turned with the body. Only the dog has one.
    fn atd_ahead(&self) -> [i32; 2] {
        let along = i32::from(self.z.atd.ofs_x);
        let angle = i32::from(self.mover.player.angle);
        [
            (along * player2::rcos(angle)) >> 12,
            (-along * player2::rsin(angle)) >> 12,
        ]
    }

    /// `Sca_ck_em`, with the zombies' `0x400`. It checks `Atd`, not `Pos`.
    fn sca_ck_em(&mut self) {
        self.sca_ck_masked(MASK);
    }

    /// `Sca_ck_em` as a routine calls it in the middle of its move, before
    /// this tick's `Oba_set_ofs`: `Atd[0]` is still where the last tick's
    /// pushes left it, whatever the routine has done to `Pos` and the facing
    /// since, with the `Atw_x` and `Atw_z` it had then, and the push moves
    /// the body by as much.
    pub(crate) fn sca_ck_stored(&mut self, mask: u16) {
        let no_oba = std::mem::replace(&mut self.z.no_oba, true);
        self.sca_ck_ahead(mask, self.z.atw);
        self.z.no_oba = no_oba;
    }

    /// `Sca_ck_em` with the records of `mask`.
    fn sca_ck_masked(&mut self, mask: u16) {
        let ahead = self.atd_ahead();
        self.sca_ck_ahead(mask, ahead);
    }

    /// [`Em::sca_ck_masked`] for a box `ahead` of the body.
    fn sca_ck_ahead(&mut self, mask: u16, [ahead_x, ahead_z]: [i32; 2]) {
        self.z.sca_info = 0;
        let radius = i32::from(self.z.atd.w);
        let depth = self.z.atd_d.map_or(radius, i32::from);
        let room = self.mover.tick.room;
        let keeps_hit = matches!(self.mover.tick.id, CROW_ID | MRX_ID);
        let body = &mut *self.mover.player;
        if *self.be_flg & BE_NO_SCA == 0
            && let Some(sca) = &room.sca
        {
            *self.be_flg &= !BE_PUSHED_Z;
            let [old_x, old_z] = body.collision_mirror;
            let prev = [old_x, body.pos[1], old_z];
            let [at_x, at_z] = sca_point(self.z, body.pos, [ahead_x, ahead_z]);
            let at = [at_x, body.pos[1], at_z];
            let floor = self.z.floor;
            if keeps_hit {
                self.z.sca_hit =
                    crate::sca::first_hit(sca, mask, at, radius, floor).map(|record| {
                        [
                            i32::from(record.x),
                            i32::from(record.z),
                            i32::from(record.width),
                            i32::from(record.depth),
                        ]
                    });
            }
            let resolved = crate::sca::resolve_with_offset(
                sca,
                mask,
                prev,
                at,
                [radius, depth],
                floor,
                [ahead_x, ahead_z],
            );
            // `Sca_ck_info`'s push moves what `Null_pos_set` adds to as well.
            let (dx, dz) = (resolved.pos[0] - at[0], resolved.pos[2] - at[2]);
            let base = &mut self.mover.work.base;
            base[0] = base[0].wrapping_add(dx as i16);
            base[2] = base[2].wrapping_add(dz as i16);
            // It moves the body through `Atd`, which others then push against.
            self.z.atd.at[0] += dx;
            self.z.atd.at[2] += dz;
            if dz != 0 {
                *self.be_flg |= BE_PUSHED_Z;
            }
            body.pos[0] += dx;
            body.pos[1] = resolved.pos[1];
            body.pos[2] += dz;
            self.z.sca_info = u32::from(resolved.hit);
        }
        body.collision_mirror = sca_point(self.z, body.pos, [ahead_x, ahead_z]);
    }

    /// `Root_ck`, toward the player.
    fn root_ck(&mut self) {
        let [x, _, z] = self.world.player;
        self.root_ck_to([x as i16, z as i16], None);
    }

    /// `Em_Zombie`'s `Root_ck`, toward [`World::root_target`]: the partner
    /// when she has this zombie nearest.
    fn root_ck_zombie(&mut self) {
        if !(0x10..=0x1F).contains(&self.mover.tick.id) {
            self.root_ck();
            return;
        }
        let [x, _, z] = self.world.root_target;
        self.root_ck_to([x as i16, z as i16], None);
    }

    fn joint(&mut self, bank: Bank, late: u16) -> bool {
        self.work().bank = bank;
        self.mover.joint_move_late(late)
    }

    fn spd(&mut self, bank: Bank) {
        self.work().bank = bank;
        self.mover.spd_get();
    }

    fn clip(&mut self, clip: u8, count: u8, hokan: u8) {
        let work = self.work();
        work.move_no = clip;
        work.move_cnt = count;
        work.hokan = hokan;
    }

    fn state(&mut self, one: u8, two: u8) {
        self.work().routine = [1, one, two, 0];
    }

    fn step(&mut self, ended: bool) {
        self.work().routine[2] += u8::from(ended);
    }

    fn rnd(&mut self) -> u8 {
        self.world.rnd.draw()
    }

    fn goto_dest(&mut self, rate: i32) {
        let [x, z] = self.work().dest;
        self.goto(i32::from(x), i32::from(z), rate);
    }

    fn goto_player(&mut self, rate: i32) {
        let [x, _, z] = self.world.player;
        self.goto(x, z, rate);
    }

    /// `Goto00`.
    fn goto(&mut self, x: i32, z: i32, rate: i32) {
        let body = &mut *self.mover.player;
        let target = direction_ck(body.pos[0], body.pos[2], x, z);
        body.angle = goto(body.angle, target, rate);
    }

    /// `Goto00_ck` toward the player: 0 once within `rate`, or the way to turn.
    fn turn_to_player(&mut self, rate: i32) -> i32 {
        let body = &*self.mover.player;
        let [x, _, z] = self.world.player;
        let target = direction_ck(body.pos[0], body.pos[2], x, z);
        turn_within(body.angle, target, rate)
    }

    fn player_within(&self, angle: u16, within: i32) -> bool {
        let [x, _, z] = self.world.player;
        self.place_within([x, z], angle, within)
    }

    /// `Dir_pos_ck` on any place.
    fn place_within(&self, [x, z]: [i32; 2], angle: u16, within: i32) -> bool {
        let body = &*self.mover.player;
        let direction = direction_ck(body.pos[0], body.pos[2], x, z);
        (i32::from(direction) + within - i32::from(angle)) & 0xFFF < within * 2
    }

    /// `splayer_work`, or an empty one with nobody in it.
    fn splayer(&self) -> Splayer {
        self.world.splayer.clone().unwrap_or_default()
    }

    /// Writes `splayer_work`; with nobody in it, nothing keeps what `write`
    /// does.
    fn write_splayer<T>(&mut self, write: impl FnOnce(&mut Splayer) -> T) -> T {
        match self.world.splayer.as_mut() {
            Some(splayer) => write(splayer),
            None => write(&mut Splayer::default()),
        }
    }

    /// `Cdir_ck` on the player: they face the same way as this body.
    fn cdir_player(&mut self) -> bool {
        let mine = self.mover.player.angle;
        self.world
            .player_facing()
            .wrapping_sub(mine)
            .wrapping_add(0x400)
            & 0xFFF
            < 0x800
    }

    /// `Pl_life_down`, under the new game's `hard_mode` and `censorship_off`.
    fn pl_life_down(&mut self, down: i32, low: bool) -> u8 {
        let (left, near_death, result) = life_down(
            *self.world.player_life,
            down,
            low,
            self.world.pl.near_death,
            self.world.difficulty,
        );
        *self.world.player_life = left;
        self.world.pl.near_death = near_death;
        if result == 2 {
            self.world.pl.damage_cnt |= 0x80;
            self.world.pl.die_start = true;
        }
        result
    }

    /// `FUN_0045b870`, which `Em_Zombie` calls after the arm's pull: the head
    /// that Claire's stomp raised `FLAG_HEAD_LEFT` for leaves the body at
    /// `(300, -300, 0)` turned by the facing and a half turn, then each move
    /// turns `0x80` about z and `0x40` about x, moves, and is pushed back off
    /// the room's walls (`PARTS_MASK`, 100 wide), which turn it round. Falling
    /// at 50 a tick, it bounces 200 above the ground with half its speed along
    /// and a quarter back up; each bounce off the ground (and each off a wall)
    /// bleeds (`Esp_call` of size 1000, a `Rnd` direction) and the ground's
    /// also knocks (sound 7). After its third the part is turned off.
    ///
    /// The blood is on the head's matrix and follows it. The end, by a wall
    /// or by the ground, puts out the fire on the head (`Esp_kill(5, 3)` on
    /// the part's `Workm`, the flame `FUN_00456780` lights there).
    ///
    /// The first tick also writes `Neck_flg`'s 1, after which `Rot_neck_em` no
    /// longer turns the neck, and whoever looks at the neck looks at the head,
    /// where [`Zombie::redraw`] leaves the part.
    fn kicked_head(&mut self) {
        const GRAVITY: i16 = 0x32;
        const RADIUS: i32 = 100;
        const ABOVE: i32 = 200;
        if self.z.flags & (FLAG_HEAD_LEFT | FLAG_HEAD_FLYING) == 0 {
            return;
        }
        if self.z.flags & FLAG_HEAD_LEFT != 0 {
            self.z.flags = (self.z.flags & !FLAG_HEAD_LEFT) | FLAG_HEAD_FLYING;
            let pose = self.mover.part_matrix(usize::from(HEAD_PART));
            // `Be_flg |= 0x8040`: it is drawn wherever it flies in the view.
            self.work().own_view_parts |= 1 << HEAD_PART;
            if !self.z.kick_head(pose, self.mover.player.angle) {
                return;
            }
        }
        let Some(mut head) = self.z.head.take() else {
            return;
        };
        let spin = player2::rot_matrix([0x40, 0, 0x80]);
        head.matrix.m = player2::mul_matrix(&head.matrix.m, &spin);
        let old = head.matrix.t;
        for (axis, speed) in head.matrix.t.iter_mut().zip(head.speed) {
            *axis += i32::from(speed);
        }
        let sca = self.mover.tick.room.sca.as_ref();
        let ground = sca.map_or(0, |sca| {
            i32::from(crate::sca::ground_at(sca, old, RADIUS, PARTS_MASK).height as i16)
        });
        let hits = |from: [i32; 3], at: [i32; 3]| {
            sca.is_some_and(|sca| {
                let floor = ((-at[1] / 1800) & 0x1F) as u8;
                crate::sca::resolve_on_floor(sca, PARTS_MASK, from, at, RADIUS, floor).hit
            })
        };
        if hits(old, head.matrix.t) {
            head.matrix.t = old;
            head.speed[0] = head.speed[0].wrapping_neg();
            head.speed[2] = head.speed[2].wrapping_neg();
            self.head_blood(&head);
            let left = head.bounces;
            head.bounces = left.wrapping_sub(1);
            if left == 0 || hits(old, old) {
                self.head_gone(&head);
                return;
            }
        }
        head.speed[1] = head.speed[1].wrapping_add(GRAVITY);
        if head.matrix.t[1] > ground - ABOVE {
            head.speed[0] >>= 1;
            head.speed[2] >>= 1;
            head.speed[1] = (head.speed[1] >> 2).wrapping_neg();
            head.matrix.t[1] = ground - ABOVE;
            self.head_blood(&head);
            self.snd_se_enem(7);
            let left = head.bounces;
            head.bounces = left.wrapping_sub(1);
            if left == 0 {
                self.head_gone(&head);
                return;
            }
        }
        self.z.head = Some(head);
    }

    /// `FUN_0045b870`'s blood where the head is: `Esp_call(0x3E8)`.
    /// It's on the head's matrix, which it follows as the head flies.
    fn head_blood(&mut self, head: &KickedHead) {
        let dir = (u16::from(self.rnd()) << 4) as i16;
        let anchor = self.anchor(HEAD_PART.into());
        self.world
            .effects
            .call_on_part(0, 0, 1000, dir, anchor, head.matrix, [0; 3]);
    }

    /// This body's part, as an effect on its matrix names it.
    fn anchor(&self, part: usize) -> crate::esp2::Anchor {
        crate::esp2::Anchor {
            body: crate::esp2::Body::Enemy(self.world.slot as u8),
            part: part as u8,
        }
    }

    /// `FUN_0045b870`'s end: the head is turned off, and the fire on it
    /// (kind 5 row 3 on the part's `Workm`) is put out.
    fn head_gone(&mut self, head: &KickedHead) {
        self.z.rest_head(head);
        player2::set_part_flags(self.mover.work, HEAD_PART, 0);
        self.kill_part_effects(5, 3, HEAD_PART.into());
    }

    /// `Esp_kill` on a part's `Workm`: the effects of a kind and row there go.
    fn kill_part_effects(&mut self, kind: u8, row: u8, part: usize) {
        let on_part = crate::esp2::MatrixKey::Work(crate::esp2::WorkMatrix {
            slot: Some(self.world.slot),
            part: Some(part),
        });
        self.world.effects.kill_on(kind, row, on_part);
    }

    /// `FUN_0045bd20`, the arm the shove's end took off.
    fn pull_arm(&mut self) {
        let Some(mut arm) = self.z.pulled.take() else {
            return;
        };
        // `Super`: the player's part 0 as the last draw composed it.
        let Some(root) = self
            .world
            .pl
            .parts
            .first()
            .copied()
            .flatten()
            .or(self.world.pl.root)
        else {
            return;
        };
        if arm.done {
            let turn = if arm.behind { 0 } else { 0x800u16 };
            let rest = [
                0,
                self.world.player_facing().wrapping_add(turn) as i16,
                -0x400,
            ];
            let facing = self.mover.player.angle;
            // `Parts_down` starts from `Workm` as the last draw left it.
            let world = arm.world;
            let mut thrown = ThrownPart::new(arm.part, world, facing, (0, -20), 0x1E, rest);
            thrown.take_below(&self.mover.tick.skeleton.children);
            let hidden = self.work().hidden_parts;
            self.z.let_arm_go(thrown, hidden);
            return;
        }
        let hand = match arm.below {
            // The first tick reads the last tick's `Workm`, from before the
            // clip stopped writing the hand.
            None => arm.hand.relative_to(&root),
            Some((forearm, hand)) => root
                .comp(&arm.local)
                .comp(&forearm)
                .comp(&hand)
                .relative_to(&root),
        };
        if arm.below.is_none() {
            // `Be_flg |= 0x9280`, and `0x9200` on the two parts below it: each
            // is drawn by its own place, in the player's hands and as it falls.
            self.work().own_view_parts |= 0b111 << arm.part;
            self.work().own_light_parts |= 0b111 << arm.part;
            arm.local = arm.world.relative_to(&root);
            let (x, z) = (
                i32::from((hand.t[0] >> 1) as i16),
                i32::from((hand.t[2] >> 1) as i16),
            );
            arm.hold = [x, i32::from((hand.t[1] as i16).wrapping_add(200)), z];
            self.snd_se_enem(9);
            // `Be_flg`'s 0x200 stops the clip writing the rest of the arm from
            // the next tick on, so it stays where this tick's `Joint_move` put it.
            let part = usize::from(arm.part);
            arm.below = self
                .mover
                .part_local(part + 1)
                .zip(self.mover.part_local(part + 2));
            if square_root0(x.wrapping_mul(x).wrapping_add(z.wrapping_mul(z))) > 800 {
                arm.done = true;
                self.z.pulled = Some(arm);
                return;
            }
        }
        let left = arm.left;
        arm.left = left.wrapping_sub(1);
        arm.done = left == 0;
        let shake = i16::from(self.rnd() & 0xF) * (1 - 2 * i16::from(arm.left & 1)) - 8;
        // `Workm` as the last draw composed it: the arm's blood is called on
        // it, before this tick's hold and shake move `M`.
        let drawn = arm.world;
        arm.shake(&hand, shake);
        if arm.left & 3 == 0 {
            let dir = self.angle();
            let row = self.rnd() & 1;
            let size = u16::from(self.rnd()) + 0xC18;
            // On the arm's `Workm`, which it follows as the arm shakes.
            let anchor = self.anchor(usize::from(arm.part));
            self.world
                .effects
                .call_on_part(0, row, size, dir, anchor, drawn, [0; 3]);
            let size = u16::from(self.rnd() & 1) + 0xC18;
            let side = (i32::from(arm.part) / 3 - 3) * 500 - 0xFA;
            self.effect(0, 0, size, dir, 0, [0, -500, side]);
        }
        self.z.pulled = Some(arm);
    }

    /// `Em10_Damage` and `Em10_Die`'s start: a shot lets go of the player.
    fn let_go(&mut self) {
        if self.world.pl.routine[0] == player2::MODE_HELD
            && self.world.pl.held_by == Some(self.world.slot)
        {
            self.world.pl.damage_cnt &= 0x7F;
            self.world.pl.neck.flags &= 0xED;
            self.world.pl.routine = [1, 0, 0, 0];
            self.world.pl.bank = Bank::Weapon;
            self.world.pl.be_flg &= !0x1004;
            *self.be_flg &= !0x1004;
        }
    }
}

/// `Root_ck`'s words on a work: its turn (`+0x150`), which counts 6 down to
/// 0, `Status_flg` (its sight bit) and `Dest`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RootCk {
    pub cnt: u8,
    pub status: u16,
    pub dest: [i16; 2],
}

/// The nine words of its frame `kara_rootck2` works `Dest` out from
/// (`0x4dfb69` on). A search that reaches the target writes them from the
/// best route's first edge. One that finds no route, from an area with no
/// links (room 212's walkway, its areas 2 and 3) or to an area none lead to,
/// writes none of them and still reads them: they hold what the stack held,
/// which is what the frame's drawing left there (under Wine a window's
/// width and height, a float and two heap pointers). In the recordings
/// looked at a dog reads the same nine at every look of one recording, and
/// others in the next recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootStack {
    /// `[esp + 0x3f]`: the edge runs along z.
    pub along_z: bool,
    /// `[esp + 0x38]` and `[esp + 0x2c]`: the point on the edge.
    pub edge: [i32; 2],
    /// `[esp + 0x88]` and `[esp + 0x5c]`: the point after it.
    pub next: [i32; 2],
    /// `[esp + 0x64]` and `[esp + 0x6c]`: the edge's first corner.
    pub first: [i32; 2],
    /// `[esp + 0x74]` and `[esp + 0x7c]`: its second.
    pub second: [i32; 2],
}

impl RootStack {
    /// What a dog's `Root_ck` found there in a recording under Wine 11.20
    /// (room 212, `Em_20` from `em_dog_normal_00`): a run hands over its own
    /// reference's (`set_re2_root_stack`).
    pub const RECORDED: Self = Self {
        along_z: false,
        edge: [0x0015_0000, 0x0143_73F8],
        next: [1, 480],
        first: [0, 0x4100_0800],
        second: [2, 0x0161_EE08],
    };

    /// The words in the trace's order (`rk`): the flag, the edge, the next
    /// point and the two corners.
    pub fn from_words(words: [i32; 9]) -> Self {
        Self {
            along_z: words[0] != 0,
            edge: [words[1], words[2]],
            next: [words[3], words[4]],
            first: [words[5], words[6]],
            second: [words[7], words[8]],
        }
    }

    /// `kara_rootck2` from `0x4dfb69`: `Dest` for a body at `body`. The
    /// point on the edge is stepped 800 along the edge's normal when the way
    /// to it is steeper than 10000 in 4096, and `Dest` is the point after it
    /// when the edge's corners, each brought in by 800, lie on either side of
    /// the way there. Every step is the original's 32-bit one, and `Dest`
    /// keeps the low halves. The one input the original doesn't survive, a
    /// slope of `i32::MIN` over -1 (its `IDIV` faults), leaves the point where
    /// it is here.
    pub fn dest(&self, body: [i32; 2]) -> [i16; 2] {
        let aim = |own: i32, other: i32, own_body: i32, other_body: i32| -> i32 {
            let delta = own.wrapping_sub(own_body);
            let square = delta != 0 && {
                let slope = other.wrapping_sub(other_body).wrapping_shl(12);
                slope.wrapping_div(delta).wrapping_abs() <= 10000
            };
            if square {
                own
            } else if delta < 0 {
                own.wrapping_add(800)
            } else {
                own.wrapping_sub(800)
            }
        };
        let mut edge = self.edge;
        let shift = if self.along_z {
            edge[0] = aim(edge[0], edge[1], body[0], body[1]);
            [0, 800]
        } else {
            edge[1] = aim(edge[1], edge[0], body[1], body[0]);
            [800, 0]
        };
        let way = [
            self.next[0].wrapping_sub(body[0]),
            self.next[1].wrapping_sub(body[1]),
        ];
        // `OuterProduct0`'s y of a corner and the way.
        let side = |corner: [i32; 2]| {
            way[0]
                .wrapping_mul(corner[1])
                .wrapping_sub(corner[0].wrapping_mul(way[1]))
        };
        let first = [0, 1].map(|n| self.first[n].wrapping_add(shift[n]).wrapping_sub(body[n]));
        let second = [0, 1].map(|n| self.second[n].wrapping_sub(body[n].wrapping_add(shift[n])));
        let to = if side(first) ^ side(second) < 0 {
            self.next
        } else {
            edge
        };
        [to[0] as i16, to[1] as i16]
    }
}

impl Default for RootStack {
    fn default() -> Self {
        Self::RECORDED
    }
}

/// What `Root_ck` reads of the room and the player.
pub(crate) struct RootWorld<'a> {
    pub guides: &'a [Guide],
    /// The rows past them (`guides_past`).
    pub past: &'a [(u8, Guide)],
    pub sca: &'a [ScaRect],
    pub player_neck: Option<[i32; 3]>,
    /// What `kara_rootck2`'s frame holds before it runs.
    pub stack: RootStack,
}

/// `Root_ck` (`0x4df320`) for a body at `body` with its head at `neck` and
/// `Type` `kind`, toward `point`, or with `area` the middle of that guide
/// area: every tick whose turn's top bit is clear it looks for the player
/// (`Status_flg`'s `0x800`); `Type`'s `0x1000` heads straight for the point;
/// otherwise in the point's area `Dest` is the point, and from another area
/// `kara_rootck2` finds the way on the turn's 0. 0 finds no way, 1 has its
/// target in this area and 2 is a tick without a look. The zombies and the
/// partner (`Spl_Root_ck_sys`) share it.
pub(crate) fn root_ck(
    state: &mut RootCk,
    kind: u16,
    world: &RootWorld<'_>,
    body: [i32; 3],
    neck: Option<[i32; 3]>,
    point: [i16; 2],
    area: Option<u8>,
) -> u8 {
    if state.cnt & 0x7F == 0 {
        state.cnt |= 7;
    }
    state.cnt = state.cnt.wrapping_sub(1);
    if state.cnt & 0x80 == 0 {
        state.status &= !STATUS_IN_SIGHT;
        if let (Some(from), Some(to)) = (neck, world.player_neck)
            && !sca_ck_line(world.sca, from, to, 0x2000)
        {
            state.status |= STATUS_IN_SIGHT;
        }
    }
    if kind & TYPE_STRAIGHT != 0 {
        state.dest = point;
        return 2;
    }
    if kind & TYPE_HELD != 0 || state.cnt & 0x80 != 0 {
        return 2;
    }
    if area.is_some() && world.guides.is_empty() {
        // A room with no table (six of the game's): the body keeps its way.
        return if state.cnt == 0 { 1 } else { 2 };
    }
    let here = guide_check(world.guides, body[0] as i16, body[2] as i16);
    let middle = area
        .and_then(|area| world.guides.get(usize::from(area)))
        .map(|guide| {
            let (x, z) = guide.middle();
            [x, z]
        });
    let (there, target) = match area {
        Some(area) => (Some(area), middle.unwrap_or(point)),
        None => (guide_check(world.guides, point[0], point[1]), point),
    };
    // A body off every area that heads for one: `kara_rootck2` searches from
    // row 0xFF, which is whatever the room's file holds 3 KB past the table.
    let here = here.or(area.map(|_| OFF_GUIDES));
    let (Some(here), Some(there)) = (here, there) else {
        return 0;
    };
    if here == there {
        state.dest = target;
        return 1;
    }
    if state.cnt == 0 {
        let from = [body[0], body[2]];
        let rows = GuideRows {
            areas: world.guides,
            past: world.past,
        };
        if let Some(dest) = kara_rootck2(&rows, here, there, from, target, &world.stack) {
            state.dest = dest;
        }
        return 1;
    }
    2
}

/// `Sca_ck_em`'s mask for a zombie.
pub const MASK: u16 = 0x400;

/// `Goto00_ck` and `Goto01_ck`: 0 once `angle` is within `rate` of `target`, or
/// the way to turn.
pub(crate) fn turn_within(angle: u16, target: u16, rate: i32) -> i32 {
    let error = (i32::from(target.wrapping_sub(angle)) + rate) & 0xFFF;
    if error < rate * 2 {
        0
    } else if error > 0x800 {
        -rate
    } else {
        rate
    }
}

/// `Guide_check`'s answer for a point in no area.
const OFF_GUIDES: u8 = 0xFF;

/// The guide table as `kara_rootck2` reads it, on past its last area.
pub struct GuideRows<'a> {
    pub areas: &'a [Guide],
    pub past: &'a [(u8, Guide)],
}

impl GuideRows<'_> {
    /// A row: past the table, one the room kept. Row 0xFF not kept has no
    /// links.
    fn get(&self, row: u8) -> Option<Guide> {
        let area = self.areas.get(usize::from(row)).copied();
        let past = || self.past.iter().find(|(at, _)| *at == row);
        area.or_else(|| past().map(|(_, guide)| *guide))
            .or_else(|| (row == OFF_GUIDES).then(Guide::default))
    }
}

/// `Guide_check`: the last area holding the point.
pub fn guide_check(guides: &[Guide], x: i16, z: i16) -> Option<u8> {
    guides
        .iter()
        .enumerate()
        .rev()
        .find(|(_, guide)| {
            (x.wrapping_sub(guide.x0) as u16) < (guide.x1.wrapping_sub(guide.x0) as u16)
                && (z.wrapping_sub(guide.z0) as u16) < (guide.z1.wrapping_sub(guide.z0) as u16)
        })
        .map(|(index, _)| index as u8)
}

/// The edge `kara_rootck2` crosses between two areas: its first corner, its
/// second, the point on it and whether it runs along z.
fn shared_edge(a: &Guide, b: &Guide) -> ([i16; 2], [i16; 2], [i16; 2], bool) {
    if a.z0 == b.z1 || a.z1 == b.z0 {
        let z = if a.z1 == b.z0 { a.z1 } else { a.z0 };
        let (x0, x1) = (a.x0.max(b.x0), a.x1.min(b.x1));
        let middle = ((i32::from(x0) + i32::from(x1)) >> 1) as i16;
        ([x0, z], [x1, z], [middle, z], false)
    } else {
        let x = if a.x1 == b.x0 { b.x0 } else { a.x0 };
        let (z0, z1) = (a.z0.max(b.z0), a.z1.min(b.z1));
        let middle = ((i32::from(z0) + i32::from(z1)) >> 1) as i16;
        ([x, z0], [x, z1], [x, middle], true)
    }
}

/// `kara_rootck2`: the way through the areas to the target. It searches every
/// route without crossing an area twice and heads for the best's first edge,
/// or straight for its second point if the first edge's corners allow. With
/// no route it heads where `stack`, what its frame held, says. `None` is a
/// link to a row the room didn't keep, which isn't followed.
pub fn kara_rootck2(
    guides: &GuideRows<'_>,
    from: u8,
    to: u8,
    body: [i32; 2],
    target: [i16; 2],
    stack: &RootStack,
) -> Option<[i16; 2]> {
    const DEPTH: usize = 16;
    let to_bit = (1u32 << (to & 31)) as u16;
    let mut links = [0u16; DEPTH + 2];
    let mut visited = [0u16; DEPTH + 2];
    let mut cost = [0u16; DEPTH + 2];
    let mut nodes = [0u8; DEPTH + 2];
    let mut points = [[0i16; 2]; DEPTH + 3];
    let mut corners = [([0i16; 2], [0i16; 2]); DEPTH + 2];
    let mut along_z = [false; DEPTH + 2];
    let mut best = i32::MAX;
    let mut route = None;
    let mut level = 0usize;
    let mut current = from;
    links[0] = guides.get(from)?.links;
    visited[0] = (1u32 << (from & 31)) as u16;
    nodes[0] = from;
    points[0] = [body[0] as i16, body[1] as i16];
    while links[0] != 0 || level != 0 {
        let remaining = links[level];
        if remaining == 0 {
            level -= 1;
            current = nodes[level];
        } else if remaining & to_bit == 0 {
            let next = remaining.trailing_zeros() as u8;
            let bit = 1u16 << next;
            links[level] = remaining & !bit;
            if level >= DEPTH {
                continue;
            }
            let (a, b) = (guides.get(current)?, guides.get(next)?);
            let (first, second, point, z) = shared_edge(&a, &b);
            corners[level + 1] = (first, second);
            along_z[level + 1] = z;
            points[level + 1] = point;
            let dx = (i32::from(points[level][0]) - i32::from(point[0])).abs();
            let dz = (i32::from(points[level][1]) - i32::from(point[1])).abs();
            cost[level + 1] = ((dx + dz) as u16).wrapping_add(cost[level]);
            nodes[level + 1] = next;
            visited[level + 1] = visited[level] | bit;
            links[level + 1] = b.links & !visited[level + 1];
            level += 1;
            current = next;
        } else {
            links[level] = remaining & !to_bit;
            let (a, b) = (guides.get(current)?, guides.get(to)?);
            let (first, second, point, z) = shared_edge(&a, &b);
            corners[level + 1] = (first, second);
            along_z[level + 1] = z;
            points[level + 1] = point;
            points[level + 2] = target;
            let from_edge = |a: i16, b: i16| (i32::from(a) - i32::from(b)) >> 3;
            let (x, z) = (
                from_edge(points[level][0], point[0]),
                from_edge(points[level][1], point[1]),
            );
            let (tx, tz) = (
                from_edge(target[0], point[0]),
                from_edge(target[1], point[1]),
            );
            let total = crate::sca::square_root0(z * z + x * x)
                + crate::sca::square_root0(tz * tz + tx * tx)
                + i32::from(cost[level]);
            if total < best {
                best = total;
                route = Some((points[1], corners[1], points[2], along_z[1]));
                // The original's search carries on from the route's first area.
                current = nodes[1];
                if level == 0 {
                    current = to;
                }
            }
        }
    }
    let wide = |point: [i16; 2]| point.map(i32::from);
    let words = route.map_or(*stack, |(edge, (first, second), next, along_z)| RootStack {
        along_z,
        edge: wide(edge),
        next: wide(next),
        first: wide(first),
        second: wide(second),
    });
    Some(words.dest(body))
}

/// `BYTE_0053ad38`: the shapes `Sca_ck_line` doesn't test.
const LINE_SKIPPED: [u8; 16] = [0, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0];

/// `Sca_ck_line`, without its answers beyond a hit: whether a box of `mask`
/// stands between two points, in plan and from both sides.
pub fn sca_ck_line(sca: &[ScaRect], from: [i32; 3], to: [i32; 3], mask: u16) -> bool {
    sca.iter().any(|record| {
        record.id & mask != 0
            && LINE_SKIPPED[usize::from(record.id & 0xF)] == 0
            && line_hits(record, from, to)
    })
}

/// [`sca_ck_line`] with `param_4` zero: the line seen from above, at any height.
pub fn sca_ck_line_plan(sca: &[ScaRect], from: [i32; 3], to: [i32; 3], mask: u16) -> bool {
    sca.iter().any(|record| {
        record.id & mask != 0
            && LINE_SKIPPED[usize::from(record.id & 0xF)] == 0
            && line_sides(record, from, to).is_some()
    })
}

/// Whether the line crosses a record from above, and if so `DWORD_00689c88`:
/// 2 if an end is inside it, otherwise 3.
fn line_sides(record: &ScaRect, from: [i32; 3], to: [i32; 3]) -> Option<u32> {
    let (x, z) = (i32::from(record.x), i32::from(record.z));
    let (width, depth) = (i32::from(record.width), i32::from(record.depth));
    let within = |value: i32, base: i32, size: i32| (value.wrapping_sub(base) as u32) < size as u32;
    if (within(from[0], x, width) && within(from[2], z, depth))
        || (within(to[0], x, width) && within(to[2], z, depth))
    {
        Some(2)
    } else {
        crosses(from[0], from[2], to[0], to[2], x, z, width, depth).then_some(3)
    }
}

fn line_hits(record: &ScaRect, from: [i32; 3], to: [i32; 3]) -> bool {
    let (x, z) = (i32::from(record.x), i32::from(record.z));
    let (width, depth) = (i32::from(record.width), i32::from(record.depth));
    let within = |value: i32, base: i32, size: i32| (value.wrapping_sub(base) as u32) < size as u32;
    let Some(mut sides) = line_sides(record, from, to) else {
        return false;
    };
    let mut floor = 0i32;
    if record.floor != 0 {
        floor = -0x708 * record.floor.trailing_zeros() as i32;
    }
    let step = i32::from(record.kind >> 6 & 0x1F) * -0x12 - i32::from(record.kind >> 11);
    let top = floor.wrapping_add(step.wrapping_mul(-100));
    let lift = step.wrapping_mul(-100);
    let below = |y: i32| (y.wrapping_add(lift) as u32) < top as u32;
    if (below(from[1]) && within(from[2], z, depth)) || (below(to[1]) && within(to[2], z, depth)) {
        sides ^= 2;
    } else if !crosses_height(from[1], from[2], to[1], to[2], step * 100, floor, z, depth) {
        return false;
    }
    if (below(from[1]) && within(from[0], x, width)) || (below(to[1]) && within(to[0], x, width)) {
        return sides != 0;
    }
    crosses_height(from[1], from[0], to[1], to[0], step * 100, floor, x, width)
}

/// Whether the segment leaves a box's four sides on both tests the original
/// makes, which is the same sum in plan and against a height.
#[allow(clippy::too_many_arguments)]
fn crosses(ax: i32, az: i32, bx: i32, bz: i32, x: i32, z: i32, width: i32, depth: i32) -> bool {
    let (w, d) = (width, depth);
    let across = az.wrapping_sub(bz);
    let along = ax.wrapping_sub(bx);
    let a = (x - ax + w).wrapping_mul(across);
    let b = (z - az).wrapping_mul(along);
    let c = (d - az + z).wrapping_mul(along);
    let e = (x - ax).wrapping_mul(across);
    let g = (ax - x).wrapping_mul(d);
    let h = (bx - x).wrapping_mul(d);
    let first = c.wrapping_sub(a) ^ b.wrapping_sub(e);
    let second =
        (bz - z).wrapping_mul(w).wrapping_sub(h) ^ (az - z).wrapping_mul(w).wrapping_sub(g);
    let third = c.wrapping_sub(e) ^ b.wrapping_sub(a);
    let fourth = (bz - d - z).wrapping_mul(w).wrapping_add(h).wrapping_neg()
        ^ (az - d - z).wrapping_mul(w).wrapping_add(g).wrapping_neg();
    !(first & second >= 0 && third & fourth >= 0)
}

#[allow(clippy::too_many_arguments)]
fn crosses_height(
    ay: i32,
    aw: i32,
    by: i32,
    bw: i32,
    high: i32,
    low: i32,
    base: i32,
    size: i32,
) -> bool {
    let across = aw.wrapping_sub(bw);
    let along = ay.wrapping_sub(by);
    let span = low.wrapping_sub(high);
    let a = (low - ay).wrapping_mul(across);
    let b = (high - ay).wrapping_mul(across);
    let c = (size - aw + base).wrapping_mul(along);
    let e = (base - aw).wrapping_mul(along);
    let g = (aw - base).wrapping_mul(span);
    let h = (bw - base).wrapping_mul(span);
    let first = b.wrapping_sub(e) ^ a.wrapping_sub(c);
    let second = size.wrapping_mul(by.wrapping_sub(high)).wrapping_sub(h)
        ^ size.wrapping_mul(ay.wrapping_sub(high)).wrapping_sub(g);
    let third = b.wrapping_sub(c) ^ a.wrapping_sub(e);
    let fourth = (by - low).wrapping_mul(size).wrapping_add(h).wrapping_neg()
        ^ (ay - low).wrapping_mul(size).wrapping_add(g).wrapping_neg();
    !(first & second >= 0 && third & fourth >= 0)
}

/// An effect's type, row, size and direction.
#[derive(Debug, Clone, Copy)]
struct EffectCall {
    kind: u8,
    row: u8,
    size: u16,
    dir: i16,
}

/// `Esp_call` on a part's matrix (`matrix`, as its last draw left it) and a
/// vector on it: the slot keeps the part, which it follows if its blocks say
/// so. A body with no such part starts it at the body, on nothing.
fn part_effect(
    effects: &mut crate::esp2::Effects,
    call: EffectCall,
    anchor: crate::esp2::Anchor,
    matrix: Option<player2::Matrix>,
    point: [i32; 3],
    body: [i32; 3],
) -> Option<usize> {
    let EffectCall {
        kind,
        row,
        size,
        dir,
    } = call;
    let Some(matrix) = matrix else {
        let at = body.map(|axis| axis as i16);
        return effects.call(kind, row, size, dir, at, false);
    };
    let point = point.map(|axis| axis as i16);
    effects.call_on_part(kind, row, size, dir, anchor, matrix, point)
}

/// `Pl_life_down` (0x4DCA40): the life left, the near-death bit, and 1 for
/// the bite that leaves the player on their last legs or 2 for the one that
/// kills.
///
/// A bite of 40 or less grows by half when the life is over 120, or at any
/// life under ARRANGE MODE (`censorship_off`). At Extreme Battle's level 3
/// (`WORD_0098EB22 == 3`) what that leaves under 30 is then taken five
/// times, and under 60 twice. Under HARD, a bite under 60 then grows by a
/// quarter (by half under ARRANGE), both rounded toward 0; and a player
/// with 50 or more life loses at most what they have, which leaves them at
/// exactly 0, alive. The debug invincibility (`FUN_0050aaa0`) isn't
/// modelled.
pub(crate) fn life_down(
    life: i16,
    down: i32,
    low: bool,
    near_death: bool,
    difficulty: Difficulty,
) -> (i16, bool, u8) {
    let mut down = down;
    if (difficulty.uncensored || life > 0x78) && down <= 0x28 {
        down += down >> 1;
    }
    if difficulty.level == 3 {
        if down < 0x1E {
            down *= 5;
        } else if down < 0x3C {
            down *= 2;
        }
    }
    if difficulty.hard {
        if down < 0x3C {
            down += if difficulty.uncensored {
                down / 2
            } else {
                down / 4
            };
        }
        if life >= 0x32 && down > i32::from(life) {
            down = i32::from(life);
        }
    }
    let left = life.wrapping_sub(down as i16);
    if left >= 0 {
        return (left, near_death, 0);
    }
    if low || (left >= -0xE && !near_death) {
        // Setting the bit writes `+0x154` as a whole word, over the life.
        return (0, true, 1);
    }
    (left, near_death, 2)
}

/// `Em_Zombie` (`0x4517f0`) after the low side is raised: a body with its
/// low side but not its high one loses the low one for the tick while the
/// player's tilt (`status`, `Status_flg`'s top bits) is up and the body is
/// less than 1500 above the player, or level and less than 1000 above,
/// unless the player holds weapon 0xE or 0x12. Ada's aim at a body down
/// reads it (`Aida_em10_at00_spl`).
fn low_side_in_sight(be_flg: u32, weapon: u8, status: u16, player_y: i32, y: i32) -> u32 {
    if be_flg & BE_LOW == 0 || be_flg & BE_HIGH != 0 || matches!(weapon, 0xE | 0x12) {
        return be_flg;
    }
    let up = status & 0x8000 != 0 && player_y - 0x5DC < y;
    let level = status & 0x4000 != 0 && player_y - 1000 < y;
    if up || level {
        be_flg & !BE_LOW
    } else {
        be_flg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Joint_trans2` with `Be_flg`'s `0x800`: `M` is scaled by `Size`, each
    /// value cut toward zero, and what is composed on it with it.
    #[test]
    fn a_shrunk_bodys_matrix_is_scaled_by_its_size() {
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(2),
            size: Some(0xE5E),
            ..Zombie::default()
        };
        let turn = zombie.drawn_turn(0x200, None);
        zombie.pose_tree.place(turn, [100, 0, 0]);
        zombie.redraw(0);
        let whole = player2::rot_matrix([0, 0x200, 0]);
        let drawn = zombie.drawn[1].unwrap();
        for (drawn, whole) in drawn.m.iter().flatten().zip(whole.iter().flatten()) {
            let scaled = i32::from(*whole) * 0xE5E / 0x1000;
            assert_eq!(i32::from(*drawn), scaled);
        }
        assert_eq!(drawn.t, [100, 0, 0]);
    }

    /// The G adult's arm (`FUN_0047a790`, `FUN_0047ab00`): off the skeleton
    /// it turns as `Workm` of the part it is on times its own `M`, in that
    /// order, without moving; it moves without turning; and back on the
    /// skeleton it has no `Workm` of its own.
    #[test]
    fn a_loose_part_turns_with_another_and_moves_apart_from_it() {
        let own = player2::rot_matrix([0x400, 0, 0]);
        let on = player2::Matrix {
            m: player2::rot_matrix([0, 0x400, 0]),
            t: [9000, 9000, 9000],
        };
        let mut zombie = Zombie::default();
        let start = player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [1, 2, 3],
        };
        for part in [9, 4] {
            zombie.loose.push(LoosePart {
                part,
                matrix: start,
                angles: [0; 3],
            });
        }
        zombie.turn_loose(9, 1, &own);
        assert_eq!(zombie.loose[0].matrix, start, "part 1 isn't drawn yet");
        zombie.drawn = vec![None, Some(on)];
        zombie.turn_loose(9, 1, &own);
        let turned = player2::mul_matrix(&on.m, &own);
        assert_ne!(turned, player2::mul_matrix(&own, &on.m));
        zombie.move_loose(9, [4, 5, 6]);
        let placed = player2::Matrix {
            m: turned,
            t: [4, 5, 6],
        };
        assert_eq!(zombie.loose[0].matrix, placed);
        assert_eq!(zombie.loose[1].matrix, start);
        zombie.join_loose(9);
        let left: Vec<u8> = zombie.loose.iter().map(|loose| loose.part).collect();
        assert_eq!(left, [4]);
        // `Init_Parts_work`, for a work taken again.
        zombie.leave_legs([0; 3], 0);
        zombie.shadow_half = Some(640);
        zombie.shadow_color = Some(0xC8_20C8);
        zombie.pool = 600;
        zombie.shadow_half_z = Some(540);
        zombie.shadow_off = true;
        zombie.shadow_place = Some((Some(0), 5, 5));
        zombie.last_draw = vec![Some(on)];
        zombie.start_parts_again();
        assert_eq!(zombie.loose, []);
        assert_eq!(zombie.last_draw(0), None);
        assert_eq!((zombie.shadow_half, zombie.shadow_half_z), (None, None));
        assert_eq!((zombie.shadow_color, zombie.shadow_place), (None, None));
        assert_eq!(zombie.pool, 0);
        assert!(!zombie.shadow_off && zombie.drawn.is_empty());
        assert_eq!((zombie.waist, zombie.legs), (None, None));
    }

    /// `Init_Parts_work` puts 1 in a part's `Be_flg` and 0 in its `+0x98` to
    /// `+0xa2`, so a work taken again has none of its last life's parts still
    /// bursting, falling, melting or run down.
    #[test]
    fn a_work_taken_again_has_no_part_falling_or_melting() {
        let burst = Burst {
            pushes: 1,
            wide: false,
        };
        let mut zombie = Zombie::test_loose(Some((10, 40)), Some((8, burst)));
        zombie.melting = vec![MeltingPart {
            part: 10,
            left: 5,
            stays: false,
            below: Vec::new(),
        }];
        zombie.test_blow(8);
        assert_eq!(zombie.thrown.len(), 1);
        assert_eq!(zombie.running_parts().count(), 1);
        assert_eq!(zombie.bursting_parts().count(), 1);
        zombie.start_parts_again();
        assert_eq!(zombie.thrown, []);
        assert_eq!(zombie.melting, []);
        assert_eq!(zombie.running_parts().count(), 0);
        assert_eq!(zombie.bursting_parts().count(), 0);
    }

    /// `ko_joint_trans2` scales a part with `Be_flg`'s 0x400 along its own
    /// axes and one with 0x2000 along the room's; a size no flag has it read,
    /// and a whole one, leave the mesh alone.
    #[test]
    fn a_part_is_drawn_at_its_own_size_as_its_flag_says() {
        let object = crate::model::TmdObject {
            vertices: vec![[100, 40, 0], [0, 0, 80]],
            normals: vec![[0x1000, 0, 0]; 2],
            ..Default::default()
        };
        let mesh = Tmd {
            objects: vec![object; 3],
        };
        let mut sizes = PartSizes::default();
        sizes.set(1, [0x1000, 0x400, 0x2000]);
        assert_eq!(sizes.of(1), [0x1000, 0x400, 0x2000]);
        assert_eq!(sizes.sized(&mesh), None);
        sizes.drawn = 0b11;
        let drawn = |sizes: &PartSizes| {
            let sized = sizes.sized(&mesh).unwrap();
            assert_eq!(sized.objects[1].vertices, mesh.objects[1].vertices);
            sized
                .objects
                .iter()
                .map(|part| part.size)
                .collect::<Vec<_>>()
        };
        let own = DrawSize::Own([0x1000, 0x400, 0x2000]);
        assert_eq!(drawn(&sizes), [DrawSize::Whole, own, DrawSize::Whole]);
        sizes.squashed = 0b10;
        let room = DrawSize::Room([0x1000, 0x400, 0x2000]);
        assert_eq!(drawn(&sizes), [DrawSize::Whole, room, DrawSize::Whole]);
        sizes.set(1, [0x1000; 3]);
        assert_eq!(sizes.sized(&mesh), None);
        // A part the mesh hasn't.
        sizes.set(9, [0; 3]);
        sizes.drawn = u32::MAX;
        assert_eq!(sizes.sized(&mesh), None);
    }

    /// `Be_flg`'s 0x800 scales a part's place by its parent's size, whatever
    /// its own, in the pose the effects read and in the one a frame draws.
    #[test]
    fn a_part_is_placed_by_its_parents_size() {
        let children = [vec![1, 2], vec![3], vec![], vec![]];
        let mut zombie = Zombie::default();
        zombie.sizes.set(0, [0x800, 0x1000, 0]);
        zombie.sizes.set(1, [0; 3]);
        assert_eq!(zombie.stretches(&children), []);
        zombie.sizes.placed = 1 << 1;
        assert_eq!(zombie.stretches(&children), [(1, [0x800, 0x1000, 0])]);
        let at = Mat4x3 {
            t: [100, -7, 50],
            ..Mat4x3::default()
        };
        let mut local = [at; 4];
        zombie.stretch_locals(&children, &mut local);
        assert_eq!(local.map(|part| part.t)[..3], [at.t, [50, -7, 0], at.t]);
    }

    /// The gas tank's `Workm`, composed on the alligator's jaw, is a little
    /// short of a turn; freed by the blast it's normalised, and the six blasts
    /// on it go by that (`alligator_blast_40a`, tick 1392).
    #[test]
    fn a_freed_object_keeps_its_place_on_a_normalised_matrix() {
        let mut object = RoomObject {
            pos: [1, 2, 3],
            parent: SuperParent::WorkJoint(2, 6),
            work_m: player2::Matrix {
                m: [[0, -4090, 0], [4090, 0, 0], [0, 0, 4096]],
                t: [100, 200, 300],
            },
            ..RoomObject::default()
        };
        object.free();
        assert_eq!(object.pos, [100, 200, 300]);
        assert_eq!(object.rotation, [0, 0, 0x400]);
        assert_eq!(object.parent, SuperParent::World);
        assert_eq!(object.work_m.t, [100, 200, 300]);
        assert_eq!(object.work_m.m, [[0, -4095, 0], [4095, 0, 0], [0, 0, 4096]]);
    }

    /// The draw composes a part hung on one of the body's own from that
    /// part's `Workm`, unturned, at its place there, and one hung on that
    /// from it in turn; a part hung on one the draw hasn't placed is left.
    /// A hidden one (`Joint_trans2` passes a part without `Be_flg`'s bit 0)
    /// keeps the `Workm` it had, which the parts hung on it go on from.
    #[test]
    fn the_draw_composes_parts_hung_on_the_bodys_own() {
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(2),
            own_hung: vec![
                hung(2, 0, [100, 200, 300]),
                hung(4, 2, [1, 2, 3]),
                hung(6, 5, [9, 9, 9]),
            ],
            ..Zombie::default()
        };
        zombie.move_parts([1000, 0, -500], 0);
        let at = |part: usize| at_part(&zombie, part);
        assert_eq!(at(0), Some([1000, 0, -500]));
        assert_eq!(at(2), Some([1100, 200, -200]));
        assert_eq!(at(4), Some([1101, 202, -197]));
        assert_eq!((at(3), at(5), at(6)), (None, None, None));
        // It follows the body, and its place can change.
        zombie.own_hung[0].at = [100, 150, 300];
        zombie.move_parts([10, 0, 0], 0);
        assert_eq!(at_part(&zombie, 2), Some([1110, 150, -200]));
        assert_eq!(at_part(&zombie, 4), Some([1111, 152, -197]));
        zombie.own_hung[1].at = [2, 2, 3];
        zombie.move_parts([5, 0, 0], 1 << 2);
        assert_eq!(at_part(&zombie, 0), Some([1015, 0, -500]));
        assert_eq!(at_part(&zombie, 2), Some([1110, 150, -200]));
        assert_eq!(at_part(&zombie, 4), Some([1112, 152, -197]));
        zombie.move_parts([0; 3], 0);
        assert_eq!(at_part(&zombie, 2), Some([1115, 150, -200]));
    }

    /// The frame's pose has them too, at the places the draw's has them, past
    /// the skeleton's joints (G5's skeleton is its parts 0 and 1), and turned
    /// with the part they hang on.
    #[test]
    fn a_frame_has_the_parts_hung_on_the_bodys_own() {
        // A quarter turn about y.
        let turned = player2::Matrix {
            m: [[0, 0, 0x1000], [0, 0x1000, 0], [-0x1000, 0, 0]],
            t: [1000, 0, -500],
        };
        let zombie = Zombie {
            own_hung: vec![
                hung(2, 0, [100, 200, 300]),
                hung(4, 2, [1, 2, 3]),
                hung(9, 7, [9, 9, 9]),
            ],
            ..Zombie::default()
        };
        let mut joints = vec![turned.drawn(); 2];
        zombie.hang_joints(&mut joints);
        assert_eq!(joints.len(), 5);
        assert_eq!(joints[0], turned.drawn());
        assert_eq!((joints[2].r, joints[4].r), (joints[0].r, joints[0].r));
        assert_eq!(joints[2].t, [1300, 200, -600]);
        assert_eq!(joints[4].t, [1303, 202, -601]);
        assert_eq!(joints[3], Mat4x3::default());
        // One blown off is where that left it.
        let mut zombie = zombie;
        zombie.own_hung.truncate(1);
        zombie.test_blow(2);
        let mut joints = vec![turned.drawn(); 3];
        zombie.hang_joints(&mut joints);
        assert_eq!(joints[2], turned.drawn());
    }

    /// The part G1's landing drops (`0x48ccb0`): it hangs on the arm with a
    /// turn of its own, for the draw and for the frame, and once it is loose
    /// the frame has it where it is, past the skeleton's joints. It turns
    /// there about its own axes (`MulMatrix`) or the room's (`MulMatrix2`).
    #[test]
    fn a_part_hangs_turned_and_spins_loose() {
        let on = player2::Matrix {
            m: player2::rot_matrix([0, 0x400, 0]),
            t: [1000, 0, -500],
        };
        let turn = [-200, 0, 0];
        let own = OwnHung {
            turn,
            ..hung(3, 0, [100, 200, 300])
        };
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(1),
            own_hung: vec![own],
            ..Zombie::default()
        };
        zombie.pose_tree.place(on.m, on.t);
        zombie.redraw(0);
        let drawn = zombie.drawn[3].unwrap();
        assert_eq!(drawn.t, [1300, 200, -600]);
        let turned = player2::mul_matrix(&on.m, &player2::rot_matrix(turn));
        assert_eq!(drawn.m, turned);
        let mut joints = vec![on.drawn()];
        zombie.hang_joints(&mut joints);
        assert_eq!(joints[3], drawn.drawn());
        // On an arm that leans, to the bit: RE 1's product gives another.
        let lean = player2::Matrix {
            m: player2::rot_matrix([0x123, 0x456, 0x789]),
            t: on.t,
        };
        let local = player2::Matrix {
            m: player2::rot_matrix(turn),
            t: own.at,
        };
        let mut joints = vec![lean.drawn()];
        zombie.hang_joints(&mut joints);
        assert_eq!(joints[3], lean.comp(&local).drawn());
        let re1 = crate::anim::compose(&lean.drawn(), &local.drawn());
        assert_ne!(joints[3], re1);

        let by = [600, 0, 0x400];
        for (room, m) in [
            (
                false,
                player2::mul_matrix(&turned, &player2::rot_matrix(by)),
            ),
            (true, player2::mul_matrix(&player2::rot_matrix(by), &turned)),
        ] {
            zombie.loose = vec![LoosePart {
                part: 3,
                matrix: drawn,
                angles: [0; 3],
            }];
            zombie.spin_loose(3, by, room);
            let spun = player2::Matrix { m, t: drawn.t };
            assert_eq!(zombie.loose[0].matrix, spun, "{room}");
            let mut joints = vec![on.drawn()];
            zombie.hang_joints(&mut joints);
            assert_eq!(joints.len(), 4);
            assert_eq!(joints[3], spun.drawn());
        }
        zombie.spin_loose(2, by, true);
        assert_eq!(zombie.loose.len(), 1);
    }

    fn hung(part: u8, on: u8, at: [i32; 3]) -> OwnHung {
        let turn = [0; 3];
        OwnHung { part, on, at, turn }
    }

    fn at_part(zombie: &Zombie, part: usize) -> Option<[i32; 3]> {
        zombie.drawn.get(part).copied().flatten().map(|m| m.t)
    }

    /// `Spl_life_down` (`0x4F5FE0`) by a body facing half a turn round, so
    /// from in front: what each mode takes, starts and gives.
    #[test]
    fn spl_life_down_by_its_mode() {
        let hit = |life: i16, damage_cnt: u8, angle: u16, down: i16, mode: u8| {
            let mut partner = Splayer {
                life,
                saved_life: life,
                damage_cnt,
                routine: [1, 9, 9, 9],
                ..Splayer::default()
            };
            let result = partner.life_down(angle, down, mode);
            assert_eq!(partner.damage_cnt, damage_cnt);
            (result, partner.life, partner.saved_life, partner.routine)
        };
        assert_eq!(hit(200, 0, 0x800, 12, 0), (0, 188, 188, [2, 0, 0, 0]));
        assert_eq!(hit(200, 0, 0, 12, 0), (0, 188, 188, [2, 1, 0, 0]));
        assert_eq!(hit(5, 0, 0x800, 12, 0), (2, -7, -7, [3, 0, 0, 0]));
        assert_eq!(hit(5, 0, 0, 12, 1), (0, 0, 0, [2, 1, 0, 0]));
        assert_eq!(hit(200, 0, 0, 12, 2), (1, 188, 188, [2, 3, 0, 0]));
        assert_eq!(hit(200, 0, 0x800, 12, 2), (0, 188, 188, [2, 2, 0, 0]));
        assert_eq!(hit(200, 1, 0, 12, 0), (0, 200, 200, [1, 9, 9, 9]));
    }

    /// What a script writes in another work is done in the order it wrote:
    /// the routines' dword, one routine, a field, bits of a field, and bits
    /// of its `Be_flg`.
    #[test]
    fn a_scripts_writes_in_another_work_are_done_in_order() {
        let mut work = player2::Work::default();
        let mut zombie = spawned(3, 0, 0);
        let mut be_flg = 0x10_0009;
        let writes = [
            SlotWrite::Routines {
                slot: 3,
                routines: [1, 9, 0, 0],
            },
            SlotWrite::Routine {
                slot: 3,
                index: 2,
                value: 7,
            },
            SlotWrite::Var {
                slot: 3,
                index: 4,
                value: 0x1000,
            },
            SlotWrite::VarBits {
                slot: 3,
                index: 7,
                clear: 0,
                set: 6,
            },
            SlotWrite::VarBits {
                slot: 3,
                index: 7,
                clear: 2,
                set: 8,
            },
            SlotWrite::BeBits {
                slot: 3,
                clear: 0x10_0000,
                set: 2,
            },
        ];
        for write in writes {
            assert_eq!(write.slot(), 3);
            write.apply(&mut be_flg, &mut work, &mut zombie);
        }
        assert_eq!(work.routine, [1, 9, 7, 0]);
        assert_eq!((zombie.vars()[4], zombie.vars()[7]), (0x1000, 12));
        assert_eq!(be_flg, 0xB);
        // A routine or a field there isn't is left alone.
        let none = SlotWrite::Routine {
            slot: 3,
            index: 4,
            value: 1,
        };
        none.apply(&mut be_flg, &mut work, &mut zombie);
        let none = SlotWrite::Var {
            slot: 3,
            index: VARS,
            value: 1,
        };
        none.apply(&mut be_flg, &mut work, &mut zombie);
        assert_eq!(work.routine, [1, 9, 7, 0]);
    }

    #[test]
    fn a_zombie_with_its_1d3_set_is_not_thrown_back() {
        let mut zombie = Zombie::default();
        assert!(zombie.can_be_knocked(0));
        zombie.damage_cnt = 0xF;
        assert!(!zombie.can_be_knocked(0));
        zombie.damage_cnt = 0x80;
        assert!(!zombie.can_be_knocked(0));
    }

    #[test]
    fn the_players_tilt_takes_a_bodys_low_side_down() {
        let low = 1 | BE_LOW;
        assert_eq!(low_side_in_sight(low, 2, 0x4000, 0, 0), 1, "level");
        assert_eq!(low_side_in_sight(low, 2, 0x8000, 0, 0), 1, "up");
        assert_eq!(low_side_in_sight(low, 2, 0x2000, 0, 0), low, "low");
        assert_eq!(
            low_side_in_sight(low, 2, 0x4000, 0, -1000),
            low,
            "1000 above"
        );
        assert_eq!(low_side_in_sight(low, 2, 0x8000, 0, -1000), 1);
        assert_eq!(low_side_in_sight(low, 2, 0x8000, 0, -1500), low);
        assert_eq!(
            low_side_in_sight(low | BE_HIGH, 2, 0x4000, 0, 0),
            low | BE_HIGH
        );
        assert_eq!(low_side_in_sight(low, 0xE, 0x4000, 0, 0), low);
        assert_eq!(low_side_in_sight(low, 0x12, 0x4000, 0, 0), low);
    }

    /// A pulled arm's tick moves only `M` (the hold, then the shake); the
    /// draw composes `Workm` from the player's part 0 and that `M`, and the
    /// next tick's blood is called on it (`special_tofu_die_play`'s 4085 and
    /// 4089).
    #[test]
    fn a_pulled_arms_workm_is_composed_at_the_draw() {
        let local = player2::Matrix {
            m: player2::rot_matrix([0, 0, 0x100]),
            t: [300, -900, 100],
        };
        let world = player2::Matrix {
            m: player2::rot_matrix([0, 0x200, 0]),
            t: [1, 2, 3],
        };
        let mut zombie = Zombie {
            pulled: Some(PulledArm {
                part: 0xC,
                behind: false,
                left: 0x38,
                done: false,
                world,
                hand: player2::Matrix::default(),
                below: None,
                local,
                hold: [100, 200, 50],
                torn: false,
            }),
            ..Zombie::default()
        };
        let hand = player2::Matrix {
            m: player2::rot_matrix([0, 0, 0]),
            t: [90, 180, 60],
        };
        let arm = zombie.pulled.as_mut().unwrap();
        arm.shake(&hand, 8);
        assert_eq!(arm.world, world, "the tick leaves Workm");
        assert_eq!(arm.local.t, [310, -880, 90]);
        assert_eq!(arm.local.m, local.turned([0, 0, 8]).m);
        let shaken = arm.local;
        let root = player2::Matrix {
            m: player2::rot_matrix([0, 0x400, 0]),
            t: [-20000, -6400, -15000],
        };
        zombie.compose_pulled(Some(root));
        assert_eq!(zombie.pulled.unwrap().world, root.comp(&shaken));
    }

    /// The adult's death shrinks `Atd[1]` and `Atd[2]` by 3 a tick from the
    /// init's 800, while `Atd[0]` (6 a tick from 0x514) is over 300.
    #[test]
    fn the_dead_adults_side_boxes_shrink_by_3() {
        assert_eq!(adult_box_width(0), 800);
        assert_eq!(adult_box_width(1), 797);
        assert_eq!(adult_box_width(167), 800 - 501);
    }

    /// A part placed by its parent's size is so placed only by the draw of a
    /// body in the cut's view, or of a part with a view test of its own.
    #[test]
    fn a_body_out_of_view_has_its_parts_where_the_pose_does() {
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(2),
            placed: vec![(1, [[50, 0, 0], [100, 0, 0]])],
            ..Zombie::default()
        };
        let mut work = player2::Work::default();
        let mut x = |out_of_view, own_view_parts| {
            work.own_view_parts = own_view_parts;
            zombie.place_by_size(ADULT_ID, out_of_view, &work);
            zombie.drawn_part(1).unwrap().t[0]
        };
        assert_eq!(x(false, 0), 50);
        assert_eq!(x(true, 0), 100);
        assert_eq!(x(true, 1 << 1), 50);
        assert_eq!(x(true, 1), 100);
        assert_eq!(x(false, 0), 50);
    }

    /// A body being born has its parts drawn nearer than its pose says: the
    /// side boxes are where the draw put them, or on the pose before one.
    #[test]
    fn the_adults_side_boxes_are_on_its_drawn_parts() {
        let at = |x| {
            Some(player2::Matrix {
                m: player2::rot_matrix([0, 0, 0]),
                t: [x, -900, 2 * x],
            })
        };
        let mut zombie = Zombie {
            parts: vec![at(700); 0x13],
            ..Zombie::default()
        };
        let places = |zombie: &Zombie| -> Vec<[i32; 3]> {
            adult_boxes(zombie, -5500)
                .iter()
                .map(|atd| atd.at)
                .collect()
        };
        assert_eq!(places(&zombie), [[700, -7000, 1400]; 2]);
        zombie.drawn = vec![at(350); 0x13];
        zombie.drawn[0x12] = at(100);
        assert_eq!(places(&zombie), [[350, -7000, 700], [100, -7000, 200]]);
    }

    fn thrown(y: i32, up: i16) -> ThrownPart {
        let matrix = player2::Matrix {
            m: player2::rot_matrix([0, 0, 0]),
            t: [1000, y, 2000],
        };
        ThrownPart::new(10, matrix, 0, (0, up), 0x32, [0, 0x400, 0])
    }

    /// Room 500's `sce_parts_down(7, 2780, 20, 100, 10, 0, 0, 1024, 3072)`
    /// on G2: any enemy's move starts by handing the scripts' parts to
    /// `Parts_down`, the parts under each with it, from where each was last
    /// drawn (`ko_joint_trans2` stops composing a part with the script's
    /// flag), or from the pose when it never was.
    #[test]
    fn a_scripts_part_goes_down_from_its_last_draw_with_the_parts_under_it() {
        let at = player2::Matrix {
            m: player2::rot_matrix([0, 0, 0]),
            t: [-16000, -3200, -23800],
        };
        let mut zombie = Zombie::default();
        let drop = |part| {
            ScriptThrow::Down(ScriptDrop {
                part,
                angle: 2780,
                along: 20,
                up: 100,
                gravity: 10,
                rest: [0, 1024, 3072],
            })
        };
        zombie.script_drops = vec![drop(7), drop(12)];
        let children: Vec<Vec<u8>> = (0..9u8)
            .map(|part| if part == 7 { vec![8] } else { Vec::new() })
            .collect();
        zombie.take_script_drops(&children, 0, |part| (part == 7).then_some(at));
        assert!(zombie.script_drops.is_empty());
        assert_eq!(zombie.thrown.len(), 1, "part 12 has no pose");
        let thrown = &zombie.thrown[0];
        assert_eq!((thrown.part, thrown.matrix.t), (7, at.t));
        assert_eq!(thrown.below, [8]);
        assert_eq!(
            thrown.velocity,
            ThrownPart::new(7, at, (2780u16).wrapping_sub(0x800), (20, 100), 10, [0; 3]).velocity
        );
        assert!(zombie.flung(7));
        // The body has moved since the draw: the part starts where it was drawn.
        let mut zombie = Zombie::default();
        let drawn = player2::Matrix {
            t: [-16100, -3000, -23800],
            ..at
        };
        zombie.drawn = vec![None; 8];
        zombie.drawn[7] = Some(drawn);
        zombie.script_drops = vec![drop(7)];
        zombie.take_script_drops(&children, 0, |_| Some(at));
        assert_eq!(zombie.thrown[0].matrix.t, drawn.t);
        // Dropped or blown off again it goes on from where it is, once.
        zombie.thrown[0].matrix.t = [50, 60, 70];
        zombie.script_drops = vec![drop(7)];
        zombie.take_script_drops(&children, 1 << 7, |_| Some(at));
        let bomb = ScriptThrow::Bomb(ScriptBomb {
            part: 7,
            dir: 0,
            speed: 10,
            gain: 0,
            up: 0,
            gravity: 0,
        });
        for _ in 0..2 {
            zombie.script_drops = vec![bomb];
            zombie.take_script_drops(&children, 0, |_| Some(at));
            assert_eq!(zombie.thrown.len(), 1);
            assert_eq!(zombie.thrown[0].matrix.t, [50, 60, 70]);
            assert!(zombie.thrown[0].blown.is_some());
        }
        // One flying from a bomb is still one part when it is dropped too.
        zombie.script_drops = vec![drop(7)];
        zombie.take_script_drops(&children, 0, |_| Some(at));
        assert_eq!(zombie.thrown.len(), 1);
        assert!(zombie.thrown[0].blown.is_some());
        // A part that is gone stays gone.
        zombie.thrown.clear();
        zombie.script_drops = vec![drop(7), bomb];
        zombie.take_script_drops(&children, 1 << 7, |_| Some(at));
        assert_eq!(zombie.thrown, []);
        // A melting one is gone at its first landing, and a bomb takes an arm
        // out of the player's hands.
        zombie.melting = vec![MeltingPart {
            part: 7,
            left: 60,
            stays: false,
            below: Vec::new(),
        }];
        zombie.script_drops = vec![drop(7)];
        zombie.take_script_drops(&children, 0, |_| Some(at));
        assert!(zombie.thrown[0].melted);
        zombie.thrown.clear();
        zombie.melting.clear();
        zombie.test_pull(7, at);
        zombie.script_drops = vec![bomb];
        zombie.take_script_drops(&children, 0, |_| Some(at));
        assert!(zombie.pulled.as_ref().is_some_and(|arm| arm.torn));
        // And when the hands let go it is still the bomb's.
        for part in [10, 7] {
            zombie.let_arm_go(ThrownPart::new(part, at, 0, (0, 50), 0x32, [0; 3]), 0);
        }
        let flying: Vec<_> = zombie.thrown.iter().map(|part| part.part).collect();
        assert_eq!(flying, [7, 10]);
        // A blast on a falling part takes it, whoever asks.
        zombie.throw(ThrownPart::blown(10, at, 0, 0, 0));
        assert_eq!(zombie.thrown.len(), 2);
        assert!(zombie.thrown.iter().all(|part| part.blown.is_some()));
    }

    /// The crawler's stomp (`FUN_00453510` at 0x16): the head goes to
    /// `Parts_bomb` from where it was last drawn, not from this tick's pose,
    /// and with no speed, rise or fall it stays there for its 0x1D ticks, so
    /// the bloods from part 8 start there (`esp_leon_a_106_108`, 2446).
    #[test]
    fn a_stomped_head_stays_where_it_was_last_drawn() {
        let at = |t| player2::Matrix {
            m: player2::rot_matrix([0, 0, 0]),
            t,
        };
        let drawn = at([2623, -12, -10818]);
        let pose = at([2648, -97, -10830]);
        let mut zombie = Zombie {
            drawn: vec![None; 9],
            ..Zombie::default()
        };
        assert_eq!(zombie.bomb_start(8, Some(pose)), Some(pose), "never drawn");
        zombie.drawn[8] = Some(drawn);
        let start = zombie.bomb_start(8, Some(pose)).unwrap();
        assert_eq!(start, drawn);
        let mut head = ThrownPart::blown(8, start, 0x400, 0, 0);
        head.gravity = 0;
        for tick in 0..0x1D {
            let blown = head.blown.unwrap();
            assert!(head.blow(blown), "there on tick {tick}");
            assert_eq!(head.matrix.t, drawn.t);
        }
        assert!(!head.blow(head.blown.unwrap()), "gone after 0x1D ticks");
    }

    /// `ko_joint_trans2` draws a blown part, pushed apart by `+0xa0`, before
    /// `Parts_bomb` moves it and counts, and has it drawn in the tick
    /// `Parts_bomb` clears its `Be_flg` too: 30 draws in all.
    #[test]
    fn a_blown_part_is_drawn_from_where_the_tick_found_it() {
        let from = player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [0, -1500, 0],
        };
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(9),
            ..Zombie::default()
        };
        zombie.throw(ThrownPart::blown(8, from, 0, 400, -100));
        let mut work = player2::Work::default();
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        let mut at = from.t;
        for draws in 1..=30 {
            assert!(!zombie.thrown.is_empty(), "draw {draws}");
            zombie.parts_down(
                &mut work,
                &DrawnBody::default(),
                &mut rnd,
                &mut effects,
                None,
            );
            let drawn: Vec<_> = zombie.detached().map(|(part, m)| (part, m.t)).collect();
            assert_eq!(drawn, [(8, at)], "draw {draws}");
            let burst = Burst {
                pushes: (1 << draws) - 1,
                wide: false,
            };
            assert_eq!(zombie.bursting_parts().collect::<Vec<_>>(), [(8, burst)]);
            assert!(!zombie.flung(8), "not `Parts_down`'s");
            if let Some(thrown) = zombie.thrown.first() {
                at = thrown.matrix.t;
            }
        }
        assert!(zombie.thrown.is_empty());
        assert_eq!(work.hidden_parts, 1 << 8);
        zombie.parts_down(
            &mut work,
            &DrawnBody::default(),
            &mut rnd,
            &mut effects,
            None,
        );
        assert_eq!(zombie.detached().count(), 0);
        assert_eq!(zombie.bursting_parts().count(), 0);
    }

    /// `ko_joint_trans3`, the draw of a body out of the cut's view, moves a
    /// blown part and counts, but doesn't push it apart. A part with `Be_flg`'s
    /// `0x8000`, as a dead zombie's head has, goes by its own place.
    #[test]
    fn a_blown_part_isnt_pushed_apart_out_of_the_view() {
        let from = player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [500, -1500, 0],
        };
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(9),
            ..Zombie::default()
        };
        let mut still = ThrownPart::blown(8, from, 0, 0, 0);
        still.blown.as_mut().unwrap().wide = true;
        zombie.throw(still);
        let mut work = player2::Work::default();
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        let square = |x: i16| crate::state::Zone {
            corners: [
                [x - 100, -100],
                [x - 100, 100],
                [x + 100, 100],
                [x + 100, -100],
            ],
            ..Default::default()
        };
        let mut draw = |work: &mut player2::Work, out_of_view, x| {
            let of = DrawnBody {
                out_of_view,
                view: Some(square(x)),
                ..DrawnBody::default()
            };
            zombie.parts_down(work, &of, &mut rnd, &mut effects, None);
            let burst = zombie.bursting_parts().next().unwrap().1;
            assert!(burst.wide);
            burst.pushes
        };
        assert_eq!(draw(&mut work, false, 0), 0b1);
        assert_eq!(draw(&mut work, true, 0), 0b1);
        assert_eq!(draw(&mut work, false, 0), 0b101);
        player2::set_part_flags(&mut work, 8, 0x8001);
        assert_eq!(draw(&mut work, false, 0), 0b101, "its own place is out");
        assert_eq!(draw(&mut work, true, 500), 0b1_0101);
        player2::set_part_flags(&mut work, 8, 0x4001);
        assert_eq!(draw(&mut work, false, 500), 0b1_0101, "unseen");
    }

    /// `ko_joint_trans2` has read a part's `Be_flg` when `Parts_bomb` puts 0
    /// in it, so its last draw goes by the `0x4000` and `0x8000` it had.
    #[test]
    fn a_blown_parts_last_draw_keeps_its_flags() {
        let mut work = player2::Work::default();
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        let of = DrawnBody::default();
        for (flags, last) in [(1, (0, 0)), (0x4001, (1 << 8, 0)), (0x8001, (0, 1 << 8))] {
            let mut zombie = Zombie::default();
            zombie.test_blow(8);
            player2::set_part_flags(&mut work, 8, flags);
            for draw in 1..30 {
                zombie.parts_down(&mut work, &of, &mut rnd, &mut effects, None);
                assert_eq!(zombie.last_draw_flags(), (0, 0), "draw {draw}");
            }
            zombie.parts_down(&mut work, &of, &mut rnd, &mut effects, None);
            assert!(zombie.thrown.is_empty());
            assert_eq!((work.unseen_parts, work.own_view_parts), (0, 0));
            assert_eq!(zombie.last_draw_flags(), last);
            zombie.parts_down(&mut work, &of, &mut rnd, &mut effects, None);
            assert_eq!(zombie.last_draw_flags(), (0, 0));
        }
    }

    /// The draw turns with Y up and `Workm` has it down: a part leaves the
    /// skeleton without its tilt turning over.
    #[test]
    fn a_part_off_the_body_keeps_the_tilt_it_had_on_it() {
        let tilt = [0x180, 0x300, 0x90];
        let from = player2::Matrix {
            m: player2::rot_matrix(tilt),
            t: [0, -1500, 0],
        };
        let [x, y, z] = tilt.map(i32::from);
        let on_it = crate::anim::rotation_matrix(x, y, z);
        let drawn = from.drawn();
        assert_eq!(drawn.t, from.t);
        for (drawn, on_it) in drawn.r.iter().flatten().zip(on_it.iter().flatten()) {
            assert!((drawn - on_it).abs() <= 4, "{drawn} {on_it}");
        }
    }

    /// Claire's stomp (`FUN_00453510` at 0x1B, then `FUN_0045b870` the same
    /// tick): the kicked head starts from the `Workm` the last draw left,
    /// not from this tick's pose, so the bloods that follow it do too
    /// (`sweep_11a_claire_a_probe`, tick 544: they were (-4, -27, 3) off,
    /// one frame of the crawl).
    #[test]
    fn a_kicked_head_leaves_from_where_it_was_last_drawn() {
        let at = |t| player2::Matrix {
            m: player2::rot_matrix([0, 0x300, 0]),
            t,
        };
        let drawn = at([-4505, -175, 391]);
        let pose = at([-4509, -202, 394]);
        let mut zombie = Zombie {
            drawn: vec![None; 9],
            ..Zombie::default()
        };
        assert!(!zombie.kick_head(None, 0), "no head");
        assert!(zombie.kick_head(Some(pose), 0));
        assert_eq!(zombie.head.as_ref().unwrap().matrix, pose, "never drawn");
        zombie.drawn[8] = Some(drawn);
        assert!(zombie.kick_head(Some(pose), 0));
        let head = zombie.head.as_ref().unwrap();
        assert_eq!(head.matrix, drawn);
        // Facing 0, it flies back along -x and up.
        assert_eq!((head.speed, head.bounces), ([-300, -300, 0], 2));
        // Facing a quarter turn, back is along z (`RotY(Cdir_y + 0x800)`).
        assert!(zombie.kick_head(Some(pose), 0x400));
        assert_eq!(zombie.head.as_ref().unwrap().speed, [0, -300, 300]);
    }

    /// The head's last bounce (`FUN_0045b870`'s end) takes the part out of
    /// play where that tick's move left it: the draw keeps that `Workm` for
    /// the blood on the part, not the one the tick before drew
    /// (`sweep_11a_claire_a_probe`, tick 563: the bloods were a step of the
    /// head's flight behind).
    #[test]
    fn a_kicked_heads_last_bounce_leaves_it_where_it_landed() {
        let at = |t| player2::Matrix {
            m: player2::rot_matrix([0x40, 0, 0x80]),
            t,
        };
        let mut zombie = Zombie {
            drawn: vec![None; 9],
            flags: FLAG_HEAD_FLYING,
            pose_tree: player2::PoseTree::chain(9),
            ..Zombie::default()
        };
        zombie.drawn[8] = Some(at([-2884, -260, -281]));
        let landed = KickedHead {
            matrix: at([-3019, -200, -216]),
            speed: [-67, -3, 32],
            bounces: 0,
        };
        zombie.head = Some(landed.clone());
        zombie.rest_head(&landed);
        assert_eq!(zombie.flags & FLAG_HEAD_FLYING, 0);
        assert_eq!(zombie.head, None);
        // The part is out of play (bit 8 hidden), so the draw keeps its `Workm`.
        zombie.redraw(1 << 8);
        assert_eq!(zombie.drawn[8], Some(landed.matrix));
    }

    /// The neck's place is its part's `Workm` whatever became of the head:
    /// where it flies (`kicked_head_11a`), where a `Parts_bomb` has it, and
    /// where the last draw left it once it's out of play.
    #[test]
    fn a_head_off_the_body_is_where_its_own_matrix_has_it() {
        let at = |t| player2::Matrix {
            m: player2::rot_matrix([0, 0, 0]),
            t,
        };
        let on_body = [0; 3];
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(10),
            ..Zombie::default()
        };
        let mut neck = |change: &dyn Fn(&mut Zombie), hidden: u32| {
            change(&mut zombie);
            zombie.redraw(hidden);
            zombie.keep_draw();
            zombie.shot_part(zombie.neck_no(0x10, 0)).unwrap()
        };
        assert_eq!(neck(&|_| (), 0), on_body);
        let kick = |zombie: &mut Zombie| {
            zombie.head = Some(KickedHead {
                matrix: at([-2884, -260, -281]),
                speed: [-67, -3, 32],
                bounces: 1,
            });
        };
        assert_eq!(neck(&kick, 0), [-2884, -260, -281]);
        let gone = |zombie: &mut Zombie| zombie.head = None;
        assert_eq!(neck(&gone, 1 << 8), [-2884, -260, -281], "out of play");
        let blow = |part, t| {
            move |zombie: &mut Zombie| {
                let blown = ThrownPart::blown(part, at(t), 0, 0, 0);
                zombie.thrown.push(blown);
            }
        };
        assert_eq!(neck(&blow(9, [1, 2, 3]), 0), on_body, "an arm");
        assert_eq!(neck(&blow(8, [4, 5, 6]), 0), [4, 5, 6]);
    }

    /// `Joint_trans2` scales `M` by `Size` (`ScaleMatrix`, towards 0), and
    /// every part's place with it: half the size, half as far from the root.
    #[test]
    fn a_body_with_a_size_draws_its_parts_closer() {
        let full = player2::rot_matrix([0, 0x155, 0]);
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(2),
            own_hung: vec![hung(2, 0, [100, 200, -300])],
            size: Some(0x800),
            ..Zombie::default()
        };
        let half = full.map(|row| row.map(|cell| cell / 2));
        assert_eq!(zombie.drawn_turn(0x155, None), half);
        let mut place = |size| {
            zombie.size = size;
            let turn = zombie.drawn_turn(0, None);
            zombie.pose_tree.place(turn, [1000, 0, -500]);
            zombie.redraw(0);
            at_part(&zombie, 2)
        };
        assert_eq!(place(None), Some([1100, 200, -800]));
        assert_eq!(place(Some(0x800)), Some([1050, 100, -650]));
    }

    #[test]
    fn a_thrown_part_goes_at_its_second_landing_and_each_draws_rnd() {
        let mut part = thrown(-100, 0);
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        let start = rnd;
        let mut landings = 0;
        let mut alive = true;
        for _ in 0..200 {
            alive = part.fall(0, 0, &mut rnd, &mut effects, None, [0; 2]);
            if !alive {
                break;
            }
            if part.matrix.t[1] == 0 && landings == 0 {
                landings = 1;
                assert!(part.velocity[1] < 0, "it bounces");
                let mut once = start;
                once.draw();
                assert_eq!(rnd, once);
            }
        }
        assert!(!alive);
        assert_eq!(landings, 1);
        let mut twice = start;
        twice.draw();
        twice.draw();
        assert_eq!(rnd, twice);
    }

    /// An enemy's effect starts on its part's drawn matrix and keeps the
    /// part (`Esp_call`'s `+0x6c`), at the vector on that matrix; one with
    /// no such part starts at the body, on nothing.
    #[test]
    fn an_enemys_effect_is_on_its_parts_matrix() {
        let mut effects = crate::esp2::Effects::default();
        effects.enter_room(crate::esp2::test_following_bank());
        let anchor = crate::esp2::Anchor {
            body: crate::esp2::Body::Enemy(3),
            part: 4,
        };
        let matrix = player2::Matrix {
            m: player2::rot_matrix([0, 0x400, 0]),
            t: [1000, -800, 2000],
        };
        let call = EffectCall {
            kind: 7,
            row: 0,
            size: 0xe00,
            dir: 0,
        };
        part_effect(
            &mut effects,
            call,
            anchor,
            Some(matrix),
            [100, 0, 0],
            [0; 3],
        );
        assert_eq!(effects.anchors_in_use(), [anchor]);
        let mut loose = crate::esp2::Effects::default();
        loose.enter_room(crate::esp2::test_following_bank());
        part_effect(&mut loose, call, anchor, None, [100, 0, 0], [5, 6, 7]);
        assert_eq!(loose.anchors_in_use(), []);
    }

    /// `Parts_bomb` runs out by count, wherever the ground is, and draws nothing.
    #[test]
    fn a_blown_part_slows_falls_and_goes_without_rnd() {
        let matrix = player2::Matrix {
            m: player2::rot_matrix([0, 0, 0]),
            t: [0, 1000, 0],
        };
        let mut part = ThrownPart::blown(3, matrix, 0, 800, 0);
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        let start = rnd;
        assert!(part.fall(0, 0, &mut rnd, &mut effects, None, [0; 2]));
        assert_eq!(part.matrix.t, [700, 1010, 0]);
        let mut ticks = 1;
        while part.fall(0, 0, &mut rnd, &mut effects, None, [0; 2]) {
            ticks += 1;
        }
        assert_eq!(ticks, 0x1D);
        assert_eq!(part.matrix.t[0], 700 + 600 + 500 + 400 + 300 + 200 + 100);
        assert_eq!(rnd, start);
        assert!(!part.takes_below());
    }

    /// `FUN_004727e0`: `Be_flg`'s 0x400 hides a spider's shadow on a wall or
    /// the ceiling's start (state 1) and, on the floor (0), over water.
    #[test]
    fn a_spider_on_a_wall_or_over_water_casts_no_shadow() {
        let run = |state: i32, be_flg: u32, wet: bool| {
            let mut z = Zombie::default();
            z.vars[SPIDER_SHADOW] = state;
            let mut be_flg = be_flg;
            spider_shadow(&mut z, &mut be_flg, wet);
            (be_flg, z.vars[SPIDER_SHADOW])
        };
        assert_eq!(run(0, 0x401, false), (1, 0), "on dry floor");
        assert_eq!(run(0, 1, true), (0x401, 0), "over water");
        assert_eq!(run(1, 1, false), (0x401, 1), "on a wall");
        assert_eq!(run(1, 1, true), (0x401, 1));
        // States past the pool leave the flag as it is.
        assert_eq!(run(4, 0x401, false), (0x401, 4));
        assert_eq!(run(4, 1, true), (1, 4));
    }

    /// `FUN_004727e0`'s states 2 and 3: a dead spider keeps its shadow as it
    /// was while it is over water. Out of it the shadow shows again, as a
    /// pool that grows by 8 a tick for 0x5A ticks.
    #[test]
    fn a_dead_spiders_shadow_comes_back_out_of_the_water_as_a_growing_pool() {
        let mut z = Zombie {
            shadow_half: Some(0x320),
            ..Zombie::default()
        };
        z.vars[SPIDER_SHADOW] = 2;
        // It died on a wall, or over water: hidden, and it stays so in water.
        let mut be_flg = 0x401;
        spider_shadow(&mut z, &mut be_flg, true);
        assert_eq!((be_flg, z.vars[SPIDER_SHADOW]), (0x401, 2));
        assert_eq!((z.shadow_half, z.shadow_color), (Some(0x320), None));
        // On dry ground the flag comes down, and the pool starts on that tick.
        spider_shadow(&mut z, &mut be_flg, false);
        assert_eq!((be_flg, z.vars[SPIDER_SHADOW]), (1, 3));
        assert_eq!(z.shadow_half, Some(0x328));
        assert_eq!(z.shadow_color, Some(SPIDER_POOL_COLOR));
        assert_eq!(z.timers.3, 0x59);
        // The pool grows whether or not water is under it, and nothing hides it again.
        for _ in 0..0x58 {
            spider_shadow(&mut z, &mut be_flg, true);
        }
        assert_eq!((z.vars[SPIDER_SHADOW], z.timers.3), (3, 1));
        spider_shadow(&mut z, &mut be_flg, false);
        assert_eq!((z.vars[SPIDER_SHADOW], z.timers.3), (4, 0));
        assert_eq!(z.shadow_half, Some(0x320 + 8 * 0x5A));
        spider_shadow(&mut z, &mut be_flg, true);
        assert_eq!(z.shadow_half, Some(0x320 + 8 * 0x5A));
        assert_eq!(be_flg, 1);
    }

    /// The pool grows in both halves, whoever set them (a script's
    /// `kage_set` gives two).
    #[test]
    fn a_dead_spiders_pool_grows_both_ways() {
        let mut z = Zombie {
            shadow_half: Some(900),
            shadow_half_z: Some(700),
            ..Zombie::default()
        };
        z.vars[SPIDER_SHADOW] = 2;
        spider_shadow(&mut z, &mut 1, false);
        assert_eq!((z.shadow_half, z.shadow_half_z), (Some(908), Some(708)));
    }

    /// `Em_25`'s `fg_stop` case (`0x46f000`): `Water_ck`'s level and 0x46, or
    /// `Ground` when that is no lower.
    #[test]
    fn a_stopped_spiders_body_lies_still_under_the_waters_level() {
        assert_eq!(spider_float_stopped(-1200, 0), -1130);
        assert_eq!(spider_float_stopped(-1200, -1131), -1131);
        assert_eq!(spider_float_stopped(-70, 0), 0);
        assert_eq!(spider_float_stopped(0, 0), 0);
    }

    /// `Em_25`'s `nFloor`: a floor for each 1800 units up, from where it
    /// stands.
    #[test]
    fn a_spiders_floor_is_its_height_over_1800() {
        for (y, floor) in [
            (0, 0),
            (100, 0),
            (-100, 0),
            (-1799, 0),
            (-1800, 1),
            (-3600, 2),
            (-7200, 4),
        ] {
            assert_eq!(spider_floor(y), floor, "{y}");
        }
    }

    /// `Parts_down`'s `Sca_ck_info` pushes nothing: a part come within 100
    /// of a wall stays where it got to, and comes back off it at a quarter
    /// of its speed.
    #[test]
    fn a_thrown_part_comes_back_off_a_wall_where_it_reached_it() {
        let sca = crate::state::Sca {
            cell_x: 0,
            cell_z: 0,
            ceiling: 0,
            tail: 0,
            records: vec![crate::state::ScaRect {
                x: 1000,
                z: -500,
                width: 100,
                depth: 1000,
                id: 0x2000,
                kind: 0xF,
                floor: 1,
            }],
        };
        let mut part = thrown(-1000, 0);
        part.matrix.t = [850, -1000, 0];
        part.velocity = [100, 0, 40];
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        assert!(part.fall(0, 0, &mut rnd, &mut effects, Some(&sca), [0; 2]));
        assert_eq!([part.matrix.t[0], part.matrix.t[2]], [950, 40]);
        assert_eq!([part.velocity[0], part.velocity[2]], [-25, -10]);
        assert!(part.fall(0, 0, &mut rnd, &mut effects, Some(&sca), [0; 2]));
        assert_eq!(part.matrix.t[0], 925);
    }

    /// For a circle (and the triangles and the diamond) `Sca_ck_info` finds
    /// the record by the part but tests the shape at the zombie's `Atd[0]`:
    /// the part turns back only when the body is inside.
    #[test]
    fn a_round_wall_turns_a_thrown_part_back_by_where_the_body_is() {
        let sca = crate::state::Sca {
            cell_x: 0,
            cell_z: 0,
            ceiling: 0,
            tail: 0,
            records: vec![crate::state::ScaRect {
                x: 1000,
                z: -500,
                width: 1000,
                depth: 1000,
                id: 0x2006,
                kind: 0xF,
                floor: 1,
            }],
        };
        for (body, back) in [([5000, 5000], false), ([1500, 0], true)] {
            let mut part = thrown(-1000, 0);
            part.matrix.t = [1400, -1000, 0];
            part.velocity = [100, 0, 0];
            let mut effects = crate::esp2::Effects::default();
            let mut rnd = Rnd::default();
            assert!(part.fall(0, 0, &mut rnd, &mut effects, Some(&sca), body));
            assert_eq!(part.matrix.t[0], 1500, "{body:?}");
            assert_eq!(part.velocity[0], if back { -25 } else { 100 }, "{body:?}");
        }
    }

    /// `FUN_004d7e30`'s `0x40000`: a slash aimed down is low on a body on the
    /// player's floor alone. A body only tested loses its `Damage_flg`, and
    /// one that isn't an enemy's takes nothing.
    #[test]
    fn a_slash_goes_to_the_bodies_it_found() {
        use crate::weapon2::{BlastEffect, BlastHit};
        let hit = |low: bool, floor: u8| {
            let mut game = crate::game::GameState::default();
            let body = |life| {
                Some(Box::new(Character {
                    zombie: Some(Zombie {
                        life,
                        floor,
                        damage_flg: 0x1FF,
                        ..Default::default()
                    }),
                    ..shot_body()
                }))
            };
            game.re2.characters.0 = vec![body(10), body(2), Some(Box::new(shot_body()))];
            let found = |slot| {
                BlastEffect::Hit(BlastHit {
                    slot,
                    weapon: 1,
                    damage: 3,
                    damage_no: 4,
                    count: 15,
                    flags: 1,
                    every: false,
                })
            };
            game.re2.player.slash = player2::Slash {
                effects: vec![BlastEffect::Tested(0), found(1), found(2), found(9)],
                low,
            };
            crate::character2::take_hit(&mut game);
            assert_eq!(game.re2.player.slash, player2::Slash::default());
            let bodies = game.re2.characters.0;
            let tested = bodies[0].as_ref().unwrap().zombie.as_ref().unwrap();
            assert_eq!((tested.life, tested.damage_flg), (10, 0x100));
            let body = bodies[1].as_ref().unwrap();
            assert_eq!(body.work.routine, [3, 1, 0, 0]);
            body.zombie.as_ref().unwrap().damage_no
        };
        assert_eq!(hit(false, 0), 4);
        assert_eq!(hit(true, 0), 0);
        assert_eq!(hit(true, 1), 4, "on another floor");
    }

    /// The blood of a landing is of the row the body's `Be_flg` picks with
    /// `0xC00000`, 0x18 for a giant spider's leg.
    #[test]
    fn a_landings_blood_is_of_the_bodys_row() {
        for (be_flg, row) in [(0x1F, 0), (0x40_0001, 8), (0x1CC0_0001, 0x18)] {
            let mut zombie = Zombie {
                thrown: vec![thrown(-10, 50)],
                ..Default::default()
            };
            let mut effects = crate::esp2::Effects::default();
            effects.test_enter_room_with(0, row);
            zombie.parts_down(
                &mut player2::Work::default(),
                &DrawnBody {
                    be_flg,
                    ..DrawnBody::default()
                },
                &mut Rnd::default(),
                &mut effects,
                None,
            );
            let made = effects.trace_field();
            assert!(made.contains(&format!(",0,{row:x},")), "{be_flg:x}: {made}");
        }
    }

    /// `Parts_down` doesn't stop at the last landing: it still turns the
    /// part on toward its rest that tick.
    #[test]
    fn a_parts_last_landing_still_turns_it() {
        let mut part = thrown(-10, 50);
        part.bounces = 2;
        let turning = part.turning;
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        assert!(!part.fall(0, 0, &mut rnd, &mut effects, None, [0; 2]));
        assert_eq!(part.matrix.t[1], 0);
        assert_eq!(part.turning, turning - 1);
    }

    /// `Parts_ryu` (`0x4C1B40`) counts a part's draws down (`+0x9e`'s low 15
    /// bits), and at the last sets `Be_flg |= 0x1062` with no speed, a fall
    /// of `0x1e` and the body's facing to turn to. `Parts_down` then moves
    /// it from the next tick, and has a part with `Be_flg`'s 0x10 gone at
    /// its first landing, the parts under it too. A part that isn't drawn
    /// isn't counted.
    #[test]
    fn a_melting_part_falls_when_its_count_ends_and_lands_once() {
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(12),
            ..Zombie::default()
        };
        zombie.melting.push(MeltingPart {
            part: 10,
            left: 2,
            stays: false,
            below: vec![11],
        });
        let mut work = player2::Work::default();
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        let turned = DrawnBody {
            facing: 0x300,
            ..DrawnBody::default()
        };
        let mut draw = |zombie: &mut Zombie, work: &mut player2::Work| {
            zombie.parts_down(work, &turned, &mut rnd, &mut effects, None);
        };
        draw(&mut zombie, &mut work);
        work.hidden_parts |= 1 << 10;
        draw(&mut zombie, &mut work);
        assert_eq!(zombie.melting[0].left, 1, "not drawn, not counted");
        work.hidden_parts = 0;
        draw(&mut zombie, &mut work);
        assert!(zombie.melting.is_empty());
        let at = zombie.drawn[10].expect("drawn").t;
        let thrown = zombie.thrown[0].clone();
        assert_eq!((thrown.part, thrown.matrix.t), (10, at));
        assert_eq!((thrown.velocity, thrown.gravity), ([0; 3], 0x1E));
        assert_eq!(thrown.rest, player2::rot_matrix([0, 0x300, 0x400]));
        assert_eq!(thrown.below, [11]);
        assert!(!zombie.flung(10), "drawn on the body");
        // It starts above the ground: two ticks of falling, then the landing.
        zombie.thrown[0].matrix.t[1] = -100;
        draw(&mut zombie, &mut work);
        assert!(zombie.flung(10));
        draw(&mut zombie, &mut work);
        assert_eq!(zombie.thrown[0].matrix.t[1], -100 + 0x1E + 0x3C);
        assert_eq!(work.hidden_parts, 0);
        draw(&mut zombie, &mut work);
        assert!(zombie.thrown.is_empty(), "gone at its first landing");
        assert_eq!(work.hidden_parts, 1 << 10 | 1 << 11);
        // The mirror's pass moves it, but the room's view has it on the body.
        work.hidden_parts = 0;
        zombie.melting.push(MeltingPart {
            part: 10,
            left: 1,
            stays: false,
            below: vec![11],
        });
        draw(&mut zombie, &mut work);
        zombie.thrown[0].matrix.t[1] = -100;
        zombie.reflected_parts_down(&mut work, &turned, &mut rnd, &mut effects, None);
        assert_eq!(zombie.thrown[0].velocity[1], 0x1E);
        assert!(!zombie.flung(10));
    }

    /// `Ryu_Parts_SortGT` draws a melting part by its `+0x98` before
    /// `Parts_ryu` adds `+0x9c` to it, and goes on with where it got to while
    /// the part falls, until it lands.
    #[test]
    fn a_melting_part_runs_down_a_step_a_draw() {
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(12),
            ..Zombie::default()
        };
        zombie.melt(10, (3, 5), false, Vec::new());
        let mut work = player2::Work::default();
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        let mut draw = |zombie: &mut Zombie| {
            zombie.parts_down(
                &mut work,
                &DrawnBody::default(),
                &mut rnd,
                &mut effects,
                None,
            );
            zombie.running_parts().collect::<Vec<_>>()
        };
        for run in [0, 5, 10] {
            assert_eq!(draw(&mut zombie), [(10, run)]);
        }
        zombie.thrown[0].matrix.t[1] = -100;
        assert_eq!(draw(&mut zombie), [(10, 15)]);
        assert_eq!(draw(&mut zombie), [(10, 15)]);
        assert_eq!(draw(&mut zombie), [(10, 15)], "its last draw");
        assert_eq!(zombie.detached().count(), 1);
        assert!(draw(&mut zombie).is_empty(), "gone");
    }

    /// Without `+0x9e`'s `0x8000` (`FUN_004af840`: the moth's part 1, 30 draws of
    /// 30) a part that is done melting stays on the body, as far down as it ran.
    #[test]
    fn a_part_that_melts_and_stays_never_falls() {
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(12),
            ..Zombie::default()
        };
        zombie.melt(1, (3, 30), true, Vec::new());
        let mut work = player2::Work::default();
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        let of = DrawnBody::default();
        for run in [0, 30, 60, 90, 90, 90] {
            zombie.parts_down(&mut work, &of, &mut rnd, &mut effects, None);
            let runs: Vec<_> = zombie.running_parts().collect();
            assert_eq!(runs, [(1, run)]);
            assert!(zombie.thrown.is_empty());
        }
    }

    /// When an arm lands for good in the mirror's pass, its hand (part 11,
    /// under 10) goes too, but the room's view has drawn it by then.
    #[test]
    fn a_hand_that_goes_in_the_mirrors_pass_is_still_in_the_rooms_view() {
        let mut children = vec![Vec::new(); 12];
        children[10] = vec![11];
        let mut arm = thrown(-150, 100);
        arm.take_below(&children);
        arm.bounces = 2;
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(12),
            thrown: vec![arm],
            ..Zombie::default()
        };
        let mut work = player2::Work::default();
        // The hand goes by its own place in the view and has its light there.
        player2::set_part_flags(&mut work, 11, 0x9001);
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        let of = DrawnBody::default();
        zombie.parts_down(&mut work, &of, &mut rnd, &mut effects, None);
        assert_eq!((work.hidden_parts, zombie.left_below()), (0, 0));
        assert_eq!(zombie.last_draw_flags(), (0, 0));
        assert_eq!(zombie.last_own_light(), 0);
        assert_eq!(zombie.gone_from_mirror(), None);
        zombie.reflected_parts_down(&mut work, &of, &mut rnd, &mut effects, None);
        assert_eq!(work.hidden_parts, 1 << 10 | 1 << 11);
        assert_eq!(zombie.left_below(), 1 << 11);
        assert_eq!(zombie.gone_from_mirror(), Some(1 << 11));
        assert_eq!(zombie.last_draw_flags(), (0, 1 << 11), "it still does");
        assert_eq!(zombie.last_own_light(), 1 << 11);
        zombie.parts_down(&mut work, &of, &mut rnd, &mut effects, None);
        assert_eq!(zombie.left_below(), 0);
        assert_eq!(zombie.last_draw_flags(), (0, 0));
        assert_eq!(zombie.last_own_light(), 0);
    }

    /// The mirror's pass moves the parts on: the room's own view keeps where
    /// the first pass drew them, in the shape the second gives them, and the
    /// next tick goes on from the second.
    #[test]
    fn a_reflected_bodys_parts_move_on_behind_the_draw() {
        let draw = |zombie: &mut Zombie, passes: usize| {
            let mut work = player2::Work::default();
            let mut effects = crate::esp2::Effects::default();
            let mut rnd = Rnd::default();
            let of = DrawnBody::default();
            zombie.parts_down(&mut work, &of, &mut rnd, &mut effects, None);
            if passes == 2 {
                zombie.reflected_parts_down(&mut work, &of, &mut rnd, &mut effects, None);
            }
            let height = zombie.detached().next().map(|(_, matrix)| matrix.t[1]);
            let run = zombie.running_parts().next().map(|(_, run)| run);
            (height, run)
        };
        let falling = || {
            let mut zombie = Zombie {
                pose_tree: player2::PoseTree::chain(12),
                ..Zombie::default()
            };
            zombie.thrown.push(thrown(-1000, 100));
            zombie
        };
        // The height the mirror has part 10 at, and the parts it doesn't show.
        let mirror = |zombie: &Zombie| {
            let gone = zombie.gone_from_mirror()?;
            Some((zombie.in_mirror(10).map(|at| at.t[1]), gone))
        };
        // A part on its way down.
        let (mut once, mut twice) = (falling(), falling());
        let singles: Vec<_> = (0..8).map(|_| draw(&mut once, 1)).collect();
        assert_eq!(mirror(&once), None);
        for (tick, passes) in singles.chunks(2).enumerate() {
            let shown = draw(&mut twice, 2);
            assert_eq!(shown, passes[0], "tick {tick}");
            assert_eq!(mirror(&twice), Some((passes[1].0, 0)), "tick {tick}");
        }
        // One that lands for good in the mirror's pass is still in the
        // room's view, and gone on the next tick.
        let mut landing = falling();
        landing.thrown[0].matrix.t[1] = -150;
        landing.thrown[0].bounces = 2;
        assert_eq!(draw(&mut landing, 2).0, Some(-150 + 100 + 0x32));
        assert!(landing.thrown.is_empty());
        assert_eq!(mirror(&landing).map(|(_, gone)| gone), Some(0));
        assert_eq!(draw(&mut landing, 2).0, None);
        assert_eq!(mirror(&landing), None);
        // One that lands for good in the first is in the room's view alone.
        let mut landing = falling();
        landing.thrown[0].matrix.t[1] = -50;
        landing.thrown[0].bounces = 2;
        draw(&mut landing, 2);
        assert_eq!(mirror(&landing), Some((None, 1 << 10)));
        // One that melts runs down twice, and falls when its count is up.
        let mut melting = Zombie {
            pose_tree: player2::PoseTree::chain(12),
            ..Zombie::default()
        };
        melting.melt(10, (4, 5), false, Vec::new());
        assert_eq!(draw(&mut melting, 2), (None, Some(5)));
        assert_eq!(draw(&mut melting, 2), (Some(0), Some(15)));
        assert_eq!(melting.thrown.len(), 1, "its four draws are up");
        assert_eq!(draw(&mut melting, 2), (Some(0), Some(20)));
    }

    /// A part already thrown off the body (an arm `Em10_Damage` takes on
    /// the same tick `Em10Dm01` picks it) gets `Be_flg |= 0x10` as it falls:
    /// `Parts_down` has it gone at its first landing, with one `Rnd`, and
    /// `Parts_ryu` doesn't start a second fall beside it when its count ends
    /// in the air.
    #[test]
    fn a_part_already_falling_that_melts_lands_once() {
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(12),
            ..Zombie::default()
        };
        zombie.thrown.push(thrown(-10, 50));
        zombie.melt(10, (0x32, 5), false, Vec::new());
        assert!(zombie.thrown[0].melted);
        let mut work = player2::Work::default();
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        zombie.parts_down(
            &mut work,
            &DrawnBody::default(),
            &mut rnd,
            &mut effects,
            None,
        );
        assert!(zombie.thrown.is_empty(), "gone at its first landing");
        let mut once = Rnd::default();
        once.draw();
        assert_eq!(rnd, once, "one draw, for the one landing");

        // Its count ends while it is still in the air.
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(12),
            ..Zombie::default()
        };
        zombie.thrown.push(thrown(-5000, -50));
        zombie.melt(10, (1, 5), false, Vec::new());
        let mut work = player2::Work::default();
        let turned = DrawnBody {
            facing: 0x300,
            ..DrawnBody::default()
        };
        zombie.parts_down(&mut work, &turned, &mut rnd, &mut effects, None);
        assert_eq!(zombie.thrown.len(), 1);
        let part = &zombie.thrown[0];
        assert_eq!(
            (part.velocity, part.gravity, part.bounces),
            ([0; 3], 0x1E, 3)
        );
        assert_eq!(part.matrix.t[1], -5000 - 50 + 0x32);
        assert!(part.melted);
    }

    /// `FUN_00458d40` on an arm that is off the body but not gone. In the
    /// player's hands, `Be_flg |= 0x1062` has it fall from there, where the
    /// hands' `M` holds it no more, and `FUN_0045bd20`'s end starts the fall
    /// again (or does nothing, once the arm has gone). Falling, it starts
    /// again from where it is.
    #[test]
    fn an_arm_torn_from_the_players_hands_falls_once() {
        let at = |t: [i32; 3]| player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t,
        };
        let torn = |up: i16| {
            let shoulder = at([7000, -2500, 7000]);
            ThrownPart::new(10, shoulder, 0, (100, up), 0x1E, [0, 0, 0x400])
        };
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(12),
            ..Zombie::default()
        };
        zombie.test_pull(10, at([0, 0, 0]));
        let root = Some(at([1000, -900, 2000]));
        zombie.compose_pulled(root);
        zombie.throw(torn(0));
        assert_eq!(zombie.thrown[0].matrix.t, [1000, -900, 2000]);
        let mut work = player2::Work::default();
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        let mut draw = |zombie: &mut Zombie, work: &mut player2::Work| {
            zombie.compose_pulled(root);
            zombie.parts_down(work, &DrawnBody::default(), &mut rnd, &mut effects, None);
        };
        draw(&mut zombie, &mut work);
        let fallen = zombie.thrown[0].matrix;
        assert_eq!(fallen.t[1], -900 + 0x1E);
        assert_eq!(zombie.test_pulled_world(), Some(fallen), "the arm's blood");
        draw(&mut zombie, &mut work);
        assert_eq!(zombie.thrown[0].matrix.t[1], -900 + 0x1E + 0x3C);
        // The hands let go of it in the air: the same part, from there.
        let from = zombie.thrown[0].matrix;
        zombie.let_arm_go(torn(-20), work.hidden_parts);
        assert_eq!(zombie.thrown.len(), 1);
        let part = &zombie.thrown[0];
        assert_eq!((part.matrix, part.bounces), (from, 3));
        assert_eq!(part.velocity[1], -20);
        while !zombie.thrown.is_empty() {
            draw(&mut zombie, &mut work);
        }
        assert_ne!(work.hidden_parts & 1 << 10, 0);
        // Gone, it doesn't fall again.
        zombie.let_arm_go(torn(-20), work.hidden_parts);
        assert!(zombie.thrown.is_empty());

        // Landed for the last time while the hands still count: it is drawn
        // neither where it lay nor in them.
        work.hidden_parts = 0;
        zombie.test_pull(10, at([0, 0, 0]));
        draw(&mut zombie, &mut work);
        assert_eq!(zombie.detached().count(), 1, "in the hands");
        zombie.throw(torn(0));
        while !zombie.thrown.is_empty() {
            assert!(zombie.detached().all(|(part, _)| part == 10));
            draw(&mut zombie, &mut work);
        }
        assert!(zombie.test_pulled_world().is_some());
        let lay = zombie.detached().collect::<Vec<_>>();
        assert_eq!((lay.len(), lay[0].1.t[1]), (1, 0), "its last draw");
        assert!(zombie.flung(10));
        draw(&mut zombie, &mut work);
        assert_eq!(zombie.detached().count(), 0);
        assert!(!zombie.flung(10));
    }

    /// A part's last landing leaves its `Workm` on the ground, where the
    /// blood that follows it stays, and then it isn't drawn.
    #[test]
    fn a_part_that_lands_for_the_last_time_is_left_where_it_landed() {
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(12),
            ..Zombie::default()
        };
        let mut part = thrown(-10, 50);
        part.bounces = 2;
        zombie.thrown.push(part);
        let mut work = player2::Work::default();
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        zombie.parts_down(
            &mut work,
            &DrawnBody::default(),
            &mut rnd,
            &mut effects,
            None,
        );
        assert!(zombie.thrown.is_empty());
        assert_ne!(work.hidden_parts & 1 << 10, 0);
        let drawn = zombie.drawn[10].expect("drawn");
        assert_eq!(drawn.t, [1000, 0, 2000]);
        // Hidden, it keeps that `Workm`.
        zombie.redraw(work.hidden_parts);
        assert_eq!(
            zombie.drawn[10].map(|matrix| matrix.t),
            Some([1000, 0, 2000])
        );
    }

    /// G1's part 0x12 hangs on `enemy_work[0]`'s part 8 at its offset,
    /// unturned: on Ben's part as the frame draws it, or on its own part 8
    /// when it is slot 0 itself.
    #[test]
    fn a_hung_part_is_drawn_on_the_part_it_hangs_on() {
        // Ben's part 8 turned a quarter round: x goes to -z.
        let turned = player2::Matrix {
            m: player2::rot_matrix([0, 0x400, 0]),
            t: [1000, -500, 2000],
        };
        let mut zombie = Zombie {
            hung: Some(Hung {
                part: 0x12,
                on_slot: 0,
                on_part: 8,
                at: [0xF6, -0xFB, 0],
                in_play: true,
            }),
            ..Zombie::default()
        };
        zombie.draw_hung(1, Some(turned));
        let drawn = zombie.drawn[0x12].unwrap();
        assert_eq!(drawn.m, turned.m);
        assert_eq!(drawn.t, [1000, -500 - 0xFB, 2000 - 0xF6]);
        // The frame has it there, past the skeleton's joints, while it is in
        // play.
        let mut joints = vec![Mat4x3::default(); 2];
        zombie.hang_joints(&mut joints);
        assert_eq!((joints.len(), joints[0x12]), (0x13, drawn.drawn()));
        let mut out_of_play = zombie.clone();
        out_of_play.hung.as_mut().unwrap().in_play = false;
        let mut joints = vec![Mat4x3::default(); 2];
        out_of_play.hang_joints(&mut joints);
        assert_eq!(joints.len(), 2);
        zombie.drawn = vec![None; 9];
        zombie.drawn[8] = Some(turned);
        zombie.draw_hung(0, None);
        assert_eq!(zombie.drawn[0x12], Some(drawn), "its own part 8 in slot 0");
        // A redraw from the skeleton keeps it.
        zombie.pose_tree = player2::PoseTree::chain(9);
        zombie.redraw(0);
        assert_eq!(zombie.drawn[0x12], Some(drawn), "kept by the redraw");
        // A push moves the skeleton, but no part that isn't drawn.
        let before = zombie.drawn.clone();
        zombie.move_parts([5, -6, 7], 1 << 8);
        let [x, y, z] = before[1].unwrap().t;
        assert_eq!(zombie.drawn[1].unwrap().t, [x + 5, y - 6, z + 7]);
        assert_eq!(zombie.drawn[8], before[8]);
        zombie.drawn.truncate(8);
        zombie.draw_hung(1, None);
        assert_eq!(
            zombie.drawn.get(0x12).copied().flatten(),
            None,
            "nothing to hang on"
        );
    }

    /// A hung part out of play (bit 0 of its `Be_flg` clear) isn't composed:
    /// its `Workm` stays as it was.
    #[test]
    fn a_hung_part_out_of_play_keeps_its_workm() {
        let on = player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [1000, -500, 2000],
        };
        let mut zombie = Zombie {
            hung: Some(Hung {
                part: 0x12,
                on_slot: 0,
                on_part: 8,
                at: [0xEB, -0xB7, 0],
                in_play: false,
            }),
            ..Zombie::default()
        };
        zombie.draw_hung(1, Some(on));
        assert_eq!(zombie.drawn.get(0x12).copied().flatten(), None);
        let before = player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [7, 8, 9],
        };
        zombie.drawn = vec![None; 0x13];
        zombie.drawn[0x12] = Some(before);
        zombie.draw_hung(1, Some(on));
        assert_eq!(zombie.drawn[0x12], Some(before));
    }

    /// The spray's drop of blood on part 0x12 (`Esp_call` kind 0 at (0x10,
    /// 0x70, 0) on it) starts on the part it hangs on, as the draw left it.
    #[test]
    fn an_effect_on_a_hung_part_starts_on_the_part_it_hangs_on() {
        let ben = player2::Matrix {
            m: player2::rot_matrix([0, 0x400, 0]),
            t: [-25000, -1200, -12000],
        };
        let mut zombie = Zombie {
            hung: Some(Hung {
                part: 0x12,
                on_slot: 0,
                on_part: 8,
                at: [0xF6, -0xFB, 0],
                in_play: true,
            }),
            ..Zombie::default()
        };
        zombie.draw_hung(1, Some(ben));
        let mut block = [0u8; crate::esp2::BLOCK_LEN];
        block[1] = 1;
        let mut effects = crate::esp2::Effects::default();
        effects.enter_room(crate::esp2::tests::bank_of(0, &[block]));
        let anchor = crate::esp2::Anchor {
            body: crate::esp2::Body::Enemy(1),
            part: 0x12,
        };
        part_effect(
            &mut effects,
            EffectCall {
                kind: 0,
                row: 0,
                size: 0xDDC,
                dir: 0,
            },
            anchor,
            zombie.drawn[0x12],
            [0x10, 0x70, 0],
            [0; 3],
        );
        // Ben's part, then the hang's (0xf6, -0xfb, 0), then the drop's
        // (0x10, 0x70, 0), each turned a quarter round.
        assert_eq!(
            effects.live_bases(),
            [[-25000, -1200 - 0xFB + 0x70, -12000 - 0xF6 - 0x10]]
        );
    }

    /// The embryo's point on its host's part: turned by the part's matrix
    /// (a quarter turn about y here) and added to its place.
    #[test]
    fn the_embryo_sits_on_its_hosts_part_turned() {
        let matrix = player2::Matrix {
            m: player2::rot_matrix([0, 0x400, 0]),
            t: [1000, -500, 2000],
        };
        let [x, y, z] = point_on(&matrix, [0, -400, -200]);
        assert_eq!(y, -900);
        assert_ne!([x, z], [1000, 1800], "turned, not just added");
        assert_eq!((x - 1000).abs() + (z - 2000).abs(), 200);
    }

    /// `FUN_00488980`, the ivy's own test of the others, starts at
    /// `enemy_work`: neither the player nor the partner pushes it.
    #[test]
    fn the_ivys_own_test_is_of_enemy_works_slots() {
        assert!(in_enemy_work(0));
        assert!(in_enemy_work(31));
        assert!(!in_enemy_work(crate::scd2::host::SPLAYER_SLOT as u8));
        assert!(!in_enemy_work(PLAYER_BODY));
    }

    /// `nOba` 0 pins `Atd[0]` where `Oba_set_ofs` would put it as it turns
    /// 0 (with `Ofs_y`), and a second 0 or the body's moves leave it; 1
    /// lets `Oba_set_ofs` move it again.
    #[test]
    fn oba_count_0_pins_atd_where_it_turns_0() {
        let mut zombie = Zombie::default();
        zombie.atd.ofs_y = -200;
        zombie.set_oba_count(0, [-24000, 0, -12000], [10, -20]);
        assert_eq!(zombie.atd.at, [-23990, -200, -12020]);
        assert!(zombie.no_oba);
        zombie.set_oba_count(0, [0, 0, 0], [0, 0]);
        assert_eq!(
            zombie.atd.at,
            [-23990, -200, -12020],
            "a second 0 leaves it"
        );
        zombie.set_oba_count(1, [0, 0, 0], [0, 0]);
        assert!(!zombie.no_oba);
    }

    /// `Sca_ck_em` tests `Atd[0]`: on the body (and `Ofs_x` ahead of it)
    /// as `Oba_set_ofs` puts it, or, with `nOba` 0, wherever it last was,
    /// however far the body has gone: room 301's embryo crawls through the
    /// north wall that would stop it at its own place.
    #[test]
    fn sca_ck_em_tests_atd_where_oba_set_ofs_left_it() {
        let mut zombie = Zombie::default();
        zombie.atd.at = [0, -200, 0];
        let body = [-25124, 0, -15469];
        assert_eq!(sca_point(&zombie, body, [30, -40]), [-25094, -15509]);
        zombie.no_oba = true;
        assert_eq!(sca_point(&zombie, body, [30, -40]), [0, 0]);
        // The init's place in room 301, -24000, -12000: out of the wall.
        let wall = crate::state::Sca {
            cell_x: -22100,
            cell_z: -21401,
            records: vec![crate::state::ScaRect {
                x: -29071,
                z: -15427,
                width: 20290,
                depth: 2550,
                id: 0xFC80,
                kind: 0x90C3,
                floor: 0xF,
            }],
            ..crate::state::Sca::default()
        };
        let pushed = |[x, z]: [i32; 2], prev: [i32; 2]| {
            crate::sca::resolve_with_offset(
                &wall,
                EMBRYO_MASK,
                [prev[0], 0, prev[1]],
                [x, 0, z],
                [200, 200],
                0,
                [0, 0],
            )
            .pos
        };
        assert_eq!(
            pushed([-25124, -15469], [-25116, -15634]),
            [-25124, 0, -15628]
        );
        assert_eq!(
            pushed([-24000, -12000], [-24000, -12000]),
            [-24000, 0, -12000]
        );
    }

    #[test]
    fn an_enemys_script_starts_from_what_its_memory_held() {
        let held = crate::heap2::Held {
            follow: Some([5, 6, 7, -8]),
            last_turns: Some([9, 100]),
            spit_wait: Some(200),
            ..Default::default()
        };
        assert_eq!(held_vars(0x1F, &held), [(SPIT_WAIT, 200)]);
        let turns = [(0, 5), (1, 6), (2, 7), (3, -8), (4, 9), (5, 100)];
        assert_eq!(held_vars(0x27, &held), turns);
        assert_eq!(held_vars(0x22, &held), []);
        assert_eq!(held_vars(0x1F, &Default::default()), []);
        // And a zombie leaves its own.
        let mut zombie = Zombie::default();
        zombie.set_var(SPIT_WAIT, 71);
        assert_eq!(spit_wait(0x10, &zombie), Some(71));
        assert_eq!(spit_wait(0x22, &zombie), None);
    }

    /// `Em_34` after `Sca_ck_em` (`0x49b8c0`): the body box grows by 10 a
    /// tick while its `At_w` is below 0x578, unless `+0x21a`'s `0x1000`
    /// holds it; the wide wall check's bit lasts one tick; and `Be_flg`'s
    /// `0x400` follows `Ground`.
    #[test]
    fn g4s_box_grows_to_0x578_unless_held() {
        let mut zombie = Zombie::default();
        zombie.atd.at_w = 0x44C - 0x32;
        zombie.atd.w = 0x44C - 0x32;
        zombie.flags = G4_SCA_WIDE | 0x21;
        let mut be_flg = 0x1C00_0005;
        assert_eq!(g4_sca_mask(zombie.flags), 0x600);
        g4_after_sca(&mut zombie, &mut be_flg, 0);
        assert_eq!((zombie.atd.at_w, zombie.atd.w), (1060, 1060));
        assert_eq!(zombie.flags, 0x21);
        assert_eq!(g4_sca_mask(zombie.flags), MASK);
        assert_eq!(be_flg, 0x1C00_0005);
        for _ in 0..40 {
            g4_after_sca(&mut zombie, &mut be_flg, -3600);
        }
        // 1390 is the last below 0x578, so it stops at 1400.
        assert_eq!((zombie.atd.at_w, zombie.atd.w), (0x578, 0x578));
        assert_eq!(be_flg, 0x1C00_0405);
        g4_after_sca(&mut zombie, &mut be_flg, 0);
        assert_eq!(be_flg, 0x1C00_0005);
        let mut held = Zombie::default();
        held.atd.at_w = 0x44C;
        held.atd.w = 0x44C;
        held.flags = G4_BOX_HELD;
        g4_after_sca(&mut held, &mut be_flg, 0);
        assert_eq!((held.atd.at_w, held.atd.w), (0x44C, 0x44C));
    }

    /// `Em_36`'s second box, the core's: `Ofs_x` ahead the way the body
    /// faces and 1500 up, 1300 wide and 1500 high.
    #[test]
    fn g5s_cores_box_is_ahead_of_the_body_the_way_it_faces() {
        let ahead = g5_core_box([9448, 0, -23400], 0, 0x898);
        assert_eq!(ahead.at, [9448 + 0x898, -1500, -23400]);
        assert_eq!((ahead.at_w, ahead.at_h, ahead.w), (1300, 1500, 1300));
        assert_eq!((ahead.ofs_x, ahead.ofs_y), (0x898, -1500));
        let turned = g5_core_box([9448, 100, -23400], 0x400, 0xE74);
        assert_eq!(turned.at, [9448, -1400, -23400 - 0xE74]);
    }

    /// `Em_34`'s second box (`0x49b86b`): part 0x1a's `Workm.t` across, the
    /// body's height less 2000, 1000 wide and 2000 high.
    #[test]
    fn g4s_second_box_follows_part_0x1a() {
        let body = |ofs_y, at_h| Atd {
            ofs_y,
            at_h,
            ..Atd::default()
        };
        let first = body(-2000, 2000);
        let head = g4_head_box([100, -3600, 200], Some([450, -5200, -70]), &first);
        assert_eq!(head.at, [450, -5600, -70]);
        assert_eq!(
            (head.at_w, head.w, head.at_h, head.ofs_y),
            (1000, 1000, 2000, -2000)
        );
        assert_eq!(
            g4_head_box([100, 0, 200], None, &first).at,
            [100, -2000, 200]
        );
        // The second form's boxes are 1500 high.
        let head = g4_head_box([100, 0, 200], Some([450, -900, -70]), &body(-1500, 1500));
        assert_eq!(
            (head.at, head.at_h, head.ofs_y),
            ([450, -1500, -70], 1500, -1500)
        );
    }

    /// The second box's part is read as the last draw left it (`Workm`), not
    /// as this tick's pose has it; before any draw, the pose.
    #[test]
    fn g4s_second_box_reads_the_last_draws_part() {
        let at = |t| {
            Some(player2::Matrix {
                m: player2::rot_matrix([0, 0, 0]),
                t,
            })
        };
        let mut zombie = Zombie {
            parts: vec![None; G4_NECK + 1],
            ..Zombie::default()
        };
        assert_eq!(g4_head(&zombie), None);
        zombie.parts[G4_NECK] = at([10, 20, 30]);
        assert_eq!(g4_head(&zombie), Some([10, 20, 30]), "never drawn");
        zombie.drawn = vec![None; G4_NECK + 1];
        zombie.drawn[G4_NECK] = at([40, 50, 60]);
        assert_eq!(g4_head(&zombie), Some([40, 50, 60]));
    }

    /// A room with a box one floor high from x 1000 to 2000, z 1000 to
    /// 2000, and the street around it.
    fn embryo_room() -> crate::state::Sca {
        crate::state::Sca {
            records: vec![crate::state::ScaRect {
                x: 1000,
                z: 1000,
                width: 1000,
                depth: 1000,
                id: 0xFC09,
                kind: 0x900F,
                floor: 1,
            }],
            ..crate::state::Sca::default()
        }
    }

    /// `Game_loop` passes `Sca_ck_hit` a 0, so an enemy's `Ground` takes the
    /// top of an object under it, and just over the point inside one.
    #[test]
    fn an_enemys_ground_takes_the_objects() {
        let sca = embryo_room();
        let mut crate_ = crate::objects::ObjectRecord {
            pos: [1500, 0, 1500],
            be_flg: 1,
            atd2: crate::objects::ObjectAtd {
                ofs: [0, 0, 0],
                at_w: 300,
                at_h: 900,
                at_d: 300,
            },
            ..crate::objects::ObjectRecord::default()
        };
        crate_.set_ofs();
        let top = crate::objects::object_top(&crate_);
        let ground = |objects: &[_], y| enemy_ground(Some(&sca), objects, [1500, y, 1500]);
        assert_eq!(ground(&[], top), 0);
        assert_eq!(ground(&[crate_], top), top);
        assert_eq!(ground(&[crate_], top + 100), top + 99);
        crate_.be_flg = 0;
        assert_eq!(ground(&[crate_], top), 0);
    }

    /// An embryo's `Ground` is found under part 0 as the last draw left it,
    /// not under the body, and at the room's origin before any draw. A dog's
    /// is under the body.
    #[test]
    fn a_bodys_ground_is_under_what_its_shadow_follows() {
        let body = [500, -1800, 500];
        let mut zombie = Zombie::default();
        let place = |zombie: &Zombie, id| zombie.ground_place(zombie.kage_part(id, 0), body);
        assert_eq!(place(&zombie, EMBRYO_ID), [0; 3]);
        zombie.drawn = vec![Some(player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [1500, -1800, 1500],
        })];
        assert_eq!(place(&zombie, EMBRYO_ID), [0; 3], "not drawn there yet");
        zombie.keep_draw();
        assert_eq!(place(&zombie, EMBRYO_ID), [1500, -1800, 1500]);
        assert_eq!(place(&zombie, DOG_ID), body);
        assert_eq!(zombie.kage_part(0x22, 0), Some(2));
        // A draw before the first run has part 0 at rest, at its own place on
        // the body.
        let skeleton = crate::model::Skeleton {
            relative: vec![[0, -100, 0]],
            children: vec![Vec::new()],
        };
        let model = Zombie {
            rest: player2::PoseTree::at_rest(&skeleton),
            ..Zombie::default()
        };
        let mut resting = Zombie::default();
        resting.link_parts(&model);
        let still = player2::rot_matrix([0; 3]);
        resting.pose_tree.place(still, [1500, -1800, 1500]);
        assert_eq!(place(&resting, EMBRYO_ID), [0; 3], "not drawn yet");
        resting.redraw(0);
        resting.keep_draw();
        assert_eq!(place(&resting, EMBRYO_ID), [1500, -1900, 1500]);
        // A vine the room places, one the ivy sets out, and one left hanging.
        let vine = [0, 1, 0x21].map(|kind| zombie.kage_part(VINE_ID, kind));
        assert_eq!(vine, [Some(2), None, Some(0)]);
        // The part a script names is the shadow's.
        zombie.shadow_place = Some((Some(10), 0, 0));
        assert_eq!(zombie.kage_part(IVY_ID, 0), Some(10));
    }

    /// `Joint_trans2` leaves a hidden part's `Workm` as it was, so a hidden
    /// part 0 keeps the embryo's `Ground` where it was last drawn; shown, it
    /// moves on even with the body out of view (nothing but the part's own
    /// bit decides).
    #[test]
    fn a_hidden_part_0_keeps_an_embryos_ground_where_it_was_drawn() {
        let mut zombie = Zombie {
            pose_tree: player2::PoseTree::chain(1),
            ..Zombie::default()
        };
        zombie.drawn = vec![Some(player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [1500, -1800, 1500],
        })];
        for (hidden, place) in [(1, [1500, -1800, 1500]), (0, [0; 3])] {
            zombie.redraw(hidden);
            zombie.keep_draw();
            assert_eq!(zombie.ground_place(Some(0), [7; 3]), place);
        }
    }

    /// `FUN_00458d40`'s head slows by 50 a tick (`+0xa4`), not 100.
    #[test]
    fn a_zombies_blown_head_slows_by_its_own_step() {
        let matrix = player2::Matrix {
            m: player2::rot_matrix([0, 0, 0]),
            t: [0, 1000, 0],
        };
        let mut part = ThrownPart::blown(8, matrix, 0, 400, -100);
        if let Some(blown) = &mut part.blown {
            blown.slowing = 50;
        }
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        assert!(part.fall(0, 0, &mut rnd, &mut effects, None, [0; 2]));
        assert_eq!(part.matrix.t, [350, 910, 0]);
        assert!(part.fall(0, 0, &mut rnd, &mut effects, None, [0; 2]));
        assert_eq!(part.matrix.t, [650, 830, 0]);
    }

    /// `FUN_00487800`: the ivy's parts go slower than `FUN_00461f40`'s, and up.
    #[test]
    fn an_ivys_blown_part_starts_slow_and_rises() {
        let matrix = player2::Matrix {
            m: player2::rot_matrix([0, 0, 0]),
            t: [0, 1000, 0],
        };
        let mut part = ThrownPart::blown(3, matrix, 0, 300, -150);
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        assert!(part.fall(0, 0, &mut rnd, &mut effects, None, [0; 2]));
        assert_eq!(part.matrix.t, [200, 860, 0]);
        assert!(part.fall(0, 0, &mut rnd, &mut effects, None, [0; 2]));
        assert_eq!(part.matrix.t, [300, 730, 0]);
    }

    #[test]
    fn a_thrown_part_turns_to_its_rest_as_it_falls() {
        let mut part = thrown(-100_000, 0);
        let rest = part.rest;
        let mut effects = crate::esp2::Effects::default();
        let mut rnd = Rnd::default();
        for _ in 0..16 {
            assert!(part.fall(0, 0, &mut rnd, &mut effects, None, [0; 2]));
        }
        let flat = |m: [[i16; 3]; 3]| m.into_iter().flatten().map(i32::from);
        for (got, want) in flat(part.matrix.m).zip(flat(rest)) {
            assert!((got - want).abs() <= 2, "{got} {want}");
        }
    }

    #[test]
    fn a_bite_takes_half_again_from_a_healthy_player() {
        assert_eq!(
            life_down(200, 20, false, false, Difficulty::default()),
            (170, false, 0)
        );
        assert_eq!(
            life_down(120, 20, false, false, Difficulty::default()),
            (100, false, 0)
        );
    }

    #[test]
    fn the_first_lethal_bite_leaves_the_player_at_nothing() {
        assert_eq!(
            life_down(10, 20, false, false, Difficulty::default()),
            (0, true, 1)
        );
    }

    /// `Pl_life_down` (0x4DCA40): a bite that leaves exactly 0 returns 0, so
    /// the player lives on at nothing, and a crawler's (mode 1) never kills:
    /// it sets the near-death bit and lets go, whatever the life.
    #[test]
    fn a_bite_to_nothing_leaves_the_player_alive_and_a_crawlers_never_kills() {
        assert_eq!(
            life_down(20, 20, false, false, Difficulty::default()),
            (0, false, 0)
        );
        assert_eq!(
            life_down(0, 5, true, true, Difficulty::default()),
            (0, true, 1)
        );
    }

    #[test]
    fn a_bite_kills_once_the_player_is_near_death_or_it_goes_deep() {
        assert_eq!(
            life_down(0, 20, false, true, Difficulty::default()),
            (-20, true, 2)
        );
        assert_eq!(
            life_down(10, 30, false, false, Difficulty::default()),
            (-20, false, 2)
        );
    }

    const HARD: Difficulty = Difficulty {
        hard: true,
        uncensored: false,
        level: 0,
    };
    const ARRANGE: Difficulty = Difficulty {
        hard: false,
        uncensored: true,
        level: 0,
    };
    const ARRANGE_HARD: Difficulty = Difficulty {
        hard: true,
        uncensored: true,
        level: 0,
    };
    const LEVEL3: Difficulty = Difficulty {
        hard: false,
        uncensored: false,
        level: 3,
    };

    /// Extreme Battle's level 3, after the half more a bite of 40 or less
    /// takes over 120 life: under 30 it is taken five times, under 60
    /// twice, and from 60 as it is. Room A18's zombie takes 60 with a bite
    /// of 8 at 200 life (12, five times) and 100 with one of 20 at 80.
    #[test]
    fn level_3_takes_a_small_bite_five_times_and_a_middling_one_twice() {
        assert_eq!(life_down(200, 8, false, false, LEVEL3), (140, false, 0));
        assert_eq!(life_down(140, 8, false, false, LEVEL3), (80, false, 0));
        assert_eq!(life_down(80, 20, false, false, LEVEL3), (-20, false, 2));
        // 19 and a half more is 28, five times; 20's 30 is taken twice.
        assert_eq!(life_down(200, 19, false, false, LEVEL3), (60, false, 0));
        assert_eq!(life_down(200, 20, false, false, LEVEL3), (140, false, 0));
        assert_eq!(life_down(100, 29, false, false, LEVEL3), (-45, false, 2));
        assert_eq!(life_down(100, 30, false, false, LEVEL3), (40, false, 0));
        assert_eq!(life_down(200, 59, false, false, LEVEL3), (82, false, 0));
        assert_eq!(life_down(200, 60, false, false, LEVEL3), (140, false, 0));
        // The other levels take what the bite is.
        assert_eq!(
            life_down(80, 20, false, false, Difficulty::default()),
            (60, false, 0)
        );
    }

    #[test]
    fn hard_mode_adds_a_quarter_to_a_bite_under_60() {
        assert_eq!(life_down(200, 20, false, false, HARD), (163, false, 0));
        assert_eq!(life_down(100, 20, false, false, HARD), (75, false, 0));
        assert_eq!(life_down(100, 59, false, false, HARD), (27, false, 0));
        assert_eq!(life_down(100, 60, false, false, HARD), (40, false, 0));
    }

    #[test]
    fn hard_mode_leaves_a_player_with_50_or_more_alive_at_nothing() {
        assert_eq!(life_down(60, 100, false, false, HARD), (0, false, 0));
        assert_eq!(life_down(50, 80, false, false, HARD), (0, false, 0));
        assert_eq!(life_down(40, 100, false, false, HARD), (-60, false, 2));
    }

    #[test]
    fn arrange_mode_adds_half_to_a_bite_of_40_or_less_at_any_life() {
        assert_eq!(life_down(100, 20, false, false, ARRANGE), (70, false, 0));
        assert_eq!(life_down(100, 41, false, false, ARRANGE), (59, false, 0));
        assert_eq!(
            life_down(100, 20, false, false, ARRANGE_HARD),
            (55, false, 0)
        );
        assert_eq!(
            life_down(100, 41, false, false, ARRANGE_HARD),
            (39, false, 0)
        );
    }

    #[test]
    fn a_crawlers_bite_never_kills() {
        assert_eq!(
            life_down(0, 30, true, true, Difficulty::default()),
            (0, true, 1)
        );
    }

    fn shot_body() -> Character {
        Character {
            id: 0x10,
            model: 0x10,
            em_set: (0, 0, 0xFF),
            arms: Default::default(),
            kage: None,
            l_spl: 0,
            dir_spl: 0,
            be_flg: 1,
            work: Work::default(),
            body: crate::player::spawn(
                crate::state::RoomId::parse("1140").unwrap(),
                &Default::default(),
            ),
            kind: 0,
            start: (0, 0),
            sound_type: 0,
            distance: 0,
            area: crate::scd2::host::NO_AREA,
            with_room: false,
            held_bank: None,
            partner: None,
            zombie: None,
        }
    }

    #[test]
    fn a_shot_takes_life_and_starts_the_damage_or_the_dying_state() {
        let mut character = shot_body();
        let mut zombie = Zombie {
            life: 20,
            d_life: [5, 9, 9],
            damage_cnt: 0x80,
            ..Zombie::default()
        };
        let hit = crate::weapon2::Hit {
            high: false,
            slot: 0,
            id: 0x10,
            weapon: 2,
            band: 1,
            region: 2,
            damage: 15,
            stun: 3,
            count: 5,
            flags: 0,
        };
        let from = character.body.pos;
        character.work.routine = [1, 4, 1, 0];
        take_hit(&mut character, &mut zombie, &hit, from);
        assert_eq!(zombie.life, 5);
        assert_eq!(character.work.routine, [2, 2, 0, 0]);
        assert_eq!(zombie.d_life, [2, 9, 9]);
        assert_eq!(zombie.damage_no, 5);
        assert_eq!(zombie.damage_cnt, 0x85);
        // `Tmp_routine`: what the hit took the body out of.
        assert_eq!(zombie.last_routine, [1, 4, 1, 0]);

        // A second hit before the body moves saves the first's routine.
        take_hit(&mut character, &mut zombie, &hit, from);
        assert_eq!(zombie.life, -10);
        assert_eq!(character.work.routine, [3, 2, 0, 0]);
        assert_eq!(zombie.last_routine, [2, 2, 0, 0]);
        // A count below nothing stays at its floor.
        assert_eq!(zombie.d_life, [0xFF, 9, 9]);
    }

    #[test]
    fn a_blast_keeps_the_routines_it_found_but_not_a_bolts() {
        let blast = |every| {
            crate::weapon2::BlastEffect::Hit(crate::weapon2::BlastHit {
                slot: 0,
                weapon: 0xA,
                damage: 1,
                damage_no: 1,
                count: 0,
                flags: 1,
                every,
            })
        };
        let mut character = shot_body();
        let mut zombie = Zombie {
            life: 100,
            ..Zombie::default()
        };
        character.work.routine = [1, 3, 1, 0];
        take_blast(&mut character, &mut zombie, &blast(true));
        assert_eq!(zombie.last_routine, [1, 3, 1, 0]);
        assert_eq!(character.work.routine, [2, 0xA, 0, 0]);
        // A second blast before its next update finds the first's hit.
        take_blast(&mut character, &mut zombie, &blast(true));
        assert_eq!(zombie.last_routine, [2, 0xA, 0, 0]);
        // A bolt's hit (`0xc02`) is never kept, and a bolt's kill (`0xc03`)
        // only by a search for every body.
        let kept = [1, 7, 7, 7];
        for (found, every, saved) in [
            ([2, 0xC, 0, 0], true, kept),
            ([2, 0xC, 0, 0], false, kept),
            ([3, 0xC, 0, 0], false, kept),
            ([3, 0xC, 0, 0], true, [3, 0xC, 0, 0]),
            // Only the whole word is a bolt's.
            ([2, 0xC, 1, 0], false, [2, 0xC, 1, 0]),
        ] {
            zombie.last_routine = kept;
            character.work.routine = found;
            take_blast(&mut character, &mut zombie, &blast(every));
            assert_eq!(zombie.last_routine, saved, "{found:?} {every}");
            assert_eq!(character.work.routine, [2, 0xA, 0, 0]);
        }
    }

    #[test]
    fn a_burning_body_takes_fun_00456780s_part_colours_and_chars_to_0x10() {
        let mut rgb = [crate::player2::DEFAULT_PART_RGB; 32];
        burn_parts(&mut rgb);
        // What the original's `zp` reads in room 100's opening for slots 0
        // and 1: part 0 and the sum over the zombie's 17 parts.
        assert_eq!(rgb[0], 0x40_4040);
        let sum = rgb[..17].iter().fold(0u32, |sum, &c| sum.wrapping_add(c));
        assert_eq!(sum, 0x666_6660);
        assert_eq!(rgb[3], crate::player2::DEFAULT_PART_RGB);
        assert_eq!(rgb[15], crate::player2::DEFAULT_PART_RGB);
        char_parts(&mut rgb);
        assert_eq!(rgb[0], 0x3F_3F3F);
        assert_eq!(rgb[14], 0x3F_3F3F);
        assert_eq!(rgb[15], crate::player2::DEFAULT_PART_RGB);
        for _ in 0..0x40 {
            char_parts(&mut rgb);
        }
        assert_eq!(rgb[0], 0x10_1010);
        assert_eq!(rgb[2], 0x40_4040);
    }

    #[test]
    fn rnd_follows_the_originals_stream() {
        let mut rnd = Rnd::default();
        assert_eq!(rnd.draw(), 0x7D);
        assert_eq!(rnd.0, 0xD97D);
        // Room 100's load and first tick draw 87, recorded from the original.
        for _ in 1..87 {
            rnd.draw();
        }
        assert_eq!(rnd.0, 24679);
    }

    #[test]
    fn turning_stops_within_the_rate() {
        assert_eq!(turn_within(0x100, 0x180, 0x100), 0);
        assert_eq!(turn_within(0, 0x400, 0x100), 0x100);
        assert_eq!(turn_within(0x400, 0, 0x100), -0x100);
    }

    fn guide(x0: i16, z0: i16, x1: i16, z1: i16, links: u16) -> Guide {
        Guide {
            x0,
            z0,
            x1,
            z1,
            links,
        }
    }

    fn rows(areas: &[Guide]) -> GuideRows<'_> {
        GuideRows { areas, past: &[] }
    }

    /// A dog off every area that heads for one searches from row 0xFF: by its
    /// links, or with none as any search with no route does.
    #[test]
    fn a_body_off_every_area_searches_from_the_row_past_the_table() {
        let guides = [
            guide(0, 0, 2000, 2000, 0b010),
            guide(2000, 0, 4000, 2000, 0b001),
        ];
        let stack = RootStack::RECORDED;
        // Room 216's row as Leon.
        let past = [(0xFF, guide(38, 4097, 26, 3637, 0b010))];
        let look = |past: &[(u8, Guide)], area| {
            let world = RootWorld {
                guides: &guides,
                past,
                sca: &[],
                player_neck: None,
                stack,
            };
            let mut state = RootCk {
                cnt: 1,
                status: 0,
                dest: [7, 7],
            };
            let found = root_ck(
                &mut state,
                0,
                &world,
                [9000, 0, 9000],
                None,
                [500, 500],
                area,
            );
            (found, state.dest)
        };
        let linked = GuideRows {
            areas: &guides,
            past: &past,
        };
        let dest = kara_rootck2(&linked, 0xFF, 1, [9000, 9000], [3000, 1000], &stack);
        assert_eq!(look(&past, Some(1)), (1, dest.unwrap()));
        assert_ne!(dest, Some(stack.dest([9000, 9000])));
        assert_eq!(look(&[], Some(1)), (1, stack.dest([9000, 9000])));
        // With a point for its target it finds no way.
        assert_eq!(look(&past, None), (0, [7, 7]));
        // Row 20's bit is off the end of a row's 16, and not row 4's.
        let past = [
            (0xFF, guide(38, 4097, 26, 3637, 0b1_0000)),
            (4, Guide::default()),
        ];
        let linked = GuideRows {
            areas: &guides,
            past: &past,
        };
        let dest = kara_rootck2(&linked, 0xFF, 20, [9000, 9000], [3000, 1000], &stack);
        assert_eq!(dest, Some(stack.dest([9000, 9000])));
        // A room with no table: the body keeps the way it had.
        let world = RootWorld {
            guides: &[],
            past: &[],
            sca: &[],
            player_neck: None,
            stack,
        };
        for area in [0, 0xFF] {
            let mut state = RootCk {
                cnt: 1,
                status: 0,
                dest: [7, 7],
            };
            let found = root_ck(&mut state, 0, &world, [9; 3], None, [5; 2], Some(area));
            assert_eq!((found, state.dest), (1, [7, 7]));
        }
    }

    #[test]
    fn the_last_guide_holding_a_point_wins() {
        let guides = [guide(0, 0, 100, 100, 0), guide(50, 50, 100, 100, 0)];
        assert_eq!(guide_check(&guides, 10, 10), Some(0));
        assert_eq!(guide_check(&guides, 60, 60), Some(1));
        assert_eq!(guide_check(&guides, 200, 10), None);
    }

    #[test]
    fn a_route_heads_straight_on_when_the_edges_corners_allow() {
        let guides = [
            guide(0, 0, 2000, 2000, 0b010),
            guide(2000, 0, 4000, 2000, 0b101),
            guide(4000, 0, 6000, 2000, 0b010),
        ];
        let stack = RootStack::RECORDED;
        let dest = kara_rootck2(&rows(&guides), 0, 2, [1000, 1000], [5000, 1000], &stack).unwrap();
        assert_eq!(dest, [4000, 1000]);
    }

    #[test]
    fn a_route_heads_for_the_edge_when_its_corners_are_in_the_way() {
        let guides = [
            guide(0, 0, 2000, 2000, 0b010),
            guide(2000, 0, 4000, 6000, 0b101),
            guide(2000, 6000, 4000, 8000, 0b010),
        ];
        let stack = RootStack::RECORDED;
        let dest = kara_rootck2(&rows(&guides), 0, 2, [1000, 200], [3000, 7000], &stack).unwrap();
        assert_eq!(dest, [2000, 1000]);
    }

    /// Room 212's walkway: areas 2 and 3 have no links, so a dog on it that
    /// heads for another area finds no route. `Dest` is then worked out from
    /// what the frame held: the places and results of the original's first
    /// calls in a recording whose stack held `RootStack::RECORDED`.
    #[test]
    fn a_search_with_no_route_heads_where_its_frame_held() {
        let guides = [
            guide(-14200, -28830, -8400, -13230, 0b0010),
            guide(-27320, -13230, -8560, -6470, 0b0001),
            guide(-32760, -14600, -27590, -6600, 0),
            guide(-8300, -14600, 1800, -7100, 0),
        ];
        let stack = RootStack::RECORDED;
        let target = [-11300, -21030];
        for (body, dest) in [
            ([-7168, -9406], [1, 480]),
            ([-7146, -9397], [0, 29688]),
            ([-7111, -9398], [1, 480]),
            ([-7057, -9376], [0, 29688]),
            ([-6938, -9399], [1, 480]),
        ] {
            assert_eq!(
                kara_rootck2(&rows(&guides), 3, 0, body, target, &stack),
                Some(dest)
            );
        }
        // An area the links don't lead to is no route either.
        let dest = kara_rootck2(
            &rows(&guides),
            0,
            3,
            [-11250, -25692],
            [-3250, -10850],
            &stack,
        );
        assert_eq!(dest, Some(stack.dest([-11250, -25692])));
    }

    #[test]
    fn dest_is_worked_out_from_the_frames_nine_words() {
        let stack = RootStack::from_words([0, 6000, 2000, 5000, 9000, 1000, 2000, 9000, 2000]);
        // The corners, brought in by 800, lie on either side of the way to
        // the next point: straight on.
        assert_eq!(stack.dest([5000, 0]), [5000, 9000]);
        // Both on one side: the point on the edge.
        assert_eq!(stack.dest([14000, -6000]), [6000, 2000]);
        // A way steeper than 10000 in 4096 steps the point 800 off the edge,
        // to the body's side of it.
        assert_eq!(stack.dest([0, 1999]), [6000, 1200]);
        assert_eq!(stack.dest([0, 2001]), [6000, 2800]);
        assert_eq!(stack.dest([0, 2000]), [6000, 1200]);
        // An edge along z steps its point along x and brings its corners in
        // along z.
        let along = RootStack::from_words([1, 2000, 6000, 9000, 5000, 2000, 1000, 2000, 9000]);
        assert_eq!(along.dest([0, 5000]), [9000, 5000]);
        assert_eq!(along.dest([1999, 0]), [1200, 6000]);
        // The words are whole, and `Dest` keeps the low halves. Both words
        // here make the slope `i32::MIN` over -1, which the original's `IDIV`
        // faults on: arklay goes on, with the point where it is.
        let wild = RootStack::from_words([0, 0x80000, -1, 0x12345, 0x6789A, 0, 0, 0, 0]);
        assert_eq!(wild.dest([0, 0]), [0x2345, 0x789A]);
        let wild = RootStack {
            first: [0x700_0000, 0x500_0000],
            second: [5, -7],
            ..wild
        };
        assert_eq!(wild.dest([0, 0]), [0, -1]);
    }

    #[test]
    fn a_body_is_pushed_out_of_another() {
        let other = Oba {
            pos: [0; 3],
            atd: Atd {
                at_w: 500,
                at_h: 0x5DC,
                at: [0, -0x5DC, 0],
                ..Atd::default()
            },
            ..Oba::default()
        };
        let mut atd = Atd {
            at_w: 500,
            at_h: 0x5DC,
            at: [600, -0x5DC, 0],
            ..Atd::default()
        };
        let mut pos = [600, 0, 0];
        assert!(oba_hit(&other, 0, &mut atd, &mut pos, None));
        assert_eq!(pos, [1006, 0, 0]);
    }

    /// Room 602's scene sets Mr. X down behind Leon (`pos_set` from the
    /// catwalk at `(10324, -7200, -9930)`, where the last draw left
    /// `Old_x` to `Old_z`) on the tick it moves Leon away, whose box is
    /// still where he stood: the push out of that box goes through to its
    /// far side in `z`, the axis on which Leon's new place lies between
    /// the catwalk and where Mr. X is set down (`mrx_602_leon`, tick 2239).
    #[test]
    fn a_body_a_script_set_down_is_pushed_from_where_it_was_drawn() {
        let leon = Oba {
            pos: [-10214, 0, -13527],
            atd: Atd {
                at_w: 450,
                at_h: 0x5FA,
                at: [-10159, -0x5FA, -15180],
                ..Atd::default()
            },
            ..Oba::default()
        };
        // `MrX_init`'s box, a tick's rise out of the floor.
        let set_down = [-10214, -3000, -15119];
        let pushed = |zombie: &Zombie| {
            let mut atd = Atd {
                at_w: 700,
                at_h: 0x6A4,
                ofs_y: -0x6A4,
                at: [set_down[0], set_down[1] - 0x6A4, set_down[2]],
                ..Atd::default()
            };
            let mut pos = set_down;
            let old = zombie.oba_old(set_down);
            assert!(oba_hit(&leon, 0, &mut atd, &mut pos, Some(old)));
            pos
        };
        let mut zombie = Zombie::default();
        assert_eq!(pushed(&zombie), [-10931, -3000, -14324], "before a draw");
        zombie.old_drawn = Some([10324, -7200, -9930]);
        // The original's place: Leon's width twice further.
        assert_eq!(pushed(&zombie), [-10931, -3000, -15224]);
    }

    #[test]
    fn a_body_with_its_flag_off_isnt_pushed() {
        let other = Oba::default();
        let mut atd = Atd::default();
        assert!(!oba_hit(&other, 2, &mut atd, &mut [0; 3], None));
    }

    /// The crow's sight passes no height: a wall counts however far below it is.
    #[test]
    fn the_plan_only_line_ignores_a_walls_height() {
        let wall = ScaRect {
            x: 1000,
            z: -500,
            width: 100,
            depth: 1000,
            id: 0x2000,
            kind: 0x40,
            floor: 1,
        };
        let (from, to) = ([0, -9000, 0], [2000, -9000, 0]);
        assert!(!sca_ck_line(&[wall], from, to, 0x2000));
        assert!(sca_ck_line_plan(&[wall], from, to, 0x2000));
        assert!(!sca_ck_line_plan(&[wall], from, to, 0x4000));
    }

    #[test]
    fn a_wall_blocks_the_line_between_two_points() {
        let wall = ScaRect {
            x: 1000,
            z: -500,
            width: 100,
            depth: 1000,
            id: 0x2000,
            // 18 steps of 100 tall.
            kind: 0x40,
            floor: 1,
        };
        assert!(sca_ck_line(
            &[wall],
            [0, -1000, 0],
            [2000, -1000, 0],
            0x2000
        ));
        assert!(!sca_ck_line(
            &[wall],
            [0, -1000, 2000],
            [2000, -1000, 2000],
            0x2000
        ));
    }
}
