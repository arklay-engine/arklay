//! RE2's player machine: `Player_move` in bio2's 1.10 PC executable.
//!
//! The port keeps the original's structure and names. Every tick
//! `routine[0]` picks a mode: 1 is the pad (`pl_move`, whose `pl_br_*` read the
//! keys and whose `pl_mv_*` move), and 4 is a script's (`Spl_Scenario`, driven
//! by `plc_motion` and `plc_dest`). Speeds aren't constants: `Spd_get` reads
//! them from the root motion of the frame about to play, which is why a walk
//! changes speed through its stride.
//!
//! What isn't ported is in `oracle/re2-deviations.md`.

use crate::hair2::Hair;
use crate::model::{Clip, ClipFrame, Keyframe, Skeleton};
use crate::player::{self, ClipSource, Input, Options, PlayerState};
use crate::state::{RoomState, ScaRect};

pub mod exbattle;
pub mod keyconfig;

/// `Key`, the mapped pad word `pl_br_*` test.
pub(crate) const KEY_FORWARD: u16 = 0x0001;
const KEY_RIGHT: u16 = 0x0002;
const KEY_BACKWARD: u16 = 0x0004;
const KEY_LEFT: u16 = 0x0008;
const KEY_TURN: u16 = KEY_RIGHT | KEY_LEFT;
const KEY_RUN: u16 = 0x0200;
/// The aim tilts: the up and down pad bits have a `Key` bit of their own too.
const KEY_TILT_UP: u16 = 0x0010;
const KEY_TILT_DOWN: u16 = 0x0020;
pub(crate) const KEY_FIRE: u16 = 0x0040;
const KEY_ACTION: u16 = 0x0080;
pub(crate) const KEY_AIM: u16 = 0x0100;
const KEY_SIDE_LEFT: u16 = 0x0400;
const KEY_SIDE_RIGHT: u16 = 0x0800;
pub(crate) const KEY_CONFIRM: u16 = 0x1000;
pub(crate) const KEY_CANCEL: u16 = 0x2000;
/// The PC's map key (the raw pad's `0x10`): `Game_loop` opens the map on its
/// `Key_trg`, and a stop leaves it out of the word.
pub const KEY_MAP: u16 = 0x4000;
/// What `Pad_set` leaves of the word while the input is stopped.
pub const KEYS_IN_A_STOP: u16 = KEY_SIDE_LEFT | KEY_SIDE_RIGHT | KEY_CONFIRM | KEY_CANCEL;

/// `routine[0]`: the pad's mode and the scripts' mode.
pub(crate) const MODE_MOVE: u8 = 1;
const MODE_DAMAGE: u8 = 2;
const MODE_DEAD: u8 = 3;
/// `Pl_dead`.
const MODE_DEAD_BODY: u8 = 7;
pub(crate) const MODE_SCENARIO: u8 = 4;
/// A script's routine 0x1A: `Aida_mv07`'s climb of the stairs.
const SCE_STAIRS: u8 = 0x1A;
/// `Pl_Em_damage` and `Pl_Em_die`: an enemy has hold of the player.
pub(crate) const MODE_HELD: u8 = 5;
pub(crate) const MODE_HELD_DIE: u8 = 6;
/// `_Spl`'s `Spl_Sp_Move`: a scene character's own scene, by its `Id`.
pub(crate) const MODE_SPECIAL: u8 = 8;
/// `Be_flg`'s 8, which keeps `Sca_ck_em` from running.
pub(crate) const BE_NO_SCA: u32 = 8;
/// `Be_flg`'s 4: `Oba_ck_hit` doesn't push this body out of the others (the
/// climb and the jump down).
pub(crate) const BE_NO_PUSH: u32 = 4;
/// `routine[1]` under [`MODE_MOVE`]: the `pl_br_*` and `pl_mv_*` tables.
const MOVE_IDLE: u8 = 0;
const MOVE_FORWARD: u8 = 1;
const MOVE_RUN: u8 = 2;
const MOVE_BACKWARD: u8 = 3;
const MOVE_ROTATE: u8 = 4;
const MOVE_AIM: u8 = 5;
/// `pl_mv06`, the crouching pick-up `Sce_Item` starts.
pub(crate) const MOVE_ITEM: u8 = 6;
pub(crate) const MOVE_STAIRS: u8 = 7;
pub(crate) const MOVE_CLIMB: u8 = 8;
const MOVE_JUMP_DOWN: u8 = 9;
/// `pl_mv_0a`: pushing a room object.
const MOVE_PUSH: u8 = 10;
/// `pl_mv_0b`, which raises `fg_status`'s `0x40` too ([`Work::holds_game`]).
const MOVE_0B: u8 = 11;
/// The port's optional quick turn, past the original's table.
const MOVE_QUICK_TURN: u8 = 0x40;
/// `Spl_Init`'s `Joint_move` late step.
const SPL_INIT_STEP: u16 = 0x100;
/// `Plc_stop`'s routine, which no table entry animates.
const STOPPED_ROUTINE: [u8; 4] = [MODE_SCENARIO, 0x14, 0, 0];
/// A frame word's top bit, which `get_null_pos` passes over.
const FRAME_SKIPPED: u32 = 0x8000;

/// A clip by health (`D_life_u`), `pl_mv_00`..`04`.
const IDLE_CLIPS: [u8; 3] = [2, 5, 8];
/// Chris (`Id` 0xB): `pl_mv_00`'s wait before his own idle, the weapons
/// (`Type & 0xFFF`) he plays it with, and its two clips of the weapon's bank.
const CHRIS_ID: u8 = 0xB;
const CHRIS_IDLE_WAIT: i16 = 300;
const CHRIS_IDLE_WEAPONS: [u16; 4] = [0x13, 1, 0, 8];
const CHRIS_IDLE_CLIPS: [u8; 2] = [0x11, 0x12];
/// `pl_mv06`'s crouch, a clip of the PLD's own.
const ITEM_CLIP: u8 = 6;
const WALK_CLIPS: [u8; 3] = [0, 3, 6];
const RUN_CLIPS: [u8; 3] = [1, 4, 7];
const BACK_CLIPS: [u8; 3] = [0, 9, 9];
const ROTATE_CLIPS: [u8; 3] = [0, 3, 6];
/// A turn per tick by health, `pl_br_01`..`04`.
const FORWARD_TURN: [u16; 3] = [0x28, 0x20, 0x10];
const RUN_TURN: [u16; 3] = [0x38, 0x30, 0x18];
const BACK_TURN: [u16; 3] = [0x28, 0x10, 0x10];
/// `pl_mv03`'s clip that walks back looking at an enemy (`D_life_u` 0 only),
/// how often it looks, and its `Lim_dir_ck`'s reach and half field of view.
const BACK_LOOK_CLIP: u8 = 1;
const BACK_LOOK_WAIT: u8 = 15;
const BACK_LOOK_REACH: u32 = 5000;
const BACK_LOOK_VIEW: u16 = 800;
/// The plain back walk takes over on a multiple of this frame.
const BACK_LOOK_FRAME_STEP: u8 = 7;
const ROTATE_TURN: [u16; 3] = [0x50, 0x30, 0x20];
/// A run only steers above this speed (`pl_br_02`).
const RUN_TURN_MIN_SPEED: i16 = 0x32;
/// What `pl_mv_02` takes off a run's speed unless badly hurt.
const RUN_SLOWDOWN: i16 = 0x11;
/// The health below which `D_life_u` rises.
const CAUTION_LIFE: i32 = 0x65;
const DANGER_LIFE: i32 = 0x15;
/// `J_seq`'s blend step, `Late_flg` in every player `Joint_move`.
const BLEND_STEP: u16 = 0x200;
/// A motion change's blend: `Hokan_flg` in the `0x70000` the routines write.
const FULL_BLEND: u8 = 7;
/// `Sce_flg`'s bits that pin a foot through a script's clip, and the part:
/// `FUN_004b2b00` composes parts 0, 1, 2, 3, 4 or 0, 1, 5, 6, 7.
const FEET: [(u16, usize); 2] = [(1, 4), (2, 7)];
/// The first of `pRoom`'s climbing clips, going up and down: a first step,
/// the step repeated, and the last.
const STAIRS_CLIPS: [u8; 2] = [0, 3];
const STAIRS_TURN: i32 = 0x50;
const STAIRS_TURN_CLOSE: i32 = 0x28;
/// The walk off the stairs lasts until this frame.
const STAIRS_WALK_OFF_FRAME: u8 = 9;
const STAIRS_FIRST_BLEND: u8 = 3;
const STAIRS_FIRST_STEP: u16 = 0x400;
/// How far the shadow leads the body on the stairs, and how fast it gets
/// there and comes back.
const STAIRS_KAGE_LEAD: i16 = 200;
const STAIRS_KAGE_STEP: i16 = 0x14;
const STAIRS_KAGE_BACK: i16 = 0x32;
/// `Oma_pl_updown_ck`'s reach to a box to climb and to a drop, by `Id + 4`
/// (`0x533370`, `0x533398`).
const CLIMB_REACH: [i32; 20] = [
    884, 1251, 581, 971, 800, 800, 800, 800, 800, 800, 800, 800, 800, 800, 800, 800, 800, 800, 800,
    600,
];
const DROP_REACH: [i32; 20] = [
    884, 653, 854, 581, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000,
    1000, 1000, 1000, 600,
];
/// `Routine_2`'s bit for a jump down, in `pl_mv_08`'s turn to the edge.
const CLIMB_IS_DROP: u8 = 2;
/// The room bank's clips: the climb, the jump down and its fall and landing.
const CLIMB_CLIP: u8 = 6;
/// `pl_mv_0a`'s clips of the player's own: the brace, played forward to
/// start and backward to end, and the push.
const PUSH_BRACE_CLIP: u8 = 7;
const PUSH_CLIP: u8 = 8;
/// The room bank's sounds 4, the push's step, and 0, its end
/// (`Snd_se_on(0x2040001)`, `Snd_se_on(0x2000001)`).
const PUSH_SOUND: u32 = 0x204_0001;
const PUSH_END_SOUND: u32 = 0x200_0001;
const JUMP_CLIP: u8 = 7;
const JUMP_FALL_CLIP: u8 = 8;
const LAND_CLIP: u8 = 9;
/// `pl_mv_09`'s `Timer3` once the fall is in water: five splashes, and the
/// top bit keeps it from starting again.
const JUMP_SPLASH: u8 = 0x85;
/// The small character (id 0xF) has its own timing, on the same clips.
const SMALL_ID: u8 = 0xF;
/// `pl_mv05_w1`'s clips: raising; holding, then firing, at each tilt.
const AIM_RAISE_CLIP: u8 = 9;
const AIM_HOLD_CLIPS: [u8; 3] = [0x0F, 0x0B, 0x0D];
const AIM_FIRE_CLIPS: [u8; 3] = [0x0E, 0x0A, 0x0C];
const AIM_RELOAD_CLIP: u8 = 0x10;
/// `Status_flg`'s tilt.
const TILT_DOWN: u16 = 0x2000;
const TILT_LEVEL: u16 = 0x4000;
const TILT_UP: u16 = 0x8000;
/// `Cdir_y` per tick in each part of the stance.
const AIM_RAISE_TURN: u16 = 0x20;
/// The turn to another target (`pl_mv05_w1_t5`) a tick, and `Timer3`'s ticks.
const AIM_SWITCH_TURN: i32 = 0xD8;
const AIM_SWITCH_TICKS: u8 = 12;
const AIM_HOLD_TURN: u16 = 0x40;
const AIM_FIRE_TURN: u16 = 8;
/// The handguns' row of the table at `0x53A305`: the frame from which the
/// raise can tilt, and from which a released shot is cut short.
const AIM_LOWER_BLEND: u8 = 0x0F;
/// The parts from the root to the foot the handguns' stance plants.
pub(crate) const AIM_FOOT_CHAIN: [usize; 5] = [0, 1, 5, 6, 7];
/// `Foot_set_pl`'s other leg, for the shotgun's stance.
const AIM_OTHER_FOOT_CHAIN: [usize; 5] = [0, 1, 2, 3, 4];
const AIM_LOWER_STEP: u16 = 0x100;
/// The knife's id, and `pl_mv05_w0_t2`'s parts: the root, then the arm down
/// to the hand that holds it.
const KNIFE: u8 = 1;
const KNIFE_CHAIN: [usize; 4] = [0, 9, 10, 11];
/// The frame past which a slash with the aim let go stops.
const KNIFE_RELEASE_FRAME: u8 = 0x14;
/// The frames between which the blade finds a wall, and the bounce's clip,
/// blend and step (`pl_mv05_w0_t6`).
const KNIFE_WALL_FRAMES: std::ops::RangeInclusive<u8> = 7..=12;
const KNIFE_BOUNCE_CLIP: u8 = 0x10;
const KNIFE_BOUNCE_BLEND: u8 = 3;
const KNIFE_BOUNCE_STEP: u16 = 0x400;
/// The frames between which the blade finds a body, its height over the hand,
/// its box (`FUN_004d7e30`'s, ahead of the hand) and its argument: row 1 of
/// the body's `Wp_dmg_tbl`, for the first body, in bands by the height.
const KNIFE_HIT_FRAMES: std::ops::RangeInclusive<u8> = 7..=11;
const KNIFE_HIT_RISE: i32 = 200;
const KNIFE_HIT_BOX: [i16; 4] = [-200, 0, 250, 125];
const KNIFE_HIT: u32 = 0x20001;
/// The hit's sound, and the ticks of blood (kind 0, by the body's floor) off
/// the hand and where on it.
const SOUND_KNIFE_HIT: u32 = 0x106_0001;
const KNIFE_BLOOD_TICKS: u8 = 2;
const KNIFE_BLOOD: u32 = 0x79C0;
const KNIFE_BLOOD_AT: [i32; 3] = [200, 200, 0];
/// `Be_flg`'s bits that pick the blood's row.
const BE_BLOOD_ROW: u32 = 0xC0_0000;
/// The splash of the blade in water, once a slash.
const SOUND_KNIFE_WATER: u32 = 0x107_0001;
/// `Sca_ck_hit`'s radius and mask for the blade's tip.
const KNIFE_WALL_RADIUS: i32 = 10;
const KNIFE_WALL_MASK: u16 = 0x2080;
/// The weapon bank's slot the bounce plays (`Snd_se_on(0x1000001)`).
const SOUND_KNIFE_WALL: u16 = 0;
/// `Em_ck`'s reach for the knife's raise, and in the rooms with a wider one
/// (`scd_var_stage` 3 room 0xA and `scd_var_stage` 6 room 4).
const KNIFE_REACH: u32 = 5000;
const KNIFE_WIDE_REACH: u32 = 30000;
const KNIFE_WIDE_ROOMS: [u16; 2] = [0x40A, 0x704];

/// The knife's reach in the room `origin`.
fn knife_reach(origin: crate::state::RoomId) -> u32 {
    if KNIFE_WIDE_ROOMS.contains(&origin.re2_room_code()) {
        KNIFE_WIDE_REACH
    } else {
        KNIFE_REACH
    }
}

/// The weapon bank's slot of an empty gun's click (`Snd_se_on(0x1010001)`).
const SOUND_EMPTY: u16 = 1;
/// The frame flag `pl_mv05_w1_t4` plays a sound of the weapon bank on; the
/// slot is the frame's [`FRAME_SOUND_SLOT`] bits.
const FRAME_SOUND: u32 = 0x10_0000;
const FRAME_SOUND_SLOT: u32 = 0xf_0000;
/// The frame flag `pl_mv05_w1_t4` fills the magazine on.
const FRAME_RELOAD: u32 = 0x40_0000;
/// `pNow_seq`: the hand lets the magazine go.
const FRAME_MAGAZINE: u32 = 0x20_0000;
/// The blend step of `Pl_damage`'s `Joint_move`s.
const DAMAGE_BLEND_STEP: u16 = 0x400;
/// The blend `Pl_damage` starts its clips with (`0x30000` in `Move_no`'s word).
const DAMAGE_BLEND: u8 = 3;
/// `Pl_damage`'s clips, all in the character's own bank.
const DAMAGE_CLIP: u8 = 5;
const STAGGER_CLIPS: [u8; 2] = [3, 4];
const FALL_CLIP: u8 = 2;
/// How long `Pl_dead` grows the shadow.
const DEAD_POOL_TICKS: u16 = 0x3C;
/// How much it grows each half on a tick.
const DEAD_POOL_GROWTH: i32 = 8;
/// How far `Pl_damage` knocks the player in a stagger.
const STAGGER_SPEED: i16 = 200;
/// `Damage_cnt`'s top bit: the player can't be damaged. The rest counts down.
const DAMAGE_LOCK: u8 = 0x80;
/// `Status_flg`'s bit: damage just ended, so the next area hit is forgiven.
const STATUS_RECOVERED: u16 = 2;
/// The frames of G3's killing clip that bleed at the neck
/// ([`Mover::em33_killed`]).
const FRAME_BITTEN: u32 = 0x10000;
/// The EDD frame bits: a footfall, and that it's the second kind of floor.
pub const FRAME_FOOTSTEP: u32 = 0x4000;
/// A walking step's noise in `0x989EEE`, which listening enemies hear.
const NOISE_STEP: u8 = 2;
/// A running step's noise: the run, the stairs and the climb.
const NOISE_RUN: u8 = 4;
pub const FRAME_FOOTSTEP_ALT: u32 = 0x2000;
/// The bit of the clip G4's bite throws the player with: a footfall.
const FRAME_THROWN_STEP: u32 = 0x10000;

/// The scripted walks' constant speeds by character id (`Spl_sce04`..`08`).
const SCE_WALK_SPEED: [i16; 16] = [
    0x4B, 0x46, 0x4B, 0x46, 0x4B, 0x46, 0x4B, 0x46, 0x4B, 0x46, 0x4B, 0x4B, 0x4B, 0x4B, 0x46, 0x32,
];
const SCE_RUN_SPEED: [i16; 16] = [
    0xC8, 0xD2, 0xC8, 0xD2, 0xC8, 0xD2, 0xC8, 0xD2, 0xC8, 0xD2, 0xC8, 0xC8, 0xC8, 0xC8, 0xDC, 0x78,
];
const SCE_BACK_SPEED: [i16; 16] = [
    0x46, 0x41, 0x46, 0x41, 0x46, 0x41, 0x46, 0x41, 0x46, 0x41, 0x46, 0x46, 0x46, 0x46, 0x37, 0x23,
];
const SCE_BACK_RUN_SPEED: [i16; 16] = [
    0x28, 0x2D, 0x28, 0x2D, 0x28, 0x2D, 0x28, 0x2D, 0x28, 0x2D, 0x28, 0x28, 0x28, 0x28, 0x2D, 0x1E,
];
/// `Plc_dest`'s turn rates for the walks, by routine, for the players' ids
/// (`0x53B2D8` on): the walks' are the same for all, and Sherry's (0xF) runs
/// and rotations turn slower.
const DEST_WALK_TURN: [i16; 16] = [0x30; 16];
const DEST_RUN_TURN: [i16; 16] = [
    0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x40,
];
const DEST_BACK_TURN: [i16; 16] = [0x30; 16];
const DEST_BACK_RUN_TURN: [i16; 16] = [
    0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x28,
];
const DEST_ROTATE_TURN: [i16; 16] = [
    0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x58, 0x50,
];
// The same tables' other half, for the characters from id 0x40 up.
/// `Spl_sce04`, `12`.
const SPL_WALK_SPEED: [i16; 32] = [
    0x14, 0x46, 0x14, 0x46, 0x3C, 0x32, 0x3C, 0x41, 0x3C, 0x41, 0x1E, 0x00, 0x00, 0x00, 0x00, 0x32,
    0x4B, 0x46, 0x4B, 0x46, 0x4B, 0x46, 0x4B, 0x46, 0x4B, 0x46, 0x4B, 0x4B, 0x4B, 0x4B, 0x46, 0x32,
];
/// `Spl_sce05`.
const SPL_RUN_SPEED: [i16; 32] = [
    0x1E, 0xDC, 0x1E, 0xDC, 0xBE, 0x78, 0xBE, 0xAA, 0xA0, 0xAA, 0x1E, 0x00, 0x00, 0x00, 0x00, 0x78,
    0xC8, 0xD2, 0xC8, 0xD2, 0xC8, 0xD2, 0xC8, 0xD2, 0xC8, 0xD2, 0xC8, 0xC8, 0xC8, 0xC8, 0xDC, 0x78,
];
/// `Spl_sce07`.
const SPL_BACK_SPEED: [i16; 32] = [
    0x19, 0x37, 0x19, 0x37, 0x37, 0x23, 0x37, 0x37, 0x37, 0x37, 0x19, 0x00, 0x00, 0x00, 0x00, 0x23,
    0x46, 0x41, 0x46, 0x41, 0x46, 0x41, 0x46, 0x41, 0x46, 0x41, 0x46, 0x46, 0x46, 0x46, 0x37, 0x23,
];
/// `Spl_sce08`.
const SPL_BACK_RUN_SPEED: [i16; 32] = [
    0x0A, 0x2D, 0x0A, 0x2D, 0x28, 0x1E, 0x28, 0x28, 0x28, 0x28, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x1E,
    0x28, 0x2D, 0x28, 0x2D, 0x28, 0x2D, 0x28, 0x2D, 0x28, 0x2D, 0x28, 0x28, 0x28, 0x28, 0x2D, 0x1E,
];
/// `Plc_dest`'s routines 4 and 0x12.
const SPL_DEST_WALK_TURN: [i16; 32] = [
    0x10, 0x30, 0x10, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x10, 0x00, 0x00, 0x00, 0x00, 0x30,
    0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30,
];
/// `Plc_dest`'s routine 5.
const SPL_DEST_RUN_TURN: [i16; 32] = [
    0x1E, 0x48, 0x1E, 0x48, 0x48, 0x40, 0x48, 0x48, 0x3C, 0x48, 0x1E, 0x00, 0x00, 0x00, 0x00, 0x40,
    0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x48, 0x40,
];
/// `Plc_dest`'s routine 7.
const SPL_DEST_BACK_TURN: [i16; 32] = [
    0x10, 0x30, 0x10, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x10, 0x00, 0x00, 0x00, 0x00, 0x30,
    0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30,
];
/// `Plc_dest`'s routine 8.
const SPL_DEST_BACK_RUN_TURN: [i16; 32] = [
    0x08, 0x30, 0x08, 0x30, 0x30, 0x28, 0x30, 0x28, 0x28, 0x28, 0x08, 0x00, 0x00, 0x00, 0x00, 0x28,
    0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x28,
];
/// `Plc_dest`'s routine 9.
const SPL_DEST_ROTATE_TURN: [i16; 32] = [
    0x20, 0x58, 0x20, 0x58, 0x58, 0x50, 0x58, 0x58, 0x58, 0x58, 0x20, 0x00, 0x00, 0x00, 0x00, 0x50,
    0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x58, 0x50,
];
/// How close to a destination counts as being there (`Spl_sce_mv02`).
const ARRIVE_DISTANCE: i32 = 100;
/// How close the facing must be before a walk starts (`Spl_sce_mv01`).
const FACING_TOLERANCE: i32 = 0x15E;
/// How close the facing must be for `Spl_sce15`'s turn to end.
const TURN_TOLERANCE: i32 = 0x80;

/// The animation bank a motion plays from: `pKan_t_ptr` and `pSub0_kan_t_ptr`.
/// A PLD's own clips, the held weapon's, or the room's.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Bank {
    Pld,
    #[default]
    Weapon,
    Room,
    /// `pSub1_kan_t_ptr`, which an enemy's grab points at its own model's.
    Held,
}

/// `J_seq2`'s part matrices for a step to `target`, with `Hokan` as it is
/// before the step: `RotMatrix` of the frame's angles, then with no blend left
/// `NormalMatrix_2`, and in a blend `HMatrix` from the last matrices,
/// `0xfff - late * Hokan` of the new, then `NormalMatrix_0`. Nothing for a
/// body that plays its clips through `J_seq`.
fn jseq2_step(work: &mut Work, target: Option<&crate::model::Keyframe>, late: u16) {
    let kept = i32::from(late).wrapping_mul(i32::from(work.hokan));
    let blend = work.hokan != 0;
    let (Some(parts), Some(target)) = (work.jseq2.as_mut(), target) else {
        return;
    };
    let fresh = parts.is_empty();
    parts.resize(target.rotations.len(), [[0; 3]; 3]);
    for (part, rotation) in parts.iter_mut().zip(&target.rotations) {
        // `PartsWork_link` leaves a new body's parts at rest.
        let last = if fresh { rot_matrix([0; 3]) } else { *part };
        *part = jseq2_matrix(last, *rotation, blend.then_some(kept));
    }
}

/// One part's `J_seq2` matrix from `last`: `RotMatrix(rotation)` made unit
/// (`NormalMatrix_2`) with no blend, or with `kept` (`late * Hokan`) left
/// of `last` (`HMatrix`, each term `>> 12` apart) made unit (`NormalMatrix_0`).
pub(crate) fn jseq2_matrix(
    last: [[i16; 3]; 3],
    rotation: [i16; 3],
    kept: Option<i32>,
) -> [[i16; 3]; 3] {
    let new = rot_matrix(rotation);
    let Some(kept) = kept else {
        return normal_matrix(&new, 2);
    };
    blend_matrix(&last, &new, 0xfff_i32.wrapping_sub(kept))
}

/// `NormalMatrix_0` (`0x450BC0`, rows 0 and 1) and `NormalMatrix_2`
/// (`0x450BF0`, rows 0 and 2): `NormalMatrix` (`0x450B00`) makes each row a
/// unit vector on its own: scaled by 1/4096, `1 / sqrt` of its squares' sum
/// (1e-9 for a zero length), times 4096 and that, truncated. The third row is
/// left as it is.
pub(crate) fn normal_matrix(m: &[[i16; 3]; 3], second: usize) -> [[i16; 3]; 3] {
    let mut out = *m;
    for index in [0, second] {
        let row = &mut out[index];
        let [x, y, z] = row.map(|v| f64::from(v) * (1.0 / 4096.0));
        let mut length = (z * z + y * y + x * x).sqrt();
        if length == 0.0 {
            length = 1e-9;
        }
        let inverse = 1.0 / length;
        *row = [x, y, z].map(|v| (v * 4096.0 * inverse) as i32 as i16);
    }
    out
}

/// The player's part of `PLAYER_WORK`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Work {
    /// `Routine_0`..`3`.
    pub routine: [u8; 4],
    /// `Floor` (`+0x106`), the floor `Sca_ck_em` checks against. Only the
    /// stairs, slopes, climbs and drops change it, so a script that moves the
    /// player to another height leaves it behind.
    pub floor: u8,
    /// The joints hold a pose of play ([`seed_pose`]); a door keeps it.
    pub posed: bool,
    /// The room was started, not entered by a door: by the title (a new
    /// game, a load, a demo, an extra) or on its own (a driver's
    /// `new_game({ room })`, a jump). Its first live tick runs `Player_move`
    /// from `Pl_init`'s routines after the scripts, as `Game_loop`'s does,
    /// where a door's settling tick keeps the spawn's frame. Taken by that
    /// tick.
    pub first_move: bool,
    /// `fg_status`'s `0x40`. The aim (`pl_mv_05`), a hit (`Pl_damage`), the
    /// death (`Pl_die`), `pl_mv_0b` and an enemy's hold (`Pl_Em_damage`,
    /// `Pl_Em_die`) raise it and leave it to the next routine's case 0, so it
    /// outlasts each by a tick. The pick-up (`pl_mv_06`), the stairs
    /// (`pl_mv_07`) and the climb (`pl_mv_08`) raise it on their first tick and
    /// drop it themselves on their last; the climb that hands over to the jump
    /// down (`pl_mv_09`) leaves that to it. While it is up START doesn't open
    /// the status screen (`Game_loop`, `0x4C02C7`).
    pub holds_game: bool,
    /// `Water` (`+0x10c`): the level of the water the player stands in, or 0.
    /// `Sce_at` clears it each tick after `Player_move` and a water area
    /// (`Sce_Water`, `aot_set` kind 7) sets it again, so a footfall reads the
    /// previous tick's.
    pub water: i16,
    /// `At_sce_no` (`+0xB`, script member 9): the last area `Sce_at_check`
    /// found the player in, `0xFF` once `Sce_work_clr_at` has cleared it.
    pub at_sce: u8,
    /// `Super_matrix`, the surface a body walks on when it isn't the floor.
    pub super_matrix: Option<[[i16; 3]; 3]>,
    /// `pSuper` on a part of the player's (`Workm`, `Em_29` on the player):
    /// the body's `Pos` and `Cdir` are then local to that part. With
    /// `Be_flg`'s `0x3000000`, the draw's `Joint_trans2` writes the place in
    /// the world into `Pos` (`M.t` is `Pos`), and keeps the local one here.
    pub super_part: Option<u8>,
    pub super_local: Option<[i32; 3]>,
    /// `Cdir_x` and `Cdir_z`, which the giant spider on a wall or the
    /// ceiling turns its body by, and a scene's `member_set` the player's.
    pub(crate) tilt: [i16; 2],
    pub move_no: u8,
    pub move_cnt: u8,
    pub hokan: u8,
    pub bank: Bank,
    pub d_life_u: u8,
    pub spd: [i16; 3],
    pub(crate) spd_base: [i16; 3],
    /// `Poison_timer` (`+0x214`): `Oma_Spl_updown_ck` keeps the facing
    /// there for a scene's climb (`Aida_mv08`).
    pub(crate) climb_dir: u16,
    /// `Sca_info`'s 1: whether `Sca_ck_em` pushed the player out of a wall
    /// on the last tick, which `pl_dm02`'s slide reads.
    pub sca_hit: bool,
    /// `Timer1` and `Timer2`: the climb's steps left and whether it goes down.
    timer1: i16,
    timer2: u8,
    /// `pl_mv03`'s `+0x16A` and `+0x16B`: whether the back walk plays its clip
    /// that looks at an enemy, and the ticks until it looks again.
    back_look: bool,
    back_wait: u8,
    /// `pl_mv06` reached sub 2 this tick: the get-item window opens
    /// (`0x4DB035`). The game takes it.
    pub item_window: bool,
    /// The flags of `pNow_seq`, the frame `Joint_move` played last.
    now_seq: u32,
    /// `Type`: the weapon, and the bit that stops the player being moved.
    pub kind: u16,
    /// `Sce_flg`: a script's motion options.
    pub sce_flg: u16,
    pub sce_flg_no: u8,
    /// `Sce_free0` and `Sce_free1`: a turn rate, or a turn at the motion's end.
    pub sce_free: [i16; 4],
    /// `Dest_x` and `Dest_z`.
    pub dest: [i16; 2],
    /// `Plc_stop`'s saved routine.
    stopped: [u8; 4],
    /// Part 0's `Workm`, as the last tick left it, for what an enemy has handed over.
    pub(crate) root: Option<Matrix>,
    /// Every part's `Workm`, as the last tick left it, at the same point as
    /// `root`: where a cockroach (`Em_29`) aims at an attach point.
    pub(crate) parts: Vec<Option<Matrix>>,
    /// Where the body stood when `parts` were composed, so they can follow
    /// what moves it before the draw ([`move_parts`]).
    pub(crate) parts_at: Option<[i32; 3]>,
    /// The body's angle and `tilt` that `parts` were composed on, and the pose
    /// they are of, for a body another work turns after its own move.
    parts_angle: u16,
    parts_tilt: [i16; 2],
    /// [`Self::hidden_parts`] as the last draw had them.
    parts_hidden: u32,
    pub(crate) parts_pose: PoseTree,
    /// `parts` as the last frame's `Joint_trans2` left them, before this
    /// tick's move: what another work reads at its `pSin_parts_ptr`.
    pub(crate) drawn_parts: Vec<Option<Matrix>>,
    /// The turn of `M` (`+0x24`) as the last draw's `Joint_trans2` left it
    /// (`RotMatrix` of `Cdir`): a room load and a door's new facing leave it
    /// until the next draw.
    pub(crate) drawn_turn: Option<[[i16; 3]; 3]>,
    /// A scene character's `Spl_mv51` ran `Kami_rot05` this pass, which
    /// composes the player's part 8 ([`kami_rot05_neck`]).
    pub kami_rot05: bool,
    /// The hair that swings behind the body's moves (`Kami_rot05`).
    pub hair: crate::hair2::Strands,
    /// `Cdir_y` of part 0 and part 8 as the last draw found them, part 8's
    /// with the neck's turn: what the hair turns with.
    pub(crate) hair_yaws: [i16; 2],
    /// `Spl_sp44_00`'s weight of part 0 and its twin (their `pSa_dat_head`'s
    /// word 3, or `Spl_sp40_00`'s word 4).
    pub(crate) sp_weight: i16,
    /// `Spl_sp44_00`'s `Timer3` (`+0x16b`): part 0 has swollen to 0x1000.
    pub(crate) sp_timer3: u8,
    /// `Kage_ofs`: how far along the body `Game_loop` probes the shadow's ground.
    kage_ofs: i16,
    /// The point `pl_mv_07` aims `pKage_work->pPos` at in place of part 0.
    kage_pos: Option<[i32; 3]>,
    /// Part 0's `Workm.t` as the last draw left it, or 0 before any
    /// (`Init_Parts_work`): the shadow's `pPos` where `Game_loop` finds
    /// [`Self::ground`], ahead of `Joint_trans2`.
    pub(crate) kage_at: [i32; 3],
    /// Where the draw on screen lit the body from, `None` before any:
    /// `Joint_trans2` calls `Set_light` on part 0's `Workm.t` before it
    /// composes the part, so it is the draw before's.
    pub(crate) lit_at: Option<[i32; 3]>,
    /// `Ground` (`+0x1C2`): the height `Game_loop`'s last draw of the work
    /// found under its shadow's `pPos`. Its routines read it on the next tick,
    /// and `MulKage` puts the shadow on it.
    pub ground: i16,
    /// `Damage_cnt`, and `Status_flg`, for `Pl_damage`, `Sce_Damage` and the
    /// enemies: its top bit is also an enemy having hold of them.
    pub(crate) damage_cnt: u8,
    pub(crate) status_flg: u16,
    /// `FUN_004f6800`'s blood this tick, whose `Rnd` the caller holds: whether
    /// it's the spray.
    pub(crate) sce_blood: Option<bool>,
    /// The part `Mag_set` drops.
    pub(crate) magazine: Option<Magazine>,
    /// The held weapon's barrel, where it has one by itself.
    pub(crate) barrel: Option<crate::barrel2::Barrel>,
    /// The bowgun's bolts, while it's held (`Plw_init_tbl` sets them up).
    pub quiver: Option<crate::bow2::Quiver>,
    /// A round was spent this tick (`Tama_decrease_i`), for the inventory.
    pub fired: bool,
    /// The rounds a burst's `Tama_decrease_i` took this tick, besides
    /// [`Work::fired`]'s.
    pub spent: u8,
    /// The bits of `fg_status` the routines raised this tick, which the
    /// caller ORs into the status bank.
    pub status_raise: u32,
    /// The bits of `fg_status` the routines dropped this tick, whoever had
    /// raised them, which the caller clears in the status bank first:
    /// `pl_mv_00` to `pl_mv_04` drop `0x40` in their case 0 (their `0x80`
    /// is [`crate::scd2::host::Re2State::view_held`]).
    pub status_drop: u32,
    /// `WORD_00691f8c`: the burst weapons' calls of `Tama_decrease_i` since
    /// one last took rounds. Only the new game clears it.
    pub tama_count: i16,
    /// `Sce_free2` and `Sce_free3`: the body the spark shot's last shot
    /// found, by slot, which its strike (`Esp_0E`, `0x98a0c8`) hits.
    pub spark_target: Option<usize>,
    /// `fg_status`'s `0x80` was dropped this tick after `pl_mv_05` raised
    /// it, so the cut is free to change: by the spark shot's strike, by each
    /// tick of the custom magnum's and the custom shotgun's shot, and by an
    /// area that clears the bit (room 704's).
    pub view_released: bool,
    /// `Attw_seq_no` and `Attw_timer`: where a burst is in its
    /// [`Weapon::burst_sequence`].
    attw: (u8, u8),
    /// The magazine was filled this tick (`Tama_reload`), for the inventory.
    pub reloaded: bool,
    /// The head's `Rot_neck` state.
    pub neck: Neck,
    /// The parts whose `Be_flg` `parts_set` cleared, by bit: they aren't drawn.
    pub hidden_parts: u32,
    /// The parts whose `Be_flg` has `0x4000`, by bit: `ko_joint_trans2` still
    /// composes their `Workm` and their children's, and sends none of their
    /// polygons. G2's body above the cable car is so, but for its arm.
    pub unseen_parts: u32,
    /// The player's part whose `pSuper` is another work's part: the head in
    /// G4's claw ([`hang_part`]).
    pub(crate) hung: Option<crate::zombie2::Hung>,
    /// The parts whose `Attribute` has 2, by bit: `MarniSortEmdGallery` adds
    /// their polygons to the frame (`0x200000`), so a black one doesn't show.
    pub added_parts: u32,
    /// The parts whose `Be_flg` has `0x8000`, by bit: each draws by whether
    /// its own place is in the cut's view, not the body's. A dead zombie's
    /// legs and head, the legs of one torn in two, the head and arm that come
    /// off one, every part of a dead licker, of the alligator and of an ivy, a
    /// vine's ends and Irons's arm as he dies are so, and what a script's
    /// `parts_set` gives the bit.
    pub own_view_parts: u32,
    /// The parts whose `Be_flg` has `0x1000`, by bit: `ko_joint_trans2` has the
    /// room's lights reach each from its own place, not the body's first
    /// part's. Those `Parts_down` has are so too ([`crate::zombie2::Zombie::flung`]).
    pub own_light_parts: u32,
    /// `Init_Parts_work` (`0x4C1500`) set the parts of a dead work taken
    /// back, where `PartsWork_link` links a new one's: the root's `Old_z` is
    /// its own z, not its height.
    pub parts_restarted: bool,
    /// `Set_enemy_work` made this body, whose parts stand at rest until its
    /// first `J_seq`: it can be drawn before it has run.
    pub spawned: bool,
    /// How far `Pl_dead` has grown the shadow's `Half_x` and `Half_z`, once
    /// it is the red of a pool of blood.
    pub pool: Option<i32>,
    /// What a script has turned those parts by before that `J_seq`.
    pub rest_turns: Vec<(usize, [i16; 3])>,
    /// `+0x150`, `Root_ck`'s turn, for a scene character in an enemy slot:
    /// `Sce_em_set` seeds it with the slot, and `Spl_Root_ck_sys` counts it
    /// down every tick, 7 again after 0. A script that makes the work a
    /// zombie's (room 202's Marvin) hands it on. The partner's is
    /// [`crate::partner2::Partner::root_cnt`]; a zombie's its own.
    pub root_turn: u8,
    /// Each part's `Poly_rgb`, `0x00BBGGRR`: the colour its polygons are
    /// lit by, `0x80` a channel at full light. `PartsWork_link` (0x4C12B0)
    /// starts every part at `0x808080`; `parts_set` cases 0 and 1 write it.
    pub part_rgb: [u32; 32],
    /// The byte at `0x689BDC`: how far the poison has TO-FU blue
    /// ([`tofu_colour`]), up to 0x40. `Player_set` clears it.
    pub tofu_poison: u8,
    /// Parts placed under their parent other than the skeleton says: the
    /// `Pos` that `Sa_parts_allmv` blends for a morphing part's children.
    pub joint_offsets: Vec<(u8, [i16; 3])>,
    /// The weights `Sa_parts_allmv` last blended each morphing part's own
    /// vertices by. They stay in the part's mesh until the next blend.
    pub morphs: Vec<(u8, Vec<i16>)>,
    /// The parts that draw another of the model's meshes, and which: what a
    /// script gave their `pTmd` and `pPacket`.
    pub meshes: Vec<(u8, u8)>,
    /// The polygons whose texture a script has moved (`Texture_Move_GTx`).
    pub texture_shifts: Vec<crate::model::TextureShift>,
    /// The model's mesh with those shapes, meshes and textures, once it has
    /// been drawn.
    pub(crate) morphed: std::sync::OnceLock<std::sync::Arc<crate::model::Tmd>>,
    /// `Parts0_pos_y`: the scale of the first part's height, `0x1000` being 1.
    pub(crate) parts0_y: i32,
    /// The first part's `Pos_y` as a routine wrote it over the pose, until the
    /// next `J_seq` writes it again: `Spl_in4b`'s 0.
    pub part0_y: Option<i16>,
    /// How far a hit has the body leaning: the extra turn `Em10Dm00` gives the
    /// first part about z, and takes from the second. `FUN_00457e60`'s first
    /// tick leans by the vector its `Esp_call` left (`vy` 300), and `Em10Dm02`
    /// by all three angles (`Super_vector`). It is in the two parts' `M`, so
    /// it stays until `J_seq` writes them again: a tick that plays no frame
    /// (the first of a death) draws the body as it leant.
    pub lean: [i16; 3],
    /// `J_seq2`'s part matrices (the licker's `Joint_move2`), when the body
    /// plays its clips that way: each part's `M` is the last one eased toward
    /// the frame's `RotMatrix` and made unit again, not the matrix of eased
    /// angles. `None` for a body that plays them through `J_seq`.
    pub jseq2: Option<Vec<[[i16; 3]; 3]>>,
    /// The parts with `Be_flg`'s 0x200, whose `M` `J_seq` leaves as it was:
    /// each keeps the turn it had when the flag was raised, whatever clip
    /// plays. `J_seq2` doesn't read the flag.
    pub(crate) held_turns: Vec<(u8, [[i16; 3]; 3])>,
    /// `pEnemy_ptr`: the enemy slot the aim turns to, or that has taken hold
    /// since. `None` is the player's own work.
    pub aim_target: Option<usize>,
    /// `Timer3` of the raise: it has been aimed again already.
    aimed_again: bool,
    /// `Timer3` of the turn to another target: the ticks it has left.
    switch_ticks: u8,
    /// Where that target last stood: the turn goes on to a body that has gone,
    /// whose work still holds its place.
    switch_at: [i32; 3],
    /// `Key_trg`, as this tick's `Pad_set` left it ([`Tick::key_trg`]).
    key_trg: u16,
    /// `fg_status`'s `0x200000`: a `pl_br_*` saw the action key go down with
    /// no stairs or climb to take it, so this tick's `Sce_at` checks the
    /// action areas (`Sce_at_check(pPl, 1, 0x10)`). `Psx_main` clears it at
    /// the frame's end.
    pub check: bool,
    /// `Be_flg`'s bits that `Oba_ck_hit` reads.
    pub be_flg: u32,
    /// `DAT_0098a0a4`: the slot of the enemy that has hold of the player.
    pub held_by: Option<usize>,
    /// `fg_system`'s `0x100` when no hold of `MODE_HELD_DIE` set it: a bite that
    /// killed outright.
    pub held_kill: bool,
    /// A dog's bite took the last life, but `fg_system`'s `0x4000000`, which
    /// starts `Die`, waits until the dog has the player down.
    pub die_held_back: bool,
    /// `fg_system`'s `0x4000000`: a `Pl_life_down` that killed, or an enemy's
    /// write of the life as -1, asks for `Die`, which `Game_loop` starts and
    /// clears. A life that fell below zero any other way (a held death's
    /// `Routine_1` writing -1 over a life that was above zero) doesn't.
    pub die_start: bool,
    /// An effect's `Pl_life_down` that killed: `Esp_move` runs after
    /// `Game_loop` has looked at `0x4000000`, so it asks for `Die` from the
    /// next pass, whose `Esp_move` moves this into [`Self::die_start`]
    /// first. The bit is up from the kill all the same.
    pub die_after_effects: bool,
    /// The angle an enemy turned the player to this tick.
    pub turn_to: Option<u16>,
    /// Where an enemy's `Approach` moved the player this tick, `x` and `z`.
    pub move_to: Option<[i32; 2]>,
    /// The height an enemy's move put the player at this tick.
    pub lift_to: Option<i32>,
    /// `Key`'s bits the enemies' moves raised and dropped this tick, which
    /// `Player_move` reads after them (`Em_2B`'s end holds the aim and the
    /// fire down, and takes the fire that started it).
    pub key_or: u16,
    pub key_clear: u16,
    /// `+0x164`, which `Null_pos_set` adds a clip's movement to.
    pub base: [i16; 3],
    /// `Timer0`, `Timer1` and `Timer2`. Each routine counts in the first for
    /// itself and leaves it for the next: a bite's blood reads it. The other
    /// two are the held states' alone here: the stairs, whose words they are
    /// too in the original, keep their own.
    pub timers: [u16; 3],
    /// `At_em_flg` (`+0xE`): the bodies `Oba_ck_em2` found the player
    /// touching, a bit each (`at_em_bit`).
    pub at_em_flg: u16,
    /// `Atd[0]`, as the last `Oba_ck_em2` left it: the box the bodies push
    /// against, which does not follow a hit that moves the player afterwards.
    pub atd: Option<crate::zombie2::Atd>,
    /// `Oba_ck_em2` ran this tick, from the player's move.
    pub(crate) oba_ran: bool,
    /// Where the player stood before `Player_move` this tick, for `Old_x2`,
    /// `Old_y2` and `Old_z2`.
    pub old: Option<[i32; 3]>,
    /// A character's `Old_x2`, `Old_y2` and `Old_z2`: its `Atd[0]` box as
    /// `Game_loop`'s draw left it last tick, which `Om_move` reads.
    pub old_box: Option<[i32; 3]>,
    /// `pOn_om` (`+0x1E4`): the room object the player stands on, or is
    /// climbing onto. `Set_room` clears it.
    pub on_object: Option<u8>,
    /// `+0x154`'s `0x1000`: `Pl_life_down` has already let the player live once.
    pub near_death: bool,
    /// `poison_status`: an ivy's spit poisoned the player. The life level
    /// and [`poison_tick`] read it; the screen's tint isn't ported.
    pub poisoned: bool,
    /// `poison_timer`: the ticks to the next life poison takes.
    pub poison_timer: u8,
    /// `Snd_se_on`s of the held states, for the caller.
    pub sounds: Vec<PlacedSound>,
    /// What `Weapon_at_ck` found this tick, for the enemy to take.
    pub hit: Option<crate::weapon2::Hit>,
    /// What the knife's search did this tick, for the enemies to take.
    pub slash: Slash,
    /// The slash's `Timer3`, the ticks of blood left, and `Sce_free2`, the
    /// slot it last hit; and its `Timer2`, whether it has splashed.
    slash_blood: u8,
    slash_body: usize,
    slash_splashed: bool,
    /// `WORD_00989eee`'s low bits: what the player did this tick, for enemies to
    /// hear. A shot is 1, a step 2, a running step 4, and aiming 0x18.
    pub noise: u8,
    /// `Esp_call`s this tick made, in order.
    pub effects: Vec<EffectCall>,
    /// The flamethrower burnt this tick, which lights the bodies as a shot
    /// does ([`crate::esp2::GunLight`]).
    pub flame_light: bool,
    /// The `Rnd` draws the aim's splashes (`Pl_water` and the hands') still
    /// owe their `effects`, made by [`Work::water_draws`] after the move.
    water_draws: Vec<WaterDraw>,
    /// `Be_flg`'s level of the shot, and a bit for each tick left of it that
    /// looks for a body.
    shot_level: usize,
    shot_ticks: u8,
    /// The gun's line, for `Shoot_camera` to look along.
    pub shot_line: Option<crate::weapon2::ShotLine>,
}

/// `Spl_Init`'s `Parts0_pos_y`, by id from 0x40.
const CHARACTER_PARTS0_Y: [u16; 28] = [
    0x107B, 0x1052, 0x107B, 0x1052, 0x119A, 0x1000, 0x119A, 0x1000, 0x10F6, 0x1000, 0xF57, 0x1000,
    0, 0, 0, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000,
    0x1000, 0x1000, 0x1000,
];

/// What a scene character's head turns by, yaw then pitch, by its EMD's number
/// from 0x40, until a script's `plc_neck` says: `Spl_Init`'s `Neck_flg` 0x92 has
/// `Rot_neck` read the rates `Plc_neck` writes (part 8's `+0xA4` and
/// `+0xA5`), and nothing has written them. `Emd_load` reads the character's
/// EMD to where its work ends and `PartsWork_set` puts its parts over what
/// follows the TMD's primitives, so they are two bytes of that file, the same
/// in both scenarios' (`Init_Parts_work` clears only up to `+0xA2`). The head
/// keeps to its pose at any rate; the rates show where the pose goes past
/// [`NECK_LIMITS`].
const CHARACTER_NECK_RATES: [[u8; 2]; 27] = [
    [0x0D, 0x86],
    [0x1E, 0x10],
    [0x33, 0x87],
    [0x1E, 0x10],
    [0x36, 0xA3],
    [0x0B, 0xC9],
    [0x36, 0xA3],
    [0x79, 0x70],
    [0x7A, 0x43],
    [0x79, 0x70],
    [0x7B, 0x62],
    [0x0A, 0xE4],
    [0; 2],
    [0; 2],
    [0; 2],
    [0x06, 0xD8],
    [0x68, 0xEC],
    [0x31, 0xCE],
    [0; 2],
    [0; 2],
    [0x68, 0xEC],
    [0x18, 0xDF],
    [0; 2],
    [0; 2],
    [0x10, 0xA9],
    [0x1C, 0xCA],
    [0x37, 0x7F],
];

/// [`CHARACTER_NECK_RATES`] of the character placed as `id`. `Emd_load` reads
/// Leon (the even ids from 0x50) and Claire (the odd ones) from the files of
/// the clothes `fg_zapping`'s flags (`zapping`) dress them in.
pub(crate) fn character_neck_rates(id: u8, zapping: impl Fn(u8) -> bool) -> [u8; 2] {
    let file = match id {
        0x50..=0x5A if id & 1 == 0 && zapping(15) => 0x5A,
        0x50..=0x5A if id & 1 == 0 && zapping(5) => 0x58,
        0x50..=0x5A if id & 1 != 0 && zapping(6) => 0x59,
        id => id,
    };
    file.checked_sub(0x40)
        .and_then(|index| CHARACTER_NECK_RATES.get(usize::from(index)))
        .copied()
        .unwrap_or_default()
}

/// `Spl_Init`'s `Kage_work_set` half sizes for id `id`: odd ids are smaller,
/// and the children 0x45 and 0x4F smaller still.
pub const fn character_shadow(id: u8) -> (i32, i32) {
    match id {
        // `Em10_Init`'s.
        0x10..0x20 => (0x190, 0x258),
        // `Em20_Init`'s (`0x45C1BC`).
        0x20 => (0x4B0, 0x258),
        // `Em22_Init`'s, and `Em_24`'s copy.
        0x22 | 0x24 => (0x44C, 0x352),
        // `MrX_init`'s, and the Super Tyrant's (`FUN_00480ad0`).
        0x2A | 0x2B => (0x226, 0x2EE),
        // `FUN_004742e0`'s and `FUN_004771d0`'s, and G1's and G2's
        // (`FUN_0048a540`, `FUN_004903f0`).
        0x27 => (400, 300),
        0x28 => (0x514, 0x514),
        0x30 => (0x320, 0x2BC),
        0x31 => (0x384, 0x320),
        // The giant moth's and its larvae's (`FUN_004acd70`'s `0x57807D0`,
        // `FUN_004b03d0`'s `0xC801F4`).
        0x3A => (0x7D0, 0x578),
        0x3B => (0x1F4, 0xC8),
        0x45 | 0x4F => (0x172, 0x1CC),
        0x4D => (500, 600),
        id if id & 1 != 0 => (0x1A4, 0x208),
        _ => (500, 600),
    }
}

/// Whether id `id`'s shadow is one the original never shows: the second
/// nine-piece shadow of a room. `Kage_work9_set` sets up the drawn primitive
/// (`FUN_0043b4f0`: its type word and its texture) numbered by the works
/// *and* the pieces in use before the one it takes, while `Kage_work9_sort`
/// hands `Marni_kage9_disp` the work's own number. The two agree only for
/// the first in the pool, the player's (`Pl_init`, taken with nothing in
/// use), so G3's (`FUN_00496a80`) and G4's (`FUN_0049b920`), which come
/// after it, are placed each tick while they are live and queued as a
/// primitive whose type is still 0, which `Marni::TransPriorityList`
/// (`0x40C840`) passes over. A script's `kage_set` writes the same work, so
/// it shows nothing either.
pub const fn shadow_unset(id: u8) -> bool {
    matches!(id, 0x33 | 0x34)
}

fn sca_records<'a>(tick: &Tick<'a>) -> &'a [ScaRect] {
    tick.room
        .sca
        .as_ref()
        .map_or(&[], |sca| sca.records.as_slice())
}

/// What a tick of the knife's slash did to the bodies (`FUN_004d7e30`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Slash {
    pub effects: Vec<crate::weapon2::BlastEffect>,
    /// `0x40000`: aimed down, it hits a body on the player's own floor low
    /// (`Damage_no` 0) whatever the height.
    pub low: bool,
}

/// A `Snd_se_on` for the tick's owner to play: its word, and where the sound
/// was at the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacedSound {
    pub word: u32,
    pub pos: [i32; 3],
}

impl PartialEq<u32> for PlacedSound {
    fn eq(&self, word: &u32) -> bool {
        self.word == *word
    }
}

/// An `Esp_call` for the tick's owner to make, at a point worked out already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectCall {
    pub kind: u8,
    pub row: u8,
    pub size: u16,
    pub dir: i16,
    pub at: [i16; 3],
    /// What the caller writes over the slot's first block once it's made.
    pub motion: Option<crate::esp2::Launch>,
    /// The part's `Workm` and the vector on it `Esp_call` was given, for an
    /// effect that follows the part ([`crate::esp2::Effects::call_on_part`]).
    pub(crate) on: Option<(u8, Matrix, [i16; 3])>,
    /// `Esp_call3D`'s turn of what's drawn (`+0x44`), for the slot and those
    /// that die with it.
    pub turn: Option<[i16; 3]>,
    /// What the caller writes over the first slot's `+0x1B` once it's made
    /// (the partner's shot marks its flash's glow, whose sound is then
    /// `0x31F0001`).
    pub generation: Option<u8>,
}

/// `Type & 0xFFF` of the grenade launcher with each of its rounds.
pub(crate) const GRENADES: u8 = 9;
/// The custom handgun, whose stance is `pl_mv05_w1`'s but which fires on its
/// own step (`pl_mv05_w4_t2`): a burst of three while the trigger is held,
/// or one shot with `fg_common`'s 0x7E up ([`Weapon::manual`]).
pub const CUSTOM_HANDGUN: u8 = 4;
/// The frames `pl_mv05_w4_t2` fires again on while the trigger is held,
/// and the frame it goes to when it doesn't.
const CUSTOM_REFIRE: [u8; 2] = [3, 6];
const CUSTOM_BURST_END: u8 = 10;
/// The hokan it goes there with.
const CUSTOM_BURST_END_BLEND: u8 = 3;
/// The Colt S.A.A. and the Beretta, which `pl_mv05_w1` fires as it does the
/// handguns.
pub const COLT: u8 = 0xD;
pub const BERETTA: u8 = 0x13;
/// TOFU's `Id`, whose run and knife slash drop [`TOFU_DROP`].
const TOFU: u8 = 0xD;
/// TOFU's drop: the player's own bank's row 0x26.
const TOFU_DROP: u32 = 0x126_2000;
/// The spark shot, Claire's (`pl_mv05_w3`).
pub const SPARK: u8 = 0xE;
/// `pl_mv05_w3_t2`'s clips: the shot, and the hold on the body it found.
const SPARK_CLIP: u8 = 0xA;
const SPARK_HOLD_CLIP: u8 = 0xB;
/// Its `Esp_call`s on part 11: the flash, at [`SPARK_FLASH_POINT`]; the miss's
/// sparks (`Esp_3E`) and the strike (`Esp_0E`), at [`SPARK_POINT`].
const SPARK_FLASH: u32 = 0x128_1800;
const SPARK_MISS: u32 = 0x603_1000;
const SPARK_STRIKE: u32 = 0x602_1000;
const SPARK_FLASH_POINT: [i16; 3] = [0x82, 0x514, 0];
const SPARK_POINT: [i16; 3] = [0x82, 0x6B8, 0];
/// The sub-machine gun and the flamethrower, which `pl_mv05_w2` fires for as
/// long as the trigger is held.
pub const SMG: u8 = 0xF;
pub const FLAMETHROWER: u8 = 0x10;
/// The rocket launcher, which `pl_mv05_w1` fires as it does the handguns but
/// for its tilts, and whose rocket does the hurting (`pl_w11_t2_move`).
pub const ROCKET: u8 = 0x11;
/// The gatling gun, which `pl_mv05_w5` fires (`pl_mv05_w5_t2`) for as long
/// as the trigger is held, on the bursts' hold, and never spends a round:
/// with its flag in `DWORD_0098e9c4` up (the gatling bonus unlocked, or the
/// status screen's toggle) `Tama_ck_i` always finds it loaded, and arklay
/// takes the flag as up for a player who holds it.
pub const GATLING: u8 = 0x12;
/// `pl_mv05_w5_t2`'s clips: the spin up, the firing, and the spin down.
const GATLING_SPIN_UP_CLIP: u8 = 0xA;
const GATLING_FIRE_CLIP: u8 = 0xB;
const GATLING_SPIN_DOWN_CLIP: u8 = 0xD;
/// Its sounds of the weapon bank: the spin up (`0x10b0001`) and the spin
/// down (`0x10c0001`), which a lowering from the firing plays too.
const SOUND_GATLING_SPIN_UP: u16 = 0xB;
const SOUND_GATLING_SPIN_DOWN: u16 = 0xC;
/// `pl_w12_t2_move` on part 11: on every third frame the flash and smoke at
/// [`GATLING_FLASH_POINT`] and an `Esp_call3D` flash further up turned by
/// [`GATLING_FLASH_TURN`]; on every sixth, smoke at [`GATLING_SMOKE`]'s
/// point and a case at [`GATLING_CASE`]'s, thrown `(Rnd % 10 + 0x80) *
/// 0x14` round from the body's facing.
const GATLING_FLASH: [u32; 2] = [0x100_1000, 0x30C_0A00];
const GATLING_FLASH_POINT: [i16; 3] = [-200, 0x4CE, 0];
const GATLING_FLASH_3D: (u32, [i16; 3]) = (0x107_5000, [-150, 0x5D2, 0]);
const GATLING_FLASH_TURN: [i16; 3] = [0, -200, 0x400];
const GATLING_SMOKE: (u32, [i16; 3]) = (0x30C_1200, [-200, 400, 0]);
const GATLING_CASE: (u32, [i16; 3]) = (0x201_0A00, [-200, 0x82, 0x14]);

/// `fg_status`'s bits the rocket launcher raises: `pl_mv05_w1_t1`'s `0x40000`
/// on each tick of the hold, and `Tama_ck_i`'s `0x800000` when its count is
/// `0xFF`, which never runs out.
const STATUS_ROCKET_HELD: u32 = 0x4_0000;
/// `fg_status`'s `0x40` as a word's bit ([`Work::holds_game`]).
const STATUS_GAME_HOLD: u32 = 0x40;
const STATUS_ENDLESS: u32 = 0x80_0000;
/// The count of a weapon that never runs out (`Tama_ck_i`, `Tama_decrease_i`).
pub const ENDLESS: u8 = 0xFF;
/// `pl_mv05_w2_t1`'s hold, `pl_mv05_w2_t2`'s burst and the end of it, by tilt
/// (down, level, up), and `pl_mv05_w2_t4`'s reload.
const BURST_HOLD_CLIPS: [u8; 3] = [0x12, 0x0C, 0x0F];
const BURST_CLIPS: [u8; 3] = [0x10, 0x0A, 0x0D];
const BURST_END_CLIPS: [u8; 3] = [0x11, 0x0B, 0x0E];
const BURST_RELOAD_CLIP: u8 = 0x13;
/// `pl_mv05_w2_t2`'s turn a tick.
const BURST_TURN: u16 = 0x20;
/// `pl_w0f_t2_move`'s flash and smoke on every third frame, and its case on
/// every sixth, along the body's facing turned by the second.
const SMG_FLASH: [u32; 2] = [0x101_1000, 0x30C_1000];
const SMG_CASE: (u32, i16, [i16; 3]) = (0x201_0900, 0x4B0, [0xAA, 0x118, 0x50]);
/// `pl_w10_t2_move`'s flame on every third frame, along the body's facing.
const FLAME: (u32, [i16; 3]) = (0x31D_1200, [0x96, 0x4B0, 0]);
/// The flamethrower's sounds: the burst's first frame and its eleventh, and a
/// change of tilt.
const SOUND_FLAME_START: u16 = 0;
const SOUND_FLAME_GO_ON: u16 = 0xB;
const SOUND_FLAME_TILT: u16 = 0xD;
/// `FUN_004d6560`'s last call, `Esp_call3D` 0x1073000 0x38E up the hand,
/// turned a quarter about z.
const COLT_SMOKE_3D: (u32, [i32; 3], [i16; 3]) = (0x107_3000, [0x82, 0x38E, 0], [0, 0, 0x400]);
/// The reload's `Esp_call(0x2070800)` on the hand, which throws the Colt's
/// cases out where the others let their magazine go.
const COLT_CASES: (u32, [i16; 3]) = (0x207_0800, [0x64, 0xDC, 0]);
/// The grenade launcher's last id, with acid rounds.
pub(crate) const ACID_ROUNDS: u8 = 0xB;
/// `FUN_004d6150`'s and `FUN_004d6460`'s point on the hand.
const GRENADE_MUZZLE: [i32; 3] = [0x78, 0x4B0, 0];

/// A splash in [`Work::effects`] whose `Rnd` draws are still to be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WaterDraw {
    effect: usize,
    kind: Draw,
}

/// What a [`WaterDraw`] draws for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Draw {
    /// `Pl_water`'s ring, 0 to 3.
    Ring(u16),
    /// A hand's splash.
    Hand,
    /// `pl_w12_t2_move`'s case: its turn from the body's facing.
    Case,
}

/// One tick of `Weapon_at_ck`'s walk of `sequence` from `Attw_seq_no` and
/// `Attw_timer`: where it is after, and whether it looks for a body.
fn attw_step(sequence: &[(u8, u8)], (mut index, mut timer): (u8, u8)) -> ((u8, u8), bool) {
    let at = |index: u8| {
        sequence
            .get(usize::from(index))
            .copied()
            .unwrap_or((0xFF, 0xFF))
    };
    if timer == 0 {
        index = index.wrapping_add(1);
        timer = at(index).1;
    }
    let mut record = at(index).0;
    if record == 0xFF {
        return ((index, timer.wrapping_sub(1)), false);
    }
    if record == 0xFE {
        index = 0;
        timer = at(0).1;
        record = at(0).0;
        if record == 0xFF {
            return ((index, timer), false);
        }
    }
    if timer == 0xFF {
        return ((index, timer), false);
    }
    ((index, timer - 1), true)
}

/// `pl_mv05_w1_t0`'s `Goto00` to who it's aiming at, and the Colt's quicker
/// one.
const AIM_ENEMY_TURN: i32 = 0xD8;
const COLT_ENEMY_TURN: i32 = 0x120;
/// The part `pl_mv05_w1_t2` gives `hit_scan_ck`: the gun's hand.
const HAND_PART: usize = 14;
/// The part `pl_w02_t2_move` works from.
pub(crate) const SHOT_PART: usize = 11;
/// [`Mover::drawn_parts`]: parts 0, 11 and 14.
type DrawnParts = [Option<Matrix>; 3];

/// `Neck_no`: the head's joint, the same for every player.
pub const NECK_JOINT: usize = 8;
/// `FUN_0045f5b0`: the dog turns two joints, and leaves `Neck_no` on the first.
pub(crate) const DOG_NECK: [usize; 2] = [2, 3];
/// `Em20_Init`'s turn rate and limit of both (`0x45c24e`: each part's `+0x9C`
/// and `+0xA0`).
const DOG_NECK_RATE: i32 = 0x20;
const DOG_NECK_LIMIT: i32 = 0x180;
/// `Pl_init`'s turn rates and limits of [`NECK_JOINT`], yaw then pitch.
const NECK_RATES: [i32; 2] = [0x60, 0x60];
/// The alligator's jaws, which [`Neck::jaw`] rolls.
const ALLIGATOR_JAWS: [usize; 2] = [6, 7];
const NECK_LIMITS: [i32; 2] = [0x200, 0x138];
/// What `Pl_neck` counts down from.
const NECK_WAIT: u8 = 0x2D;
/// Its count when the title's game begins, new or loaded, two `Player_move`s
/// after the static's `0x2D`: the title's load's (`Set_room`) and
/// `Game_loop`'s step 1's. The original's count is a static, which a second
/// game in one run (after a reel or a death) finds where the last one left
/// it; arklay starts each from here.
const NECK_WAIT_AT_START: u8 = NECK_WAIT - 2;
/// `Player_move`'s `Pl_neck`: how far it looks, and half its field of view.
const NECK_REACH: u32 = 7000;
const NECK_VIEW: u16 = 0x5DC;
/// `Sca_ck_line`'s mask between `Pl_neck`'s two heads.
const NECK_LINE_MASK: u16 = 0x2080;
/// `plc_neck`'s `0x8000` in its second word: aim at another work's neck.
pub(crate) const NECK_AT_WORK: i16 = -0x8000;

/// The state `Plc_neck` leaves for `Rot_neck`, and the turn that adds to the
/// head's pose.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Neck {
    /// `Neck_flg`.
    pub flags: u8,
    /// The script's three words, at `+0x170`, and what a sweep keeps in them.
    pub words: [i16; 3],
    /// `plc_neck`'s rates, used while `flags`' top bit is set.
    pub rates: [u8; 2],
    /// The head's yaw and pitch on top of its pose (the joint's `+0x98`).
    pub turn: [i16; 2],
    /// Where the head was last, in the world (the joint's `+0x5C`), for
    /// another's aim at it.
    pub position: Option<[i32; 3]>,
    /// A scene character's head as the joint's `Workm` holds it for whoever
    /// looks at it: where the last draw left it, or where `_Spl`'s call by
    /// `Id` has composed it this tick, before the room's pushes. `None` before
    /// the first draw, when [`Self::position`] stands in. The original reads
    /// the 0 that `Sce_em_set` left there, so a look on a load's own pass
    /// starts from the room's origin; no room is known to show it.
    pub workm: Option<[i32; 3]>,
    /// Where the last frame's draw left the player's [`Self::position`]. A
    /// part that isn't drawn keeps its `Workm`: a head bitten off stays there
    /// for whoever looks at it, though the body is dragged on.
    pub drawn_at: Option<[i32; 3]>,
    /// `+0x1B8`: whose head, in [`Necks`], `Pl_neck` has it look at. `None` is
    /// its own, so it follows its pose.
    pub target: Option<usize>,
    /// The second joint's yaw, when the neck has two (`DOG_NECK`).
    pub turn_two: Option<i16>,
    /// `FUN_0045f5b0` turned the two joints since the last `Joint_move`.
    /// `Joint_move` makes each part's matrix from its pose alone, and
    /// `Rot_neck_em` then makes the joint's again with its turn: once a
    /// routine plays a frame without running it (a hit, its death), the head
    /// is drawn without its turn, which is kept. A tick that does neither
    /// (stopped, or rising at `Move_cnt` 0) leaves the matrices as they were.
    pub two_turned: bool,
    /// The alligator's jaws (`Em_23`'s `+0x22a` and `+0x228`): the roll of
    /// parts 6 and 7 on top of their pose.
    pub jaw: [i16; 2],
    /// `BYTE_0053a7d8`: the ticks until `Pl_neck` looks again. It's a static,
    /// so a new room doesn't restart it.
    pub wait: u8,
    /// `Neck_no` when it isn't [`NECK_JOINT`]: the joint the yaw turns.
    pub joint: Option<u8>,
    /// Whether `Rot_neck_em` or `Rot_neck` has turned `joint` since the last
    /// `Joint_move`, which makes its matrix from its pose alone: its yaw
    /// (either) and its pitch (`Rot_neck`). `None` where a script doesn't turn
    /// a part by its number: the yaw is always drawn.
    pub joint_turned: Option<[bool; 2]>,
    /// `Em_28`'s turn: a third of the yaw on each of parts 2 to 4, not all of
    /// it on `joint`.
    pub thirds: bool,
    /// The joint's rate and limit are 0, as `Mover::rest_parts` leaves them:
    /// `Rot_neck_em` turns it no more.
    pub fixed: bool,
    /// `joint`'s yaw is drawn as `Rot_neck_em_n`'s callers add it: a turn to
    /// the left is a unit short.
    pub folded: bool,
    /// Where the player's body was when `position` was last placed, so the
    /// head can follow the tick's pushes ([`follow_pushes`]).
    pub body: Option<[i32; 3]>,
    /// This tick took a pending place or turn (a script's, a driver's, a
    /// start's as settled), or an enemy gave the body one: a stopped tick's
    /// draw puts the head there (`draw_stopped`).
    pub moved: bool,
}

impl Neck {
    /// The joint's `Workm` of a character that isn't an enemy, as whoever
    /// reads it finds it: its own `Root_ck`, `Spl_enemy_ck` and shots, and
    /// who looks at it ([`Self::workm`]).
    pub(crate) fn drawn(&self) -> Option<[i32; 3]> {
        self.workm.or(self.position)
    }
}

/// Where `part` hangs from its parent: the work's `own` place for it
/// (`Work::joint_offsets`), else the `skeleton`'s; none for a part the
/// skeleton doesn't have.
pub(crate) fn part_place(
    skeleton: &[[i16; 3]],
    own: &[(u8, [i16; 3])],
    part: usize,
) -> Option<[i16; 3]> {
    let skeleton = skeleton.get(part).copied()?;
    Some(
        own.iter()
            .find(|(index, _)| usize::from(*index) == part)
            .map_or(skeleton, |(_, at)| *at),
    )
}

/// [`part_place`] for every part of the skeleton.
pub(crate) fn part_places(skeleton: &[[i16; 3]], own: &[(u8, [i16; 3])]) -> Vec<[i16; 3]> {
    (0..skeleton.len())
        .filter_map(|part| part_place(skeleton, own, part))
        .collect()
}

impl Work {
    /// Whether it doesn't take the pad's steps: a script steers it, or
    /// `Player_move` passes it over.
    pub fn scripted(&self) -> bool {
        in_scenario(self) || self.kind & KIND_NOT_MOVED != 0
    }

    /// `Sa_parts_allmv` on `part`: its vertices take the shape of `weights`.
    pub(crate) fn set_morph(&mut self, part: u8, weights: &[i16]) {
        let last = self.morphs.iter_mut().find(|(index, _)| *index == part);
        match last {
            Some((_, last)) if last == weights => return,
            Some((_, last)) => *last = weights.to_vec(),
            None => self.morphs.push((part, weights.to_vec())),
        }
        self.morphed = std::sync::OnceLock::new();
    }

    /// [`Self::set_morph`], and `part`'s children take the places the part's of
    /// the model's `morphs` has for `weights`.
    pub(crate) fn sa_parts_allmv(
        &mut self,
        morphs: &[crate::model::PartMorph],
        part: u8,
        weights: &[i16],
    ) {
        let Some(morph) = morphs.iter().find(|morph| morph.part == part) else {
            return;
        };
        let joints = morph.joint_offsets(weights);
        self.joint_offsets
            .retain(|(index, _)| joints.iter().all(|(child, _)| child != index));
        self.joint_offsets.extend(joints);
        self.set_morph(part, weights);
    }

    /// `part` draws the model's mesh `mesh` from now on.
    pub(crate) fn set_mesh(&mut self, part: u8, mesh: u8) {
        self.meshes.retain(|&(index, _)| index != part);
        self.meshes.push((part, mesh));
        self.morphed = std::sync::OnceLock::new();
    }

    /// Some polygons of a part take the texels `shift` moves them to from now
    /// on, in place of where the last shift of the same ones had them.
    pub(crate) fn shift_texture(&mut self, shift: crate::model::TextureShift) {
        let same = |other: &&mut crate::model::TextureShift| {
            (other.part, &other.triangles, &other.quads)
                == (shift.part, &shift.triangles, &shift.quads)
        };
        match self.texture_shifts.iter_mut().find(same) {
            Some(last) if last.by == shift.by => return,
            Some(last) => last.by = shift.by,
            None => self.texture_shifts.push(shift),
        }
        self.morphed = std::sync::OnceLock::new();
    }

    /// What the work adds to a body's `pose`: its height and its head.
    pub fn set_parts0_y(&mut self, scale: i32) {
        self.parts0_y = scale;
    }

    pub fn apply_to_pose(&self, anim: &crate::anim::AnimPlayer, pose: &mut Keyframe) {
        pose.offset[1] = self.root_height(anim, pose.offset[1]);
        self.neck.apply(pose);
    }

    /// The draw's locals from the work: each part's own place under its
    /// parent where the work has one (`joint_offsets`; part 0's is the
    /// clip's), `J_seq2`'s matrices for a body that plays through it (the
    /// first `len()` parts, with y flipped as the draw has them) or the turns
    /// `held_turns` keeps, then the lean.
    pub fn pose_locals(&self, local: &mut [crate::anim::Mat4x3]) {
        for &(part, at) in &self.joint_offsets {
            if part != 0
                && let Some(joint) = local.get_mut(usize::from(part))
            {
                joint.t = at.map(i32::from);
            }
        }
        if let Some(parts) = &self.jseq2 {
            for (joint, m) in local.iter_mut().zip(parts) {
                joint.r = flip_y(m.map(|row| row.map(i32::from)));
            }
        } else {
            for &(part, m) in &self.held_turns {
                if let Some(joint) = local.get_mut(usize::from(part)) {
                    joint.r = flip_y(m.map(|row| row.map(i32::from)));
                }
            }
        }
        self.lean_locals(local);
    }

    /// `Em10Dm00`'s lean on the joints' matrices on their parents', as
    /// `lean` turns the pose's `Workm`: what the draw composes. The draw's
    /// matrices turn a flipped Y (`Matrix::drawn`), so each is
    /// flipped to the game's turn for the lean and back.
    pub fn lean_locals(&self, local: &mut [crate::anim::Mat4x3]) {
        let mut parts: Vec<Option<Matrix>> = local
            .iter()
            .take(2)
            .map(|joint| {
                Some(Matrix {
                    m: flip_y(joint.r).map(|row| row.map(|cell| cell as i16)),
                    t: joint.t,
                })
            })
            .collect();
        lean(&mut parts, self.lean);
        for (joint, part) in local.iter_mut().zip(parts.into_iter().flatten()) {
            joint.r = flip_y(part.m.map(|row| row.map(i32::from)));
        }
    }

    /// The turn a part keeps while its `Be_flg` has 0x200.
    fn held_turn(&self, part: usize) -> Option<[[i16; 3]; 3]> {
        let mut held = self.held_turns.iter();
        held.find(|&&(at, _)| usize::from(at) == part)
            .map(|&(_, m)| m)
    }

    /// The pose the parts of `anim`'s body have. One [`Self::spawned`] has
    /// them at rest until its first `J_seq`: every turn 0 on the skeleton.
    /// The drawing pass (`0x4C05C0`) can come before that (a nest's young in
    /// a slot the slots' pass has gone by), and so can another work's read.
    pub(crate) fn pose(&self, anim: &crate::anim::AnimPlayer, tick: &Tick) -> Option<Keyframe> {
        if self.spawned && anim.unplayed() {
            return Some(self.rest_pose(tick));
        }
        let (clips, keyframes) = tick.banks.get(self.bank);
        anim.pose_keyframe(clips, keyframes)
    }

    /// The parts as `PartsWork_link` leaves them, and as they have been
    /// turned since.
    fn rest_pose(&self, tick: &Tick) -> Keyframe {
        let relative = &tick.skeleton.relative;
        let mut rotations = vec![[0i16; 3]; relative.len()];
        for &(part, by) in &self.rest_turns {
            if let Some(rotation) = rotations.get_mut(part) {
                *rotation = std::array::from_fn(|axis| rotation[axis].wrapping_add(by[axis]));
            }
        }
        Keyframe {
            offset: relative.first().copied().unwrap_or_default(),
            vertex: [0; 3],
            rotations,
        }
    }

    /// The root's height on `anim`'s pose, as `J_seq` scaled it
    /// ([`crate::anim::AnimPlayer::scaled_root_y`]).
    pub(crate) fn root_height(&self, anim: &crate::anim::AnimPlayer, height: i16) -> i16 {
        self.part0_y
            .unwrap_or_else(|| anim.scaled_root_y(height, self.parts0_y))
    }
}

/// `Rot_neck_em_n`'s turn as its callers add it to a part: 12 bits of it, less
/// 0xfff (not 0x1000) above 0x800, so one to the left is a unit short.
fn fold(turn: i16) -> i16 {
    let turn = turn & 0xFFF;
    if turn > 0x800 { turn - 0xFFF } else { turn }
}

impl Neck {
    /// Add the turn to `pose`, as `Rot_neck` does around its `RotMatrix`.
    /// With `Neck_flg`'s bit 1 up, `Rot_neck` and `Rot_neck_em` do nothing,
    /// so the head keeps the `RotMatrix` of its pose that `J_seq` gave it:
    /// the turn (`+0x98`) is kept but not drawn.
    pub fn apply(&self, pose: &mut Keyframe) {
        if self.jaw != [0, 0] {
            for (joint, roll) in ALLIGATOR_JAWS.into_iter().zip(self.jaw) {
                if let Some(rotation) = pose.rotations.get_mut(joint) {
                    rotation[2] = rotation[2].wrapping_add(roll);
                }
            }
        }
        if self.flags & 1 != 0 {
            return;
        }
        if self.thirds {
            // `Em_28`: a third of it is added to `Cdir_y` of parts 2 to 4 for
            // their `RotMatrix`.
            let third = fold(self.turn[0]) / 3;
            for joint in 2..=4 {
                if let Some(rotation) = pose.rotations.get_mut(joint) {
                    rotation[1] = rotation[1].wrapping_add(third);
                }
            }
            return;
        }
        if let Some(turn_two) = self.turn_two {
            let turns = DOG_NECK.into_iter().zip([self.turn[0], turn_two]);
            for (joint, turn) in turns.filter(|_| self.two_turned) {
                if let Some(rotation) = pose.rotations.get_mut(joint) {
                    rotation[1] = rotation[1].wrapping_add(turn);
                }
            }
            return;
        }
        if let Some(joint) = self.joint {
            let [yaw, pitch] = self.joint_turned.unwrap_or([true, false]);
            if let Some(rotation) = pose.rotations.get_mut(usize::from(joint)) {
                if yaw {
                    let turn = self.turn[0];
                    let turn = if self.folded { fold(turn) } else { turn };
                    rotation[1] = rotation[1].wrapping_add(turn);
                }
                if pitch {
                    rotation[2] = rotation[2].wrapping_add(self.turn[1]);
                }
            }
            return;
        }
        if let Some(rotation) = pose.rotations.get_mut(NECK_JOINT) {
            rotation[1] = rotation[1].wrapping_add(self.turn[0]);
            rotation[2] = rotation[2].wrapping_add(self.turn[1]);
        }
    }
}

/// A part's `Poly_rgb` as `PartsWork_link` leaves it: full light.
pub const DEFAULT_PART_RGB: u32 = 0x0080_8080;

/// `Parts_set`'s case 2 on `work`: `Be_flg`, whose first bit draws the part.
pub fn set_part_flags(work: &mut Work, part: u8, flags: u16) {
    parts_set(work, part as i8, 2, flags as i16, false);
}

/// `Parts_set` (0x4E5F60) on `work`: one field of the part's `PARTS_W`.
///
/// - Case 0 writes `Poly_rgb`'s first two bytes (red and green), case 1 its
///   third (blue). In room 702 (`room_702`) the original writes `0x0505` and
///   `5` instead, whatever the script says.
/// - Case 2 writes the low word of `Be_flg`, whose bit 0 has `Joint_trans2`
///   transform and draw the part. The original writes the whole word, which
///   also clears the `0x8`, `0x10` and `0x20` bits; arklay keeps bit 0, as
///   [`Work::hidden_parts`], `0x1000`, as [`Work::own_light_parts`], `0x4000`,
///   as [`Work::unseen_parts`], and `0x8000`, as [`Work::own_view_parts`].
/// - Case 3 writes `Be_flg`'s high word, which nothing that draws reads
///   (`ko_joint_trans2` takes the low word only), so it has no field here.
/// - Cases 4 to 6 write the part's `Cdir_x/y/z`, which the animated path never
///   reads (`J_seq2` builds the part's matrix from its `Rot_x/y/z`), so they
///   have no field either. No room script uses cases 3 to 6.
///
/// The part is the operand's signed byte: the original writes out of bounds
/// for a negative part or one past the work's parts; here a part outside
/// `0..32` does nothing.
pub fn parts_set(work: &mut Work, part: i8, case: u8, value: i16, room_702: bool) {
    let Ok(index) = usize::try_from(part) else {
        return;
    };
    if index >= 32 {
        return;
    }
    let rgb = &mut work.part_rgb[index];
    match case {
        0 => {
            let word = if room_702 {
                0x0505
            } else {
                u32::from(value as u16)
            };
            *rgb = *rgb & 0x00FF_0000 | word;
        }
        1 => {
            let byte = if room_702 { 5 } else { u32::from(value as u8) };
            *rgb = *rgb & 0x0000_FFFF | byte << 16;
        }
        // The low word of the part's `Be_flg`: its bit 0 has the part
        // composed and drawn, with `0x1000` it is lit from its own place, with
        // `0x4000` composed and not drawn, and with `0x8000` drawn while its
        // own place is in the cut's view.
        2 => {
            let bit = 1 << index;
            if value & 1 == 0 {
                work.hidden_parts |= bit;
            } else {
                work.hidden_parts &= !bit;
            }
            if value & 0x4000 == 0 {
                work.unseen_parts &= !bit;
            } else {
                work.unseen_parts |= bit;
            }
            if value as u16 & 0x8000 == 0 {
                work.own_view_parts &= !bit;
            } else {
                work.own_view_parts |= bit;
            }
            if value & 0x1000 == 0 {
                work.own_light_parts &= !bit;
            } else {
                work.own_light_parts |= bit;
            }
        }
        _ => {}
    }
}

/// A part's `Poly_rgb` as a tint on arklay's lit colour: the original
/// multiplies the vertex light by twice each byte, at most 0xFF
/// (`TransObjectNgTin3_VinsNins`, `0x407690`), over 0xFF, so `0x80` is the
/// colour every part has unless a script changes it, and full light.
pub fn part_tint(rgb: u32) -> [u8; 3] {
    let channel = |shift: u32| (((rgb >> shift) & 0xFF) * 2).min(255) as u8;
    [channel(0), channel(8), channel(16)]
}

/// `Plc_neck` on `work`: what to do with the head from now on.
pub fn plc_neck(work: &mut Work, mode: u8, words: [i16; 3], rates: [u8; 2]) {
    let neck = &mut work.neck;
    neck.flags = match mode {
        0 => 0x92,
        1 | 5 => 0x84,
        2 => 0x88,
        3 => 0xAA,
        4 => 0xD8,
        6 => 0,
        _ => 0x80,
    };
    neck.words = [words[0], words[1], words[2]];
    if mode == 5 {
        neck.words[0] = match words[0] {
            1 => 0,
            2 => 1,
            _ => words[1].wrapping_add(2),
        };
        neck.words[1] = NECK_AT_WORK;
    }
    neck.rates = rates;
}

/// `Neck_Dir_ZY`: the yaw and pitch from `from` to `to`.
fn neck_direction(from: [i32; 3], to: [i32; 3]) -> [i32; 2] {
    let (x, z) = (to[0] - from[0], to[2] - from[2]);
    let y = from[1] - to[1];
    let level = crate::sca::square_root0(z.wrapping_mul(z).wrapping_add(x.wrapping_mul(x)));
    let mut direction = [0; 2];
    if z != 0 {
        direction[0] = if z < 0 { 0x400 } else { 0xC00 };
    }
    if x != 0 {
        let half = if x < 0 { 0x800 } else { 0 };
        direction[0] = -(catan(z.wrapping_mul(0x1000) / x) + half) & 0xFFF;
    }
    if y != 0 {
        direction[1] = if y < 0 { 0xC00 } else { 0x1400 };
    }
    if level != 0 {
        direction[1] = -catan(y.wrapping_mul(0x1000) / level) & 0xFFF;
    }
    direction
}

/// The part `Mag_set` starts the magazine under.
const MAGAZINE_HAND: usize = 11;
/// `M.t` of the magazine's part under the hand (`0x4D2FC0`), and of the
/// flamethrower's tank (`0x4D32B0`).
const MAGAZINE_OFFSET: [i32; 3] = [0, 150, 0];
const TANK_OFFSET: [i32; 3] = [-200, 400, 0];
/// Chris's handgun, whose entry (`0x4DBFD0`) sets nothing up.
const CHRIS_HANDGUN: u8 = 0x13;
/// `BYTE_0053a422`.
const MAGAZINE_SPEED: i32 = 0x1E;
/// `Status_flg`'s bits that go with `pOn_om`.
const STATUS_ON_OBJECT: u16 = 0x0600;
/// `Status_flg`: there's a magazine in the gun to drop.
const STATUS_MAGAZINE: u16 = 1;

/// The magazine a reload drops: `Mag_down` keeps it falling straight down to
/// its first bounce, sends it spinning along the ground after that, and takes
/// it away at its second landing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Magazine {
    /// `Workm`.
    pub(crate) matrix: Matrix,
    /// `+0x3a` and `+0x3c`.
    speed: [i16; 2],
    /// `+0x38`: `Ground` as it left the hand.
    ground: i16,
    /// `+0x84`.
    fall: i16,
    /// `+0x79`.
    bounces: u8,
}

#[cfg(test)]
impl Magazine {
    /// One at rest there.
    pub(crate) fn at(matrix: Matrix) -> Self {
        Self {
            matrix,
            speed: [0; 2],
            ground: 0,
            fall: 0,
            bounces: 0,
        }
    }
}

impl Work {
    /// `Om_move`'s end with no `pOn_om`: `Status_flg` loses `0x0600`, which
    /// `Set_room` clears with `pOn_om` too.
    pub(crate) fn leave_object(&mut self) {
        self.status_flg &= !STATUS_ON_OBJECT;
    }

    /// `Player_set` (`0x4D93A0`), a start's, a load's and a change of
    /// character's: `Status_flg` starts over, the near-death reprieve with
    /// it, and the next reload drops a magazine if there's a round in the
    /// gun.
    pub(crate) fn player_set(&mut self, loaded: bool) {
        self.status_flg = 0;
        self.near_death = false;
        if loaded {
            self.fit_magazine();
        }
    }

    /// The gun has a magazine for the next reload to drop: `Player_set` with
    /// a round in it, and `St_exit` (`0x501FD1`) with a count in the held slot.
    pub(crate) fn fit_magazine(&mut self) {
        self.status_flg |= STATUS_MAGAZINE;
    }

    /// The move's `Rnd` draws the tick's owner makes after it, in
    /// `pl_mv05_w1_t2`'s order: `Weapon_at_ck`'s for the hit it found
    /// ([`crate::weapon2::hit_rolls`], the Beretta's and `hard_mode`'s, which
    /// `hard` and the room's code are for), then the splashes'
    /// ([`Self::water_draws`]).
    pub(crate) fn shot_draws(&mut self, rnd: &mut crate::zombie2::Rnd, hard: bool, room_code: u16) {
        if let Some(hit) = self.hit.as_mut() {
            crate::weapon2::hit_rolls(hit, rnd, hard, room_code);
        }
        self.water_draws(rnd);
    }

    /// The aim's splashes' `Rnd`, in the order the original draws it: two for
    /// each of `Pl_water`'s rings (its turn, then its size) and one for each
    /// hand's splash (its size). Nothing else in the move draws, so drawing
    /// after it keeps the order.
    pub(crate) fn water_draws(&mut self, rnd: &mut crate::zombie2::Rnd) {
        for draw in std::mem::take(&mut self.water_draws) {
            let Some(effect) = self.effects.get_mut(draw.effect) else {
                continue;
            };
            match draw.kind {
                Draw::Ring(ring) => {
                    let turn = u16::from(rnd.draw()) * 4;
                    effect.dir = (effect.dir as u16).wrapping_sub(turn) as i16;
                    let base = if ring < 2 { 0x818 } else { 0xC00 };
                    effect.size = u16::from(rnd.draw()) * 4 + base;
                }
                Draw::Hand => effect.size = u16::from(rnd.draw()) * 4 + 0x60C,
                Draw::Case => {
                    let turn = (u16::from(rnd.draw()) % 10 + 0x80) * 0x14;
                    effect.dir = effect.dir.wrapping_add(turn as i16);
                }
            }
        }
    }

    /// `Mag_down`, and where the magazine bounced this tick, for its sound.
    pub(crate) fn mag_down(&mut self, rnd: &mut crate::zombie2::Rnd) -> Option<[i32; 3]> {
        let magazine = self.magazine.as_mut()?;
        magazine.fall = magazine.fall.wrapping_add(0x14);
        magazine.matrix.t[1] += i32::from(magazine.fall);
        let ground = i32::from(magazine.ground);
        let mut bounced = None;
        if ground < magazine.matrix.t[1] {
            if magazine.bounces == 0 {
                self.magazine = None;
                return None;
            }
            magazine.matrix.t[1] = ground;
            magazine.bounces -= 1;
            magazine.fall = -(magazine.fall / 2);
            if rnd.draw() & 1 != 0 {
                magazine.speed = magazine.speed.map(|speed| -speed);
            }
            bounced = Some(magazine.matrix.t);
        }
        if magazine.bounces == 0 {
            magazine.matrix.m = mul_matrix(&rot_matrix([0x100, 0, 0]), &magazine.matrix.m);
            magazine.matrix.t[0] += i32::from(magazine.speed[0]);
            magazine.matrix.t[2] += i32::from(magazine.speed[1]);
        }
        bounced
    }
}

/// A held weapon's own part as the draw has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WeaponPart {
    pub(crate) world: Matrix,
    /// `Be_flg`'s `0x400`: the size it is drawn at.
    pub(crate) size: Option<[i16; 3]>,
    /// Its `0x8000`: it goes by its own place in the cut's view, and not by
    /// the player's.
    pub(crate) own_view: bool,
    /// It hangs on the hand, as a barrel does.
    pub(crate) on_hand: bool,
}

impl Work {
    /// The parts of the `weapon` that `id` holds past the one in the hand
    /// (`hand`, part 11 as it is drawn), in its file's order: the barrel, the
    /// magazine that fell out of it or the bolts. None for one that isn't
    /// drawn.
    pub(crate) fn weapon_parts(
        &self,
        id: u8,
        weapon: u8,
        hand: &Matrix,
    ) -> Vec<Option<WeaponPart>> {
        let part = |world| WeaponPart {
            world,
            size: None,
            own_view: false,
            on_hand: false,
        };
        if weapon == crate::bow2::BOW {
            let quiver = self.quiver.iter();
            let bolts = quiver.flat_map(crate::bow2::Quiver::drawn);
            return bolts
                .map(|bolt| {
                    bolt.map(|bolt| WeaponPart {
                        size: bolt.sized.then_some(crate::bow2::FLIGHT_SIZE),
                        own_view: bolt.own_view,
                        ..part(bolt.world)
                    })
                })
                .collect();
        }
        // Before the weapon's first `Player_move` it is as it was set up.
        let barrel = crate::barrel2::Barrel::held(self.barrel.clone(), id, weapon);
        let barrel = barrel.map(|barrel| WeaponPart {
            on_hand: true,
            ..part(barrel.world(hand))
        });
        vec![barrel.or(self.magazine.map(|magazine| part(magazine.matrix)))]
    }

    /// Each part's `Workm` on the pose, but a part that isn't drawn keeps the
    /// last one (Leon's head, once an ivy has bitten it off).
    fn compose_parts(&mut self) {
        let pose = &self.parts_pose;
        self.parts = pose.compose_drawn(&[], self.hidden_parts, &self.parts);
        self.parts_hidden = self.hidden_parts;
    }

    /// The player's neck joint as this frame's draw leaves it.
    pub fn draw_neck(&mut self) {
        self.keep_hidden_neck();
        self.neck.drawn_at = self.neck.position;
    }

    /// The head's part isn't drawn: its joint is where it last was.
    fn keep_hidden_neck(&mut self) {
        if self.hidden_parts & (1 << NECK_JOINT) != 0 && self.neck.drawn_at.is_some() {
            self.neck.position = self.neck.drawn_at;
        }
    }

    /// The root of `Joint_trans2`: `Cdir_y`, on the surface it walks on.
    pub(crate) fn body_rotation(&self, angle: u16) -> [[i16; 3]; 3] {
        let [x, z] = self.tilt;
        let turn = rot_matrix([x, angle as i16, z]);
        self.super_matrix
            .map_or(turn, |surface| mul_matrix(&surface, &turn))
    }

    /// The turn of `M` as this tick's move finds it: the last draw's
    /// (`Joint_trans2`), whatever has turned `Cdir` since. `angle` is for a
    /// body no draw has posed yet.
    pub(crate) fn m_turn(&self, angle: u16) -> [[i16; 3]; 3] {
        self.drawn_turn.unwrap_or_else(|| self.body_rotation(angle))
    }

    /// `pKage_work->pPos`: part 0's place, unless the stairs moved it.
    pub fn kage_pos(&self) -> Option<[i32; 3]> {
        self.kage_pos.or(self.root.map(|root| root.t))
    }

    /// `Game_loop`'s `Ground` of the player, before the draw composes part 0
    /// again: `Sca_ck_hit` with no reach at the shadow's `pPos`, `Kage_ofs`
    /// along `Cdir_y`.
    pub(crate) fn find_ground(
        &mut self,
        sca: Option<&crate::state::Sca>,
        objects: &[crate::objects::ObjectRecord],
        angle: u16,
    ) {
        let turn = rot_matrix([0, angle as i16, 0]);
        let ofs = i32::from(self.kage_ofs);
        let at = self.kage_pos.unwrap_or(self.kage_at);
        let at = [
            at[0] + i32::from(((i32::from(turn[0][0]) * ofs) >> 12) as i16),
            at[1],
            at[2] + i32::from(((i32::from(turn[2][0]) * ofs) >> 12) as i16),
        ];
        let mask = crate::sca::PLAYER_MASK;
        self.ground = crate::objects::sca_ck_hit(sca, objects, at, 0, mask).height as i16;
    }

    /// The draw has composed part 0, where the next one finds the ground. A
    /// player whose routines haven't run in the room has only the `root` the
    /// load's draw gave them ([`place_neck`]).
    pub(crate) fn keep_kage(&mut self) {
        let part0 = self.parts.first().copied().flatten().or(self.root);
        if let Some(part0) = part0 {
            self.kage_at = part0.t;
        }
    }
}

impl Default for Work {
    fn default() -> Self {
        Self {
            // An idling player a tick into `pl_mv_00`. A room's load starts
            // from `Pl_init`'s routines instead ([`Work::entering_room`]).
            shot_level: 0,
            shot_ticks: 0,
            attw: (0, 0),
            spent: 0,
            status_raise: 0,
            status_drop: 0,
            tama_count: 0,
            spark_target: None,
            view_released: false,
            shot_line: None,
            super_matrix: None,
            super_part: None,
            super_local: None,
            tilt: [0, 0],
            floor: 0,
            posed: false,
            first_move: false,
            holds_game: false,
            routine: [MODE_MOVE, MOVE_IDLE, 1, 0],
            move_no: IDLE_CLIPS[0],
            move_cnt: 1,
            hokan: FULL_BLEND - 1,
            bank: Bank::Weapon,
            hidden_parts: 0,
            unseen_parts: 0,
            hung: None,
            added_parts: 0,
            own_view_parts: 0,
            own_light_parts: 0,
            parts_restarted: false,
            spawned: false,
            pool: None,
            rest_turns: Vec::new(),
            root_turn: 0,
            parts_at: None,
            parts_angle: 0,
            parts_tilt: [0; 2],
            parts_hidden: 0,
            parts_pose: PoseTree::default(),
            drawn_parts: Vec::new(),
            drawn_turn: None,
            kami_rot05: false,
            hair: Default::default(),
            hair_yaws: [0; 2],
            sp_weight: 0,
            sp_timer3: 0,
            part_rgb: [DEFAULT_PART_RGB; 32],
            tofu_poison: 0,
            joint_offsets: Vec::new(),
            morphs: Vec::new(),
            meshes: Vec::new(),
            texture_shifts: Vec::new(),
            morphed: std::sync::OnceLock::new(),
            parts0_y: 0x1000,
            part0_y: None,
            lean: [0; 3],
            jseq2: None,
            held_turns: Vec::new(),
            aim_target: None,
            aimed_again: false,
            switch_ticks: 0,
            switch_at: [0; 3],
            key_trg: 0,
            check: false,
            be_flg: 1,
            held_by: None,
            held_kill: false,
            die_held_back: false,
            die_start: false,
            die_after_effects: false,
            turn_to: None,
            move_to: None,
            lift_to: None,
            key_or: 0,
            key_clear: 0,
            base: [0; 3],
            timers: [0; 3],
            at_em_flg: 0,
            atd: None,
            oba_ran: false,
            old: None,
            old_box: None,
            on_object: None,
            near_death: false,
            poisoned: false,
            poison_timer: 0,
            sounds: Vec::new(),
            hit: None,
            slash: Slash::default(),
            slash_blood: 0,
            slash_body: 0,
            slash_splashed: false,
            noise: 0,
            effects: Vec::new(),
            flame_light: false,
            water_draws: Vec::new(),
            water: 0,
            at_sce: crate::scd2::host::NO_AREA,
            d_life_u: 0,
            spd: [0; 3],
            spd_base: [0; 3],
            climb_dir: 0,
            sca_hit: false,
            timer1: 0,
            timer2: 0,
            back_look: false,
            back_wait: 0,
            item_window: false,
            now_seq: 0,
            kind: 0,
            sce_flg: 0,
            sce_flg_no: 0,
            sce_free: [0; 4],
            dest: [0; 2],
            stopped: [0; 4],
            root: None,
            parts: Vec::new(),
            kage_ofs: 0,
            kage_pos: None,
            kage_at: [0; 3],
            lit_at: None,
            ground: 0,
            damage_cnt: 0,
            status_flg: 0,
            sce_blood: None,
            magazine: None,
            barrel: None,
            quiver: None,
            fired: false,
            reloaded: false,
            neck: Neck {
                wait: NECK_WAIT_AT_START,
                ..Neck::default()
            },
        }
    }
}

impl Work {
    /// `Timer0` and `Timer1` (`+0x158`, `+0x15A`) as `Spl_Scenario`'s states
    /// have them: the second is the stairs'.
    pub(crate) fn scene_timers(&self) -> [i16; 2] {
        [self.timers[0] as i16, self.timer1]
    }

    pub(crate) fn set_scene_timers(&mut self, [timer0, timer1]: [i16; 2]) {
        self.timers[0] = timer0 as u16;
        self.timer1 = timer1;
    }

    /// `Pl_init` (`Set_room`'s `Player_move`, before the room's scripts):
    /// what a room's first tick of play starts from. It leaves the routines'
    /// first tick to the room's first live `Player_move`, a start's on its
    /// first tick ([`Work::first_move`]) and a door's after its settling
    /// tick, so a scene the load pass or that tick's scripts start on the
    /// player (`plc_motion`, `plc_dest`, `plc_stop`) finds `1, 0, 0, 0` and
    /// the blend at 0, and is run by the same `Player_move`.
    pub fn entering_room(&self) -> Self {
        Self {
            routine: [MODE_MOVE, MOVE_IDLE, 0, 0],
            hokan: 0,
            d_life_u: self.d_life_u,
            kind: self.kind,
            posed: self.posed,
            tama_count: self.tama_count,
            // `poison_status` and `poison_timer` are globals `Pl_init`
            // leaves alone.
            poisoned: self.poisoned,
            poison_timer: self.poison_timer,
            // Only `Player_set` gives the parts their colour back
            // (`PartsWork_link`) and clears the poison's blue.
            part_rgb: self.part_rgb,
            tofu_poison: self.tofu_poison,
            // The head's world position is the joints' last matrix, which a
            // room load leaves alone until the new room is drawn.
            neck: Neck {
                wait: self.neck.wait,
                position: self.neck.position,
                ..Neck::default()
            },
            first_move: self.first_move,
            drawn_turn: self.drawn_turn,
            hair: {
                let mut hair = self.hair.clone();
                hair.init();
                hair
            },
            // `Pl_init` clears only the parts' `Cdir`, not the body's, and
            // leaves their `Workm`: the room's first draw finds the ground
            // where the last room's left part 0.
            tilt: self.tilt,
            kage_at: self.kage_at,
            // `Pl_init` sizes `Atd[0]` but leaves where it stands: the bodies
            // the load's first move (`Em_init_move`) pushes out of the player
            // are pushed out of where the last room left it.
            atd: self.atd,
            // Nor does it write `Timer0` to `Timer2`.
            timers: self.timers,
            // `Set_room` clears only `Om_move`'s bits of `Status_flg`
            // (`0x4DE961`): the magazine, the aim's last tilt, the tick a
            // hit's end forgives and the near-death reprieve go through the
            // door ([`Work::player_set`]).
            status_flg: self.status_flg & !STATUS_ON_OBJECT,
            near_death: self.near_death,
            // The weapon's barrel stays as it is: only `Pl_weapon_ch` sets it
            // up again ([`Work::weapon_ch`]). A magazine that fell stays too,
            // but has come to rest before the aim that let it go can end.
            barrel: self.barrel.clone(),
            ..Self::default()
        }
    }

    /// `Pl_weapon_ch`: the held weapon's own parts are set up again, though it
    /// is the one already held.
    pub(crate) fn weapon_ch(&mut self) {
        self.barrel = None;
        self.magazine = None;
        self.quiver = None;
    }

    /// The rest of `Set_room`'s `Player_move` (`0x4DE9D2`), whose routine is
    /// `Pl_init`: `Pl_init` clears `Neck_flg`, so `Pl_neck` counts its wait
    /// down there too, once a load. A look that falls due then leaves the
    /// head on none: arklay takes it that no body is in play before the
    /// room's scripts and `Em_init_move` place them, so `pEnemy_neck` stays
    /// on the player, where `Pl_init` put it.
    pub fn load_pl_neck(&mut self) {
        if self.neck.wait != 0 {
            self.neck.wait -= 1;
        } else {
            self.neck.wait = NECK_WAIT;
        }
    }

    /// A room started on its own stands for the door of a warp out of a new
    /// game's first tick, whose load counts the look's wait down once more
    /// than the title's start does.
    pub fn start_by_door(&mut self) {
        self.load_pl_neck();
    }

    /// Whether the player is aiming (`pl_mv_05`), which raises `fg_status`'s
    /// `0x80` and so holds the cut on screen (`Re2State::view_held`).
    pub fn holds_view(&self) -> bool {
        self.aiming() && !self.view_released
    }

    /// The player is aiming, as after a tick of `pl_mv_05`.
    #[cfg(test)]
    pub(crate) fn aim_for_test(&mut self) {
        self.routine = [MODE_MOVE, MOVE_AIM, 0, 0];
    }

    /// `pl_mv_05` runs.
    fn aiming(&self) -> bool {
        self.routine[0] == MODE_MOVE && self.routine[1] == MOVE_AIM
    }

    /// The routines that raise `fg_status`'s `0x40` and leave it up for the
    /// next routine to drop ([`Work::holds_game`]).
    fn holds_game_now(&self) -> bool {
        self.aiming()
            || matches!(
                self.routine[0],
                MODE_DAMAGE | MODE_DEAD | MODE_HELD | MODE_HELD_DIE
            )
            || (self.routine[0] == MODE_MOVE && self.routine[1] == MOVE_0B)
    }

    /// The routines that hold `fg_status`'s `0x40` and drop it themselves on
    /// their last tick ([`Work::holds_game`]). The jump down doesn't raise it:
    /// the climb, the one routine that leads to it, has.
    fn holds_game_in_routine(&self) -> bool {
        self.routine[0] == MODE_MOVE
            && matches!(
                self.routine[1],
                MOVE_ITEM | MOVE_STAIRS | MOVE_CLIMB | MOVE_JUMP_DOWN
            )
    }

    /// On the stairs or jumping down off a box the collision tail runs
    /// neither the bodies' push nor the room's walls. A climb up a box is
    /// gated by its bits instead: `pl_mv_08` (`0x4DB670`) raises `Be_flg`'s
    /// 4 (no body push) as it starts and 8 (no walls) on clip frame 0x11,
    /// and drops both on 0x31 (Sherry's 0x77).
    pub fn climbing(&self) -> bool {
        self.routine[0] == MODE_MOVE
            && match self.routine[1] {
                MOVE_STAIRS => true,
                MOVE_JUMP_DOWN => self.routine[3] < 5,
                _ => false,
            }
    }

    /// The trace's `beh` and `as`, and its `mot` field: `Routine_2`, `Routine_3`,
    /// `Move_no`, `Move_cnt`, `Hokan_flg`, `D_life_u` and the speed.
    pub fn trace_fields(&self) -> ([u8; 2], [i32; 9]) {
        (
            [self.routine[0], self.routine[1]],
            [
                i32::from(self.routine[2]),
                i32::from(self.routine[3]),
                i32::from(self.move_no),
                i32::from(self.move_cnt),
                i32::from(self.hokan),
                i32::from(self.d_life_u),
                i32::from(self.spd[0]),
                i32::from(self.spd[1]),
                i32::from(self.spd[2]),
            ],
        )
    }
}

/// The clips and keyframes behind each [`Bank`].
#[derive(Clone, Copy)]
pub struct Banks<'a> {
    pub pld: (&'a [Clip], &'a [Keyframe]),
    pub weapon: (&'a [Clip], &'a [Keyframe]),
    pub room: (&'a [Clip], &'a [Keyframe]),
    pub held: (&'a [Clip], &'a [Keyframe]),
}

impl<'a> Banks<'a> {
    pub fn get(&self, bank: Bank) -> (&'a [Clip], &'a [Keyframe]) {
        match bank {
            Bank::Pld => self.pld,
            Bank::Weapon => self.weapon,
            Bank::Room => self.room,
            Bank::Held => self.held,
        }
    }
}

/// One tick's inputs from the rest of the game.
pub struct Tick<'a> {
    pub room: &'a RoomState,
    pub banks: Banks<'a>,
    pub skeleton: &'a Skeleton,
    /// The model's `pSa_dat` morphs, which shape a part and move its children.
    pub morphs: &'a [crate::model::PartMorph],
    pub input: Input,
    pub options: Options,
    /// The character id, `Id`.
    pub id: u8,
    pub life: i32,
    pub poisoned: bool,
    /// `fg_stop`'s top bit, which freezes the player's whole routine.
    pub stopped: bool,
    pub weapon: Weapon,
    /// `player_work`'s table of necks a `plc_neck` can aim at: the player, the
    /// second player, then the enemy slots.
    pub necks: Necks,
    /// What the shots and the aim see of the enemy slots.
    pub targets: &'a [crate::weapon2::Target],
    /// Who `Pl_neck` can look at, in its order: none while the room has no
    /// enemies.
    pub neck_targets: &'a [NeckTarget],
    /// `BYTE_00989eeb`: the room's enemies so far.
    pub enemies: u8,
    /// `fg_status`'s `0x2000`: last tick's `Om_move` pushed an object.
    pub pushing: bool,
    /// The room's objects (`pOm`), as last tick's `Om_move` left them: the
    /// climb onto one, standing on it, and the ground their tops make.
    pub objects: &'a [crate::objects::ObjectRecord],
    /// The other characters in play, for the climb's and the jump down's
    /// `Oma_obj_ck_all` (`character2::first_boxes`).
    pub bodies: &'a [crate::zombie2::Oba],
    /// `Key_trg`: the keys `Pad_set` saw go down this tick
    /// ([`crate::scd2::host::Re2State::set_key`]). Under an input stop it
    /// keeps only [`KEYS_IN_A_STOP`], and the tick the stop ends raises
    /// nothing, so a key held through the stop is no new press.
    pub key_trg: u16,
    /// The player's `Cdir_y` (`DAT_00989f66`) for a body that isn't the
    /// player: `Snd_se_walk` heads every walker's ripples by it, not by the
    /// walker's own. `None` in the player's own tick.
    pub player_angle: Option<u16>,
}

/// A body `Pl_neck` considers.
#[derive(Debug, Clone, Copy)]
pub struct NeckTarget {
    /// Its place in [`Necks`].
    pub index: usize,
    /// `Type`.
    pub kind: u16,
    pub pos: [i32; 3],
    pub neck: [i32; 3],
    /// `+0x1F0`: how far it was from the player when it last ran.
    pub distance: u32,
    /// `Life` (`+0x156`) and `Cdir_y`.
    pub life: i16,
    pub angle: u16,
}

/// The necks of [`Tick::necks`].
pub type Necks = [Option<[i32; 3]>; NECK_WORKS];
/// `player_work`, `splayer_work` and `enemy_work`'s 32 (room 40B's swarm
/// fills 24).
pub const NECK_WORKS: usize = 34;

/// The folder `Pl_weapon_ch` (`0x4D2D20`) reads character `id`'s PLW for
/// weapon `weapon` (`Type & 0xFFF`) from: Leon's for his alternates up to
/// 0xA, Claire's for hers up to 9, and the rest their own. Leon's 8 and 0xA
/// hold 8's handgun.
pub fn plw_holder(id: u8, weapon: u8) -> u8 {
    if matches!(id, 8 | 0xA) && weapon == 2 {
        8
    } else if id <= 0xA {
        id & 1
    } else {
        id
    }
}

/// The handguns' row's first byte of the table at `0x53A305` (`0x53A30B`):
/// 0x85 in the executable's data. The end of `Pl_weapon_ch` rewrites it on
/// every load of the handgun ([`Self::equip`]), and nothing puts it back,
/// so it lasts as long as the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandgunFrame(pub u8);

impl Default for HandgunFrame {
    fn default() -> Self {
        Self(0x85)
    }
}

impl HandgunFrame {
    /// `0x4D3010`, at the end of `Pl_weapon_ch` for character `id` holding
    /// `weapon`: the handgun ORs in 0x80, then Leon's 8 and 0xA make it 0x03.
    #[must_use]
    pub fn equip(self, id: u8, weapon: u8) -> Self {
        HandgunUpdate::equip(id, weapon).apply(self)
    }
}

/// What a run of `Pl_weapon_ch`'s loads does to [`HandgunFrame`], whatever
/// it was before: so loads made where the process's byte wasn't to hand (a
/// session's room boot, before the app gives it its statics) can be put on
/// it later, in order.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum HandgunUpdate {
    /// No load of the handgun.
    #[default]
    Keep,
    /// The handgun loaded, last by a character other than 8 or 0xA.
    Mark,
    /// The byte set outright: 0x03 by 8 or 0xA, 0x83 by another after them.
    Set(u8),
}

impl HandgunUpdate {
    /// One load of `weapon` by character `id`.
    pub fn equip(id: u8, weapon: u8) -> Self {
        if weapon != 2 {
            Self::Keep
        } else if matches!(id, 8 | 0xA) {
            Self::Set(0x03)
        } else {
            Self::Mark
        }
    }

    /// This, then `next`.
    #[must_use]
    pub fn then(self, next: Self) -> Self {
        match (self, next) {
            (update, Self::Keep) => update,
            (_, Self::Set(frame)) => Self::Set(frame),
            (Self::Set(frame), Self::Mark) => Self::Set(frame | 0x80),
            (_, Self::Mark) => Self::Mark,
        }
    }

    /// The byte after these loads, from `frame`.
    pub fn apply(self, frame: HandgunFrame) -> HandgunFrame {
        match self {
            Self::Keep => frame,
            Self::Mark => HandgunFrame(frame.0 | 0x80),
            Self::Set(set) => HandgunFrame(set),
        }
    }
}

/// What the player's `Type` and the inventory say about the held weapon.
#[derive(Debug, Default, Clone, Copy)]
pub struct Weapon {
    /// `Type & 0xFFF`.
    pub id: u8,
    /// `Tama_ck_i`: there is a round in it.
    pub loaded: bool,
    /// `Tama_reload_ck`: the inventory has its ammunition; down for the
    /// launchers, which are never reloaded whatever it holds.
    pub spare: bool,
    /// The rounds in it, for the bursts' `Tama_decrease_i`.
    pub rounds: u8,
    /// Its bit of the extras word (`0x98E9C4`) is up, with a slot holding
    /// it: `Tama_ck_i` finds it loaded and `Tama_decrease_i` takes nothing,
    /// the bursts' counter (`WORD_00691f8c`) untouched.
    pub infinite: bool,
    /// `fg_common`'s 0x7E (the status screen's MANUAL): the custom handgun
    /// fires one shot a press, not a burst.
    pub manual: bool,
    /// Nothing turns the player to an enemy, neither the raise nor the
    /// button that switches target: the extras word's lowest bit, or
    /// `fg_system`'s `0x40`, ARRANGE MODE's (its `0x800`, tested with it, is
    /// up from `Init_system` on).
    pub free_aim: bool,
    /// The handgun's first byte of `Self::frames`, as the process's loads
    /// of it left it.
    pub handgun: HandgunFrame,
}

impl Weapon {
    /// Whether [`Mover::pl_mv_aim`] handles it: the knife, the starting
    /// handguns, the magnums, the shotguns, the grenade launcher, the bowgun,
    /// the Colt S.A.A., the spark shot, the sub-machine gun, the flamethrower
    /// and the Beretta.
    fn aims(&self) -> bool {
        matches!(
            self.id,
            KNIFE
                | 2..=8
                | GRENADES..=crate::bow2::BOW
                | COLT
                | SPARK
                | SMG
                | FLAMETHROWER
                | ROCKET
                | GATLING
                | BERETTA
        )
    }

    /// `pl_mv05_w2_t1` doesn't tilt the gatling gun's hold either, though
    /// `pl_mv05_w1_t0` would let its raise tilt past frame 90.
    fn hold_tilts(&self) -> bool {
        self.tilts() && self.id != GATLING
    }

    /// `Tama_ck_i`'s `fg_status |= 0x800000`: the sub-machine gun and the
    /// rocket launcher at a count of `0xFF`, and the gatling gun, whose flag
    /// is always up.
    pub(crate) fn endless_flag(&self) -> bool {
        (matches!(self.id, SMG | ROCKET) && self.rounds == ENDLESS) || self.id == GATLING
    }

    /// `pl_mv05_w1_t0` and `pl_mv05_w1_t1` never tilt the spark shot or the
    /// rocket launcher.
    fn tilts(&self) -> bool {
        !matches!(self.id, SPARK | ROCKET)
    }

    /// `pl_mv05_w1_t2` looks for a body itself (`Weapon_at_ck`): not with the
    /// launchers and the bowgun, whose shot is what they fire, nor with the
    /// rocket launcher, whose sequence (`0x53984c`) only waits.
    fn looks(&self) -> bool {
        !self.shoots_effects() && self.id != ROCKET
    }

    /// `pl_mv05_w_tbl`'s `pl_mv05_w3`: the spark shot shares the handguns'
    /// raise, lowering, reload and lock and the bursts' hold, but fires its
    /// own way (`pl_mv05_w3_t2`), and never tilts.
    fn sparks(&self) -> bool {
        self.id == SPARK
    }

    /// `pl_mv05_w_tbl`'s `pl_mv05_w2`: the sub-machine gun and the
    /// flamethrower share the handguns' raise, lowering and lock, but hold,
    /// fire and reload on their own clips.
    fn bursts(&self) -> bool {
        matches!(self.id, SMG | FLAMETHROWER)
    }

    /// The hold's clips, by tilt.
    fn hold_clips(&self) -> [u8; 3] {
        if self.bursts() || self.sparks() || self.id == GATLING {
            BURST_HOLD_CLIPS
        } else {
            AIM_HOLD_CLIPS
        }
    }

    fn reload_clip(&self) -> u8 {
        if self.bursts() {
            BURST_RELOAD_CLIP
        } else {
            AIM_RELOAD_CLIP
        }
    }

    /// `At_tbl_top`'s sequence for a burst: the record and the ticks it
    /// lasts. A record of 0xFF waits, 0xFE starts again, and a count of 0xFF
    /// ends it. The sub-machine gun looks on every third tick; the
    /// flamethrower's never looks (its flames do).
    fn burst_sequence(&self) -> &'static [(u8, u8)] {
        if self.id == SMG {
            &[(0, 1), (0xFF, 2), (0xFE, 0xFF)]
        } else if self.id == GATLING {
            // `0x539DBC`'s bytes `00 02 ff 01 fe ff`: it looks on two
            // ticks in three.
            &[(0, 2), (0xFF, 1), (0xFE, 0xFF)]
        } else if self.id == CUSTOM_HANDGUN {
            // The handguns' `0x539B24`, `00 01 00 ff`: it looks on the
            // shot's first tick, then waits.
            &[(0, 1), (0, 0xFF)]
        } else {
            &[(0, 0xFF)]
        }
    }

    /// `pl_mv05_w1_t2` looks for no body itself with the launchers and the
    /// bowgun: what they fire does.
    fn shoots_effects(&self) -> bool {
        matches!(self.id, GRENADES..=0xC)
    }

    /// `pl_mv05_tbl`'s `pl_mv05_w0` (`0x4d4b20`): the knife shares the
    /// handguns' routines but the attack.
    fn is_knife(&self) -> bool {
        self.id == KNIFE
    }

    /// `DAT_0053A305`'s row of its three, each frame past which something is
    /// allowed: tilting down, tilting up, and stopping a shot. The first two
    /// keep a bit that chooses `Foot_set_pl`'s leg.
    fn frames(&self) -> [u8; 3] {
        match self.id {
            KNIFE => [0x85, 0x85, 0x32],
            5 => [0x85, 0x87, 25],
            6 => [0x85, 0x87, 35],
            7 => [7, 10, 28],
            8 => [0x88, 0x8A, 35],
            GRENADES..=ACID_ROUNDS => [0x8A, 0x8C, 26],
            crate::bow2::BOW => [0x86, 0x87, 10],
            COLT => [0x85, 0x86, 5],
            SMG | FLAMETHROWER => [0x87, 0x88, 0],
            SPARK => [0x9E, 0x9E, 0x1E],
            ROCKET => [0x9E, 0x9E, 0x5A],
            GATLING => [0x5A, 0x5A, 0x5A],
            CUSTOM_HANDGUN => [0x85, 0x87, 15],
            2 => [self.handgun.0, 0x87, 8],
            // The other handguns' and the Beretta's.
            _ => [0x85, 0x87, 8],
        }
    }

    /// `pl_mv05_w1_t0`'s step of the turn to who it's aiming at.
    fn enemy_turn(&self) -> i32 {
        if self.id == COLT {
            COLT_ENEMY_TURN
        } else {
            AIM_ENEMY_TURN
        }
    }

    fn tilt_down_frame(&self) -> u8 {
        self.frames()[0] & 0x7F
    }

    fn tilt_up_frame(&self) -> u8 {
        self.frames()[1] & 0x7F
    }

    fn fire_cancel_frame(&self) -> u8 {
        self.frames()[2]
    }

    /// `Foot_set_pl`'s chain for this weapon, for a character of id `id`.
    fn foot_chain(&self, id: u8) -> &'static [usize; 5] {
        if self.frames()[usize::from(id & 1)] & 0x80 != 0 {
            &AIM_FOOT_CHAIN
        } else {
            &AIM_OTHER_FOOT_CHAIN
        }
    }

    /// `At_tbl_top`'s sequence: a bit for each tick of a shot, the lowest first,
    /// on which it looks for a body.
    fn shot_ticks(&self) -> u8 {
        match self.id {
            6 => 0b111,
            7 => 0b1_0101,
            8 => 0b101_0101,
            _ => 1,
        }
    }

    /// The hand's point and calls of `pl_wNN_t2_move` on a frame of its clip.
    fn shot_effects(&self, frame: u8) -> &'static [ShotEffect] {
        const CASE: [ShotCall; 3] = [
            (0x308_0900, None),
            (0x308_0900, None),
            (0x200_0900, Some(0x694)),
        ];
        const MAGNUM_CASE: &[ShotEffect] = &[ShotEffect {
            point: [0x14A, 0x32, 0],
            calls: &CASE,
        }];
        const SHOTGUN_CASE: &[ShotEffect] = &[ShotEffect {
            point: [0xB8, 0x22E, -0x50],
            calls: &[(0x308_0D00, None), (0x202_0900, Some(0x514))],
        }];
        const SHOTGUN_SMOKE: &[ShotEffect] = &[ShotEffect {
            point: [0xB8, 0x21A, -0x50],
            calls: &[(0x308_0D00, None)],
        }];
        match (self.id, frame) {
            // `pl_w02_t2_move`, which the Beretta shares.
            (2 | 3 | BERETTA, 1) => &[ShotEffect {
                point: [0x8A, 0x267, 8],
                calls: &[(0x30A_0E00, None), (0x100_0E00, None)],
            }],
            // `FUN_004d6560`: the flash, the smoke and their glow up the
            // barrel, then [`COLT_SMOKE_3D`].
            (COLT, 2) => &[
                ShotEffect {
                    point: [0x82, 0x2DA, 0],
                    calls: &[(0x100_1000, None)],
                },
                ShotEffect {
                    point: [0x82, 0x118, 0],
                    calls: &[
                        (0x104_1000, None),
                        (0x106_1000, Some(0x800)),
                        (0x30A_0C00, None),
                    ],
                },
                ShotEffect {
                    point: [0x82, 0x33E, 0],
                    calls: &[(0x30C_1000, None)],
                },
            ],
            (2 | BERETTA, 3) => &[ShotEffect {
                point: [0x15E, 0x28, -15],
                calls: &[
                    (0x308_0900, None),
                    (0x308_0900, None),
                    (0x200_0700, Some(0x514)),
                ],
            }],
            // `pl_w04_t2_move`: the flash on each shot's frame, the case on
            // each shot's third.
            (CUSTOM_HANDGUN, 1 | 4 | 7) => &[ShotEffect {
                point: [0x78, 600, -0x8A],
                calls: &[(0x30A_0D00, None), (0x100_0D00, None)],
            }],
            (CUSTOM_HANDGUN, 3 | 6 | 10) => &[ShotEffect {
                point: [0xA0, 200, 0x3C],
                calls: &[
                    (0x308_0900, None),
                    (0x308_0900, None),
                    (0x200_0700, Some(0x514)),
                ],
            }],
            (3, 3) => &[ShotEffect {
                point: [0xA0, 200, 0x3C],
                calls: &[
                    (0x308_0900, None),
                    (0x308_0900, None),
                    (0x200_0700, Some(0x514)),
                ],
            }],
            (5, 1) => &[ShotEffect {
                point: [0x6E, 0x29E, -10],
                calls: &[(0x30A_1400, None), (0x100_1D00, None)],
            }],
            (6, 1) => &[
                ShotEffect {
                    point: [0x82, 900, -10],
                    calls: &[(0x30A_1800, None), (0x100_2000, None)],
                },
                ShotEffect {
                    point: [0x82, 0x44C, -10],
                    calls: &[(0x102_3000, None)],
                },
            ],
            (5 | 6, 4) => MAGNUM_CASE,
            (7, 1) => &[
                ShotEffect {
                    point: [0x96, 0x514, 0],
                    calls: &[(0x100_1D00, None), (0x104_1000, None), (0x30C_1800, None)],
                },
                ShotEffect {
                    point: [0x96, 0x708, 0],
                    calls: &[(0x30E_1000, None), (0x102_5000, None)],
                },
                ShotEffect {
                    point: [0x96, 0x8FC, 0],
                    calls: &[(0x30E_1D00, None)],
                },
            ],
            (0xA | ACID_ROUNDS, 1) => &[ShotEffect {
                point: GRENADE_MUZZLE,
                calls: &[
                    (0x100_2000, None),
                    (0x20C_1000, Some(0)),
                    (0x308_1200, None),
                ],
            }],
            // `pl_w11_t2_move`: the flash, the rocket along the body's
            // facing and the smoke at the muzzle, and smoke out of the back.
            (ROCKET, 1) => &[
                ShotEffect {
                    point: [0, 0x44C, 0],
                    calls: &[
                        (0x100_2000, None),
                        (0x20D_1000, Some(0)),
                        (0x30A_1A00, None),
                    ],
                },
                ShotEffect {
                    point: [300, -900, 0],
                    calls: &[(0x30A_1500, None)],
                },
            ],
            (7, 0x1A) | (8, 5) => SHOTGUN_CASE,
            (7, 0x1B) | (8, 6) => SHOTGUN_SMOKE,
            (8, 1) => &[
                ShotEffect {
                    point: [0x30C, 0x532, 0],
                    calls: &[
                        (0x100_2900, None),
                        (0x104_1600, None),
                        (0x105_4000, None),
                        (0x30C_1600, None),
                    ],
                },
                ShotEffect {
                    point: [0x3BF, 0x65E, 0],
                    calls: &[(0x30E_0E00, None), (0x104_1800, None)],
                },
                ShotEffect {
                    point: [0x4E5, 0x852, 0],
                    calls: &[(0x30E_1600, None), (0x103_5900, None), (0x104_1A00, None)],
                },
                ShotEffect {
                    point: [0x646, 0xAAA, 0],
                    calls: &[(0x30E_2000, None)],
                },
            ],
            _ => &[],
        }
    }
}

/// One point of a `pl_wNN_t2_move`, and the `Esp_call`s made at it.
struct ShotEffect {
    point: [i32; 3],
    calls: &'static [ShotCall],
}

/// An `Esp_call`'s word of kind, row and size, and what to add to the player's
/// facing for its direction.
type ShotCall = (u32, Option<i16>);

/// The head where the render's joint matrices put it on the pose on screen,
/// with the routines not run: a door's last frame draws the new room. So does
/// a player with no parts yet get their part 0, which the shadow follows.
pub fn place_neck(work: &mut Work, player: &mut PlayerState, tick: &Tick<'_>) {
    let pos = player.pos;
    let mover = &mut Mover {
        work,
        player,
        tick,
        rnd: crate::zombie2::Rnd::default(),
        arrived: None,
        stairs: None,
        scene_climb: None,
    };
    mover.place_neck();
    if mover.work.parts.is_empty() {
        mover.work.root = mover.part_matrix(0);
    }
    work.neck.body = Some(pos);
}

/// `Kami_rot05` (`0x4B3FE0`), the hair's swing that `Op_PartsSort05` and
/// `Op_PartsSort06` run for a scene's Claire (`Spl_mv51`) or Sherry: whoever
/// it swings, it composes the player's part 8 `Workm` (`+0x5C`, the head)
/// from the player's `M` (`pPl + 0x24`), whose turn is the last draw's and
/// whose place is `Pos` now, and the pose's parts 0 and 8. A room load's
/// `Em_init_move` runs it while the door plays and no draw follows: room
/// 400's Claire puts Sherry's head over the scene's `pos_set` from the load.
pub fn kami_rot05_neck(work: &mut Work, player: &mut PlayerState, tick: &Tick<'_>) {
    let turn = work.m_turn(player.angle);
    let head = Mover {
        work: &mut *work,
        player,
        tick,
        rnd: crate::zombie2::Rnd::default(),
        arrived: None,
        stairs: None,
        scene_climb: None,
    }
    .chain_matrix_turned(&[0, NECK_JOINT], turn);
    if let Some(head) = head {
        work.neck.position = Some(head.t);
    }
}

/// The pose on the joints before the player's first tick of play. A started
/// room's joints were never posed, and the clip blend its first `Player_move`
/// starts eases out of this pose: `Pl_init`'s idle frame ([`idle_pose`]),
/// which is the one on the joints whatever clip and count a script of the
/// load or of the first tick has set (`plc_motion`, `plc_cnt`). Once per
/// player; a door keeps the last room's pose ([`Work::entering_room`]).
pub fn seed_pose(work: &mut Work, player: &mut PlayerState, tick: &Tick<'_>) {
    if std::mem::replace(&mut work.posed, true) {
        return;
    }
    let (clips, keyframes) = tick.banks.get(Bank::Weapon);
    if let Some(pose) = idle_pose(clips, keyframes) {
        player.anim.set_applied_pose(Some(pose.clone()));
    }
}

/// `Player_move`. The result is the room flag a finished scripted walk raises.
pub fn player_move(
    work: &mut Work,
    player: &mut PlayerState,
    tick: &Tick<'_>,
    rnd: &mut crate::zombie2::Rnd,
) -> Option<u8> {
    player_move_with(work, player, tick, rnd, None)
}

/// [`player_move`] for a scene character whose `Spl_Scenario` states can
/// climb and jump down (`scene_climb`).
pub(crate) fn player_move_with<'a>(
    work: &'a mut Work,
    player: &'a mut PlayerState,
    tick: &'a Tick<'_>,
    rnd: &mut crate::zombie2::Rnd,
    scene_climb: Option<&'a mut dyn SceneClimb>,
) -> Option<u8> {
    work.key_trg = tick.key_trg;
    work.check = false;
    if tick.stopped {
        draw_stopped(work, player, tick);
        return None;
    }
    work.neck.moved = false;
    let held_game = work.holds_game_now();
    if work.routine[0] == MODE_MOVE && work.routine[1] <= MOVE_ROTATE && work.routine[2] == 0 {
        work.status_drop |= STATUS_GAME_HOLD;
    }
    if work.damage_cnt & !DAMAGE_LOCK != 0 {
        work.damage_cnt -= 1;
    }
    work.noise &= 0xE0;
    let mut mover = Mover {
        work,
        player,
        tick,
        rnd: *rnd,
        arrived: None,
        stairs: None,
        scene_climb,
    };
    match mover.work.routine[0] {
        MODE_MOVE => mover.pl_move(),
        MODE_DAMAGE => mover.pl_damage(),
        MODE_DEAD => mover.pl_die(),
        MODE_DEAD_BODY => mover.pl_dead(),
        MODE_SCENARIO => mover.scenario(),
        _ => {}
    }
    // The jump down takes `nFloor` from the height.
    if mover.work.routine[0] == MODE_MOVE && mover.work.routine[1] == MOVE_JUMP_DOWN {
        mover.work.floor = crate::sca::floor_toward_zero(mover.player.pos[1]);
    }
    mover.pl_neck();
    mover.rot_neck();
    mover.work.neck.body = Some(mover.player.pos);
    mover.work.root = mover.part_matrix(0);
    mover.latch_parts();
    mover.work.holds_game =
        held_game || mover.work.holds_game_now() || mover.work.holds_game_in_routine();
    *rnd = mover.rnd;
    mover.arrived
}

/// `Oba_ck_em` and `Sca_ck_em` push the player after `Rot_neck`, and the
/// head's `+0x5C` is on the pushed body: move the head by what the pushes
/// moved the body since it was placed, a slope's height (`Sca_hit_slope`)
/// included. `Game_loop`'s `Joint_trans2` draws the parts after the pushes
/// too, so the parts' `Workm` (`Work::parts`) moves with them.
pub fn follow_pushes(work: &mut Work, pos: [i32; 3]) {
    let Some(body) = work.neck.body else {
        return;
    };
    let by: [i32; 3] = std::array::from_fn(|axis| pos[axis] - body[axis]);
    // Part 0 goes with the others, once there are any.
    let root = work.root.as_mut().filter(|_| work.parts.is_empty());
    for at in work
        .neck
        .position
        .iter_mut()
        .chain(root.map(|root| &mut root.t))
    {
        for (axis, by) in at.iter_mut().zip(by) {
            *axis += by;
        }
    }
    work.neck.body = Some(pos);
    let angle = work.parts_angle;
    move_parts(work, pos, angle);
}

/// A stopped tick, held or not: `Player_move` returns at once, and the head
/// isn't placed, but it is on the body the tick's pushes move (`Die`'s slow
/// motion, which stops two ticks in three while an enemy's boxes still push
/// the dead player). What moved the body before the tick (a door's new
/// position, for one) it doesn't follow, but for this tick's scripts and
/// enemies: `Joint_trans2` draws the player where a `pos_set` puts it (room
/// 213's scene, which raises the stop on the same pass) or an enemy's move
/// does (Mr. X's end in room 702, likewise).
fn draw_stopped(work: &mut Work, player: &mut PlayerState, tick: &Tick<'_>) {
    if std::mem::take(&mut work.neck.moved) {
        place_neck(work, player, tick);
    }
    work.neck.body = Some(player.pos);
    latch_stopped(work, player, tick);
}

/// `Joint_trans2` draws the player on a stopped tick too: the pose holds, and
/// the parts' `Workm` are on where the body is.
fn latch_stopped(work: &mut Work, player: &mut PlayerState, tick: &Tick<'_>) {
    Mover {
        work,
        player,
        tick,
        rnd: crate::zombie2::Rnd::default(),
        arrived: None,
        stairs: None,
        scene_climb: None,
    }
    .latch_parts();
}

/// `Joint_trans2`'s draw of a scene character: every part's `Workm` on the
/// pose as its tick and the pushes left it, what another work hung on one of
/// its parts composes on (G1's part 0x12 on Ben's part 8).
pub(crate) fn latch_drawn(work: &mut Work, player: &mut PlayerState, tick: &Tick<'_>) {
    latch_stopped(work, player, tick);
}

/// `Pl_before`, `Game_loop`'s call before it draws the player: the hair
/// swings from the parts' places this tick. `Op_PartsSort05` (Claire's) and
/// `Op_PartsSort06` compose the part it hangs from again whether the draw does
/// or not, so a head bitten off goes on with the body, and from the body's pose
/// though the draw hangs it on another work's (`hang_part`): the ponytail of
/// a head on G4's claw swings by the body.
pub fn swing_player_hair(work: &mut Work, angle: u16, hair: Option<Hair>) {
    let mut parent = hair.and_then(|hair| work.workm(hair.parent()));
    if let Some(part) = hair.map(Hair::parent)
        && let Some(posed) = work.parts_pose.on_first(part)
    {
        let bit = 1 << part;
        if work.hidden_parts & bit != 0
            && let Some(world) = work.parts.get_mut(part)
        {
            *world = Some(posed);
            parent = Some(posed);
            // Her neck joint's place is that part's `Workm`.
            if part == NECK_JOINT {
                work.neck.position = Some(posed.t);
                work.neck.drawn_at = work.neck.position;
            }
        } else if work.hung.is_some_and(|hung| usize::from(hung.part) == part) {
            // The draw, which comes after, puts the head back on its claw.
            parent = Some(posed);
        }
    }
    let yaw = hair_yaw(hair, work.hair_yaws, angle);
    work.hair.swing(hair, parent, yaw);
}

/// `Spl_mv51` or `Spl_mv45` in a scene character's own move: the hair swings
/// from where its pose has it before the room pushes it.
pub(crate) fn swing_character_hair(
    work: &mut Work,
    player: &mut PlayerState,
    tick: &Tick<'_>,
    hair: Option<Hair>,
) {
    Mover {
        work,
        player,
        tick,
        rnd: crate::zombie2::Rnd::default(),
        arrived: None,
        stairs: None,
        scene_climb: None,
    }
    .swing_hair(hair);
}

/// The way the hair faces: `Op_PartsSort05` adds part 8's yaw to part 0's
/// and the body's, `Op_PartsSort06` doesn't.
fn hair_yaw(hair: Option<Hair>, [root, head]: [i16; 2], angle: u16) -> i16 {
    let yaw = root.wrapping_add(angle as i16);
    match hair {
        Some(Hair::Ponytail) => yaw.wrapping_add(head),
        _ => yaw,
    }
}

/// Extreme Battle's door (`Ex_door`) starts a clip of the bank the
/// player's routines play from (`pKan_t_ptr`, the held weapon's):
/// `Move_no`, `Move_cnt` 0 and `Hokan_flg`, the routines left as they
/// stand.
pub fn ex_door_clip(work: &mut Work, clip: u8, blend: u8) {
    work.bank = Bank::Weapon;
    work.move_no = clip;
    work.move_cnt = 0;
    work.hokan = blend;
}

/// `Ex_door`'s `Joint_move` of the player with `late` as its `Late_flg`.
pub fn ex_door_joint(work: &mut Work, player: &mut PlayerState, tick: &Tick<'_>, late: u16) {
    Mover::new(work, player, tick).joint_move_late_reversed(late, false);
}

/// `Ex_door`'s `Joint_trans2` of the player: every part's `Workm` on the
/// pose, which its camera's next step reads part 0's place from, the head's
/// among them.
pub fn ex_door_draw(work: &mut Work, player: &mut PlayerState, tick: &Tick<'_>) {
    latch_stopped(work, player, tick);
    Mover::new(work, player, tick).place_neck();
}

/// The parts' `Workm` move with the body to `pos` and turn to `angle`, as the
/// draw after the pushes, the enemies and the scripts composes them there
/// (the alligator turns the player in its jaws): what an effect on a part
/// follows (`Effects::anchors`). The bowgun's bolts still on it follow the
/// hand, and the player's shadow part 0: `Game_loop` calls `MulKage` after it.
pub fn move_parts(work: &mut Work, pos: [i32; 3], angle: u16) {
    let Some(at) = work.parts_at else {
        return;
    };
    let turned = angle != work.parts_angle || work.tilt != work.parts_tilt;
    let posed = !work.parts_pose.local.is_empty();
    // One hidden now stays, and one hidden until now is drawn where it is.
    let hidden = work.hidden_parts | work.parts_hidden != 0;
    if posed && (turned || hidden) {
        let turn = work.body_rotation(angle);
        work.parts_pose.place(turn, pos);
        work.compose_parts();
        work.parts_angle = angle;
        work.parts_tilt = work.tilt;
        work.drawn_turn = Some(turn);
    } else {
        let by: [i32; 3] = std::array::from_fn(|axis| pos[axis] - at[axis]);
        for part in work.parts.iter_mut().flatten() {
            for (axis, by) in part.t.iter_mut().zip(by) {
                *axis += by;
            }
        }
    }
    work.parts_at = Some(pos);
    if let Some(&Some(part0)) = work.parts.first() {
        work.root = Some(part0);
    }
    if let Some(quiver) = &mut work.quiver
        && let Some(Some(hand)) = work.parts.get(SHOT_PART)
    {
        quiver.follow(hand);
    }
}

/// `Joint_trans2` of the player with a part [`Work::hung`] on another work's,
/// whose `Workm` is `on`: the player is drawn before the enemies, so it is the
/// one that work's last draw left. The part keeps its own turn, and takes the
/// ones under it along. For after [`move_parts`].
pub(crate) fn hang_part(work: &mut Work, on: Option<Matrix>) {
    let (Some(hung), Some(on), Some(at)) = (work.hung, on, work.parts_at) else {
        return;
    };
    let part = usize::from(hung.part);
    let turn = work.body_rotation(work.parts_angle);
    let pose = &mut work.parts_pose;
    let Some(Some(local)) = pose.local.get_mut(part) else {
        return;
    };
    local.t = hung.at;
    pose.place(turn, at);
    pose.hang(part, on);
    work.compose_parts();
    if part == NECK_JOINT {
        work.neck.position = work.workm(part).map(|head| head.t);
    }
}

/// A driver's warp puts the player at `pos` with their parts, where a
/// script's `pos_set` leaves the parts for the next draw to move: an aiming
/// player's planted foot would take the body straight back
/// ([`Mover::planted_foot`]).
pub(crate) fn warp_parts(work: &mut Work, pos: [i32; 3]) {
    let angle = work.parts_angle;
    move_parts(work, pos, angle);
}

/// Ada's pendant as the player, just past her skeleton
/// ([`crate::hair2::hang_pendant`]).
pub(crate) const PENDANT_PART: usize = crate::hair2::FIRST_PART;

/// `Pl_init`: Ada wears her pendant once `fg_scenario`'s 0x50 is up, which
/// room 30B's scene raises in scenario B. Nobody else's part there is a pendant.
pub(crate) fn wear_pendant(re2: &mut crate::scd2::host::Re2State) {
    let bit = 1 << PENDANT_PART;
    let ada = re2.pl_id == crate::game::pl_change2::ADA;
    if !ada || re2.flag(crate::scd2::host::SCENARIO_BANK, 0x50) {
        re2.player.hidden_parts &= !bit;
    } else {
        re2.player.hidden_parts |= bit;
    }
}

/// `Pl_init` (`0x4D9940`), as game mode 3 runs it when the status screen
/// closes (`0x4C000D` zeroes the routines first): the move starts again from
/// routine 1, 0, 0, 0 and clip 2 of the player's own bank, whose first frame
/// `Joint_move` plays at once, unblended, so `Move_cnt` is 1. The head looks
/// ahead again, and `pEnemy_ptr` is the player's own work. The engine poses
/// that frame on the same tick ([`pose_init`]).
pub fn pl_init(work: &mut Work) {
    if let Some(quiver) = &mut work.quiver {
        quiver.clear();
    }
    work.routine = [MODE_MOVE, 0, 0, 0];
    work.damage_cnt = 0;
    work.sce_flg = 0;
    work.aim_target = None;
    work.bank = Bank::Pld;
    work.move_no = 2;
    work.move_cnt = 1;
    work.hokan = 0;
    work.neck.flags = 0;
    work.neck.joint = None;
    work.neck.turn = [0; 2];
    work.neck.target = None;
    work.hair.init();
}

/// `Pl_init`'s `Joint_move`: the joints take clip 2's first frame, which the
/// next clip's blend then starts from, and the head is placed on it.
pub fn pose_init(work: &mut Work, player: &mut PlayerState, tick: &Tick<'_>) {
    let (clips, keyframes) = tick.banks.get(Bank::Weapon);
    if let Some(pose) = idle_pose(clips, keyframes) {
        player.anim.set_applied_pose(Some(pose.clone()));
    }
    place_neck(work, player, tick);
    // The reset pose's draw leaves every part's `Workm` on it, which an
    // `Esp_call` on a part copies before the next `Player_move`.
    Mover {
        work,
        player,
        tick,
        rnd: crate::zombie2::Rnd::default(),
        arrived: None,
        stairs: None,
        scene_climb: None,
    }
    .latch_parts();
}

/// The rest of game mode 3's `Player_move` on a screen's return (`0x4C000D`),
/// after [`pl_init`]: `Pl_neck` and `Rot_neck` run on `Pl_init`'s pose as on
/// any tick, so the look's wait counts down, and a look that falls due finds
/// the room's bodies where the screen left them.
pub fn return_pose(work: &mut Work, player: &mut PlayerState, tick: &Tick<'_>) {
    let (clips, keyframes) = tick.banks.get(Bank::Weapon);
    if let Some(pose) = idle_pose(clips, keyframes) {
        player.anim.set_applied_pose(Some(pose.clone()));
    }
    let mut mover = Mover::new(work, player, tick);
    mover.pl_neck();
    mover.rot_neck();
    pose_init(work, player, tick);
}

/// The idle's first frame, clip 2 of the weapon's bank (`pSub0_kan_t_ptr`),
/// where `Pl_init` stands the player: at a new game, through a door and when
/// the get-item window closes. Leon's handgun has his skeleton's own root
/// and no turn on the parts down to the head; Claire's (`PL01W03`'s keyframe
/// 50) stands her 14 units higher than her skeleton's root and rolls her hips.
pub fn idle_pose<'k>(clips: &[Clip], keyframes: &'k [Keyframe]) -> Option<&'k Keyframe> {
    let frame = clips.get(2)?.frames.first()?;
    keyframes.get(usize::from(frame.keyframe))
}

/// `Player_move` (`0x4D97B0`) from `Pl_init`'s routines, as game mode 3 runs
/// it on a screen's return: the noise's low bits go, TO-FU takes his colour,
/// the poison its step, and routine 0, 0 is `Pl_init`, which zeroes
/// `Damage_cnt`. Its `fg_status &= !0x80` isn't modelled here.
pub fn return_move(work: &mut Work, id: u8, life: &mut i16, max_life: i16) {
    work.noise &= 0xE0;
    tofu_colour(work, id, *life, max_life);
    poison_tick(work, life);
    pl_init(work);
}

/// `Player_move`'s colour for TO-FU (`Id` 0xD), before the poison's step: he
/// is all part 0, whose green and blue fall with his life, to none once it is
/// below 0, over a red that stays. Every other tick (by the `Move_cnt` the
/// last one left) the poison adds one to its blue, up to 0x40, and once
/// cured takes one back.
pub fn tofu_colour(work: &mut Work, id: u8, life: i16, max_life: i16) {
    if id != crate::game::pl_change2::TOFU {
        return;
    }
    let shade = if life < 0 {
        0
    } else {
        ((i32::from(life) << 15) / i32::from(max_life.max(1))) as u32 >> 8
    };
    if work.move_cnt & 1 == 0 {
        work.tofu_poison = if work.poisoned {
            (work.tofu_poison + 1).min(0x40)
        } else {
            work.tofu_poison.saturating_sub(1)
        };
    }
    work.part_rgb[0] = (shade << 8 | shade) * 0x100 + 0x80 + u32::from(work.tofu_poison) * 0x1_0000;
}

/// `Player_move`'s poison, before its routine: while `poison_status` is set,
/// a life each time `poison_timer` runs out, never the last one.
pub fn poison_tick(work: &mut Work, life: &mut i16) {
    if !work.poisoned {
        return;
    }
    let left = work.poison_timer;
    work.poison_timer = left.wrapping_sub(1);
    if left == 0 {
        work.poison_timer = 0x1E;
        if *life > 1 {
            *life -= 1;
        }
    }
}

/// `Sce_poison_clr` (`0x4E90E0`): `poison_status` and `poison_timer` go, and
/// the work's four routines are written as one word, 1: the idle starts
/// again from its first state, whatever the player was doing.
pub fn poison_clr(work: &mut Work) {
    work.poisoned = false;
    work.poison_timer = 0;
    work.routine = [MODE_MOVE, MOVE_IDLE, 0, 0];
}

/// `Player_move` while an enemy has hold of the player (`Pl_Em_damage`,
/// `Pl_Em_die`), whose states draw `Rnd`.
pub fn player_held(
    work: &mut Work,
    player: &mut PlayerState,
    tick: &Tick<'_>,
    held: &mut Held<'_>,
) {
    if tick.stopped {
        // The slow motion of a death in a zombie's hold (room 20A).
        draw_stopped(work, player, tick);
        return;
    }
    work.neck.moved = false;
    if work.damage_cnt & !DAMAGE_LOCK != 0 {
        work.damage_cnt -= 1;
    }
    work.noise &= 0xE0;
    // `Pl_Em_damage` and `Pl_Em_die` raise `fg_status`'s `0x40` on every
    // held tick, the free tick included, so START is refused from the tick
    // after the grab until the tick after the free ([`Work::holds_game`]).
    work.holds_game = true;
    work.be_flg &= !4;
    let mut mover = Mover::new(work, player, tick);
    mover.em10_held(held);
    mover.pl_neck();
    mover.rot_neck();
    mover.work.neck.body = Some(mover.player.pos);
    mover.work.root = mover.part_matrix(0);
    mover.latch_parts();
}

/// Whether [`player_held`] runs the player, not [`player_move`].
pub fn is_held(work: &Work) -> bool {
    matches!(work.routine[0], MODE_HELD | MODE_HELD_DIE)
}

/// What [`player_held`] sees of the rest of the game.
pub struct Held<'a> {
    pub holder: [i32; 3],
    pub holder_angle: u16,
    /// Where an ivy's head points (`FUN_004887d0`'s turn): its `Cdir_y`, its
    /// neck's turn and pose, less its side.
    pub holder_aim: u16,
    /// Its id, whose table says what becomes of the player.
    pub holder_id: u8,
    /// Its slot.
    pub holder_slot: Option<u8>,
    /// Its `Move_cnt`, which G3's kill starts the player's clip from.
    pub holder_move_cnt: u8,
    /// Where G3's frame grips a knocked-back player, x and z.
    pub holder_grip: Option<[i32; 2]>,
    /// `enemy_work[0]`'s `Pos_x`, `Pos_y` and `Pos_z`: G5's body, which a
    /// tentacle's blow knocks the player towards.
    pub work0: [i32; 3],
    /// `splayer_work`'s `Pos_x` and `Pos_z`: 0, 0 with nobody in it.
    pub splayer: [i32; 2],
    /// `DWORD_009888d8`'s low byte, which some of the frames wait on.
    pub draw_buffer: u8,
    pub rnd: &'a mut crate::zombie2::Rnd,
    pub life: &'a mut i16,
    /// `Be_flg`'s bits to clear from the holder: the hold has ended.
    pub released: bool,
    /// The hold wrote `fg_system`'s `0x4000000` with the life: `Die` is due.
    pub die: bool,
    /// The slots a shove threw back.
    pub knocks: u32,
}

/// A tick of [`player_move`]: the state the original keeps in globals.
pub(crate) struct Mover<'a, 'b> {
    pub(crate) work: &'a mut Work,
    pub(crate) player: &'a mut PlayerState,
    pub(crate) tick: &'a Tick<'b>,
    /// `Rnd`, which Sherry's climb draws (`pl_mv_08`): [`player_move`]
    /// hands the game's in and takes it back.
    rnd: crate::zombie2::Rnd,
    arrived: Option<u8>,
    /// `Sca_info`'s stairs: those last tick's end left in front of the player.
    stairs: Option<&'b ScaRect>,
    /// A scene character's own climb and jump down, for one that has them.
    scene_climb: Option<&'a mut dyn SceneClimb>,
}

/// What a scene character's `Spl_Scenario` states reach of its own words
/// beyond the player's (Sherry's and Ada's, `crate::partner2`):
/// `Oma_Spl_updown_ck` in `Spl_sce04`'s and `Spl_sce05`'s walk, and the climb
/// and jump down it sends the body to (`Routine_1` 0x16 to 0x19, `Aida_mv08`
/// and `Aida_mv09`).
pub(crate) trait SceneClimb {
    /// `Oma_Spl_updown_ck`: whether it found a box to climb or an edge to
    /// jump down from, and sent the body there.
    fn updown_ck(&mut self, mover: &mut Mover<'_, '_>) -> bool;
    /// `Aida_mv08`.
    fn climb(&mut self, mover: &mut Mover<'_, '_>);
    /// `Aida_mv09`.
    fn jump_down(&mut self, mover: &mut Mover<'_, '_>);
}

/// `Pad_set`'s word, whose bits are each a column of the table it maps the
/// pad with. The table's row 0 (`0x5338D8`) gives the one button for the
/// action, the shot and the confirm (raw `0x80`) all three bits, so a press
/// of the action key also raises `KEY_FIRE`, which `Gacha_ch` counts.
pub fn key_word(input: &Input) -> u16 {
    let bit = |set: bool, value: u16| if set { value } else { 0 };
    let action = input.action_held || input.action_pressed;
    bit(input.up, KEY_FORWARD | KEY_TILT_UP)
        | bit(input.right, KEY_RIGHT | KEY_SIDE_RIGHT)
        | bit(input.down, KEY_BACKWARD | KEY_TILT_DOWN)
        | bit(input.left, KEY_LEFT | KEY_SIDE_LEFT)
        | bit(input.run, KEY_RUN | KEY_CANCEL)
        | bit(action || input.fire, KEY_CONFIRM | KEY_FIRE | KEY_ACTION)
        | bit(input.aim, KEY_AIM)
        | bit(input.map_held, KEY_MAP)
}

/// The pad as `Player_move` finds `Key` after the enemies' moves: the bits
/// they raised (`Work::key_or`) held down and the ones they dropped
/// (`Work::key_clear`) let go, for this move only. Only the aim and the fire
/// are carried. A raised bit is held, not pressed (`Key_trg` is `Pad_set`'s).
/// The pad's fire is one button with the action and the confirm
/// ([`key_word`]), so the fire is dropped by letting all of it go, its press
/// with it, where the original clears `Key`'s `0x40` alone: the one caller
/// (`Em_2B`) does it on a tick it also stops `Player_move`.
pub fn forced_keys(work: &mut Work, mut pad: Input) -> Input {
    let raise = std::mem::take(&mut work.key_or);
    let drop = std::mem::take(&mut work.key_clear);
    if drop & KEY_FIRE != 0 {
        pad.fire = false;
        pad.fire_pressed = false;
        pad.action_held = false;
        pad.action_pressed = false;
    }
    if drop & KEY_AIM != 0 {
        pad.aim = false;
    }
    pad.fire |= raise & KEY_FIRE != 0;
    pad.aim |= raise & KEY_AIM != 0;
    pad
}

impl<'a, 'b> Mover<'a, 'b> {
    /// `Sca_info`'s stairs (`+0x112`'s 0x10, `0x695E7C`): those in front
    /// of the body, none while it stands on an object.
    fn stairs_ahead(&self) -> Option<&'b ScaRect> {
        self.tick
            .room
            .sca
            .as_ref()
            .filter(|_| self.work.on_object.is_none())
            .and_then(|sca| {
                crate::sca::stairs_ahead(
                    sca,
                    self.player.pos,
                    self.player.angle,
                    self.player.radius,
                )
            })
    }

    pub(crate) fn new(work: &'a mut Work, player: &'a mut PlayerState, tick: &'a Tick<'b>) -> Self {
        Self {
            work,
            player,
            tick,
            rnd: crate::zombie2::Rnd::default(),
            arrived: None,
            stairs: None,
            scene_climb: None,
        }
    }
}

/// `D_life_u`: 0 fine, 1 caution, 2 danger.
fn life_level(life: i32, poisoned: bool) -> u8 {
    if life < DANGER_LIFE {
        2
    } else if life < CAUTION_LIFE || poisoned {
        1
    } else {
        0
    }
}

impl Mover<'_, '_> {
    fn set_routine(&mut self, routine: u8) {
        self.work.routine = [MODE_MOVE, routine, 0, 0];
    }

    /// The health check at the top of every `pl_br_*`.
    fn update_life_clips(&mut self) {
        if self.work.routine[2] != 0 && self.work.move_cnt != 0 {
            return;
        }
        let before = self.work.d_life_u;
        let level = life_level(self.tick.life, self.tick.poisoned);
        self.work.d_life_u = level;
        if before != level {
            self.work.routine[2] = 0;
        }
    }

    /// The keys' turn (`pl_br_01`, `0x4d9fa0`, and the other moves'), which
    /// adds to `Cdir_y` and masks nothing: the word is 16 bits.
    fn turn(&mut self, key: u16, rates: &[u16; 3]) {
        let rate = rates[usize::from(self.work.d_life_u)];
        if key & KEY_RIGHT != 0 {
            self.player.angle = self.player.angle.wrapping_add(rate);
        }
        if key & KEY_LEFT != 0 {
            self.player.angle = self.player.angle.wrapping_sub(rate);
        }
    }

    /// `Pl_move`: the branch on the keys, then the movement it chose.
    fn pl_move(&mut self) {
        // `Sca_ck_em` leaves `Sca_info` empty while the player stands on an
        // object.
        self.stairs = self.stairs_ahead();
        let (input, mut target) = player::analog_input(
            self.player,
            self.tick.room,
            self.tick.input,
            self.tick.options,
            self.work.routine[1] == MOVE_RUN,
        );
        self.player.input = input;
        let mut key = key_word(&input);
        if target.is_some() {
            key &= !KEY_TURN;
        }
        if self.tick.options.quick_turn
            && self.work.routine[1] <= MOVE_ROTATE
            && ((input.down && !input.up && input.run_pressed) || input.quick_turn_pressed)
        {
            self.set_routine(MOVE_QUICK_TURN);
        }
        // The hands as the last tick drew them (`Workm`), before the
        // branches and the analog stick turn the player.
        let wading = self.wading_parts();
        match self.work.routine[1] {
            MOVE_IDLE => self.pl_br_idle(key),
            MOVE_FORWARD => self.pl_br_forward(key),
            MOVE_RUN => self.pl_br_run(key),
            MOVE_BACKWARD => self.pl_br_backward(key),
            MOVE_ROTATE => self.pl_br_rotate(key),
            MOVE_JUMP_DOWN => self.pl_br_jump_down(key),
            MOVE_PUSH => self.pl_br_push(key),
            _ => {}
        }
        // `pl_mv_05` reads the keys itself, and the analog stick as
        // directions, from the tick the weapon is raised.
        if self.work.routine[1] == MOVE_AIM && target.take().is_some() {
            self.player.input = self.tick.input;
            key = key_word(&self.tick.input);
        }
        if let Some(target) = target {
            self.player.angle = player::analog_turned(self.player.angle, target);
        }
        match self.work.routine[1] {
            MOVE_IDLE => self.pl_mv_idle(),
            MOVE_FORWARD => self.pl_mv_forward(wading.as_ref()),
            MOVE_RUN => self.pl_mv_run(wading.as_ref()),
            MOVE_BACKWARD => self.pl_mv_backward(wading.as_ref()),
            MOVE_ROTATE => self.pl_mv_rotate(wading.as_ref()),
            MOVE_AIM => self.pl_mv_aim(key),
            MOVE_ITEM => self.pl_mv_item(),
            MOVE_STAIRS => self.pl_mv_stairs(),
            MOVE_CLIMB => self.pl_mv_climb(),
            MOVE_JUMP_DOWN => self.pl_mv_jump_down(),
            MOVE_PUSH => self.pl_mv_push(),
            MOVE_QUICK_TURN => self.mv_quick_turn(),
            _ => {}
        }
    }

    /// The end of the `pl_br_*` that can raise the weapon.
    fn aim_branch(&mut self, key: u16) {
        if key & KEY_AIM != 0 && self.tick.weapon.aims() {
            self.set_routine(MOVE_AIM);
        }
    }

    /// The end of the `pl_br_*` with both: the stairs come first.
    fn end_branch(&mut self, key: u16) {
        if !self.stairs_branch(key) {
            self.aim_branch(key);
        }
    }

    /// The action key at stairs, whether or not `Sca_hit_stairs` takes it.
    /// Held or new, it tries the stairs and then a climb; new and taken by
    /// neither, it asks for this tick's check ([`Work::check`]).
    fn stairs_branch(&mut self, key: u16) -> bool {
        if key & KEY_ACTION == 0 {
            return false;
        }
        if let Some(stairs) = self.stairs {
            let _ = self.sca_hit_stairs(stairs);
            return true;
        }
        if self.updown_ck() {
            return true;
        }
        self.raise_check();
        false
    }

    /// `fg_status |= 0x200000` on `Key_trg`'s action bit.
    fn raise_check(&mut self) {
        if self.work.key_trg & KEY_ACTION != 0 {
            self.work.check = true;
        }
    }

    /// `Oma_pl_updown_ck` (`0x4CDE00`): a box to climb in front of the
    /// player, a climb record's or a room object's, or a drop, off a drop
    /// record or off the object the player stands on (`pOn_om`). Another
    /// character at the point ([`Self::body_in_the_way`]) stops either.
    fn updown_ck(&mut self) -> bool {
        use crate::sca::{FLOOR_HEIGHT, INFO_DOWN, INFO_UP, PLAYER_MASK};
        let Some(sca) = self.tick.room.sca.as_ref() else {
            return false;
        };
        // A quarter turn, the nearest to the player's facing.
        let facing = self.player.angle.wrapping_add(0x200) & 0xFC00;
        let [x, y, z] = self.player.pos;
        let radius = self.player.radius;
        let floor = self.work.floor;
        let reach = |table: &[i32; 20]| table[(usize::from(self.tick.id) + 4) % table.len()];
        let (dx, dz) = rotate(facing, reach(&CLIMB_REACH), 0);
        let up = [x + dx, y - FLOOR_HEIGHT, z + dz];
        if floor < 31 {
            let info = crate::sca::info_at(sca, PLAYER_MASK, up, floor);
            // `Oma_on_check` faces the object with the player's own heading.
            let object = crate::objects::oma_on_check(
                self.tick.objects,
                floor,
                self.work.on_object,
                self.player.pos,
                self.player.angle,
                radius as u16,
            );
            if info & INFO_UP != 0 || object.is_some() {
                let ground = self.object_ground(up, radius);
                if ground.height <= up[1]
                    && !ground.blocked
                    && !self.body_in_the_way(up, self.work.be_flg)
                {
                    self.work.routine = [MODE_MOVE, MOVE_CLIMB, 0, 0];
                    self.work.on_object = object;
                    return true;
                }
            }
        }
        let (dx, dz) = rotate(facing, reach(&DROP_REACH), 0);
        let mut down = [x + dx, y, z + dz];
        let ground = self.object_ground(down, radius);
        let landing = ground.height.min(ground.ceiling);
        if landing <= y
            || (crate::sca::info_at(sca, PLAYER_MASK, down, floor) & INFO_DOWN == 0
                && self.work.on_object.is_none())
        {
            return false;
        }
        // No other object may stand where the player lands, nor at the
        // player's own height there. `Sca_ck_hit` has just put every
        // object's box on its position (`Oma_set_ofs`).
        down[1] = landing;
        if self.object_in_the_way(down, y, radius) || self.body_in_the_way(down, self.work.be_flg) {
            return false;
        }
        self.work.on_object = None;
        self.work.routine = [MODE_MOVE, MOVE_CLIMB, CLIMB_IS_DROP, 0];
        true
    }

    /// The drop's `Omd_in_check`s: an object in play (other than the one
    /// the body stands on, `pOn_om`) at the landing `down` or at the body's
    /// own height `y` there.
    pub(crate) fn object_in_the_way(&self, down: [i32; 3], y: i32, radius: i32) -> bool {
        self.tick
            .objects
            .iter()
            .enumerate()
            .filter(|&(index, obj)| {
                obj.be_flg & 1 != 0
                    && obj.be_flg & 2 == 0
                    && self.work.on_object != Some(index as u8)
            })
            .any(|(_, obj)| {
                let mut obj = *obj;
                obj.set_ofs();
                crate::objects::omd_in_check(down, &obj, radius, true)
                    || crate::objects::omd_in_check([down[0], y, down[2]], &obj, radius, true)
            })
    }

    /// `Oma_obj_ck_all` (`0x4CEF90`): another character's box where this
    /// body's (`be_flg` its `Be_flg`) would be at `at`.
    pub(crate) fn body_in_the_way(&self, at: [i32; 3], be_flg: u32) -> bool {
        let height = match self.tick.id {
            id @ 0x40.. => character_height(id),
            id => crate::character2::player_height(id),
        };
        let own = crate::zombie2::Atd {
            ofs_x: 0,
            ofs_y: -(height as i16),
            at_w: self.player.radius as u16,
            at_h: height,
            w: self.player.radius as u16,
            at: [at[0], at[1] - i32::from(height), at[2]],
        };
        self.tick
            .bodies
            .iter()
            .any(|other| crate::zombie2::oba_ck_only(other, be_flg, &own))
    }

    /// `Sca_ck_hit` with the room objects' tops (`param_4` 0) at `pos`.
    pub(crate) fn object_ground(&self, pos: [i32; 3], radius: i32) -> crate::sca::Ground {
        crate::objects::sca_ck_hit(
            self.tick.room.sca.as_ref(),
            self.tick.objects,
            pos,
            radius,
            crate::sca::PLAYER_MASK,
        )
    }

    /// `Oma_ob_pull2` toward the object the player stands on, at most `max`
    /// on each axis.
    fn pull_to_object(&mut self, max: u32) {
        self.pull_box_to_object(self.player.pos, max);
    }

    /// [`Self::pull_to_object`] for a player whose box (`Atd[0]`) is still at
    /// `at`, where the tick found them: the pull is worked out from the box.
    fn pull_box_to_object(&mut self, at: [i32; 3], max: u32) {
        let Some(obj) = self
            .work
            .on_object
            .and_then(|index| self.tick.objects.get(usize::from(index)))
        else {
            return;
        };
        let height = crate::character2::player_height(self.tick.id);
        let pos = self.player.pos;
        let mut chr = crate::objects::CharBox::standing(
            pos,
            pos,
            -(height as i16),
            self.player.radius as u16,
            height,
        );
        chr.at = [at[0], at[1] - i32::from(height), at[2]];
        chr.be_flg = self.work.be_flg;
        crate::objects::oma_ob_pull2(&mut chr, obj, max);
        self.player.pos = chr.pos;
    }

    /// The first steps of `pl_mv_08`: turn square to the box. It answers
    /// whether the turn has finished.
    fn square_up(&mut self) -> bool {
        self.joint_move();
        let angle = self.player.angle;
        let step = (angle >> 2) & 0xFF;
        let angle = if angle & 0x200 == 0 {
            angle.wrapping_sub(step)
        } else {
            angle.wrapping_add(step)
        };
        self.player.angle = angle;
        if angle & 0x3E0 != 0 {
            return false;
        }
        self.player.angle = angle & 0xFF00;
        true
    }

    /// The landing's turn back to the pad.
    fn pl_br_jump_down(&mut self, key: u16) {
        if self.work.routine[3] <= 4 {
            return;
        }
        if key & KEY_FORWARD != 0 {
            self.set_routine(if key & KEY_RUN != 0 {
                MOVE_RUN
            } else {
                MOVE_FORWARD
            });
        }
        if key & KEY_BACKWARD != 0 {
            self.set_routine(MOVE_BACKWARD);
        }
        if key & KEY_TURN != 0 {
            self.set_routine(MOVE_ROTATE);
        }
        // `pl_br_09` asks for the check first and then tries the stairs, with
        // no climb.
        if self.work.key_trg & KEY_ACTION != 0 {
            self.work.check = true;
            if let Some(stairs) = self.stairs {
                let _ = self.sca_hit_stairs(stairs);
            }
        }
        self.aim_branch(key);
    }

    /// `pl_mv_08`: turn square to a box, then climb it, or hand over to the
    /// jump down.
    fn pl_mv_climb(&mut self) {
        if self.work.routine[3] == 0 {
            self.work.routine[3] = 1;
            self.work.bank = Bank::Weapon;
            self.work.move_no = 0;
            self.work.move_cnt = 0;
            self.work.hokan = FULL_BLEND;
            self.work.spd[0] = 0x32;
            // Not pushed out of the other bodies (`Oba_ck_hit`) until the
            // climb is done.
            self.work.be_flg |= BE_NO_PUSH;
        }
        match self.work.routine[3] {
            1 => {
                if self.square_up() {
                    if self.work.routine[2] & CLIMB_IS_DROP != 0 {
                        self.work.routine = [MODE_MOVE, MOVE_JUMP_DOWN, self.work.routine[2], 0];
                    } else {
                        self.work.routine[3] = 2;
                    }
                }
                return;
            }
            2 => {
                self.work.routine[3] = 3;
                self.work.bank = Bank::Room;
                self.work.move_no = CLIMB_CLIP;
                self.work.hokan = STAIRS_FIRST_BLEND;
            }
            3 => {}
            _ => {
                self.pull_to_object(1000);
                self.set_routine(MOVE_IDLE);
                return;
            }
        }
        // Drawn in to the object being climbed, 4 a frame on each axis.
        self.pull_to_object(4);
        // The body lifts on the clip's frame: the move and the height together.
        let small = self.tick.id == SMALL_ID;
        let (lift, reach, end) = if small {
            (99, 0x224, 0x77)
        } else {
            (0x1D, 1000, 0x31)
        };
        let frame = self.work.move_cnt;
        // `Floor` goes up a floor here, a dozen frames before the body does
        // (`0x4DB79A`), and the camera's zones and collision see it from then.
        if frame == 0x11 {
            self.work.damage_cnt |= DAMAGE_LOCK;
            self.work.floor = self.work.floor.wrapping_add(1);
            self.work.be_flg |= BE_NO_SCA;
        }
        // Sherry's clip skips from frame 0x39 to 0x56 three times in four,
        // blending in again (`0x4DB7F9`).
        if small && frame == 0x39 && self.rnd.draw() & 3 != 0 {
            self.work.move_no = CLIMB_CLIP;
            self.work.move_cnt = 0x56;
            self.work.hokan = 5;
        }
        let frame = self.work.move_cnt;
        if frame == lift {
            self.work.spd[0] = reach;
            self.add_speed_xz();
            self.player.pos[1] -= crate::sca::FLOOR_HEIGHT;
        }
        if frame == end {
            self.work.damage_cnt &= !DAMAGE_LOCK;
            self.work.be_flg &= !(BE_NO_PUSH | BE_NO_SCA);
        }
        if self.joint_move_late(STAIRS_FIRST_STEP) {
            self.work.routine[3] = 4;
        }
        // Out of water: `Pl_water` on the clip's odd frames below 0xF.
        let frame = self.work.move_cnt;
        if i32::from(self.work.water) < self.drawn_ground() && frame < 0xF && frame & 1 != 0 {
            let root = self.part_matrix(0);
            self.pl_water(root);
        }
        // `pl_mv_08`'s footfalls are a run's noise.
        if self.work.now_seq & FRAME_FOOTSTEP != 0 {
            self.work.noise |= NOISE_RUN;
            self.footstep(1);
        }
    }

    /// `pl_mv_09`: jump off the edge, fall and land.
    fn pl_mv_jump_down(&mut self) {
        match self.work.routine[3] {
            0 => {
                self.work.routine[3] = 1;
                self.work.bank = Bank::Room;
                self.work.move_no = JUMP_CLIP;
                self.work.move_cnt = 0;
                self.work.hokan = FULL_BLEND;
                self.work.be_flg |= BE_NO_PUSH;
                self.jump_step();
            }
            1 => self.jump_step(),
            2 => {
                self.work.damage_cnt |= DAMAGE_LOCK;
                self.work.routine[3] = 3;
                self.work.move_no = JUMP_FALL_CLIP;
                self.work.move_cnt = 0;
                self.work.hokan = 0;
                let small = self.tick.id == SMALL_ID;
                let (speed, drop, timer) = if small {
                    (600, 0x96, 3)
                } else {
                    (1000, 0x226, 5)
                };
                self.work.spd[0] = speed;
                self.player.pos[1] += drop;
                self.work.timers[0] = timer;
                self.work.spd[2] = 0;
                let from = self.player.pos;
                self.add_speed_xz();
                // `Timer3` (`+0x16B`, the back walk's wait): the splash's
                // ticks.
                self.work.back_wait = 0;
                self.fall(from);
            }
            3 => self.fall(self.player.pos),
            4 => {
                self.work.routine[3] = 5;
                self.work.move_no = LAND_CLIP;
                self.work.move_cnt = 4;
                self.work.hokan = FULL_BLEND;
                // `Pos_y = (short)Ground`: the shadow probe's, objects
                // included, as `Game_loop` left it.
                self.player.pos[1] = self.drawn_ground();
                self.work.damage_cnt &= !DAMAGE_LOCK;
                self.work.be_flg &= !BE_NO_PUSH;
                // `Snd_se_walk(1, 4, w)`, with its ripples in water.
                self.foot_down(1, false);
                // The landing is heard as loud as a running step.
                self.work.noise |= 4;
                self.land();
            }
            5 => self.land(),
            _ => {
                self.pull_to_object(1000);
                self.set_routine(MOVE_IDLE);
            }
        }
    }

    /// [`Work::ground`], as the last tick's draw left it.
    pub(crate) fn drawn_ground(&self) -> i32 {
        i32::from(self.work.ground)
    }

    fn jump_step(&mut self) {
        let ended = self.joint_move();
        let last = if self.tick.id == SMALL_ID { 0x1A } else { 0xE };
        self.work.routine[3] = if ended { 2 } else { self.work.routine[3] };
        if self.work.move_cnt == last {
            self.work.routine[3] = 2;
        }
    }

    /// The fall, and into water a splash (`Pl_water`) on each of its first
    /// five ticks there (`Timer3` 0x85). `from` is where the tick found the
    /// player: `Add_speedXZ` moves them and not their box, so on the tick of
    /// the jump an object they land on pulls them on by a step more if they
    /// jumped from outside its top.
    fn fall(&mut self, from: [i32; 3]) {
        self.player.pos[1] += i32::from(self.work.timers[0] as i16) * 0x1E;
        self.work.timers[0] += 1;
        let ground = self
            .object_ground(self.player.pos, self.player.radius)
            .height;
        // Landing on an object's top: the player stands on it.
        let pos = self.player.pos;
        let radius = self.player.radius;
        if let Some(index) = self.tick.objects.iter().position(|obj| {
            let mut obj = *obj;
            obj.set_ofs();
            obj.be_flg & 1 != 0
                && obj.be_flg & 2 == 0
                && crate::objects::omd_in_check(pos, &obj, radius, false)
                && i32::from(ground as i16) == crate::objects::object_top(&obj)
        }) {
            self.work.on_object = Some(index as u8);
        }
        self.pull_box_to_object(from, 0x30);
        self.joint_move();
        if i32::from(self.work.water) < ground && self.work.back_wait == 0 {
            self.work.back_wait = JUMP_SPLASH;
        }
        if self.work.back_wait & 0x7F != 0 {
            self.work.back_wait -= 1;
            let root = self.part_matrix(0);
            self.pl_water(root);
        }
        if ground - 300 < self.player.pos[1] {
            self.work.routine[3] = 4;
        }
    }

    fn land(&mut self) {
        if self.work.move_cnt == 6 {
            self.foot_down(1, true);
        }
        self.pull_to_object(0x30);
        if self.joint_move() {
            self.work.routine[3] = 6;
        }
    }

    /// `Sca_hit_stairs`: from either end, in reach of the middle of its width.
    /// It also writes the end's position to `Atd[0]`, which the next tick
    /// replaces from the player's own. A body in a script's routine
    /// (`Routine_0` 4) climbs by `Aida_mv07` (0x1A) rather than `pl_mv_07`,
    /// with `Be_flg`'s 8 up, which keeps `Sca_ck_em` off it until the climb's
    /// end drops it; `pl_mv_07`'s own climb is held off the walls by
    /// [`Work::climbing`]. The original also raises `fg_status`'s 0x40 here
    /// for every body, which `pl_mv_07` drops on its last tick and
    /// `Aida_mv07` never does; that isn't modelled. True when it takes the
    /// stairs.
    fn sca_hit_stairs(&mut self, stairs: &ScaRect) -> bool {
        let (x, z) = (i32::from(stairs.x), i32::from(stairs.z));
        let (width, depth) = (i32::from(stairs.width), i32::from(stairs.depth));
        let (px, pz) = (self.player.pos[0] - x, self.player.pos[2] - z);
        let axis = stairs.kind >> 4;
        let along_x = axis & 2 == 0;
        let (across, across_size, along, along_size) = if along_x {
            (pz, depth, px, width)
        } else {
            (px, width, pz, depth)
        };
        if ((across_size - 500) as u32) < ((across - 0xFA) as u32)
            || ((along_size + 0x514) as u32) < ((along + 0x28A) as u32)
        {
            return false;
        }
        let (low, high) = crate::sca::stairs_ends(stairs);
        let diff = low - high;
        let steps = ((i64::from(diff) * 0x6E5D_4C3B) >> 32) as i32 - diff;
        self.work.timer1 = ((steps >> 10) - (steps >> 31) - 1) as i16;
        if self.work.routine[0] == MODE_SCENARIO {
            self.work.routine[1] = SCE_STAIRS;
            self.work.be_flg |= BE_NO_SCA;
        } else {
            self.work.routine[1] = MOVE_STAIRS;
        }
        self.work.routine[2] = 0;
        let near = along < along_size >> 1;
        self.work.timer2 = u8::from((axis & 1 == 1) == near);
        self.work.timers[0] = match (along_x, near) {
            (true, true) => 0,
            (true, false) => 0x800,
            (false, true) => 0xC00,
            (false, false) => 0x400,
        };
        true
    }

    /// `pl_mv_07`: turn to the stairs, climb them step by step, walk off. The
    /// shadow leads the body by `Timer0` meanwhile, and probes its ground
    /// `Kage_ofs` further on.
    fn pl_mv_stairs(&mut self) {
        let climb = STAIRS_CLIPS[usize::from(self.work.timer2 != 0)];
        if self.work.routine[2] == 0 {
            self.work.routine[2] = 1;
            self.work.bank = Bank::Weapon;
            self.work.move_no = 0;
            self.work.move_cnt = 0;
            self.work.hokan = FULL_BLEND;
            self.work.damage_cnt |= DAMAGE_LOCK;
        }
        match self.work.routine[2] {
            1 => {
                let target = self.work.timers[0];
                self.player.angle = goto(self.player.angle, target, STAIRS_TURN);
                let error =
                    (i32::from(target) - i32::from(self.player.angle) + STAIRS_TURN_CLOSE) & 0x0FFF;
                if error < STAIRS_TURN_CLOSE * 2 {
                    self.work.routine[2] = 2;
                    self.player.angle = goto(self.player.angle, target, STAIRS_TURN);
                }
                self.joint_move();
            }
            2 | 3 => {
                if self.work.routine[2] == 2 {
                    self.work.routine[2] = 3;
                    // `Floor` steps the whole flight here, `Timer1` floors up or
                    // down, before the first step (`0x4DB1B7`).
                    let flight = self.work.timer1 as u8;
                    self.work.floor = if self.work.timer2 == 0 {
                        self.work.floor.wrapping_add(flight)
                    } else {
                        self.work.floor.wrapping_sub(flight)
                    };
                    self.work.bank = Bank::Room;
                    self.work.move_no = climb;
                    self.work.move_cnt = 0;
                    self.work.hokan = STAIRS_FIRST_BLEND;
                    self.work.timers[0] = 0;
                }
                self.stairs_step(climb, STAIRS_FIRST_STEP);
                let down = self.work.timer2 != 0;
                let step = if down {
                    STAIRS_KAGE_STEP
                } else {
                    -STAIRS_KAGE_STEP
                };
                let mut lead = (self.work.timers[0] as i16).wrapping_add(step);
                self.work.kage_ofs = self.work.kage_ofs.wrapping_add(STAIRS_KAGE_STEP);
                if (down && lead > STAIRS_KAGE_LEAD) || (!down && lead < -STAIRS_KAGE_LEAD) {
                    lead = if down {
                        STAIRS_KAGE_LEAD
                    } else {
                        -STAIRS_KAGE_LEAD
                    };
                    self.work.kage_ofs = STAIRS_KAGE_LEAD;
                }
                self.work.timers[0] = lead as u16;
                self.stairs_kage(lead);
            }
            4 => {
                self.stairs_step(climb, BLEND_STEP);
                self.stairs_kage(self.stairs_full_lead());
            }
            5 => {
                self.spd_get();
                if self.joint_move() {
                    self.work.routine[2] = 6;
                }
                self.add_speed_xyz();
                self.stairs_kage(self.stairs_full_lead());
            }
            6 | 7 => {
                let down = self.work.timer2 != 0;
                if self.work.routine[2] == 6 {
                    self.work.routine[2] = 7;
                    self.work.bank = Bank::Weapon;
                    self.work.move_no = 0;
                    self.work.move_cnt = 0;
                    self.work.hokan = FULL_BLEND;
                    self.work.timers[0] = self.stairs_full_lead() as u16;
                }
                // The lead and the probe both shrink back to the body.
                let step = if down {
                    -STAIRS_KAGE_BACK
                } else {
                    STAIRS_KAGE_BACK
                };
                let lead = (self.work.timers[0] as i16).wrapping_add(step);
                self.work.kage_ofs = self.work.kage_ofs.wrapping_sub(STAIRS_KAGE_BACK);
                let lead = if (down && lead < 0) || (!down && lead > 0) {
                    self.work.kage_ofs = 0;
                    0
                } else {
                    lead
                };
                self.work.timers[0] = lead as u16;
                self.stairs_kage(lead);
                self.spd_get();
                self.joint_move();
                self.add_speed_xz();
                if self.work.move_cnt > STAIRS_WALK_OFF_FRAME {
                    self.set_routine(MOVE_IDLE);
                    self.work.damage_cnt &= !DAMAGE_LOCK;
                    self.work.kage_pos = None;
                }
            }
            _ => {}
        }
        // `pl_mv_07`'s footfalls are a run's noise.
        self.footfall(0, NOISE_RUN);
    }

    /// The shadow's whole lead on the stairs, ahead going down and behind
    /// going up.
    fn stairs_full_lead(&self) -> i16 {
        if self.work.timer2 != 0 {
            STAIRS_KAGE_LEAD
        } else {
            -STAIRS_KAGE_LEAD
        }
    }

    /// `pl_mv_07`'s `DWORD_00689be0`, the shadow's `pPos`: `lead` along `M`
    /// from part 0 as the last tick left it.
    fn stairs_kage(&mut self, lead: i16) {
        let Some(root) = self.work.root else {
            return;
        };
        let m = self.work.body_rotation(self.player.angle);
        let lead = i32::from(lead);
        self.work.kage_pos = Some(std::array::from_fn(|axis| {
            root.t[axis] + i32::from(((i32::from(m[axis][0]) * lead) >> 12) as i16)
        }));
    }

    /// A step of the climb's first or repeated clip: the last step's clip
    /// follows when the steps run out.
    fn stairs_step(&mut self, climb: u8, late: u16) {
        self.spd_get();
        if self.joint_move_late(late) {
            let first = self.work.routine[2] == 3;
            self.work.timer1 -= 1;
            if first {
                self.work.routine[2] = 4;
                self.work.move_no = climb + 1;
                self.work.move_cnt = 0;
                self.work.hokan = 0;
            }
            if self.work.timer1 == 0 {
                self.work.routine[2] = 5;
                self.work.move_no = climb + 2;
                self.work.move_cnt = 0;
                self.work.hokan = 0;
            }
        }
        self.add_speed_xyz();
    }

    fn pl_br_idle(&mut self, key: u16) {
        self.update_life_clips();
        if key & KEY_TURN != 0 {
            self.set_routine(MOVE_ROTATE);
        }
        if key & KEY_BACKWARD != 0 {
            self.set_routine(MOVE_BACKWARD);
        }
        if key & KEY_FORWARD != 0 {
            self.set_routine(if key & KEY_RUN != 0 {
                MOVE_RUN
            } else {
                MOVE_FORWARD
            });
        }
        self.end_branch(key);
    }

    fn pl_br_forward(&mut self, key: u16) {
        self.update_life_clips();
        if key & KEY_FORWARD == 0 {
            self.set_routine(MOVE_IDLE);
            if key & KEY_TURN != 0 {
                self.set_routine(MOVE_ROTATE);
            }
            if key & KEY_BACKWARD != 0 {
                self.set_routine(MOVE_BACKWARD);
            }
            return;
        }
        self.turn(key, &FORWARD_TURN);
        if key & KEY_RUN != 0 {
            self.set_routine(MOVE_RUN);
        }
        // An object gave way: push it, run or not. The aim still wins.
        if self.tick.pushing {
            self.set_routine(MOVE_PUSH);
        }
        self.end_branch(key);
    }

    /// `pl_br_0a`: forward let go, or the object stopped giving way, ends the
    /// push's walk (state 5) with motion 7 backward.
    fn pl_br_push(&mut self, key: u16) {
        if (key & KEY_TILT_UP == 0 || !self.tick.pushing) && self.work.routine[2] == 5 {
            self.work.routine[2] = 6;
            self.work.move_no = PUSH_BRACE_CLIP;
            self.work.move_cnt = 0;
            self.work.hokan = FULL_BLEND;
            self.snd_se_on(PUSH_END_SOUND);
        }
    }

    /// `pl_mv_0a`: square up to the object, brace (motion 7), push (motion 8)
    /// until `pl_br_0a` ends it, let go (motion 7 backward), and stand.
    fn pl_mv_push(&mut self) {
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.work.routine[2] = 1;
                    self.work.bank = Bank::Weapon;
                    self.work.move_no = self.life_clip(&WALK_CLIPS);
                    self.work.move_cnt = 0;
                    self.work.hokan = FULL_BLEND;
                }
                // The step of the frame before.
                if self.work.now_seq & FRAME_FOOTSTEP != 0 {
                    self.footstep(1);
                    self.work.noise |= 4;
                }
                if self.square_up() {
                    self.work.routine[2] = 2;
                }
            }
            2 | 3 => {
                if self.work.routine[2] == 2 {
                    self.work.routine[2] = 3;
                    self.push_clip(PUSH_BRACE_CLIP);
                }
                if self.joint_move() {
                    self.work.routine[2] += 1;
                }
            }
            4 | 5 => {
                if self.work.routine[2] == 4 {
                    self.work.routine[2] = 5;
                    self.push_clip(PUSH_CLIP);
                }
                if self.work.move_cnt == 1 {
                    self.snd_se_on(PUSH_SOUND);
                }
                // `Foot_set_pl`'s second mode: the step is how far the foot is
                // from where the last draw left it.
                let chain = if self.tick.id == SMALL_ID {
                    &AIM_FOOT_CHAIN
                } else {
                    &AIM_OTHER_FOOT_CHAIN
                };
                let planted = self.planted_foot(chain);
                self.joint_move();
                if self.tick.id == SMALL_ID {
                    self.work.spd[0] = 5;
                }
                if self.work.now_seq & FRAME_FOOTSTEP_ALT != 0
                    && let (Some(planted), Some(foot)) = (planted, self.chain_position(chain))
                {
                    let (dx, dz) = (foot[0] - planted[0], foot[2] - planted[2]);
                    self.work.spd[0] = crate::sca::square_root0(
                        dz.wrapping_mul(dz).wrapping_add(dx.wrapping_mul(dx)),
                    ) as i16;
                }
                self.work.spd[2] = 0;
                self.add_speed_xz();
            }
            6 => {
                if self.joint_move_late_reversed(BLEND_STEP, true) {
                    self.work.routine[2] += 1;
                }
            }
            _ => self.set_routine(MOVE_IDLE),
        }
    }

    /// One of the push's clips of the player's own, from its first frame,
    /// blended in.
    fn push_clip(&mut self, clip: u8) {
        self.work.bank = Bank::Pld;
        self.work.move_no = clip;
        self.work.move_cnt = 0;
        self.work.hokan = FULL_BLEND;
    }

    fn pl_br_run(&mut self, key: u16) {
        self.update_life_clips();
        if key & KEY_RUN == 0 || key & KEY_FORWARD == 0 {
            self.set_routine(MOVE_IDLE);
            if key & KEY_TURN != 0 {
                self.set_routine(MOVE_ROTATE);
            }
            if key & KEY_BACKWARD != 0 {
                self.set_routine(MOVE_BACKWARD);
            }
            if key & KEY_FORWARD != 0 {
                self.set_routine(MOVE_FORWARD);
            }
            return;
        }
        if self.work.spd[0] > RUN_TURN_MIN_SPEED {
            self.turn(key, &RUN_TURN);
        }
        self.end_branch(key);
    }

    fn pl_br_backward(&mut self, key: u16) {
        self.update_life_clips();
        if key & KEY_BACKWARD == 0 {
            self.set_routine(MOVE_IDLE);
            if key & KEY_TURN != 0 {
                self.set_routine(MOVE_ROTATE);
            }
            if key & KEY_FORWARD != 0 {
                self.set_routine(MOVE_FORWARD);
            }
            return;
        }
        self.turn(key, &BACK_TURN);
        // `pl_br_03` doesn't try the stairs or a climb.
        self.raise_check();
        self.aim_branch(key);
    }

    fn pl_br_rotate(&mut self, key: u16) {
        self.update_life_clips();
        if key & KEY_TURN == 0 {
            self.set_routine(MOVE_IDLE);
        }
        if key & KEY_BACKWARD != 0 {
            self.set_routine(MOVE_BACKWARD);
        }
        if key & KEY_FORWARD != 0 {
            self.set_routine(if key & KEY_RUN != 0 {
                MOVE_RUN
            } else {
                MOVE_FORWARD
            });
        }
        self.turn(key, &ROTATE_TURN);
        self.end_branch(key);
    }

    /// `pl_mv05_w1`: the handguns' stance, and `pl_mv05_w2`, the bursts'.
    /// `Status_flg`'s top bits hold the tilt.
    fn pl_mv_aim(&mut self, key: u16) {
        let chain = self.tick.weapon.foot_chain(self.tick.id);
        let planted = self.planted_foot(chain);
        let drawn = self.drawn_parts();
        self.work.view_released = false;
        match self.work.routine[2] {
            0 => self.aim_raise(key, &drawn),
            1 => self.aim_hold(key),
            2 if self.tick.weapon.is_knife() => self.aim_slash(key),
            2 if self.tick.weapon.bursts() => self.aim_burst(key, &drawn),
            2 if self.tick.weapon.sparks() => self.aim_spark(key, &drawn),
            2 if self.tick.weapon.id == GATLING => self.aim_gatling(key, &drawn),
            2 if self.tick.weapon.id == CUSTOM_HANDGUN => self.aim_custom(key, &drawn),
            2 => self.aim_fire(key, &drawn),
            3 => self.aim_lower(key, &drawn),
            4 => self.aim_reload(),
            5 => self.aim_switch(),
            6 if self.tick.weapon.is_knife() => self.knife_bounce(),
            _ => {}
        }
        if self.work.spd[0] == 0
            && (self.work.routine[2] != 0 || self.work.hokan == 0)
            && let (Some(planted), Some(foot)) = (planted, self.chain_position(chain))
        {
            self.player.pos[0] += planted[0] - foot[0];
            self.player.pos[2] += planted[2] - foot[2];
        }
    }

    /// The handguns' foot in the world, on the current pose: `Foot_set_pl`'s
    /// chain, the root, the hips and that leg's three parts.
    pub(crate) fn foot_position(&self) -> Option<[i32; 3]> {
        self.chain_position(&AIM_FOOT_CHAIN)
    }

    /// `pSin_parts_ptr[0].Pos_y`: how far the pose has the root off the
    /// ground, as `J_seq` leaves it: scaled by the body's height and blended
    /// ([`Work::root_height`]).
    pub(crate) fn root_y(&self) -> i32 {
        self.pose().map_or(0, |pose| {
            i32::from(self.work.root_height(&self.player.anim, pose.offset[1]))
        })
    }

    /// `Rot_neck`: turn the head toward what `Plc_neck` asked for, or back to
    /// its pose.
    /// `Rot_neck_em`: the head turns toward `target`, within its limit, and only
    /// that way. `Neck_Dir_ZY` aims from the neck's `Workm.t` (`+0x5C`) as the
    /// last draw left it (`drawn`), not from this tick's pose; with no draw yet,
    /// from the pose.
    pub(crate) fn rot_neck_em(&mut self, target: Option<[i32; 3]>, drawn: Option<[i32; 3]>) {
        if self.work.neck.flags & 1 != 0 {
            return;
        }
        let aim_from = drawn.or_else(|| self.chain_position(&[0, NECK_JOINT]));
        let old = self.work.neck.turn[0];
        if let Some(turn) = self.rot_joint_em(NECK_JOINT, aim_from, old, target) {
            self.work.neck.turn[0] = turn;
        }
    }

    /// Where the head is once `Oba_ck_em` and `Sca_ck_em` have pushed the
    /// body: the neck joint's `+0x5C` that the next tick's `Root_ck` and
    /// a partner's `Spl_enemy_ck` look from. The original's world
    /// matrices are made after the pushes, so the head moves with them, and
    /// with the lean a hit gives part 0 ([`Work::lean`]), which the draw
    /// composes too.
    pub(crate) fn place_neck(&mut self) {
        if let Some(position) = self.drawn_neck() {
            self.work.neck.position = Some(position);
        }
        self.work.keep_hidden_neck();
        self.work.drawn_turn = Some(self.work.body_rotation(self.player.angle));
    }

    /// The neck joint's place on this tick's pose, under the lean.
    fn drawn_neck(&self) -> Option<[i32; 3]> {
        if self.work.lean == [0; 3] {
            return self.chain_position(&[0, NECK_JOINT]);
        }
        let tree = self.pose_tree(self.work.body_rotation(self.player.angle));
        let part = |index: usize| tree.local.get(index).copied().flatten();
        Some(tree.root.comp(&part(0)?).comp(&part(NECK_JOINT)?).t)
    }

    /// `FUN_0045f5b0`: `Rot_neck_em` on both of the dog's neck joints, each
    /// aimed from its own `Workm.t` as the last draw left it (`drawn`; from
    /// the pose with no draw yet) and turned at `Em20_Init`'s rate within its
    /// limit.
    pub(crate) fn rot_neck_dog(&mut self, target: Option<[i32; 3]>, drawn: [Option<[i32; 3]>; 2]) {
        let [first, second] = DOG_NECK;
        if self.work.neck.flags & 1 == 0 {
            let angle = self.player.angle as i16;
            let (rate, limit) = (DOG_NECK_RATE, DOG_NECK_LIMIT);
            let old = self.work.neck.turn[0];
            let aim_from = drawn[0].or_else(|| self.part_point(first, [0, 0, 0]));
            if let Some(turn) =
                self.rot_joint_with(first, aim_from, old, target, angle, rate, limit)
            {
                self.work.neck.turn[0] = turn;
            }
            let old = self.work.neck.turn_two.unwrap_or(0);
            let aim_from = drawn[1].or_else(|| self.part_point(second, [0, 0, 0]));
            if let Some(turn) =
                self.rot_joint_with(second, aim_from, old, target, angle, rate, limit)
            {
                self.work.neck.turn_two = Some(turn);
            }
            self.work.neck.two_turned = true;
        }
    }

    /// One joint of `Rot_neck_em`: its new yaw, starting from `old`.
    fn rot_joint_em(
        &mut self,
        joint: usize,
        from: Option<[i32; 3]>,
        old: i16,
        target: Option<[i32; 3]>,
    ) -> Option<i16> {
        let angle = self.player.angle as i16;
        let fixed = self.work.neck.fixed;
        self.rot_joint_with(
            joint,
            from,
            old,
            target,
            angle,
            if fixed { 0 } else { NECK_RATES[0] },
            if fixed { 0 } else { NECK_LIMITS[0] },
        )
    }

    /// The pose the body's parts have ([`Work::pose`]).
    pub(crate) fn pose(&self) -> Option<Keyframe> {
        self.work.pose(&self.player.anim, self.tick)
    }

    /// Add to parts' own rotations (`+0x68`), which the next `J_seq`'s blend
    /// starts from: at rest, on a new body that has played nothing.
    pub(crate) fn turn_parts(&mut self, deltas: Vec<(usize, [i16; 3])>) {
        if self.work.spawned && self.player.anim.unplayed() {
            self.work.rest_turns.extend(deltas);
        } else {
            self.player.anim.rotate_joints(deltas);
        }
    }

    /// A body that has played nothing yet has its parts as `PartsWork_link`
    /// links them, every turn 0 on the skeleton: a first clip that blends
    /// (`Em20_Init`'s `Hokan_flg` 0xF) starts from there.
    fn rest_new_parts(&mut self) {
        if self.work.hokan == 0 || self.player.anim.posed() {
            return;
        }
        let mut rest = self.work.rest_pose(self.tick);
        // The link writes the root's height to its `Old_z` too, which the
        // blend reads as its last z, but not when it sets a dead work's again.
        if !self.work.parts_restarted {
            rest.offset[2] = rest.offset[1];
        }
        self.player.anim.set_applied_pose(Some(rest));
    }

    /// Every part back at rest, as `FUN_00455170` leaves a zombie's after its
    /// `Joint_move`: `M` the identity, `Cdir` and `Free` 0. The root stays at
    /// the frame's height, the next clip blends from here, and the neck's
    /// rate and limit are gone.
    pub(crate) fn rest_parts(&mut self) {
        if let Some(mut pose) = self.pose() {
            pose.rotations.fill([0; 3]);
            self.player.anim.set_applied_pose(Some(pose));
        }
        self.work.neck.turn = [0; 2];
        self.work.neck.fixed = true;
    }

    /// `Rot_neck_em` on `Neck_no` `joint`, given the work's direction and the
    /// joint's rate and limit (its `+0x9C` and `+0xA0`).
    pub(crate) fn rot_neck_joint(
        &mut self,
        joint: usize,
        from: Option<[i32; 3]>,
        target: Option<[i32; 3]>,
        angle: i16,
        rate: i32,
        limit: i32,
    ) {
        if self.work.neck.flags & 1 != 0 {
            return;
        }
        let old = self.work.neck.turn[0];
        if let Some(turn) = self.rot_joint_with(joint, from, old, target, angle, rate, limit) {
            self.work.neck.turn[0] = turn;
        }
    }

    /// `Rot_neck`'s pitch on `Neck_no` `joint`, toward a point (`Neck_flg`'s
    /// 4), given the joint's rate and limit (its `+0x9E` and `+0xA2`).
    pub(crate) fn rot_neck_joint_pitch(
        &mut self,
        joint: usize,
        from: Option<[i32; 3]>,
        target: [i32; 3],
        rate: i32,
        limit: i32,
    ) {
        if self.work.neck.flags & 1 != 0 {
            return;
        }
        let pose = self.pose();
        let Some(bone) = pose.and_then(|pose| pose.rotations.get(joint).copied()) else {
            return;
        };
        let bone = i32::from(bone[2]);
        let mut aim = from.map_or(0, |from| neck_direction(from, target)[1]);
        if limit * 2 < (aim + limit) & 0xFFF {
            aim = if aim & 0x800 == 0 { limit } else { -limit };
        }
        let old = i32::from(self.work.neck.turn[1]);
        let error = rate - old - bone + aim;
        let mut turn = old - rate;
        if error & 0x800 == 0 {
            turn += rate * 2;
        }
        if error & 0xFFF < rate * 2 {
            turn = aim - bone;
        }
        self.work.neck.turn[1] = turn as i16;
    }

    #[allow(clippy::too_many_arguments)]
    fn rot_joint_with(
        &mut self,
        joint: usize,
        from: Option<[i32; 3]>,
        old: i16,
        target: Option<[i32; 3]>,
        angle: i16,
        rate: i32,
        limit: i32,
    ) -> Option<i16> {
        let pose = self.pose()?;
        let bone = pose.rotations.get(joint).copied()?;
        let root = pose.rotations.first().copied()?;
        let bone = i32::from(bone[1]);
        let facing = i32::from(angle) + i32::from(root[1]);
        let neck = &self.work.neck;
        let mut aim = match (from, target) {
            (Some(from), Some(target)) => neck_direction(from, target)[0],
            _ => 0,
        };
        if neck.flags & 2 != 0 {
            aim = bone + facing;
        }
        let rate = if neck.flags & 0x80 != 0 {
            i32::from(neck.rates[0])
        } else {
            rate
        };
        if limit * 2 < (aim - facing + limit) & 0xFFF {
            aim = if (aim - facing) & 0x800 == 0 {
                limit + facing
            } else {
                facing - limit
            };
        }
        let old = i32::from(old);
        let error = rate - old - bone - facing + aim;
        let mut turn = old - rate;
        if error & 0x800 == 0 {
            turn += rate * 2;
        }
        if error & 0xFFF < rate * 2 {
            turn = aim - bone - facing;
        }
        Some(turn as i16)
    }

    /// `Pl_neck`: every so often, choose the nearest body the head can see in
    /// front of it, standing bodies before those on the floor.
    fn pl_neck(&mut self) {
        if self.work.neck.flags & 1 != 0 {
            return;
        }
        if self.work.neck.wait != 0 {
            self.work.neck.wait -= 1;
            return;
        }
        self.work.neck.wait = NECK_WAIT;
        let sca = self.tick.room.sca.as_ref();
        let from = self.work.neck.position.unwrap_or(self.player.pos);
        let [x, _, z] = self.player.pos;
        let angle = self.player.angle;
        let mut nearest = None;
        let mut nearest_down = None;
        let mut reach = NECK_REACH;
        let mut reach_down = i32::MAX as u32;
        for target in self.tick.neck_targets {
            if target.kind & 0xC000 != 0
                || sca.is_some_and(|sca| {
                    crate::zombie2::sca_ck_line(&sca.records, from, target.neck, NECK_LINE_MASK)
                })
                || direction_ck(x, z, target.pos[0], target.pos[2])
                    .wrapping_sub(angle)
                    .wrapping_add(NECK_VIEW)
                    & 0xFFF
                    >= NECK_VIEW * 2
            {
                continue;
            }
            if target.kind & 0x2000 == 0 {
                if target.distance < reach {
                    reach = target.distance;
                    nearest = Some(target.index);
                }
            } else if target.distance < reach_down {
                reach_down = target.distance;
                nearest_down = Some(target.index);
            }
        }
        self.work.neck.target = nearest.or(nearest_down);
    }

    pub(crate) fn rot_neck(&mut self) {
        if self.work.neck.flags & 1 != 0 {
            // The head is part `Neck_no` (`Spl_in4b`'s 0) all the same, for
            // another's aim at it.
            self.work.neck.position = match self.work.neck.joint {
                Some(0) => self.chain_position(&[0]),
                _ => self.chain_position(&[0, NECK_JOINT]),
            };
            return;
        }
        let Some(pose) = self.pose() else {
            return;
        };
        let (Some(bone), Some(root)) = (
            pose.rotations.get(NECK_JOINT).copied(),
            pose.rotations.first().copied(),
        ) else {
            return;
        };
        // `Neck_Dir_ZY` aims from the head's `+0x5C`, where the last draw's
        // `Joint_trans2` left it; the head's place on this pose is the next
        // tick's.
        let head = self.chain_position(&[0, NECK_JOINT]);
        let from = self.work.neck.position.or(head);
        let cdir = i32::from(self.player.angle as i16);
        let root = i32::from(root[1]);
        let facing = cdir + root;
        let bone = [i32::from(bone[1]), i32::from(bone[2])];
        let neck = &mut self.work.neck;
        let flags = neck.flags;
        let mut aim = [0; 2];
        neck.position = head;
        let looked_at = neck.target.and_then(|index| *self.tick.necks.get(index)?);
        if let (Some(from), Some(to)) = (from, looked_at) {
            aim = neck_direction(from, to);
        }
        if flags & 4 != 0
            && let Some(from) = from
        {
            let to = if neck.words[1] == NECK_AT_WORK {
                let necks = &self.tick.necks;
                necks.get(neck.words[0] as usize).copied().flatten()
            } else {
                Some([neck.words[0], neck.words[1], neck.words[2]].map(i32::from))
            };
            if let Some(to) = to {
                aim = neck_direction(from, to);
            }
        }
        if flags & 8 != 0 {
            aim = [i32::from(neck.words[1]) + facing, i32::from(neck.words[2])];
        }
        if flags & 0x40 != 0 {
            if neck.words[2] == 0 {
                neck.words[2] = 1;
                neck.words[1] = (NECK_LIMITS[0] + facing - 0x80) as i16;
            }
            aim[0] = i32::from(neck.words[1]);
        }
        if flags & 2 != 0 {
            aim[0] = bone[0] + facing;
        }
        if flags & 0x10 != 0 {
            aim[1] = bone[1];
        }
        if neck.target.is_none() && flags & 0x80 == 0 {
            aim = [bone[0] + facing, bone[1]];
        }

        let rate = if flags & 0x80 != 0 {
            i32::from(neck.rates[0])
        } else {
            NECK_RATES[0]
        };
        let limit = NECK_LIMITS[0];
        if limit * 2 < (aim[0] - facing + limit) & 0xFFF {
            aim[0] = if (aim[0] - facing) & 0x800 == 0 {
                limit + facing
            } else {
                facing - limit
            };
        }
        let old = i32::from(neck.turn[0]);
        let error = rate - old - bone[0] - facing + aim[0];
        let mut turn = old - rate;
        if error & 0x800 == 0 {
            turn += rate * 2;
        }
        if error & 0xFFF < rate * 2 {
            turn = aim[0] - bone[0] - facing;
            if neck.flags & 0x40 != 0 {
                neck.words[0] = neck.words[0].wrapping_sub(1);
                if neck.words[0] == 0 {
                    neck.flags = 0x12;
                }
                neck.words[1] = (facing * 2 + 0x80 - i32::from(neck.words[1])) as i16;
            }
        }
        neck.turn[0] = turn as i16;

        if neck.flags & 0x20 != 0 {
            if neck.words[2] == 0 {
                neck.words[2] = 1;
                neck.words[1] = NECK_LIMITS[1] as i16;
            }
            aim[1] = i32::from(neck.words[1]);
        }
        let rate = if neck.flags & 0x80 != 0 {
            i32::from(neck.rates[1])
        } else {
            NECK_RATES[1]
        };
        let limit = NECK_LIMITS[1];
        if limit * 2 < (aim[1] + limit) & 0xFFF {
            aim[1] = if aim[1] & 0x800 == 0 { limit } else { -limit };
        }
        let old = i32::from(neck.turn[1]);
        let error = rate - old - bone[1] + aim[1];
        let mut turn = old - rate;
        if error & 0x800 == 0 {
            turn += rate * 2;
        }
        if error & 0xFFF < rate * 2 {
            turn = aim[1] - bone[1];
            if neck.flags & 0x20 != 0 {
                if aim[1] != 0 {
                    neck.words[0] = neck.words[0].wrapping_sub(1);
                    if neck.words[0] == 0 {
                        neck.flags = 0x12;
                    }
                    neck.words[1] = 0;
                } else {
                    neck.words[1] = NECK_LIMITS[1] as i16;
                }
            }
        }
        neck.turn[1] = turn as i16;
    }

    /// Where the last of `chain`'s joints is in the world, on the current pose.
    fn chain_position(&self, chain: &[usize]) -> Option<[i32; 3]> {
        Some(self.chain_matrix(chain)?.t)
    }

    /// Where a part's matrix puts a point of its own: what `Esp_call` is given
    /// a part's matrix and a vector for.
    pub(crate) fn part_point(&self, part: usize, point: [i32; 3]) -> Option<[i32; 3]> {
        let world = self.part_matrix(part)?;
        Some(std::array::from_fn(|axis| {
            let turned: i32 = (0..3)
                .map(|index| i32::from(world.m[axis][index]) * point[index])
                .sum();
            world.t[axis] + (turned >> 12)
        }))
    }

    pub(crate) fn part_matrix(&self, part: usize) -> Option<Matrix> {
        fn chain_to(
            children: &[Vec<u8>],
            from: usize,
            part: usize,
            chain: &mut Vec<usize>,
        ) -> bool {
            chain.push(from);
            if from == part {
                return true;
            }
            let found = children.get(from).is_some_and(|next| {
                next.iter()
                    .any(|&child| chain_to(children, usize::from(child), part, chain))
            });
            if !found {
                chain.pop();
            }
            found
        }
        let mut chain = Vec::new();
        if !chain_to(&self.tick.skeleton.children, 0, part, &mut chain) {
            return None;
        }
        self.chain_matrix(&chain)
    }

    /// `Work::parts`: each part's `Workm` on the current pose, the head on
    /// its neck's turn.
    fn latch_parts(&mut self) {
        let turn = self.work.body_rotation(self.player.angle);
        self.work.parts_pose = self.pose_tree(turn);
        self.work.compose_parts();
        self.work.parts_angle = self.player.angle;
        self.work.parts_tilt = self.work.tilt;
        self.work.parts_at = Some(self.player.pos);
        self.work.drawn_turn = Some(turn);
        self.work.hair_yaws = self.hair_yaws();
    }

    /// `Op_PartsSort05` or `Op_PartsSort06` on the current pose.
    pub(crate) fn swing_hair(&mut self, hair: Option<Hair>) {
        let parts = hair.map_or_else(Vec::new, |_| self.posed_parts());
        let parent = hair.and_then(|hair| parts.get(hair.parent()).copied().flatten());
        let yaw = hair_yaw(hair, self.hair_yaws(), self.player.angle);
        self.work.hair.swing(hair, parent, yaw);
    }

    /// `Cdir_y` of part 0 and part 8, with the turn `Rot_neck` keeps apart
    /// from part 8's (`Free[0]`) unless `Neck_flg`'s 1 leaves it out.
    fn hair_yaws(&self) -> [i16; 2] {
        let rotations = self.posed_rotations();
        let yaw = |part: usize| rotations.get(part).map_or(0, |turn: &[i16; 3]| turn[1]);
        let neck = match self.work.neck.flags & 1 {
            0 => self.work.neck.turn[0],
            _ => 0,
        };
        [yaw(0), yaw(NECK_JOINT).wrapping_add(neck)]
    }

    /// Every part's `Workm` on the current pose, with the neck's turn on its
    /// joint, as the skeleton composes them from the root: what `FUN_004886f0`
    /// leaves for the ivy's vines.
    pub(crate) fn posed_parts(&self) -> Vec<Option<Matrix>> {
        self.posed_parts_turned(self.work.body_rotation(self.player.angle))
    }

    /// `CompM(M, part 0's M)` between two draws, as `FUN_0045bb80` runs it:
    /// part 0's `Workm` on the body where it stands now (`M`'s place is
    /// `Pos`) with this tick's pose under it, and `M` still turned as the
    /// last draw's `RotMatrix` left it ([`Work::drawn_turn`]). The second
    /// value is that turn. The body's own matrix with no pose.
    pub(crate) fn root_on_drawn_turn(&self) -> (Matrix, [[i16; 3]; 3]) {
        let turn = self
            .work
            .drawn_turn
            .unwrap_or_else(|| self.work.body_rotation(self.player.angle));
        let tree = self.pose_tree(turn);
        let root = match tree.local.first().copied().flatten() {
            Some(local) => tree.root.comp(&local),
            None => tree.root,
        };
        (root, turn)
    }

    /// [`Self::posed_parts`] from a root turned by `turn`.
    pub(crate) fn posed_parts_turned(&self, turn: [[i16; 3]; 3]) -> Vec<Option<Matrix>> {
        self.pose_tree(turn).compose(&[])
    }

    /// The current pose as each part's matrix on its parent's, from a root
    /// turned by `turn`, for [`PoseTree::compose`].
    pub(crate) fn pose_tree(&self, turn: [[i16; 3]; 3]) -> PoseTree {
        let skeleton = &self.tick.skeleton;
        let mut tree = PoseTree {
            root: Matrix {
                m: turn,
                t: self.player.pos,
            },
            local: vec![None; skeleton.relative.len()],
            children: skeleton.children.clone(),
            hung: None,
        };
        let Some(mut pose) = self.pose() else {
            tree.local.clear();
            return tree;
        };
        self.work.neck.apply(&mut pose);
        for (part, local) in tree.local.iter_mut().enumerate() {
            let Some(rotation) = pose.rotations.get(part) else {
                continue;
            };
            let t = if part == 0 {
                let [x, y, z] = pose.offset;
                Some([x, self.work.root_height(&self.player.anim, y), z])
            } else {
                self.relative(part)
            };
            *local = t.map(|t| Matrix {
                m: self.part_rotation(part, *rotation),
                t: t.map(i32::from),
            });
        }
        lean(&mut tree.local, self.work.lean);
        tree
    }

    /// A move that writes a part's own rotation (`+0x68`) after its
    /// `Joint_move`: it's drawn so, and the next `J_seq`'s blend starts there.
    pub(crate) fn set_part_rotation(&mut self, part: usize, rotation: [i16; 3]) {
        if let Some(now) = self.posed_rotations().get(part) {
            let delta = std::array::from_fn(|axis| rotation[axis].wrapping_sub(now[axis]));
            self.turn_parts(vec![(part, delta)]);
        }
    }

    /// The parts' own rotations on the current pose: `+0x68`, which
    /// `Rot_neck_em` puts back after it builds the neck's matrix.
    pub(crate) fn posed_rotations(&self) -> Vec<[i16; 3]> {
        self.pose().map_or_else(Vec::new, |pose| pose.rotations)
    }

    /// A part's `M`: its own rotation and its place under its parent.
    pub(crate) fn part_local(&self, part: usize) -> Option<Matrix> {
        let pose = self.pose()?;
        Some(Matrix {
            m: self.part_rotation(part, *pose.rotations.get(part)?),
            t: self.relative(part)?.map(i32::from),
        })
    }

    /// Where every part sits under its parent ([`part_places`]).
    pub(crate) fn part_places(&self) -> Vec<[i16; 3]> {
        part_places(&self.tick.skeleton.relative, &self.work.joint_offsets)
    }

    /// Where a part sits under its parent: the skeleton's, or what the work
    /// put in its place.
    fn relative(&self, part: usize) -> Option<[i16; 3]> {
        part_place(&self.tick.skeleton.relative, &self.work.joint_offsets, part)
    }

    /// `Joint_trans2`'s `Workm`s, in `parts`, from last tick's: the parts
    /// go in index order, each on its parent's `Workm` (this tick's for a
    /// parent before it, last tick's for one after it), and a part whose
    /// `Be_flg` bit 0 is clear (`hidden`) isn't transformed at all, so it
    /// keeps last tick's matrix and its children compose with that.
    pub(crate) fn joint_trans2(&self, hidden: u32, parts: &mut Vec<Option<Matrix>>) {
        let skeleton = &self.tick.skeleton;
        let count = skeleton.relative.len();
        parts.resize(count, None);
        let Some(pose) = self.pose() else {
            return;
        };
        let mut parents = vec![None; count];
        for (parent, children) in skeleton.children.iter().enumerate() {
            for &child in children {
                if let Some(slot) = parents.get_mut(usize::from(child)) {
                    *slot = Some(parent);
                }
            }
        }
        let root = Matrix {
            m: self.work.body_rotation(self.player.angle),
            t: self.player.pos,
        };
        for part in 0..count {
            if part < 32 && hidden & 1 << part != 0 {
                continue;
            }
            let parent = if part == 0 {
                Some(root)
            } else {
                parents[part].and_then(|parent| parts[parent])
            };
            let t = if part == 0 {
                let [x, y, z] = pose.offset;
                Some([x, self.work.root_height(&self.player.anim, y), z])
            } else {
                self.relative(part)
            };
            parts[part] = match (parent, t, pose.rotations.get(part)) {
                (Some(parent), Some(t), Some(rotation)) => Some(parent.comp(&Matrix {
                    m: self.part_rotation(part, *rotation),
                    t: t.map(i32::from),
                })),
                _ => None,
            };
        }
    }

    fn chain_matrix(&self, chain: &[usize]) -> Option<Matrix> {
        self.chain_matrix_turned(chain, self.work.body_rotation(self.player.angle))
    }

    /// [`Self::chain_matrix`] from a root turned by `turn`.
    fn chain_matrix_turned(&self, chain: &[usize], turn: [[i16; 3]; 3]) -> Option<Matrix> {
        let pose = self.pose()?;
        let mut world = Matrix {
            m: turn,
            t: self.player.pos,
        };
        for &part in chain {
            let t = if part == 0 {
                let [x, y, z] = pose.offset;
                [x, self.work.root_height(&self.player.anim, y), z]
            } else {
                self.relative(part)?
            };
            world = world.comp(&Matrix {
                m: self.part_rotation(part, *pose.rotations.get(part)?),
                t: t.map(i32::from),
            });
        }
        Some(world)
    }

    /// Where `Foot_set_pl` finds the foot at the end of `chain`: its `Workm`,
    /// which the last draw left. What has moved the body since (an enemy's
    /// push, which comes before `Player_move`, or a script's `pos_set`) hasn't
    /// moved it, so the foot takes the body back. Before any draw it is on the
    /// current pose.
    pub(crate) fn planted_foot(&self, chain: &[usize]) -> Option<[i32; 3]> {
        Some(self.drawn_part(*chain.last()?)?.t)
    }

    /// `Foot_set_pl`: move the player so the foot stays where it was planted.
    pub(crate) fn foot_set(&mut self, planted: Option<[i32; 3]>) {
        if let (Some(planted), Some(foot)) = (planted, self.foot_position()) {
            self.player.pos[0] += planted[0] - foot[0];
            self.player.pos[2] += planted[2] - foot[2];
        }
    }

    /// A clip of the stance, from its first frame, blended in.
    fn aim_clip(&mut self, clip: u8) {
        self.work.routine[3] = 1;
        self.work.bank = Bank::Weapon;
        self.work.move_no = clip;
        self.work.move_cnt = 0;
        self.work.hokan = FULL_BLEND;
    }

    /// The keys' turn while aiming (`pl_mv05_w1_t0`, `0x4d5020`, and the
    /// aim's other states), on the whole word as [`Self::turn`]'s.
    fn aim_turn(&mut self, key: u16, rate: u16) {
        if key & KEY_LEFT != 0 {
            self.player.angle = self.player.angle.wrapping_sub(rate);
        }
        if key & KEY_RIGHT != 0 {
            self.player.angle = self.player.angle.wrapping_add(rate);
        }
    }

    fn aim_stage(&mut self, stage: u8) {
        self.work.routine[2] = stage;
        self.work.routine[3] = 0;
    }

    fn set_tilt(&mut self, tilt: u16) {
        self.work.status_flg = self.work.status_flg & 0x1FFF | tilt;
    }

    /// `pl_mv05_w1_t0`.
    fn aim_raise(&mut self, key: u16, drawn: &DrawnParts) {
        match self.work.routine[3] {
            0 => {
                self.aim_clip(AIM_RAISE_CLIP);
                self.set_tilt(TILT_LEVEL);
                self.em_ck(self.raise_reach());
                self.work.aimed_again = false;
                self.work.neck.flags |= 0x12;
                self.work.spd[0] = 0;
            }
            1 => {}
            2 => {
                self.aim_stage(1);
                return;
            }
            _ => return,
        }
        self.aim_splashes(300, drawn);
        if !self.tick.weapon.free_aim
            && let Some(target) = self.aim_target()
        {
            let to = direction_ck(
                self.player.pos[0],
                self.player.pos[2],
                target.at[0],
                target.at[1],
            );
            self.player.angle = goto(self.player.angle, to, self.tick.weapon.enemy_turn());
        }
        // A tilt down looks again, for the nearest within reach (`Key_trg`'s 0x20).
        if self.work.key_trg & KEY_TILT_DOWN != 0 && !self.work.aimed_again {
            self.em_ck(3000);
            self.work.aimed_again = true;
        }
        self.aim_turn(key, AIM_RAISE_TURN);
        if self.joint_move() {
            self.work.routine[3] += 1;
        }
        // The spark shot and the rocket launcher raise level, whatever is held.
        if !self.tick.weapon.tilts() {
            return;
        }
        if self.work.move_cnt > self.tick.weapon.tilt_down_frame() && key & KEY_TILT_DOWN != 0 {
            self.aim_stage(1);
            self.set_tilt(TILT_DOWN);
            return;
        }
        if self.work.move_cnt > self.tick.weapon.tilt_up_frame() && key & KEY_TILT_UP != 0 {
            self.aim_stage(1);
            self.set_tilt(TILT_UP);
        }
    }

    /// `Em_ck`, from the neck.
    fn em_ck(&mut self, range: u32) {
        let neck = self.work.neck.position.unwrap_or(self.player.pos);
        let sca = sca_records(self.tick);
        self.work.aim_target =
            crate::weapon2::em_ck(self.tick.targets, sca, self.player.pos, neck, range);
    }

    /// The body `pEnemy_ptr` has, if it is an enemy's.
    fn aim_target(&self) -> Option<&crate::weapon2::Target> {
        let slot = self.work.aim_target?;
        self.tick.targets.iter().find(|target| target.slot == slot)
    }

    /// `pl_mv05_w1_t5` (`0x4d6c20`), every weapon's: the target switches on
    /// the first tick, and the player turns to it for up to 13 ticks or until
    /// they face it. The clip is set but nothing steps it, so the parts stay
    /// as they were until the hold's own. With nobody to turn to it goes
    /// straight back to the hold.
    fn aim_switch(&mut self) {
        match self.work.routine[3] {
            0 => {
                self.work.routine[3] = 1;
                let slots = self.tick.neck_targets.iter();
                let live: Vec<usize> = slots.filter_map(|body| body.index.checked_sub(2)).collect();
                let neck = self.work.neck.position.unwrap_or(self.player.pos);
                self.work.aim_target = crate::weapon2::next_target(
                    self.tick.targets,
                    &live,
                    usize::from(self.tick.enemies),
                    sca_records(self.tick),
                    (self.player.pos, neck, self.player.angle),
                    self.work.aim_target,
                );
                if self.work.aim_target.is_none() {
                    self.aim_stage(1);
                    return;
                }
                self.work.bank = Bank::Weapon;
                self.work.move_no = AIM_RAISE_CLIP;
                self.work.move_cnt = 3;
                self.work.hokan = 0xF;
                self.work.switch_ticks = AIM_SWITCH_TICKS;
            }
            1 => {}
            _ => return,
        }
        if let Some(at) = self.aim_target().map(|target| target.pos) {
            self.work.switch_at = at;
        }
        let at = self.work.switch_at;
        let [x, _, z] = self.player.pos;
        let to = direction_ck(x, z, at[0], at[2]);
        self.player.angle = goto(self.player.angle, to, AIM_SWITCH_TURN);
        if crate::weapon2::faces(self.player.pos, self.player.angle, at, 0x10) {
            self.aim_stage(1);
        }
        if self.work.switch_ticks == 0 {
            self.aim_stage(1);
        }
        self.work.switch_ticks = self.work.switch_ticks.wrapping_sub(1);
    }

    /// `hit_scan_ck` and `Weapon_at_ck`, on a tick the shot looks for a body.
    fn shoot(&mut self) {
        let weapon = self.tick.weapon.id;
        let level = self.work.shot_level;
        let shooter = crate::weapon2::Shooter {
            pos: self.player.pos,
            neck: self.work.neck.position.unwrap_or(self.player.pos),
            turn: self.work.m_turn(self.player.angle),
            weapon,
            level,
        };
        let sca = sca_records(self.tick);
        self.work.hit = crate::weapon2::weapon_at_ck(&shooter, self.tick.targets, sca);
    }

    /// The clip of `clips` for the tilt.
    fn tilt_clip(&self, clips: [u8; 3]) -> u8 {
        match self.work.status_flg >> 13 {
            1 => clips[0],
            2 => clips[1],
            4 => clips[2],
            _ => 0,
        }
    }

    /// `pl_mv05_w1_t1`, and `pl_mv05_w2_t1` on its own clips.
    fn aim_hold(&mut self, key: u16) {
        if self.work.routine[3] == 0 {
            self.aim_clip(self.tilt_clip(self.tick.weapon.hold_clips()));
            // The knife makes no noise aiming but the stance's own.
            self.work.noise |= if self.tick.weapon.is_knife() {
                0x08
            } else {
                0x18
            };
        }
        if key & KEY_AIM == 0 {
            self.aim_stage(3);
            return;
        }
        // `pl_mv05_w2_t1` leaves the spark shot's tilt as it is, and
        // `pl_mv05_w1_t1` the rocket launcher's, raising `fg_status`'s
        // `0x40000` instead.
        let tilts = self.tick.weapon.hold_tilts();
        if self.tick.weapon.id == ROCKET {
            self.work.status_raise |= STATUS_ROCKET_HELD;
        }
        if tilts && key & KEY_TILT_UP != 0 && self.work.status_flg & TILT_UP == 0 {
            self.work.routine[3] = 0;
            self.set_tilt(TILT_UP);
            return;
        }
        if tilts && key & KEY_TILT_DOWN != 0 && self.work.status_flg & TILT_DOWN == 0 {
            self.work.routine[3] = 0;
            self.set_tilt(TILT_DOWN);
            return;
        }
        if tilts
            && key & (KEY_TILT_UP | KEY_TILT_DOWN) == 0
            && self.work.status_flg & TILT_LEVEL == 0
        {
            self.work.routine[3] = 0;
            self.set_tilt(TILT_LEVEL);
            return;
        }
        // The raw pad's press (`0x9885FE`), not `Key`'s.
        if self.tick.input.lock_pressed && !self.tick.weapon.free_aim {
            self.aim_stage(5);
        }
        if key & KEY_FIRE != 0 {
            if self.tick.weapon.endless_flag() {
                self.work.status_raise |= STATUS_ENDLESS;
            }
            if self.tick.weapon.loaded {
                self.aim_stage(2);
                return;
            }
            if self.tick.input.fire_pressed {
                // The reload starts next tick: this one still turns and
                // steps the hold (`pl_mv05_w1` falls through to `Joint_move`).
                if self.tick.weapon.spare {
                    self.aim_stage(4);
                } else {
                    self.player.queue_sound(SOUND_EMPTY);
                }
            }
        }
        self.aim_turn(key, AIM_HOLD_TURN);
        self.joint_move();
    }

    /// `pl_mv05_w1_t2`.
    fn aim_fire(&mut self, key: u16, drawn: &DrawnParts) {
        if self.work.routine[3] == 0 {
            // The matrix `Shoot_camera` reads is the last tick's, so the new
            // clip mustn't be set yet.
            self.work.shot_line =
                self.part_matrix(SHOT_PART)
                    .map(|hand| crate::weapon2::ShotLine {
                        from: hand.t,
                        matrix: hand.m,
                    });
            let bow_hand = self.part_matrix(SHOT_PART);
            let clip = match self.work.status_flg >> 13 {
                1 => AIM_FIRE_CLIPS[0],
                2 => AIM_FIRE_CLIPS[1],
                4 => AIM_FIRE_CLIPS[2],
                _ => 0,
            };
            self.aim_clip(clip);
            self.work.noise |= 1;
            if self.tick.weapon.id == crate::bow2::BOW {
                // `FUN_004d58c0`: a silent shot of three bolts.
                self.work.noise &= !1;
                if let Some(hand) = bow_hand {
                    let quiver = self.work.quiver.get_or_insert_with(Default::default);
                    for side in 0..3 {
                        quiver.launch(side, &hand, self.player.angle);
                    }
                }
            }
            // Leon's 8 and 0xA fire weapon 2 with one hand, and the other
            // hangs (`0x4D5569`).
            let part = if matches!(self.tick.id, 8 | 0xA) && self.tick.weapon.id == 2 {
                SHOT_PART
            } else {
                HAND_PART
            };
            let hand = self.part_point(part, [0; 3]).unwrap_or(self.player.pos);
            self.work.shot_level = crate::weapon2::hit_scan_ck(
                self.tick.id,
                self.tick.weapon.id,
                self.player.pos[1],
                self.work.parts0_y,
                hand[1],
            );
            self.work.shot_ticks = self.tick.weapon.shot_ticks();
            // `pl_mv05_t2_init`'s `Tama_decrease_i`, which leaves a count of
            // `0xFF` as it is.
            self.work.fired = self.tick.weapon.rounds != ENDLESS;
            self.work.spd = [0; 3];
        }
        if self.work.shot_ticks & 1 != 0 && self.tick.weapon.looks() {
            self.shoot();
        }
        self.work.shot_ticks >>= 1;
        self.aim_turn(key, AIM_FIRE_TURN);
        if key & KEY_AIM == 0 && self.work.move_cnt > self.tick.weapon.fire_cancel_frame() {
            self.aim_stage(1);
            self.work.spd = [0; 3];
            return;
        }
        let shot_from = self.work.effects.len();
        self.shot_effects();
        let kicks = matches!(self.tick.weapon.id, 6 | 8) && self.tick.id != 0xB;
        if kicks {
            self.spd_get();
        }
        let ended = self.joint_move();
        if ended {
            self.aim_stage(1);
            self.work.spd = [0; 3];
        }
        // The splashes come before `pl_wp02_tbl`'s calls in the original,
        // which takes the effects' draws in the order they were called.
        let splash_from = self.work.effects.len();
        let draws_from = self.work.water_draws.len();
        self.aim_splashes(200, drawn);
        let splashes = self.work.effects.split_off(splash_from);
        self.work.effects.splice(shot_from..shot_from, splashes);
        for draw in &mut self.work.water_draws[draws_from..] {
            draw.effect = draw.effect - splash_from + shot_from;
        }
        if matches!(self.tick.weapon.id, GRENADES..=ACID_ROUNDS)
            && self.work.move_cnt == 8
            && !self.tick.weapon.loaded
        {
            // `FUN_004d6150` and `FUN_004d6460`: the grenade launcher's last
            // round stops the shot. The bowgun's plays on: its
            // `pl_w01_t2_move` only plays sounds.
            self.aim_stage(1);
            self.work.spd = [0; 3];
        }
        // Then it breaks open, a frame sooner from the clip aimed up.
        let opens = if self.work.move_no == AIM_FIRE_CLIPS[2] {
            9
        } else {
            10
        };
        if matches!(self.tick.weapon.id, GRENADES..=ACID_ROUNDS)
            && self.work.move_cnt == opens
            && let Some(barrel) = &mut self.work.barrel
        {
            barrel.open();
        }
        // `pl_w01_t2_move`, the bowgun's, only plays them.
        let sounds = matches!(self.tick.weapon.id, 7 | GRENADES..=crate::bow2::BOW);
        if sounds && self.work.now_seq & FRAME_SOUND != 0 {
            self.player
                .queue_sound(((self.work.now_seq & FRAME_SOUND_SLOT) >> 16) as u16);
        }
        if kicks {
            self.add_speed_xz();
        }
        // `pl_w06_t2_move` and `pl_w08_t2_move` end by dropping `fg_status`'s
        // `0x80`: the cut follows a player the shot's kick moves.
        if matches!(self.tick.weapon.id, 6 | 8) {
            self.work.view_released = true;
        }
    }

    /// `pl_mv05_w4_t2` (`0x4d8ea0`): the custom handgun's shots. `hit_scan_ck`
    /// looks at the hand on every tick. It fires on frame 0, and again on
    /// frames 3 and 6 while the trigger is held and the gun has a round;
    /// otherwise, or on frame 3 with [`Weapon::manual`], it goes to frame 10,
    /// the burst's end. Each shot starts `Weapon_at_ck`'s sequence, takes a
    /// round and sets the shot's line; `Weapon_at_ck` runs on every tick.
    fn aim_custom(&mut self, key: u16, drawn: &DrawnParts) {
        if self.work.routine[3] == 0 {
            let clip = self.tilt_clip(AIM_FIRE_CLIPS);
            self.aim_clip(clip);
            self.work.noise |= 1;
            self.work.spd = [0; 3];
        }
        let hand = self
            .part_point(HAND_PART, [0; 3])
            .unwrap_or(self.player.pos);
        self.work.shot_level = crate::weapon2::hit_scan_ck(
            self.tick.id,
            self.tick.weapon.id,
            self.player.pos[1],
            self.work.parts0_y,
            hand[1],
        );
        let weapon = self.tick.weapon;
        if weapon.manual && self.work.move_cnt == CUSTOM_REFIRE[0] {
            self.work.move_cnt = CUSTOM_BURST_END;
            self.work.hokan = CUSTOM_BURST_END_BLEND;
        }
        let frame = self.work.move_cnt;
        let fires = if frame == 0 {
            true
        } else if CUSTOM_REFIRE.contains(&frame) {
            let again = key & KEY_FIRE != 0 && weapon.loaded;
            if !again {
                self.work.move_cnt = CUSTOM_BURST_END;
                self.work.hokan = CUSTOM_BURST_END_BLEND;
            }
            again
        } else {
            false
        };
        if fires {
            self.init_weapon_at();
            // `Tama_decrease_i`: one round, none from an empty gun or one
            // that never runs out.
            if !weapon.infinite && weapon.rounds != ENDLESS && weapon.rounds > self.work.spent {
                self.work.spent += 1;
            }
            // `Shoot_camera` reads the hand as the last draw left it.
            self.work.shot_line =
                self.part_matrix(SHOT_PART)
                    .map(|hand| crate::weapon2::ShotLine {
                        from: hand.t,
                        matrix: hand.m,
                    });
        }
        if self.weapon_at_seq() {
            self.shoot();
        }
        self.aim_turn(key, AIM_FIRE_TURN);
        if key & KEY_AIM == 0 && self.work.move_cnt > weapon.fire_cancel_frame() {
            self.aim_stage(1);
            self.work.spd = [0; 3];
            return;
        }
        let shot_from = self.work.effects.len();
        self.shot_effects();
        if self.joint_move() {
            self.aim_stage(1);
            self.work.spd = [0; 3];
        }
        // `Pl_water` comes before `pl_w04_t2_move`'s calls in the original.
        let water = self.work.water;
        if water != 0
            && i32::from(water) < self.drawn_ground()
            && self.work.move_cnt < 6
            && self.work.move_cnt & 1 != 0
        {
            let splash_from = self.work.effects.len();
            let draws_from = self.work.water_draws.len();
            self.pl_water(drawn[0]);
            let splashes = self.work.effects.split_off(splash_from);
            self.work.effects.splice(shot_from..shot_from, splashes);
            for draw in &mut self.work.water_draws[draws_from..] {
                draw.effect = draw.effect - splash_from + shot_from;
            }
        }
    }

    /// `pl_mv05_w2_t2`: the burst, for as long as the trigger is held and the
    /// gun has rounds. `hit_scan_ck` looks at the hand on every tick, and
    /// `Weapon_at_ck` follows the weapon's sequence; a change of tilt goes on
    /// from the frame the burst had reached. Letting go of the trigger plays
    /// the burst's end, from which a press fires again.
    fn aim_burst(&mut self, key: u16, drawn: &DrawnParts) {
        let hand = self
            .part_point(HAND_PART, [0; 3])
            .unwrap_or(self.player.pos);
        self.work.shot_level = crate::weapon2::hit_scan_ck(
            self.tick.id,
            self.tick.weapon.id,
            self.player.pos[1],
            self.work.parts0_y,
            hand[1],
        );
        let weapon = self.tick.weapon;
        match self.work.routine[3] {
            0..=2 => {
                if self.work.routine[3] == 0 {
                    self.aim_clip(self.tilt_clip(BURST_CLIPS));
                }
                if self.work.routine[3] == 1 {
                    // A new tilt keeps the frame.
                    self.work.move_no = self.tilt_clip(BURST_CLIPS);
                    self.work.hokan = FULL_BLEND;
                    self.init_weapon_at();
                    self.work.routine[3] = 2;
                }
                let spends = weapon.id != SMG || self.work.move_cnt.is_multiple_of(3);
                if spends && !self.tama_decrease() {
                    self.work.routine[3] = 3;
                    return;
                }
                self.work.noise |= 1;
                if self.weapon_at_seq() {
                    self.shoot();
                }
                let shot_hand = self.drawn_part(SHOT_PART);
                self.joint_move();
                self.burst_effects(shot_hand);
                if key & KEY_AIM == 0 {
                    self.aim_stage(3);
                    return;
                }
                let tilt = if key & KEY_TILT_UP != 0 && self.work.status_flg & TILT_UP == 0 {
                    Some(TILT_UP)
                } else if key & KEY_TILT_DOWN != 0 && self.work.status_flg & TILT_DOWN == 0 {
                    Some(TILT_DOWN)
                } else if key & (KEY_TILT_UP | KEY_TILT_DOWN) == 0
                    && self.work.status_flg & TILT_LEVEL == 0
                {
                    Some(TILT_LEVEL)
                } else {
                    None
                };
                if let Some(tilt) = tilt {
                    self.work.routine[3] = 1;
                    self.set_tilt(tilt);
                    if weapon.id == FLAMETHROWER {
                        self.player.queue_sound(SOUND_FLAME_TILT);
                    }
                    return;
                }
                if key & KEY_FIRE == 0 {
                    self.work.routine[3] = 3;
                    return;
                }
                let water = self.work.water;
                if water != 0
                    && i32::from(water) < self.drawn_ground()
                    && self.work.move_cnt & 3 == 0
                {
                    self.pl_water(drawn[0]);
                }
            }
            3 | 4 => {
                if self.work.routine[3] == 3 {
                    self.aim_clip(self.tilt_clip(BURST_END_CLIPS));
                    self.work.routine[3] = 4;
                }
                if self.joint_move() {
                    self.work.routine[3] += 1;
                }
                if key & KEY_FIRE != 0 {
                    if weapon.loaded {
                        self.work.routine[2] = 2;
                        self.work.routine[3] = 1;
                        return;
                    }
                    if self.tick.input.fire_pressed {
                        if weapon.spare {
                            self.aim_stage(4);
                        } else {
                            self.player.queue_sound(SOUND_EMPTY);
                        }
                    }
                }
            }
            5 => self.aim_stage(1),
            _ => {}
        }
        self.aim_turn(key, BURST_TURN);
    }

    /// `pl_mv05_w5_t2` (`0x4d9140`): the gatling gun. It spins up (clip 0xA,
    /// sound 0xB), then fires (clip 0xB) for as long as the trigger is held:
    /// `Weapon_at_ck` at the level's record (`BYTE_0053a522`, with no
    /// `hit_scan_ck`) on its sequence, then `pl_w12_t2_move`. Letting go of
    /// the trigger spins it down (clip 0xD, sound 0xC), from which a press
    /// fires again; letting go of the aim lowers it with the same sound. It
    /// takes no rounds. The barrels are driven until it is let go.
    fn aim_gatling(&mut self, key: u16, drawn: &DrawnParts) {
        if self.work.routine[3] <= 2
            && let Some(barrel) = &mut self.work.barrel
        {
            barrel.drive();
        }
        match self.work.routine[3] {
            0 | 1 => {
                if self.work.routine[3] == 0 {
                    self.work.status_flg |= TILT_LEVEL;
                    self.aim_clip(GATLING_SPIN_UP_CLIP);
                    self.init_weapon_at();
                    self.player.queue_sound(SOUND_GATLING_SPIN_UP);
                }
                if self.joint_move() {
                    self.aim_clip(GATLING_FIRE_CLIP);
                    self.work.routine[3] = 2;
                }
            }
            2 => {
                self.work.noise |= 1;
                self.work.shot_level = 1;
                if self.weapon_at_seq() {
                    self.shoot();
                }
                let shot_hand = self.drawn_part(SHOT_PART);
                self.joint_move();
                self.gatling_effects(shot_hand);
                if key & KEY_AIM == 0 {
                    self.aim_stage(3);
                    self.player.queue_sound(SOUND_GATLING_SPIN_DOWN);
                    return;
                }
                if key & KEY_FIRE == 0 {
                    self.work.routine[3] = 3;
                    return;
                }
                let water = self.work.water;
                if water != 0
                    && i32::from(water) < self.drawn_ground()
                    && self.work.move_cnt & 3 == 0
                {
                    self.pl_water(drawn[0]);
                }
            }
            3 | 4 => {
                if self.work.routine[3] == 3 {
                    self.aim_clip(GATLING_SPIN_DOWN_CLIP);
                    self.work.routine[3] = 4;
                    self.work.spd[0] = 0;
                    self.player.queue_sound(SOUND_GATLING_SPIN_DOWN);
                }
                if self.joint_move() {
                    self.work.routine[3] += 1;
                }
                if key & KEY_FIRE != 0 {
                    // `Tama_ck_i`: its flag is up, so it is always loaded.
                    self.work.status_raise |= STATUS_ENDLESS;
                    self.work.routine[2] = 2;
                    self.work.routine[3] = 1;
                    return;
                }
            }
            5 => self.aim_stage(1),
            _ => {}
        }
        self.aim_turn(key, AIM_FIRE_TURN);
    }

    /// `pl_w12_t2_move`, on the frame `Joint_move` reached, from the hand as
    /// the last draw left it. The case's turn waits for its `Rnd`
    /// ([`Work::water_draws`]).
    fn gatling_effects(&mut self, hand: Option<Matrix>) {
        let frame = self.work.move_cnt;
        let Some(hand) = hand else {
            return;
        };
        let angle = self.player.angle as i16;
        let push = |work: &mut Work, word: u32, dir: i16, point: [i16; 3], turn| {
            work.effects.push(EffectCall {
                kind: (word >> 24) as u8,
                row: (word >> 16) as u8,
                size: word as u16,
                dir,
                at: crate::esp2::apply_matrix(&hand, point),
                motion: None,
                on: Some((SHOT_PART as u8, hand, point)),
                turn,
                generation: None,
            });
        };
        if frame % 3 == 1 {
            for word in GATLING_FLASH {
                push(self.work, word, 0, GATLING_FLASH_POINT, None);
            }
            let (word, point) = GATLING_FLASH_3D;
            push(self.work, word, 0, point, Some(GATLING_FLASH_TURN));
        }
        if frame % 6 == 1 {
            let (word, point) = GATLING_SMOKE;
            push(self.work, word, 0, point, None);
            let (word, point) = GATLING_CASE;
            push(self.work, word, angle, point, None);
            self.work.water_draws.push(WaterDraw {
                effect: self.work.effects.len() - 1,
                kind: Draw::Case,
            });
        }
    }

    /// `pl_mv05_w3_t2` (`0x4d8b40`): the spark shot. Its first tick looks
    /// for a body, at the level and then low (`Weapon_at_ck` with `0x8000`,
    /// which hurts nothing), keeps the one found and takes a round. The shot
    /// then plays (clip 0xA): a flash on its first frame, and the miss's
    /// sparks (`Esp_3E`) if it found none. With a body, the fourth frame
    /// holds on it (clip 0xB), takes two more rounds and lets the root
    /// motion move the player, and its first frame strikes (`Esp_0E`), with
    /// the cut free to change.
    fn aim_spark(&mut self, key: u16, drawn: &DrawnParts) {
        let rounds = self.tick.weapon.rounds;
        // `Tama_decrease_i`'s 0xE: a gun at `0xFF` (none to take) keeps it.
        let spend = |work: &mut Work, taken: u8| {
            if rounds != 0xFF {
                work.spent = work.spent.wrapping_add(taken);
            }
        };
        match self.work.routine[3] {
            0 | 1 => {
                if self.work.routine[3] == 0 {
                    self.aim_clip(SPARK_CLIP);
                    self.work.noise |= 1;
                    self.work.spark_target = [1, 0].into_iter().find_map(|level| self.look(level));
                    spend(self.work, 1);
                }
                if self.joint_move() {
                    self.aim_stage(1);
                }
                if self.work.move_cnt == 4 && self.work.spark_target.is_some() {
                    self.work.routine[3] = 2;
                    self.work.move_no = SPARK_HOLD_CLIP;
                    self.work.move_cnt = 0;
                    self.work.hokan = 0;
                    spend(self.work, 2);
                }
                if self.work.move_cnt == 1 {
                    self.spark_effect(SPARK_FLASH, 0, SPARK_FLASH_POINT);
                    if self.work.spark_target.is_none() {
                        self.spark_effect(SPARK_MISS, self.player.angle as i16, SPARK_POINT);
                    }
                }
                self.spark_rings(drawn);
            }
            2 => {
                self.spd_get();
                if self.joint_move() {
                    self.aim_stage(1);
                    self.work.spd = [0; 3];
                }
                self.add_speed_xz();
                if self.work.move_cnt > 0x14 && key & KEY_AIM == 0 {
                    self.work.spd = [0; 3];
                    self.aim_stage(1);
                    return;
                }
                self.spark_rings(drawn);
                if self.work.move_cnt == 1 {
                    self.spark_effect(SPARK_STRIKE, self.player.angle as i16, SPARK_POINT);
                }
                self.work.view_released = true;
            }
            _ => {}
        }
        self.aim_turn(key, AIM_FIRE_TURN);
        if key & KEY_AIM == 0 && self.work.move_cnt > self.tick.weapon.fire_cancel_frame() {
            self.aim_stage(1);
        }
    }

    /// `Weapon_at_ck` with `0x8000` at record `level`: the body the shot
    /// would hit, which keeps its life.
    fn look(&self, level: usize) -> Option<usize> {
        let shooter = crate::weapon2::Shooter {
            pos: self.player.pos,
            neck: self.work.neck.position.unwrap_or(self.player.pos),
            turn: self.work.m_turn(self.player.angle),
            weapon: self.tick.weapon.id,
            level,
        };
        let sca = sca_records(self.tick);
        crate::weapon2::weapon_at_ck(&shooter, self.tick.targets, sca).map(|hit| hit.slot)
    }

    /// The spark shot's `Pl_water`: the rings on frames 1, 3 and 5 while the
    /// water is above `Ground`.
    fn spark_rings(&mut self, drawn: &DrawnParts) {
        let water = self.work.water;
        if water != 0
            && i32::from(water) < self.drawn_ground()
            && self.work.move_cnt < 6
            && self.work.move_cnt & 1 != 0
        {
            self.pl_water(drawn[0]);
        }
    }

    /// An `Esp_call` of `word` on part 11's `Workm`, at `point` on it.
    fn spark_effect(&mut self, word: u32, dir: i16, point: [i16; 3]) {
        let Some(hand) = self.drawn_part(SHOT_PART) else {
            return;
        };
        self.work.effects.push(EffectCall {
            kind: (word >> 24) as u8,
            row: (word >> 16) as u8,
            size: word as u16,
            dir,
            at: crate::esp2::apply_matrix(&hand, point),
            motion: None,
            on: Some((SHOT_PART as u8, hand, point)),
            turn: None,
            generation: None,
        });
    }

    /// `init_Weapon_at`: the sequence from its start.
    fn init_weapon_at(&mut self) {
        let sequence = self.tick.weapon.burst_sequence();
        self.work.attw = (0, sequence[0].1);
    }

    /// `Weapon_at_ck`'s walk of the sequence: whether this tick looks for a
    /// body.
    fn weapon_at_seq(&mut self) -> bool {
        let (attw, looks) = attw_step(self.tick.weapon.burst_sequence(), self.work.attw);
        self.work.attw = attw;
        looks
    }

    /// `Tama_decrease_i` for the bursts: seven calls in eight take nothing
    /// ([`Work::tama_count`]), and the eighth takes two rounds, or finds the
    /// gun empty after one.
    fn tama_decrease(&mut self) -> bool {
        // Its first tests: the weapon's bit of the extras word, then a count
        // of 0xFF, take nothing and leave the counter.
        if self.tick.weapon.infinite || self.tick.weapon.rounds == 0xFF {
            return true;
        }
        let count = self.work.tama_count.wrapping_add(1);
        if count < 8 {
            self.work.tama_count = count;
            return true;
        }
        self.work.tama_count = 0;
        let left = self.tick.weapon.rounds.saturating_sub(self.work.spent);
        if left == 0 {
            return false;
        }
        self.work.spent += 1;
        if left == 1 {
            return false;
        }
        self.work.spent += 1;
        true
    }

    /// `pl_w0f_t2_move` and `pl_w10_t2_move`, on the frame `Joint_move`
    /// reached, from the hand as the last draw left it.
    fn burst_effects(&mut self, hand: Option<Matrix>) {
        let frame = self.work.move_cnt;
        let angle = self.player.angle as i16;
        let mut calls: Vec<(u32, i16, [i16; 3])> = Vec::new();
        if self.tick.weapon.id == SMG {
            if frame % 3 == 1 {
                let point = [0x46, 1000, if self.tick.id > 3 { -100 } else { -60 }];
                calls.extend(SMG_FLASH.map(|word| (word, 0, point)));
            }
            if frame % 6 == 1 {
                let (word, turn, point) = SMG_CASE;
                calls.push((word, angle.wrapping_add(turn), point));
            }
        } else {
            if frame % 3 == 1 {
                self.work.flame_light = true;
                let (word, point) = FLAME;
                calls.push((word, angle, point));
            }
            // At `+0x790`: part 11's `Pos_x` to `Pos_z`, its place under its
            // parent, which `Snd_se_on` takes as a point in the room.
            let at = self
                .relative(SHOT_PART)
                .map_or(self.player.pos, |pos| pos.map(i32::from));
            if frame == 1 {
                self.player.queue_sound_at(SOUND_FLAME_START, at);
            }
            if frame == 0xB {
                self.player.queue_sound_at(SOUND_FLAME_GO_ON, at);
            }
        }
        let Some(hand) = hand else {
            return;
        };
        for (word, dir, point) in calls {
            self.work.effects.push(EffectCall {
                kind: (word >> 24) as u8,
                row: (word >> 16) as u8,
                size: word as u16,
                dir,
                at: crate::esp2::apply_matrix(&hand, point),
                motion: None,
                on: Some((SHOT_PART as u8, hand, point)),
                turn: None,
                generation: None,
            });
        }
    }

    /// `Em_ck`'s reach as the raise starts: none for the guns, and the knife's.
    fn raise_reach(&self) -> u32 {
        if !self.tick.weapon.is_knife() {
            return 0;
        }
        knife_reach(self.tick.room.origin())
    }

    /// `pl_mv05_w0_t6` (`0x4486c0`): the blade's bounce off a wall, until its
    /// clip ends.
    fn knife_bounce(&mut self) {
        if self.joint_move_late(KNIFE_BOUNCE_STEP) {
            self.aim_stage(1);
        }
    }

    /// `pl_mv05_w0_t2` (`0x4d4b40`): the knife's slash. It doesn't turn, spend
    /// anything or make a noise. From the seventh frame to the twelfth the
    /// blade's tip, ahead of the hand by what's left of the clip's 25 frames,
    /// finds a wall through `Sca_ck_hit` and bounces off it. Up to the
    /// eleventh it searches for a body at the hand (`0x4d7e30`), and the hit
    /// sounds and bleeds off the hand for two ticks. Id 0xD drops a bit of
    /// itself ([`Mover::tofu_drop`]) on the frames whose count is a multiple
    /// of 8 (8, 16, 24, and the clip's last tick, which puts the count back
    /// to 0), after the blood.
    fn aim_slash(&mut self, key: u16) {
        if self.work.routine[3] == 0 {
            let clip = match self.work.status_flg >> 13 {
                1 => AIM_FIRE_CLIPS[0],
                2 => AIM_FIRE_CLIPS[1],
                4 => AIM_FIRE_CLIPS[2],
                _ => 0,
            };
            self.aim_clip(clip);
            self.work.slash_blood = 0;
            self.work.slash_splashed = false;
            // `Be_flg`'s top bits take the tilt.
            self.work.be_flg = self.work.be_flg & 0x1FFF_FFFF
                | (u32::from(self.work.status_flg) << 16) & 0xE000_0000;
        }
        let held = key & KEY_AIM != 0;
        if !held && self.work.move_cnt > self.tick.weapon.fire_cancel_frame() {
            self.aim_stage(1);
            return;
        }
        if self.joint_move() {
            self.aim_stage(1);
        }
        if !held && self.work.move_cnt > KNIFE_RELEASE_FRAME {
            self.aim_stage(1);
            self.work.spd = [0; 3];
            return;
        }
        let frame = self.work.move_cnt;
        if let (Some(hand), Some(sca)) =
            (self.chain_matrix(&KNIFE_CHAIN), self.tick.room.sca.as_ref())
        {
            // `ApplyMatrixSV`: the reach along the body's facing.
            let reach = (25 - i32::from(frame)) * 15;
            let rotation = self.work.body_rotation(self.player.angle);
            let ahead =
                |axis: usize| (i32::from(rotation[axis][2]) * i32::from(reach as i16)) >> 12;
            let tip = [
                hand.t[0] + i32::from(ahead(0) as i16),
                hand.t[1],
                hand.t[2] + i32::from(ahead(2) as i16),
            ];
            self.slash_splashes(frame, &hand);
            let hit = self.slash_ck(frame, hand.t);
            // With the room's objects (`param_4` 0).
            let ground = crate::objects::sca_ck_hit(
                Some(sca),
                self.tick.objects,
                tip,
                KNIFE_WALL_RADIUS,
                KNIFE_WALL_MASK,
            );
            if KNIFE_WALL_FRAMES.contains(&frame) && (ground.blocked || ground.under_record) {
                self.work.routine[2] = 6;
                self.work.routine[3] = 0;
                self.work.move_no = KNIFE_BOUNCE_CLIP;
                self.work.move_cnt = 0;
                self.work.hokan = KNIFE_BOUNCE_BLEND;
                self.joint_move_late(KNIFE_BOUNCE_STEP);
                self.player.queue_sound(SOUND_KNIFE_WALL);
                return;
            }
            if hit {
                self.snd_se_on(SOUND_KNIFE_HIT);
                self.work.slash_blood = KNIFE_BLOOD_TICKS;
            }
        }
        self.slash_blood();
        // Id 0xD's drop, on every eighth frame of the slash.
        if self.tick.id == TOFU && self.work.move_cnt & 7 == 0 {
            self.tofu_drop();
        }
        // `pl_w01_t2_move` (`0x4d5930`): the frame's sound.
        if self.work.now_seq & FRAME_SOUND != 0 {
            self.player
                .queue_sound(((self.work.now_seq & FRAME_SOUND_SLOT) >> 16) as u16);
        }
    }

    /// The slash's splashes in water: `Pl_water`'s rings on the pose this
    /// tick's `Joint_move` left, and one at the hand while it is under the surface, with a sound the first
    /// time.
    fn slash_splashes(&mut self, frame: u8, hand: &Matrix) {
        let water = self.work.water;
        if water == 0 {
            return;
        }
        if i32::from(water) < self.drawn_ground() && frame < 6 && frame & 1 != 0 {
            let root = self.part_matrix(0);
            self.pl_water(root);
        }
        if i32::from(water) >= hand.t[1] {
            return;
        }
        self.work.water_draws.push(WaterDraw {
            effect: self.work.effects.len(),
            kind: Draw::Hand,
        });
        self.work.effects.push(EffectCall {
            kind: 0x1A,
            row: 0,
            size: 0,
            dir: self.player.angle as i16,
            at: hand.t.map(|axis| axis as i16),
            motion: None,
            on: None,
            turn: None,
            generation: None,
        });
        if !std::mem::replace(&mut self.work.slash_splashed, true) {
            self.snd_se_on(SOUND_KNIFE_WATER);
        }
    }

    /// The blade's search for the first body in its box, with the hand at
    /// `hand`. Returns whether it hit one.
    fn slash_ck(&mut self, frame: u8, hand: [i32; 3]) -> bool {
        if !KNIFE_HIT_FRAMES.contains(&frame) {
            return false;
        }
        let blast = crate::weapon2::Blast {
            at: [hand[0], hand[1] + KNIFE_HIT_RISE, hand[2]],
            dir: self.player.angle as i16,
            word: KNIFE_HIT,
        };
        let mut targets = self.tick.targets.to_vec();
        let effects = crate::weapon2::blast_ck(&blast, &mut KNIFE_HIT_BOX.clone(), &mut targets);
        let hit = effects.iter().find_map(|effect| match effect {
            crate::weapon2::BlastEffect::Hit(hit) => Some(hit.slot),
            crate::weapon2::BlastEffect::Tested(_) => None,
        });
        if let Some(slot) = hit {
            self.work.slash_body = slot;
        }
        self.work.slash = Slash {
            effects,
            low: self.work.status_flg & TILT_DOWN != 0,
        };
        hit.is_some()
    }

    /// A tick of the hit's blood, off the hand.
    fn slash_blood(&mut self) {
        if self.work.slash_blood == 0 {
            return;
        }
        self.work.slash_blood -= 1;
        let slot = self.work.slash_body;
        let Some(body) = self.tick.targets.iter().find(|body| body.slot == slot) else {
            return;
        };
        let call = (body.be_flg & BE_BLOOD_ROW | KNIFE_BLOOD) >> 3;
        let dir = self.player.angle as i16;
        let part = KNIFE_CHAIN[3];
        self.part_effect(
            0,
            (call >> 16) as u8,
            call as u16,
            dir,
            part,
            KNIFE_BLOOD_AT,
        );
    }

    /// A part's `Workm` as the last draw left it, after the last tick's
    /// pushes ([`Work::parts`], or [`Work::drawn_parts`], where a zombie's
    /// are), or on the pose before this tick's move when nothing was latched:
    /// the matrix an `Esp_call` on the part copies.
    fn drawn_part(&self, part: usize) -> Option<Matrix> {
        [&self.work.parts, &self.work.drawn_parts]
            .into_iter()
            .find_map(|parts| parts.get(part).copied().flatten())
            .or_else(|| self.part_matrix(part))
    }

    /// The parts' `Workm` as the last `Joint_trans2` left them: the pose,
    /// place and turn from before this tick's move.
    fn drawn_parts(&self) -> DrawnParts {
        [0, SHOT_PART, HAND_PART].map(|part| self.part_matrix(part))
    }

    /// The aim's splashes in water: `Pl_water`'s four rings on Move_cnt 1, 3
    /// and 5 while the water is above `Ground`, then one off each hand
    /// (parts 11 and 14) the water reaches, within 300 of part 11 and
    /// `hand14` of part 14. Their `Rnd` waits for [`Work::water_draws`].
    /// The original reads the parts' `Workm`, which is last tick's pose even
    /// where `Joint_move` has already run (`pl_mv05_w1_t2`), so `drawn` is
    /// [`Mover::drawn_parts`] from before the move.
    fn aim_splashes(&mut self, hand14: i32, drawn: &DrawnParts) {
        let water = self.work.water;
        if water == 0 {
            return;
        }
        if i32::from(water) < self.drawn_ground()
            && self.work.move_cnt < 6
            && self.work.move_cnt & 1 != 0
        {
            self.pl_water(drawn[0]);
        }
        self.hand_splashes(hand14, 300, drawn);
    }

    /// [`Self::pl_water`] on part 0 as the pose before the move has it, for
    /// the partner's aim.
    pub(crate) fn pl_water_before_move(&mut self) {
        let root = self.part_matrix(0);
        self.pl_water(root);
    }

    /// [`Self::drawn_part`], for the partner's shot.
    pub(crate) fn drawn_part_of(&self, part: usize) -> Option<Matrix> {
        self.drawn_part(part)
    }

    /// `Pl_water` (`0x4d49c0`): four rings (`Esp_call` kind 0x1a) a quarter
    /// turn apart on part 0's `Workm`, at the water's level. Their `Rnd`
    /// waits for [`Work::water_draws`].
    fn pl_water(&mut self, root: Option<Matrix>) {
        let dir = self.player.angle as i16;
        let root = root.map_or(self.player.pos, |part| part.t);
        let at = [root[0] as i16, self.work.water, root[2] as i16];
        for ring in 0..4u16 {
            self.work.water_draws.push(WaterDraw {
                effect: self.work.effects.len(),
                kind: Draw::Ring(ring),
            });
            self.work.effects.push(EffectCall {
                kind: 0x1A,
                row: 0,
                size: 0,
                dir: dir.wrapping_add((ring * 0x400) as i16),
                at,
                motion: None,
                on: None,
                turn: None,
                generation: None,
            });
        }
    }

    /// The splashes off the hands (parts 11 and 14) the water reaches: one
    /// `Esp_call` kind 0x1a, row 0, `along` each hand's matrix (its y), while
    /// `Water` is within 300 of part 11 and `hand14` of part 14. Each one's
    /// size is a `Rnd` (`* 4 + 0x60C`), which waits for
    /// [`Work::water_draws`]. `drawn` is [`Mover::drawn_parts`] from before
    /// the move, since the original reads the parts' `Workm`.
    fn hand_splashes(&mut self, hand14: i32, along: i32, drawn: &DrawnParts) {
        let water = self.work.water;
        let dir = self.player.angle as i16;
        for (hand, reach) in [(drawn[1], 300), (drawn[2], hand14)] {
            let Some(hand) = hand else {
                continue;
            };
            if i32::from(water) < hand.t[1] + reach {
                let at = hand
                    .comp(&Matrix {
                        m: rot_matrix([0; 3]),
                        t: [0, along, 0],
                    })
                    .t;
                self.work.water_draws.push(WaterDraw {
                    effect: self.work.effects.len(),
                    kind: Draw::Hand,
                });
                self.work.effects.push(EffectCall {
                    kind: 0x1A,
                    row: 0,
                    size: 0,
                    dir,
                    at: at.map(|axis| axis as i16),
                    motion: None,
                    on: None,
                    turn: None,
                    generation: None,
                });
            }
        }
    }

    /// `pl_w02_t2_move` and `pl_w03_t2_move`: the flash, then the smoke and the
    /// case thrown out, off the hand. These run after `Joint_move` on the frame
    /// it reached, but the hand's matrix is still last tick's, which this is
    /// called early to see.
    fn shot_effects(&mut self) {
        let frame = self.work.move_cnt.wrapping_add(1);
        let angle = self.player.angle as i16;
        if self.tick.weapon.id == GRENADES && frame == 1 {
            self.grenades();
            return;
        }
        for effect in self.tick.weapon.shot_effects(frame) {
            let Some(hand) = self.drawn_part(SHOT_PART) else {
                continue;
            };
            let point = effect.point.map(|axis| axis as i16);
            let at = crate::esp2::apply_matrix(&hand, point);
            for &(word, dir) in effect.calls {
                self.work.effects.push(EffectCall {
                    kind: (word >> 24) as u8,
                    row: (word >> 16) as u8,
                    size: word as u16,
                    dir: dir.map_or(0, |dir| angle.wrapping_add(dir)),
                    at,
                    motion: None,
                    on: Some((SHOT_PART as u8, hand, point)),
                    turn: None,
                    generation: None,
                });
            }
        }
        if self.tick.weapon.id == COLT
            && frame == 2
            && let Some(hand) = self.drawn_part(SHOT_PART)
        {
            let (word, point, turn) = COLT_SMOKE_3D;
            let point = point.map(|axis| axis as i16);
            self.work.effects.push(EffectCall {
                kind: (word >> 24) as u8,
                row: (word >> 16) as u8,
                size: word as u16,
                dir: 0,
                at: crate::esp2::apply_matrix(&hand, point),
                motion: None,
                on: Some((SHOT_PART as u8, hand, point)),
                turn: Some(turn),
                generation: None,
            });
        }
    }

    /// `FUN_004d6150`'s first frame: a flash and five grenades out of the
    /// muzzle, spread across and up by their velocities. Aimed up, they take
    /// their speeds across from the second row of `ACROSS`.
    fn grenades(&mut self) {
        const ACROSS: [[i16; 3]; 2] = [[0, -120, -240], [250, 200, 150]];
        /// The grenades' `+8` and `+0xe`, `+0x10`, by which of the three
        /// columns of `ACROSS` each takes.
        const SPREAD: [(i8, i16, i16, usize); 5] = [
            (-10, 600, 0, 0),
            (-20, 400, 100, 1),
            (-20, 400, -100, 1),
            (-40, 250, 50, 2),
            (-40, 250, -50, 2),
        ];
        let Some(hand) = self.drawn_part(SHOT_PART) else {
            return;
        };
        let point = GRENADE_MUZZLE.map(|axis| axis as i16);
        let call = |word: u32, dir: i16, motion| EffectCall {
            kind: (word >> 24) as u8,
            row: (word >> 16) as u8,
            size: word as u16,
            dir,
            at: crate::esp2::apply_matrix(&hand, point),
            motion,
            on: Some((SHOT_PART as u8, hand, point)),
            turn: None,
            generation: None,
        };
        self.work.effects.push(call(0x100_2000, 0, None));
        let across = ACROSS[usize::from(self.work.status_flg & TILT_UP != 0)];
        let angle = self.player.angle as i16;
        for (accel, up, side, column) in SPREAD {
            let motion = crate::esp2::Launch {
                accel,
                velocity: [across[column], up, side],
            };
            self.work
                .effects
                .push(call(0x20C_0A00, angle, Some(motion)));
        }
    }

    /// `pl_mv05_w1_t3` (`0x4d69f0`), every weapon's third phase: the raising
    /// clip backwards, back to the pad. In water each hand within 300 of it
    /// splashes on every tick, the first too, 200 along the hand (the other
    /// phases' are 300 along) and with the facing from before the turn; it
    /// makes none of `Pl_water`'s rings.
    fn aim_lower(&mut self, key: u16, drawn: &DrawnParts) {
        if self.work.routine[3] == 0 {
            self.aim_clip(AIM_RAISE_CLIP);
            self.work.move_cnt = 1;
            self.work.hokan = AIM_LOWER_BLEND;
        }
        if self.work.water != 0 {
            self.hand_splashes(300, 200, drawn);
        }
        self.aim_turn(key, AIM_HOLD_TURN);
        if self.joint_move_late_reversed(AIM_LOWER_STEP, true) {
            self.set_routine(MOVE_IDLE);
            self.work.neck.flags &= 0xED;
        }
    }

    /// `pl_mv05_w1_t4`: the frame marked for it fills the magazine. The
    /// bursts' `pl_mv05_w2_t4` is the same on its own clip.
    fn aim_reload(&mut self) {
        if self.work.routine[3] == 0 {
            self.aim_clip(self.tick.weapon.reload_clip());
        }
        // `Workm` is the last `Joint_trans2`'s, from before this tick's frame.
        let hand = self.part_matrix(MAGAZINE_HAND);
        if self.joint_move() {
            self.aim_stage(1);
        }
        if self.work.now_seq & FRAME_SOUND != 0 {
            self.player
                .queue_sound(((self.work.now_seq & FRAME_SOUND_SLOT) >> 16) as u16);
        }
        if self.work.now_seq & FRAME_MAGAZINE != 0 && self.work.status_flg & STATUS_MAGAZINE != 0 {
            if self.tick.weapon.id == COLT {
                self.colt_cases(hand);
            } else {
                self.mag_set(hand);
            }
            self.work.status_flg &= !STATUS_MAGAZINE;
        }
        if self.work.now_seq & FRAME_RELOAD != 0 {
            self.work.reloaded = true;
            self.work.status_flg |= STATUS_MAGAZINE;
        }
    }

    /// `pl_mv05_w1_t4`'s call in place of `Mag_set` for the Colt: its spent
    /// cases out of the hand, along the body's facing.
    fn colt_cases(&mut self, hand: Option<Matrix>) {
        let Some(hand) = hand else {
            return;
        };
        let (word, point) = COLT_CASES;
        self.work.effects.push(EffectCall {
            kind: (word >> 24) as u8,
            row: (word >> 16) as u8,
            size: word as u16,
            dir: self.player.angle as i16,
            at: crate::esp2::apply_matrix(&hand, point),
            motion: None,
            on: Some((MAGAZINE_HAND as u8, hand, point)),
            turn: None,
            generation: None,
        });
    }

    /// `Mag_set`: a gun with a magazine lets it go from the hand. The weapons
    /// that have one all share a row of `BYTE_0053a420`.
    fn mag_set(&mut self, hand: Option<Matrix>) {
        let Some(hand) = hand else {
            return;
        };
        if !matches!(self.tick.weapon.id, 2..=6 | 0xF | 0x10 | 0x13) {
            return;
        }
        let (x, z) = rotate(self.player.angle.wrapping_add(0x400), MAGAZINE_SPEED, 0);
        self.work.magazine = Some(Magazine {
            matrix: hand.comp(&Matrix {
                m: rot_matrix([0; 3]),
                t: match self.tick.weapon.id {
                    FLAMETHROWER => TANK_OFFSET,
                    CHRIS_HANDGUN => [0; 3],
                    _ => MAGAZINE_OFFSET,
                },
            }),
            speed: [x as i16, z as i16],
            ground: self.drawn_ground() as i16,
            fall: 0,
            bounces: 1,
        });
    }

    /// The first tick of a motion: its clip, from the first frame, blended in.
    fn start_motion(&mut self, bank: Bank, clip: u8) {
        self.work.routine[2] = 1;
        self.work.bank = bank;
        self.work.move_no = clip;
        self.work.move_cnt = 0;
        self.work.hokan = FULL_BLEND;
    }

    fn life_clip(&self, clips: &[u8; 3]) -> u8 {
        clips[usize::from(self.work.d_life_u)]
    }

    /// `pl_mv_00`: standing. Chris (`Id` 0xB) stands for 300 ticks with
    /// one of his idle's weapons, then plays clip 0x11 and holds clip 0x12.
    fn pl_mv_idle(&mut self) {
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.start_motion(Bank::Weapon, self.life_clip(&IDLE_CLIPS));
                    self.work.timers[0] = 0;
                }
                self.joint_move();
                self.work.timers[0] = self.work.timers[0].wrapping_add(1);
                if self.work.timers[0] as i16 > CHRIS_IDLE_WAIT
                    && self.tick.id == CHRIS_ID
                    && CHRIS_IDLE_WEAPONS.contains(&(self.work.kind & 0x0FFF))
                {
                    self.next_idle_clip(CHRIS_IDLE_CLIPS[0], 2);
                }
            }
            2 => {
                if self.joint_move() {
                    self.next_idle_clip(CHRIS_IDLE_CLIPS[1], 3);
                }
            }
            _ => {
                self.joint_move();
            }
        }
    }

    /// `pl_mv_00`'s change to Chris's next idle clip, blended in.
    fn next_idle_clip(&mut self, clip: u8, routine: u8) {
        self.work.move_no = clip;
        self.work.move_cnt = 0;
        self.work.hokan = FULL_BLEND;
        self.work.routine[2] = routine;
    }

    fn pl_mv_forward(&mut self, drawn: Option<&DrawnParts>) {
        if self.work.routine[2] == 0 {
            self.start_motion(Bank::Weapon, self.life_clip(&WALK_CLIPS));
            self.work.noise |= 2;
        }
        self.spd_get();
        self.joint_move();
        if self.work.now_seq & FRAME_FOOTSTEP != 0 {
            self.work.noise |= 2;
        }
        self.footstep(0);
        self.wading_splashes(drawn);
        self.slow_in_deep_water();
        self.add_speed_xz();
    }

    /// `pl_mv_01` to `pl_mv_03`: in water more than 500 over the ground, a
    /// third off the step.
    fn slow_in_deep_water(&mut self) {
        if i32::from(self.work.water) < self.drawn_ground() - 500 {
            let spd = self.work.spd[0];
            self.work.spd[0] = spd - spd / 3;
        }
    }

    fn pl_mv_run(&mut self, drawn: Option<&DrawnParts>) {
        if self.work.routine[2] == 0 {
            self.start_motion(Bank::Weapon, self.life_clip(&RUN_CLIPS));
            self.work.noise |= 4;
        }
        self.spd_get();
        self.joint_move();
        if self.work.now_seq & FRAME_FOOTSTEP != 0 {
            self.work.noise |= 4;
        }
        self.footstep(1);
        self.wading_splashes(drawn);
        // A sub other than 1 skips the clip and the drop (`LAB_004da65a`),
        // which only a script's `Routine_2` reaches.
        if self.tick.id == TOFU && self.work.routine[2] == 1 && self.work.move_cnt & 7 == 7 {
            self.tofu_drop();
        }
        if self.work.d_life_u < 2 {
            self.work.spd[0] = self.work.spd[0].wrapping_sub(RUN_SLOWDOWN);
        }
        self.slow_in_deep_water();
        self.add_speed_xz();
    }

    /// TOFU's drop, on every eighth frame of its run (`pl_mv_02`,
    /// `0x4DA440`) and of its knife's slash (`pl_mv05_w0_t2`, `0x4D4B40`):
    /// `Esp_call(0x1262000)`, kind 1 (the player's own bank) row 0x26, on
    /// part 0's `Workm` as the last draw left it, at a point and a turn each
    /// drawn from `Rnd`. The move's splashes draw theirs first, so the ones
    /// [`Work::water_draws`] holds are drawn here.
    fn tofu_drop(&mut self) {
        let rnd = &mut self.rnd;
        self.work.water_draws(rnd);
        let mut draw = || u16::from(rnd.draw()) * 2;
        let x = 0x100u16.wrapping_sub(draw());
        let y = 0u16.wrapping_sub(0x2E8).wrapping_sub(draw());
        let z = 0x100u16.wrapping_sub(draw());
        let dir = self.player.angle.wrapping_add(0x900).wrapping_sub(draw());
        self.part_effect(
            (TOFU_DROP >> 24) as u8,
            (TOFU_DROP >> 16) as u8,
            TOFU_DROP as u16,
            dir as i16,
            0,
            [x, y, z].map(|axis| i32::from(axis as i16)),
        );
    }

    /// `pl_mv03` (`0x4da7c0`). Every 15 ticks, unhurt, it swaps to the clip
    /// that looks at an enemy while one is in view, and back when none is,
    /// keeping the frame (the plain clip's on a multiple of 7).
    fn pl_mv_backward(&mut self, drawn: Option<&DrawnParts>) {
        if self.work.routine[2] == 0 {
            self.start_motion(Bank::Pld, self.life_clip(&BACK_CLIPS));
            self.work.back_look = false;
            self.work.back_wait = 0;
            self.work.noise |= 2;
        }
        if self.work.back_wait == 0 && self.work.d_life_u == 0 {
            self.work.aim_target = self.enemy_in_view(BACK_LOOK_REACH, BACK_LOOK_VIEW);
            let seen = self.work.aim_target.is_some();
            if seen != self.work.back_look {
                let frame = if seen {
                    self.work.move_cnt
                } else {
                    self.work.move_cnt / BACK_LOOK_FRAME_STEP * BACK_LOOK_FRAME_STEP
                };
                self.work.move_no = if seen { BACK_LOOK_CLIP } else { BACK_CLIPS[0] };
                self.work.back_look = seen;
                // Two `Spd_get`s move the speed's base onto the new clip's
                // frame, so this tick's own one finds no step.
                self.work.move_cnt = 0;
                self.work.hokan = FULL_BLEND;
                self.spd_get();
                self.work.move_cnt = frame;
                self.spd_get();
            }
            self.work.back_wait = BACK_LOOK_WAIT;
        }
        self.work.back_wait = self.work.back_wait.wrapping_sub(1);
        self.spd_get();
        self.joint_move();
        if self.work.now_seq & FRAME_FOOTSTEP != 0 {
            self.work.noise |= 2;
        }
        self.footstep(0);
        self.wading_splashes(drawn);
        self.slow_in_deep_water();
        self.add_speed_xz();
    }

    /// `Lim_dir_ck` (`0x4DAA60`): the slot of the nearest enemy in play (not
    /// the second player) within `reach` of the player, alive, upright, in the
    /// view of `view` either side, in clear sight head to head, and facing the
    /// player's way back rather than away. None while the room has no enemies.
    fn enemy_in_view(&self, reach: u32, view: u16) -> Option<usize> {
        if self.tick.enemies == 0 {
            return None;
        }
        let sca = self.tick.room.sca.as_ref();
        let from = self.work.neck.position.unwrap_or(self.player.pos);
        let [x, _, z] = self.player.pos;
        let angle = self.player.angle;
        let mut nearest = (reach, None);
        for target in self.tick.neck_targets {
            if target.index < 2 || target.kind & 0xE000 != 0 || target.life < 0 {
                continue;
            }
            let (dx, dz) = (x - target.pos[0], z - target.pos[2]);
            let distance =
                crate::sca::square_root0(dz.wrapping_mul(dz).wrapping_add(dx.wrapping_mul(dx)))
                    as u32;
            if distance < nearest.0
                && !sca.is_some_and(|sca| {
                    crate::zombie2::sca_ck_line(&sca.records, from, target.neck, NECK_LINE_MASK)
                })
                && direction_ck(x, z, target.pos[0], target.pos[2])
                    .wrapping_sub(angle)
                    .wrapping_add(view)
                    & 0xFFF
                    < view * 2
                && target.angle.wrapping_sub(angle).wrapping_add(0x400) & 0xFFF >= 0x800
            {
                nearest = (distance, Some(target.index - 2));
            }
        }
        nearest.1
    }

    /// `pl_mv_04` (`0x4DAE70`): the turn on the spot. Its footfalls are a
    /// step's noise (`0x989EEE |= 2`), which a listening licker hears.
    fn pl_mv_rotate(&mut self, drawn: Option<&DrawnParts>) {
        if self.work.routine[2] == 0 {
            self.start_motion(Bank::Weapon, self.life_clip(&ROTATE_CLIPS));
            self.work.spd = [0; 3];
        }
        self.joint_move();
        if self.work.now_seq & FRAME_FOOTSTEP != 0 {
            self.work.noise |= 2;
        }
        self.footstep(0);
        self.wading_splashes(drawn);
    }

    /// The walk's, run's, back step's and turn's splashes in water
    /// (`pl_mv_01`, `_02`, `_03` and `_04`, after `Snd_se_walk`): off the
    /// hands, within 300 of both, on odd `Move_cnt` (the frame `Joint_move`
    /// has just moved to).
    fn wading_splashes(&mut self, drawn: Option<&DrawnParts>) {
        if let Some(drawn) = drawn
            && self.work.move_cnt & 1 != 0
        {
            self.hand_splashes(300, 300, drawn);
        }
    }

    /// [`Mover::drawn_parts`] for [`Mover::wading_splashes`], taken before
    /// the tick turns or moves the player, and only in water.
    fn wading_parts(&self) -> Option<DrawnParts> {
        (self.work.water != 0).then(|| self.drawn_parts())
    }

    /// `pl_mv06` (`0x4DAFF0`): the crouching pick-up. Sub 0 and 1 play the
    /// crouch and sub 2 opens the get-item window, which the game shows
    /// with the player held in sub 3. The window's close runs `Pl_init`, so
    /// the stand-up in sub 4 to 6 (the crouch played backwards, then
    /// routine 1, 0) is reached only if something sets sub 4, which the
    /// pick-up doesn't. `pl_br06` (`0x4DBFD0`) reads no keys.
    fn pl_mv_item(&mut self) {
        let reverse = match self.work.routine[2] {
            0 => {
                self.start_motion(Bank::Pld, ITEM_CLIP);
                self.work.spd[..2].fill(0);
                false
            }
            1 => false,
            2 => {
                self.work.item_window = true;
                self.work.routine[2] = 3;
                return;
            }
            4 => {
                self.start_motion(Bank::Pld, ITEM_CLIP);
                self.work.routine[2] = 5;
                true
            }
            5 => true,
            6 => {
                self.work.routine = [MODE_MOVE, MOVE_IDLE, 0, 0];
                return;
            }
            _ => return,
        };
        if self.joint_move_late_reversed(BLEND_STEP, reverse) {
            self.work.routine[2] += 1;
        }
    }

    fn mv_quick_turn(&mut self) {
        if self.work.routine[2] == 0 {
            self.start_motion(Bank::Weapon, WALK_CLIPS[0]);
            self.work.timers[0] = 0;
        }
        if self.work.timers[0] < 8 {
            self.work.timers[0] += 1;
            self.player.angle = self.player.angle.wrapping_add(0x100);
        } else {
            self.set_routine(MOVE_IDLE);
        }
        self.joint_move();
        self.footstep(0);
    }

    /// `Spd_get`: this tick's speed, the root motion since the previous frame.
    pub(crate) fn spd_get(&mut self) {
        let reverse = self.work.sce_flg & 0x80 != 0 && self.work.routine[0] == MODE_SCENARIO;
        self.spd_get_reversed(reverse);
    }

    pub(crate) fn spd_get_reversed(&mut self, reverse: bool) {
        let (clips, keyframes) = self.tick.banks.get(self.work.bank);
        let Some(clip) = clips.get(usize::from(self.work.move_no)) else {
            return;
        };
        let count = usize::from(self.work.move_cnt);
        let index = if reverse {
            clip.frames.len().wrapping_sub(count + 1)
        } else {
            count
        };
        let vertex = |frame: Option<&ClipFrame>| {
            frame
                .and_then(|frame| keyframes.get(usize::from(frame.keyframe)))
                .map(|keyframe| keyframe.vertex)
        };
        let Some(current) = vertex(clip.frames.get(index)) else {
            return;
        };
        if count == 0 {
            self.work.spd_base = [0; 3];
            if reverse && let Some(first) = vertex(clip.frames.first()) {
                for axis in 0..3 {
                    self.work.spd_base[axis] = first[axis].wrapping_add(current[axis]);
                }
            }
        }
        let base = self.work.spd_base;
        self.work.spd = std::array::from_fn(|axis| current[axis].wrapping_sub(base[axis]));
        self.work.spd_base = current;
        // The original packs the base's x and y in one word, and x's sign
        // extension spills over y: a backward step gets a base y of -1.
        self.work.spd_base[1] |= current[0] >> 15;
    }

    /// `Pl_damage`: the hit reactions a `Sce_Damage` or an enemy starts.
    /// `Routine_1` 4 and 5, the falls on `pSub1`'s clips, play as the plain
    /// hit when no enemy has handed the player its clips
    /// (`oracle/re2-deviations.md`).
    fn pl_damage(&mut self) {
        let has_sub1 = !self.tick.banks.held.0.is_empty();
        match self.work.routine[1] {
            4 if has_sub1 => self.pl_dm02(),
            5 if has_sub1 => self.pl_dm03(),
            2 | 3 => {
                let back = self.work.routine[1] & 1;
                let speed = [
                    if back == 0 {
                        -STAGGER_SPEED
                    } else {
                        STAGGER_SPEED
                    },
                    // The original writes the x speed as a 32-bit word.
                    i16::from(back) - 1,
                    0,
                ];
                let sound = (u32::from(back) + 1) << 16 | 0x400_0001;
                if !self.damage_step(STAGGER_CLIPS[usize::from(back)], speed, sound) {
                    return;
                }
                if self.work.hokan != 0 {
                    self.add_speed_xz();
                }
                self.damage_joint(DAMAGE_BLEND_STEP);
            }
            6 => self.pl_die(),
            _ => {
                let sound = if self.work.routine[1] == 0 {
                    0x400_0001
                } else {
                    0x401_0001
                };
                if self.damage_step(DAMAGE_CLIP, [0; 3], sound) {
                    self.damage_joint(DAMAGE_BLEND_STEP);
                }
            }
        }
    }

    /// `Spl_Damage` (`0x4f0450`), `_Spl`'s `Routine_0` 2: a partner's hit
    /// reaction on her main bank's clips (`pKan_t_ptr`). `Routine_1` 2
    /// and 3 stagger forward or back (clip 3 or 4, `Spd_x` -200 or 200 as a
    /// 32-bit word) as `Hokan_flg` lasts; the others play clip 5 where she
    /// stands. The first tick locks `+0x1D3` and raises `+0x1C0`'s 0x12 and
    /// answers true, for `Snd_se_enem(0)` and `Be_flg`'s 4 cleared; the clip's
    /// end gives her back `Routine_0` 1. `Routine_1` 5 does nothing, and 4 is
    /// her death, [`Self::spl_die`].
    pub(crate) fn spl_damage(&mut self) -> bool {
        let kind = self.work.routine[1];
        if kind == 4 {
            return self.spl_die();
        }
        if kind == 5 {
            return false;
        }
        let stagger = kind == 2 || kind == 3;
        let started = match self.work.routine[2] {
            0 => {
                let back = kind & 1;
                self.work.routine[2] = 1;
                self.work.move_cnt = 0;
                self.work.move_no = if stagger { 3 + back } else { 5 };
                self.work.hokan = DAMAGE_BLEND;
                self.work.spd[0] = if stagger {
                    i16::from(back) * 400 - 200
                } else {
                    0
                };
                self.work.spd[1] = if stagger { i16::from(back) - 1 } else { 0 };
                self.work.spd[2] = 0;
                self.work.neck.flags |= 0x12;
                self.work.damage_cnt |= DAMAGE_LOCK;
                true
            }
            1 => false,
            2 => {
                self.work.routine = [MODE_MOVE, 0, 0, 0];
                self.work.damage_cnt = 0;
                self.work.neck.flags &= 0xED;
                return false;
            }
            _ => return false,
        };
        if stagger && self.work.hokan != 0 {
            self.add_speed_xz();
        }
        self.work.bank = Bank::Pld;
        if self.joint_move_late(0x400) {
            self.work.routine[2] += 1;
        }
        started
    }

    /// `Spl_die00` (`0x4f5940`), `Spl_Die`'s `Routine_1` 0 (`Routine_0` 3) and
    /// `Spl_Damage`'s 4: a partner's death, the player's clip, blend and foot
    /// ([`Self::pl_die`]) on her main bank. The first tick answers true, for
    /// `Snd_se_enem(3)` and `fg_system`'s `0x4000000`, which starts `Die`; the
    /// tick after the clip's end leaves her in `Spl_Dead` (`Routine_0` 7),
    /// which does nothing. `Spl_Die`'s `Routine_1` 1 does nothing either.
    pub(crate) fn spl_die(&mut self) -> bool {
        if self.work.routine[0] == MODE_DEAD && self.work.routine[1] == 1 {
            return false;
        }
        let planted = self.planted_foot(&AIM_FOOT_CHAIN);
        let started = self.work.routine[2] == 0;
        match self.work.routine[2] {
            0 => {
                self.work.routine[2] = 1;
                self.work.move_no = FALL_CLIP;
                self.work.move_cnt = 0;
                self.work.hokan = FULL_BLEND;
                self.work.spd = [0; 3];
                self.work.damage_cnt |= DAMAGE_LOCK;
                self.work.neck.flags = 1;
                self.work.bank = Bank::Pld;
                self.damage_joint(BLEND_STEP);
            }
            1 => {
                self.work.bank = Bank::Pld;
                self.damage_joint(BLEND_STEP);
            }
            2 => self.work.routine = [MODE_DEAD_BODY, 0, 0, 0],
            _ => {}
        }
        if self.work.hokan == 0 {
            self.foot_set(planted);
        }
        started
    }

    /// `Gacha_ch`: a button pressed this tick, which shortens a fall's wait.
    fn gacha(&self) -> u16 {
        u16::from(self.work.key_trg & 0x34F != 0)
    }

    /// The wait on the floor before a fall's getting up: longer the less life
    /// is left.
    fn floor_wait(&self) -> u16 {
        let life = self.tick.life;
        let mut wait: u16 = 0x1E;
        if life < 0x96 {
            wait = 0x3C;
        }
        if life < 0x46 {
            wait += 0x32;
        }
        if life < 0x1E {
            wait += 0x32;
        }
        if life == 0 {
            wait += 100;
        }
        wait
    }

    /// Start a fall's clip on `pSub1`'s bank.
    fn sub1_clip(&mut self, clip: u8) {
        self.work.bank = Bank::Held;
        self.work.move_no = clip;
        self.work.move_cnt = 0;
        self.work.hokan = DAMAGE_BLEND;
    }

    /// `pl_dm02`, `Pl_damage`'s `Routine_1` 4: knocked down backwards on the
    /// enemy's clips (`pSub1`), sliding, onto a wall if one stops the slide
    /// (`Sca_info`'s 1), the wait on the floor (shorter for each button
    /// pressed) and the getting up, ending in the player's own clip 6 played
    /// backwards.
    fn pl_dm02(&mut self) {
        const LATE: u16 = 0x400;
        let mut sub = self.work.routine[2];
        if sub == 0 {
            self.work.spd = [-800, 0, 0];
            self.sub1_clip(2);
            self.work.neck.flags |= 0x12;
            self.work.routine[2] = 1;
            self.work.damage_cnt |= DAMAGE_LOCK;
            self.snd_se_on(0x401_0001);
            self.work.be_flg &= !4;
            sub = 1;
        }
        match sub {
            1 => {
                if self.work.hokan == 0 {
                    self.work.routine[2] = 2;
                }
                self.add_speed_xz();
                self.work.bank = Bank::Held;
                self.joint_move_late(LATE);
                self.work.spd[0] = self.work.spd[0].wrapping_add(0x96);
                if self.work.sca_hit {
                    self.work.routine[2] = 5;
                }
            }
            2 | 3 => {
                if sub == 2 {
                    self.sub1_clip(3);
                    self.work.routine[2] = 3;
                    self.snd_se_on(0x22A_0001);
                }
                self.add_speed_xz();
                self.work.bank = Bank::Held;
                let ended = self.joint_move_late(LATE);
                self.work.spd[0] = self.work.spd[0].wrapping_add(0xF);
                self.work.routine[2] += u8::from(ended);
                if self.work.spd[0] > 0 {
                    self.work.spd[0] = 0;
                }
            }
            4 => {
                self.work.routine = [MODE_MOVE, 0, 0, 0];
                self.work.damage_cnt = 0;
                self.work.neck.flags &= 0xED;
            }
            5 | 6 => {
                if sub == 5 {
                    self.sub1_clip(0);
                    self.work.routine[2] = 6;
                    self.snd_se_on(0x229_0001);
                    self.snd_se_on(0x402_0001);
                }
                self.work.bank = Bank::Held;
                let ended = self.joint_move_late(LATE);
                self.work.routine[2] += u8::from(ended);
            }
            7 | 8 => {
                if sub == 7 {
                    self.sub1_clip(4);
                    self.work.routine[2] = 8;
                    self.work.timers[0] = self.floor_wait();
                }
                self.work.bank = Bank::Held;
                self.joint_move_late_reversed(LATE, true);
                let gacha = self.gacha();
                self.work.timers[0] = self.work.timers[0].wrapping_sub(gacha * 5 + 1);
                if (self.work.timers[0] as i16) < 0 {
                    self.work.routine[2] = 9;
                }
            }
            9 | 10 => {
                if sub == 9 {
                    self.sub1_clip(1);
                    self.work.routine[2] = 10;
                    self.work.damage_cnt = 0;
                }
                self.work.bank = Bank::Held;
                if self.joint_move_late(LATE) {
                    self.work.routine[2] = 0xB;
                    self.work.bank = Bank::Pld;
                    self.work.move_no = 6;
                    self.work.move_cnt = 0;
                    self.work.hokan = DAMAGE_BLEND;
                }
            }
            0xB => {
                self.work.bank = Bank::Pld;
                if self.joint_move_late_reversed(LATE, true) {
                    self.work.routine[2] = 4;
                }
            }
            _ => {}
        }
    }

    /// `pl_dm03`, `Pl_damage`'s `Routine_1` 5: knocked down forwards on the
    /// enemy's clips (`pSub1`), the wait on the floor (shorter for each
    /// button pressed) and the getting up, ending in the player's own clip 6
    /// played backwards.
    fn pl_dm03(&mut self) {
        const LATE: u16 = 0x400;
        let mut sub = self.work.routine[2];
        if sub == 0 {
            self.work.damage_cnt |= DAMAGE_LOCK;
            self.sub1_clip(5);
            self.work.routine[2] = 1;
            self.work.spd = [400, 0, 0];
            self.work.neck.flags |= 0x12;
            self.snd_se_on(0x402_0001);
            self.work.be_flg &= !4;
            sub = 1;
        }
        match sub {
            1 => {
                if self.work.move_cnt == 5 && self.work.hokan == 3 {
                    self.snd_se_on(0x402_0001);
                }
                self.add_speed_xz();
                self.work.bank = Bank::Held;
                let ended = self.joint_move_late(LATE);
                self.work.routine[2] += u8::from(ended);
                let slow = if self.work.hokan == 0 { 0x32 } else { 0x14 };
                self.work.spd[0] = self.work.spd[0].wrapping_sub(slow);
                if self.work.spd[0] < 0 {
                    self.work.spd[0] = 0;
                }
            }
            2 | 3 => {
                if sub == 2 {
                    self.sub1_clip(4);
                    self.work.routine[2] = 3;
                    self.work.timers[0] = self.floor_wait();
                }
                self.work.bank = Bank::Held;
                self.joint_move_late_reversed(LATE, true);
                let gacha = self.gacha();
                self.work.timers[0] = self.work.timers[0].wrapping_sub(gacha * 3 + 1);
                if (self.work.timers[0] as i16) < 0 {
                    self.work.routine[2] = 4;
                }
            }
            4 | 5 => {
                if sub == 4 {
                    self.sub1_clip(1);
                    self.work.routine[2] = 5;
                    self.work.damage_cnt = 0;
                }
                self.work.bank = Bank::Held;
                if self.joint_move_late(LATE) {
                    self.work.routine[2] = 6;
                    self.work.bank = Bank::Pld;
                    self.work.move_no = 6;
                    self.work.move_cnt = 0;
                    self.work.hokan = DAMAGE_BLEND;
                }
            }
            6 => {
                self.work.bank = Bank::Pld;
                if self.joint_move_late_reversed(LATE, true) {
                    self.work.routine = [MODE_MOVE, 0, 0, 0];
                    self.work.damage_cnt = 0;
                    self.work.neck.flags &= 0xED;
                }
            }
            _ => {}
        }
    }

    /// `Pl_die`, and `pl_die00` for `Pl_damage`'s `Routine_1` 6: the cry and the
    /// fall, then `Pl_dead`.
    fn pl_die(&mut self) {
        let planted = self.planted_foot(&AIM_FOOT_CHAIN);
        match self.work.routine[2] {
            0 => {
                self.work.routine[2] = 1;
                self.work.bank = Bank::Pld;
                self.work.move_no = FALL_CLIP;
                self.work.move_cnt = 0;
                self.work.hokan = FULL_BLEND;
                self.work.damage_cnt |= DAMAGE_LOCK;
                self.work.spd = [0; 3];
                self.work.neck.flags = 1;
                self.snd_se_on(0x403_0001);
                self.damage_joint(BLEND_STEP);
            }
            1 => self.damage_joint(BLEND_STEP),
            2 => self.work.routine = [MODE_DEAD_BODY, 0, 0, 0],
            _ => {}
        }
        if self.work.hokan == 0 {
            self.foot_set(planted);
        }
    }

    /// `Pl_dead`, which grows the shadow into a pool of blood ([`Work::pool`]).
    fn pl_dead(&mut self) {
        if self.work.routine[1] == 0 {
            self.work.routine[1] = 1;
            self.work.timers[0] = DEAD_POOL_TICKS;
        } else if self.work.routine[1] != 1 {
            return;
        }
        self.work.pool = Some(self.work.pool.unwrap_or(0) + DEAD_POOL_GROWTH);
        if self.work.timers[0] == 0 {
            self.work.routine[1] = 2;
        }
        self.work.timers[0] = self.work.timers[0].wrapping_sub(1);
    }

    /// The opening of `Pl_damage`'s plain cases: start `clip`, or at the end
    /// of it hand back to the pad. False when no frame plays this tick.
    fn damage_step(&mut self, clip: u8, speed: [i16; 3], sound: u32) -> bool {
        match self.work.routine[2] {
            0 => {
                self.work.routine[2] = 1;
                self.work.bank = Bank::Pld;
                self.work.move_no = clip;
                self.work.move_cnt = 0;
                self.work.hokan = DAMAGE_BLEND;
                self.work.spd = speed;
                self.work.damage_cnt |= DAMAGE_LOCK;
                self.work.neck.flags |= 0x12;
                self.work.be_flg &= !4;
                self.snd_se_on(sound);
                true
            }
            1 => true,
            2 => {
                self.work.routine = [MODE_MOVE, MOVE_IDLE, 0, 0];
                self.work.status_flg |= STATUS_RECOVERED;
                self.work.damage_cnt = 0;
                self.work.neck.flags &= 0xED;
                false
            }
            _ => false,
        }
    }

    /// `Routine_2` advances when a damage clip ends.
    fn damage_joint(&mut self, late: u16) {
        if self.joint_move_late(late) {
            self.work.routine[2] += 1;
        }
    }

    /// `Joint_move` and `J_seq`: play one frame. True when the clip ended.
    fn joint_move(&mut self) -> bool {
        self.joint_move_late(BLEND_STEP)
    }

    pub(crate) fn joint_move_late(&mut self, late: u16) -> bool {
        let reverse = self.work.routine[0] == MODE_SCENARIO && self.work.sce_flg & 0x80 != 0;
        self.joint_move_late_reversed(late, reverse)
    }

    pub(crate) fn joint_move_late_reversed(&mut self, late: u16, reverse: bool) -> bool {
        self.work.part0_y = None;
        self.work.lean = [0; 3];
        self.work.neck.two_turned = false;
        self.rest_new_parts();
        if let Some(turned) = &mut self.work.neck.joint_turned {
            *turned = [false; 2];
        }
        let (clips, keyframes) = self.tick.banks.get(self.work.bank);
        let stray;
        let clips = if usize::from(self.work.move_no) < clips.len() {
            clips
        } else {
            stray = stray_clips(clips, self.work.move_no);
            &stray
        };
        let Some(clip) = clips.get(usize::from(self.work.move_no)) else {
            return true;
        };
        if clip.frames.is_empty() {
            return true;
        }
        let outside = if reverse {
            frame_before_start(clips, usize::from(self.work.move_no), self.work.move_cnt)
        } else {
            frame_past_end(clips, usize::from(self.work.move_no), self.work.move_cnt)
        };
        if let Some((other, frame)) = outside {
            return self.joint_move_outside(other, frame, late);
        }
        let count = usize::from(self.work.move_cnt) % clip.frames.len();
        let index = if reverse {
            clip.frames.len() - 1 - count
        } else {
            count
        };
        self.work.now_seq = clip.frames[index].flags;
        self.player.clip_source = match self.work.bank {
            Bank::Pld => ClipSource::Emd,
            Bank::Weapon => ClipSource::Emw,
            Bank::Room => ClipSource::Room,
            Bank::Held => ClipSource::Damage,
        };
        jseq2_step(
            self.work,
            keyframes.get(usize::from(clip.frames[index].keyframe)),
            late,
        );
        let anim = &mut self.player.anim;
        anim.clip = usize::from(self.work.move_no);
        anim.frame = count;
        anim.blend_counter = u16::from(self.work.hokan);
        anim.blend_step = late;
        anim.re2_blend = true;
        anim.y_scale = self.work.parts0_y;
        anim.reverse = reverse;
        anim.timing = 0;
        let ended = anim.update(clips);
        // `J_seq` writes the pose into the parts at once. The queued step names
        // a keyframe of this bank, and a hold's end switches the bank after its
        // last frame (`FUN_00463210`'s release), so fold it now.
        anim.pose_keyframe(clips, keyframes);
        self.work.move_cnt = anim.frame as u8;
        self.work.hokan = anim.blend_counter as u8;
        ended
    }

    /// A part's `M` before `Joint_trans2` turns it into a `Workm`: `J_seq2`'s
    /// matrix, the turn a held part keeps ([`Work::held_turns`]), or
    /// `RotMatrix` of the pose's angles. A `J_seq2` body's
    /// `rotation` is not read, so a turn added to the pose's angles (the
    /// neck's, `Neck::apply`) would be lost: no `J_seq2` body (the lickers)
    /// calls `Rot_neck_em`, and `Em_28`, whose death plays through `J_seq2`,
    /// turns no part from then on.
    fn part_rotation(&self, part: usize, rotation: [i16; 3]) -> [[i16; 3]; 3] {
        debug_assert!(
            self.work.jseq2.is_none() || self.work.neck.turn == [0; 2] || self.work.neck.thirds,
            "a J_seq2 body's neck turn is not drawn"
        );
        self.work
            .jseq2
            .as_ref()
            .and_then(|parts| parts.get(part))
            .copied()
            .or_else(|| match self.work.jseq2 {
                Some(_) => None,
                None => self.work.held_turn(part),
            })
            .unwrap_or_else(|| rot_matrix(rotation))
    }

    /// A part's `Be_flg` 0x200: raised, the part keeps the turn this tick's
    /// pose gives it until it is lowered ([`Work::held_turns`]).
    pub(crate) fn hold_part_turn(&mut self, part: usize, held: bool) {
        let pose = self.pose();
        let rotation = pose.and_then(|pose| pose.rotations.get(part).copied());
        let own = rotation.map(|rotation| self.part_rotation(part, rotation));
        let turns = &mut self.work.held_turns;
        if !held {
            turns.retain(|&(at, _)| usize::from(at) != part);
        } else if turns.iter().all(|&(at, _)| usize::from(at) != part)
            && let (Ok(at), Some(own)) = (u8::try_from(part), own)
        {
            turns.push((at, own));
        }
    }

    /// Play through `J_seq2` from the pose `J_seq` left: each part's `M` the
    /// raw `RotMatrix` of its angles, as `Em_24`'s init (`FUN_0046cfa0`,
    /// `Joint_move`) leaves them.
    pub(crate) fn start_jseq2(&mut self) {
        let parts = self.posed_rotations().into_iter().map(rot_matrix).collect();
        self.work.jseq2 = Some(parts);
    }

    /// Play through `J_seq2` from the matrices the last draw had: each part's
    /// `M` the `RotMatrix` of its angles with the neck's turn on them, as
    /// `J_seq` and then `Em_28`'s `RotMatrix` of parts 2 to 4 leave them
    /// before its death's `Joint_move2` (`FUN_0047b5b0`).
    pub(crate) fn start_jseq2_turned(&mut self) {
        let parts = self.pose().map_or_else(Vec::new, |mut pose| {
            self.work.neck.apply(&mut pose);
            let turns = pose.rotations.into_iter().enumerate();
            turns
                .map(|(part, rotation)| {
                    let held = self.work.held_turn(part);
                    held.unwrap_or_else(|| rot_matrix(rotation))
                })
                .collect()
        });
        self.work.jseq2 = Some(parts);
    }

    /// `Joint_move` with `Move_cnt` at or past its clip's length: `pSeq_ptr`
    /// reads on into the clips after it, or for a clip played backwards into
    /// those before it (`frame` of clip `other`), and `J_seq` ends the clip
    /// there, leaving `Move_cnt` 0.
    fn joint_move_outside(&mut self, other: usize, frame: usize, late: u16) -> bool {
        let (clips, keyframes) = self.tick.banks.get(self.work.bank);
        self.work.now_seq = clips[other].frames[frame].flags;
        jseq2_step(
            self.work,
            keyframes.get(usize::from(clips[other].frames[frame].keyframe)),
            late,
        );
        let anim = &mut self.player.anim;
        anim.clip = other;
        anim.frame = frame;
        anim.blend_counter = u16::from(self.work.hokan);
        anim.blend_step = late;
        anim.re2_blend = true;
        anim.y_scale = self.work.parts0_y;
        anim.reverse = false;
        anim.timing = 0;
        anim.update(clips);
        anim.pose_keyframe(clips, keyframes);
        anim.clip = usize::from(self.work.move_no);
        anim.frame = 0;
        self.work.move_cnt = 0;
        self.work.hokan = anim.blend_counter as u8;
        true
    }

    /// `Set_base_pos`: where this body's clip must start for it to be here now.
    pub(crate) fn set_base_pos(&mut self) -> [i16; 3] {
        let [x, y, z] = self.null_pos(0);
        let pos = self.player.pos;
        self.work.base = [
            pos[0].wrapping_sub(x) as i16,
            pos[1].wrapping_sub(y) as i16,
            pos[2].wrapping_sub(z) as i16,
        ];
        self.work.base
    }

    /// `Null_pos_set`: the body stands where the clip's frame puts it from its
    /// base, turned by `turn` more than it faces.
    pub(crate) fn null_pos_set(&mut self, turn: u16) {
        let [x, y, z] = self.null_pos(turn);
        let base = self.work.base.map(i32::from);
        self.player.pos = [base[0] + x, base[1] + y, base[2] + z];
    }

    /// `get_null_pos`, turned by `RotMatrixY`.
    fn null_pos(&self, turn: u16) -> [i32; 3] {
        let (clips, keyframes) = self.tick.banks.get(self.work.bank);
        let (move_no, move_cnt) = (self.work.move_no, self.work.move_cnt);
        let index = match clips.get(usize::from(move_no)) {
            Some(clip) => clip
                .frames
                .iter()
                .skip(usize::from(move_cnt))
                .find(|frame| frame.flags & FRAME_SKIPPED == 0)
                .map(|frame| frame.keyframe),
            None => stray_keyframe(clips, move_no, move_cnt),
        };
        let Some(keyframe) = index.and_then(|index| keyframes.get(usize::from(index))) else {
            return [0; 3];
        };
        let [x, y, z] = keyframe.vertex.map(i32::from);
        let (x, z) = rotate(self.player.angle.wrapping_add(turn), x, z);
        [x, y, z]
    }

    /// `FUN_0045a820`, `FUN_0045b000`: the zombie's table of what it does to the
    /// player it holds.
    fn em10_held(&mut self, held: &mut Held<'_>) {
        if held.holder_id == crate::zombie2::DOG_ID {
            self.em20_pldie();
            return;
        }
        if held.holder_id == crate::zombie2::CROW_ID {
            self.em21_held(held);
            return;
        }
        if held.holder_id == crate::zombie2::MRX_ID {
            self.em2a_held(held);
            return;
        }
        if held.holder_id == crate::zombie2::TYRANT_ID {
            self.em2b_held(held);
            return;
        }
        if held.holder_id == crate::zombie2::ALLIGATOR_ID {
            self.em23_held(held);
            return;
        }
        if held.holder_id == crate::zombie2::EMBRYO_ID {
            self.em27_held(held);
            return;
        }
        if held.holder_id == crate::zombie2::ADULT_ID {
            self.em28_held();
            return;
        }
        if held.holder_id == crate::zombie2::G1_ID {
            self.em30_killed(held);
            return;
        }
        if held.holder_id == crate::zombie2::G3_ID {
            if self.work.routine[0] == MODE_HELD_DIE {
                self.em33_killed(held);
            } else {
                self.em33_held(held);
            }
            return;
        }
        if held.holder_id == crate::zombie2::G2_ID {
            if self.work.routine[0] == MODE_HELD_DIE {
                self.em31_killed(held);
            } else {
                self.em31_held(held);
            }
            return;
        }
        if held.holder_id == crate::zombie2::G4_ID {
            if self.work.routine[0] == MODE_HELD_DIE {
                self.em34_killed(held);
            } else {
                self.em34_held(held);
            }
            return;
        }
        if held.holder_id == crate::zombie2::EM2D_ID {
            self.em2d_held(held);
            return;
        }
        if held.holder_id == crate::zombie2::G5_ID {
            self.em36_killed();
            return;
        }
        if held.holder_id == crate::zombie2::G5_ARM_ID {
            self.em37_held(held);
            return;
        }
        if matches!(
            held.holder_id,
            crate::zombie2::IVY_ID | crate::zombie2::POISON_IVY_ID
        ) {
            self.em2e_held(held);
            return;
        }
        if held.holder_id == crate::zombie2::ROACH_ID {
            self.em29_held();
            return;
        }
        if held.holder_id == crate::zombie2::MOTH_ID {
            self.em3a_held(held);
            return;
        }
        let root = self.part_matrix(0);
        let dying = self.work.routine[0] == MODE_HELD_DIE;
        if dying {
            self.held_dying(held);
        } else {
            match self.work.routine[1] {
                0 | 1 => self.held_standing(held),
                2 | 3 => self.held_low(held),
                _ => self.held_dying(held),
            }
        }
        self.held_water(held, root, dying);
    }

    /// The end of `FUN_0045a820` (the hold) and `FUN_0045b000` (the kill): in
    /// water, with part 0's `Workm` less than 500 below its level (y points
    /// down: `Workm.t[1] - 500 < Water`), every 16th frame rings the water
    /// around the player as a zombie's walk does (`FUN_0045bb80`,
    /// [`crate::zombie2`]'s `ring_water`), and the kill's plays the splash
    /// (`Snd_se_on(0x2020001)`). `root` is part 0 as the last draw left it,
    /// which the test reads; the rings are around part 0 as `FUN_0045bb80`'s
    /// own `CompM` then puts it ([`Self::root_on_drawn_turn`]). That `CompM`
    /// writes part 0's `Workm`, where `Game_loop` then probes the shadow's
    /// ground (`pKage_work->pPos`) before the draw composes it again, so on
    /// a ring's tick [`Work::kage_at`] is this tick's part 0.
    fn held_water(&mut self, held: &mut Held<'_>, root: Option<Matrix>, dying: bool) {
        let water = self.work.water;
        let root = root.map_or(self.player.pos, |part| part.t);
        if water == 0 || root[1] - 500 >= i32::from(water) || self.work.move_cnt & 0xF != 1 {
            return;
        }
        let (root, turn) = self.root_on_drawn_turn();
        self.work.root = Some(root);
        self.work.kage_at = root.t;
        let (under, ahead) = ring_places(&root, &turn, water);
        let angle = self.player.angle as i16;
        for (quarter, at) in [(0, ahead), (0x400, ahead), (0x800, under), (0xC00, under)] {
            let dir = angle
                .wrapping_sub((u16::from(held.rnd.draw()) * 4) as i16)
                .wrapping_add(quarter);
            let size = u16::from(held.rnd.draw()) * 4 + 0xC00;
            self.work.effects.push(EffectCall {
                kind: 0x1A,
                row: 0,
                size,
                dir,
                at,
                motion: None,
                on: None,
                turn: None,
                generation: None,
            });
        }
        if dying {
            self.snd_se_on(0x202_0001);
        }
    }

    /// `FUN_00484a80`, `em_damage_table_real[0x1d]`: in the grip of a body in
    /// room 205's walls, on its clips. `Routine_2` 0 and 1 face the body (or
    /// turn the back to it, when the player faced its way) and play clip 0
    /// until the body sets 2 at the end of its grab; 2 and 3 play clip 1, and
    /// 4 lets go. The player takes no damage.
    fn em2d_held(&mut self, held: &mut Held<'_>) {
        const LATE: u16 = 0x100;
        self.work.bank = Bank::Held;
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.held_clip(0, 0xF);
                    self.work.routine[2] = 1;
                    let side = u32::from(held.rnd.draw() & 1) + 1;
                    self.snd_se_on(side << 16 | 0x400_0001);
                    // `Cdir_ck(player, body)`, then `Goto00` at 0x800, which
                    // always lands on the way to the body; the half turn after
                    // it is left unmasked.
                    let behind = held
                        .holder_angle
                        .wrapping_sub(self.player.angle)
                        .wrapping_add(0x400)
                        & 0xFFF
                        < 0x800;
                    let [x, _, z] = held.holder;
                    let angle = direction_ck(self.player.pos[0], self.player.pos[2], x, z);
                    self.player.angle = if behind {
                        angle.wrapping_add(0x800)
                    } else {
                        angle
                    };
                }
                self.joint_move_late(LATE);
            }
            2 | 3 => {
                if self.work.routine[2] == 2 {
                    self.held_clip(1, 7);
                    self.work.routine[2] = 3;
                }
                let ended = self.joint_move_late(LATE);
                self.work.routine[2] += u8::from(ended);
            }
            4 => {
                self.work.routine = [MODE_MOVE, 0, 0, 0];
                self.work.damage_cnt &= 0x7F;
                self.work.bank = Bank::Weapon;
            }
            _ => {}
        }
    }

    /// `FUN_00463210`: with a crow on the head, until it lets go.
    fn em21_held(&mut self, held: &mut Held<'_>) {
        const LATE: u16 = 0x200;
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.work.bank = Bank::Held;
                    self.held_clip(0, 7);
                    self.work.routine[2] = 1;
                }
                if self.joint_move_late(LATE) {
                    self.held_clip(1, 7);
                    self.work.routine[2] = 2;
                }
            }
            2 => {
                self.joint_move_late(LATE);
            }
            3 | 4 => {
                if self.work.routine[2] == 3 {
                    if *held.life < 0 {
                        self.work.routine = [MODE_DEAD, 0, 0, 0];
                        return;
                    }
                    self.held_clip(2, 7);
                    self.work.routine[2] = 4;
                }
                if self.joint_move_late(LATE) {
                    self.held_clip(1, 7);
                    // `FUN_00462ce0` writes the routines alone, where the
                    // zombies' [`Self::held_end`] also lets the head turn
                    // again and takes a flinch's lock off.
                    self.work.routine = [MODE_MOVE, 0, 0, 0];
                    self.work.bank = Bank::Weapon;
                    held.released = true;
                }
            }
            _ => {}
        }
    }

    /// `FUN_00487c70`: the ivy's table, on its `pSub1` clips. `Routine_1` 0
    /// pulls the player in, 1 holds them while it squeezes, 2 lets them go.
    /// Its three rows run on into `em_die_table[0x2e]`'s (`FUN_00487f10`,
    /// `0x529fc8`), which the kill (`MODE_HELD_DIE`) takes from its own 0: 3
    /// pulled in, 4 swallowed and 5 eaten.
    fn em2e_held(&mut self, held: &mut Held<'_>) {
        const LATE: u16 = 0x40;
        self.work.bank = Bank::Held;
        let row = if self.work.routine[0] == MODE_HELD_DIE {
            self.work.routine[1].wrapping_add(3)
        } else {
            self.work.routine[1]
        };
        match row {
            0 => {
                if self.work.routine[2] == 0 {
                    self.work.routine[2] = 1;
                    self.held_clip(0, 0x3F);
                    self.work.neck.flags |= 1;
                    let [x, _, z] = held.holder;
                    let (dx, dz) = (self.player.pos[0] - x, self.player.pos[2] - z);
                    let distance = crate::sca::square_root0(
                        dz.wrapping_mul(dz).wrapping_add(dx.wrapping_mul(dx)),
                    );
                    self.work.timers[1] = (distance as i16).wrapping_sub(0x5BF) as u16;
                    self.work.timers[2] = 7;
                    self.snd_se_on(0x401_0001);
                }
                let left = self.work.timers[2] as u8;
                let reach = if left == 0 {
                    0
                } else {
                    self.work.timers[2] = u16::from(left - 1);
                    (i32::from(self.work.timers[1] as i16) >> 3) * i32::from(left as i8)
                };
                self.em2e_place(held, reach + 0x5BF);
                if self.joint_move_late(LATE) {
                    self.work.routine[1] = 1;
                    self.work.routine[2] = 0;
                    self.work.routine[3] = 0;
                }
            }
            1 => {
                if self.work.routine[2] == 0 {
                    self.work.routine[2] = 1;
                    self.held_clip(1, 0x1F);
                    self.work.timers[2] = 0x1F;
                } else if self.work.routine[2] == 2 {
                    // `Timer3` starts at 1, so the squeeze shows this tick.
                    self.work.routine[2] = 1;
                    self.work.routine[3] = 0;
                    self.snd_se_on(0x402_0001);
                    self.em2e_blood();
                }
                let left = self.work.timers[2] as u8;
                let reach = if left == 0 {
                    0
                } else {
                    self.work.timers[2] = u16::from(left - 1);
                    (i32::from(left as i8) * 0x11C) / 0x1F
                };
                self.em2e_place(held, reach + 0x4A3);
                if self.joint_move_late(0x80) {
                    self.work.hokan = 0x1F;
                }
            }
            2 => {
                if self.work.routine[2] == 0 {
                    self.work.routine[2] = 1;
                    self.held_clip(4, 0x1F);
                    self.spd_get();
                    self.joint_move_late(LATE);
                    self.work.timers[0] = 0x4A3;
                    return;
                }
                self.spd_get();
                if self.joint_move_late(LATE) {
                    self.work.routine = [MODE_MOVE, 0, 0, 0];
                    self.work.damage_cnt &= 0x7F;
                    self.work.be_flg &= !0x42;
                    self.work.bank = Bank::Weapon;
                    self.work.neck.flags &= 0xED;
                    held.released = true;
                }
                self.add_speed_xz_at(0x800);
                self.work.timers[0] = self.work.timers[0].wrapping_add(self.work.spd[0] as u16);
                if self.work.timers[0] as i16 > 0x739 {
                    self.work.be_flg &= !0x42;
                }
            }
            3 => {
                if self.work.routine[2] == 0 {
                    self.work.routine[2] = 1;
                    self.held_clip(3, 0x3F);
                    self.work.neck.flags |= 1;
                }
                self.joint_move_late(LATE);
            }
            5 => {
                if self.work.routine[2] == 0 {
                    self.work.routine[2] = 1;
                    self.held_clip(2, 0x3F);
                    self.work.be_flg |= 8;
                } else if self.work.routine[2] != 1 {
                    return;
                }
                self.null_pos_set(0x800);
                let ended = self.joint_move_late(LATE);
                self.work.routine[2] += u8::from(ended);
            }
            6..=8 => {}
            // `0x487f70`: the first tick goes on into the swallow.
            _ => match self.work.routine[2] {
                0 | 1 => {
                    if self.work.routine[2] == 0 {
                        self.work.routine[2] = 1;
                        self.held_clip(0, 0x3F);
                        self.work.neck.flags |= 1;
                    }
                    self.null_pos_set(0x800);
                    if self.joint_move_late(LATE) {
                        self.work.routine[2] = 2;
                        self.held_clip(1, 0x3F);
                    }
                }
                2 => {
                    self.null_pos_set(0x800);
                    if self.joint_move_late(LATE) {
                        self.work.routine[1] = 2;
                        self.work.routine[2] = 0;
                        self.work.routine[3] = 0;
                    }
                }
                _ => {}
            },
        }
    }

    /// `FUN_004887d0`: the player `reach` out along the ivy's head.
    fn em2e_place(&mut self, held: &Held<'_>, reach: i32) {
        let m = rot_matrix([0, held.holder_aim as i16, 0]);
        let turned = |row: usize| (i32::from(m[row][0]) * reach) >> 12;
        self.player.pos[0] = held.holder[0] + i32::from(turned(0) as i16);
        self.player.pos[2] = held.holder[2] + i32::from(turned(2) as i16);
    }

    /// `FUN_00488570(player, 0, 8)`: blood at the player's first part.
    fn em2e_blood(&mut self) {
        let [x, _, z] = self.player.pos;
        self.part_effect(4, 0x0F, 0x1400, direction_ck(x, z, x, z) as i16, 0, [0; 3]);
    }

    /// `FUN_004805e0`: Mr. X's table, on his `pSub1` clips. `Routine_1` 0 and
    /// 1 are the blow that throws the player back or turns them round, and 2
    /// is the kill.
    fn em2a_held(&mut self, held: &mut Held<'_>) {
        self.work.bank = Bank::Held;
        match self.work.routine[1] {
            0 => self.em2a_thrown(),
            2 => self.em2a_killed(held),
            _ => self.em2a_turned(),
        }
    }

    /// `FUN_0047bca0`, `em_damage_table[0x28]`: the G adult's bite on the
    /// player. The first tick starts the player's `pSub1` clip `Routine_1`
    /// (blend 3), locks `Damage_cnt` and sets `Neck_flg`; every tick takes
    /// the clip's own speed (`Spd_get`, `Add_speedXZ`) through a `Joint_move`
    /// that ends the hold, with the `Routine`s back to 1, 0, 0, 0, and the
    /// neck, the lock and `fg_status`'s `0x40` cleared. The script's
    /// `pl_hold` names the adult as the holder.
    fn em28_held(&mut self) {
        self.work.bank = Bank::Held;
        match self.work.routine[2] {
            0 => {
                self.work.routine[2] = 1;
                self.held_clip(self.work.routine[1], DAMAGE_BLEND);
                self.work.neck.flags = 1;
                self.work.damage_cnt |= DAMAGE_LOCK;
                let sound = if self.work.routine[1] == 0 {
                    0x400_0001
                } else {
                    0x401_0001
                };
                self.snd_se_on(sound);
            }
            1 => {}
            _ => return,
        }
        self.spd_get_reversed(false);
        if self.joint_move_late(0x400) {
            self.work.routine = [MODE_MOVE, 0, 0, 0];
            self.work.neck.flags = 0;
            self.work.holds_game = false;
            self.work.damage_cnt &= 0x7F;
            self.work.bank = Bank::Weapon;
        }
        self.add_speed_xz();
    }

    /// `FUN_00476c60`, `em_damage_table[0x27]`: a G embryo on the player, on
    /// its `pSub1` clips. The embryo's latch (`FUN_00475280`) sets
    /// `Routine_2`: 0 when it takes hold (clip 0), 2 when it lets go (clip 4,
    /// then free), 4 when its bite kills (clip 1), 6 when it goes in (clip 2)
    /// and 8 at the end (clip 3, with blood at part 8, then the dead body).
    /// (The `Be_flg` `0x80` that 4 and 6 set on parts 0 and 8 draws nothing:
    /// `ko_joint_trans2` only calls the empty `MarniOut` for it. The words
    /// written beside it on part 8 are [`Self::mark_head`]'s.)
    fn em27_held(&mut self, held: &mut Held<'_>) {
        self.work.bank = Bank::Held;
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.held_clip(0, 7);
                    self.work.routine[2] = 1;
                    self.snd_se_on(0x400_0001);
                }
                self.joint_move_late(0x200);
            }
            2 | 3 => {
                if self.work.routine[2] == 2 {
                    self.held_clip(4, 7);
                    self.work.routine[2] = 3;
                    self.work.damage_cnt &= 0x7F;
                }
                if self.joint_move_late(0x100) {
                    self.work.routine = [MODE_MOVE, 0, 0, 0];
                    self.work.bank = Bank::Weapon;
                }
            }
            4 | 5 => {
                if self.work.routine[2] == 4 {
                    self.held_clip(1, 0xF);
                    self.work.routine[2] = 5;
                    self.work.neck.flags = 1;
                }
                self.joint_move_late(0x100);
            }
            6 | 7 => {
                if self.work.routine[2] == 6 {
                    self.held_clip(2, 0xF);
                    self.work.routine[2] = 7;
                    self.mark_head(0x40);
                }
                self.joint_move_late(0x100);
            }
            8 | 9 => {
                let dir = self.player.angle as i16;
                if self.work.routine[2] == 8 {
                    self.held_clip(3, 0xF);
                    self.work.routine[2] = 9;
                    self.part_effect(0, 2, 0x13E8, dir, 8, [0; 3]);
                    self.part_effect(0, 2, 0x1000, dir.wrapping_add(0x800), 8, [0; 3]);
                }
                let count = self.work.move_cnt;
                if count < 0xF && count & 1 == 0 {
                    let size = u16::from(held.rnd.draw()) * 8 + 0x400;
                    self.part_effect(0, 0, size, dir, 8, [0; 3]);
                }
                if matches!(count, 0x2D | 0x30 | 5) {
                    self.part_effect(0, 2, 0x1000, dir, 8, [0; 3]);
                }
                self.spd_get_reversed(false);
                let ended = self.joint_move_late(0x100);
                self.work.routine[2] += u8::from(ended);
                self.add_speed_xz();
            }
            10 => self.work.routine = [MODE_DEAD_BODY, 0, 0, 0],
            _ => {}
        }
    }

    /// `FUN_0046a710`, `em_damage_table_real[0x13]`: the alligator's jaws.
    /// `Routine_1` 1 drags the player to it, 2 throws them back from the
    /// front and 3 from behind, on the room's clips.
    fn em23_held(&mut self, held: &mut Held<'_>) {
        match self.work.routine[1] {
            1 => self.em23_dragged(held),
            2 => self.em23_thrown(),
            3 => self.em23_thrown_round(),
            _ => self.em23_killed(),
        }
    }

    /// `FUN_0046a710`'s other `Routine_1`s: caught at the corridor's end. It
    /// stands on its own clip until the alligator sets its `Timer0`, then
    /// plays the alligator's clip from the base it set. The clip is the
    /// player's (`pKan_t_ptr`), not the weapon's, whose clip 2 stands a little
    /// higher or lower. `fg_stop`'s `0x1000000` is raised by the alligator's
    /// script.
    fn em23_killed(&mut self) {
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.work.timers[0] = 0;
                    self.work.routine[2] = 1;
                }
                self.work.bank = Bank::Pld;
                self.work.move_no = 2;
                self.work.move_cnt = 0;
                self.work.hokan = 3;
                self.joint_move_late(0x400);
                if self.work.timers[0] != 0 {
                    self.work.move_no = 1;
                    self.work.move_cnt = 0;
                    self.work.hokan = 0;
                    self.work.routine[2] = 2;
                }
            }
            2 => {
                self.work.bank = Bank::Held;
                self.null_pos_set(0);
                if self.work.move_cnt == 3 {
                    self.snd_se_on(0x402_0001);
                }
                let ended = self.joint_move_late(0x1000);
                self.work.routine[2] += u8::from(ended);
            }
            3 => self.work.damage_cnt = 0x80,
            _ => {}
        }
    }

    /// `FUN_0046acf0(step)`: the drag's blood, its first three ticks. Each step
    /// takes three of the player's parts from its first and a point on each,
    /// as `Esp_call`'s matrix and vector: blood rows 1, 2 and 1 toward the
    /// step's way, then rows 2, 0 and 0 a quarter round from it. The parts
    /// are posed as the last draw left them, before this tick's move.
    fn em23_drag_blood(&mut self, step: u8) {
        /// The way, the first part, and the points on it and the two after.
        const STEPS: [(i16, usize, [[i32; 3]; 3]); 3] = [
            (0x850, 4, [[0, 0, 0], [0, 0, 0], [0, 200, 0]]),
            (0x536, 3, [[0, 200, 0], [0, 300, 0], [0, 200, 0]]),
            (0x9E6, 1, [[-300, -500, 200], [0, 0, 200], [-200, 600, 400]]),
        ];
        /// Row and size of each call, and whether it turns a quarter.
        const CALLS: [(u8, u16, bool, usize); 6] = [
            (1, 0x1800, false, 0),
            (2, 0x1000, false, 1),
            (1, 0x1800, false, 2),
            (2, 0x2000, true, 0),
            (0, 0x1800, true, 1),
            (0, 0x1000, true, 2),
        ];
        let Some(&(dir, first, points)) = STEPS.get(usize::from(step)) else {
            return;
        };
        for (row, size, turned, index) in CALLS {
            let dir = if turned { dir.wrapping_add(0x400) } else { dir };
            self.part_effect(0, row, size, dir, first + index, points[index]);
        }
    }

    /// `FUN_0046a710`'s `Routine_1` 1: caught by its reach, and pulled in,
    /// bleeding over its first three ticks, on the alligator's clip.
    /// `fg_system`'s `0x4000000` isn't ported.
    fn em23_dragged(&mut self, held: &mut Held<'_>) {
        if self.work.routine[2] == 0 {
            self.snd_se_on(0x403_0001);
            self.work.move_no = 0;
            self.work.move_cnt = 3;
            self.work.hokan = 0;
            self.work.routine[3] = 0;
            self.work.routine[2] = 1;
        } else if self.work.routine[2] != 1 {
            return;
        }
        if self.work.routine[3] < 3 {
            self.em23_drag_blood(self.work.routine[3]);
            self.work.routine[3] += 1;
        }
        let [x, _, z] = held.holder;
        let to = direction_ck(x, z, self.player.pos[0], self.player.pos[2]);
        self.player.angle = goto(self.player.angle, to, 0x80);
        self.work.bank = Bank::Held;
        let ended = self.joint_move_late(0x400);
        self.work.routine[2] += u8::from(ended);
    }

    /// `FUN_0046a710`'s `Routine_1` 2: thrown back, sliding to a stop.
    fn em23_thrown(&mut self) {
        const LATE: u16 = 0x400;
        self.work.bank = Bank::Room;
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.snd_se_on(0x401_0001);
                    self.work.spd = [-800, 0, 0];
                    self.work.move_no = 0x12;
                    self.work.move_cnt = 0;
                    self.work.hokan = 3;
                    self.work.routine[2] = 1;
                    self.work.damage_cnt |= 0x80;
                    self.work.neck.flags |= 0x12;
                }
                if self.work.hokan == 0 {
                    self.work.routine[2] = 2;
                }
                self.add_speed_xz();
                self.joint_move_late(LATE);
                self.work.spd[0] = self.work.spd[0].wrapping_add(0x96);
            }
            2 | 3 => {
                if self.work.routine[2] == 2 {
                    self.work.move_no = 0x13;
                    self.work.move_cnt = 0;
                    self.work.hokan = 3;
                    self.work.routine[2] = 3;
                }
                self.add_speed_xz();
                let first = self.joint_move_late(LATE);
                let second = self.joint_move_late(LATE);
                self.work.spd[0] = self.work.spd[0].wrapping_add(0xF);
                self.work.routine[2] += u8::from(first) + u8::from(second);
                if self.work.spd[0] > 0 {
                    self.work.spd[0] = 0;
                }
            }
            4 => {
                self.work.routine = [MODE_MOVE, 0, 0, 0];
                self.work.damage_cnt = 0;
                self.work.neck.flags &= 0xED;
            }
            _ => {}
        }
    }

    /// `FUN_0046a710`'s `Routine_1` 3: thrown forward from behind, then
    /// back to the player's own clip.
    fn em23_thrown_round(&mut self) {
        const LATE: u16 = 0x400;
        match self.work.routine[2] {
            0 | 1 => {
                self.work.bank = Bank::Room;
                if self.work.routine[2] == 0 {
                    self.snd_se_on(0x402_0001);
                    self.work.move_no = 0x14;
                    self.work.move_cnt = 0;
                    self.work.hokan = 3;
                    self.work.routine[2] = 1;
                    self.work.spd = [800, 0, 0];
                    self.work.damage_cnt |= 0x80;
                    self.work.neck.flags |= 0x12;
                }
                self.add_speed_xz();
                let ended = self.joint_move_late(LATE);
                self.work.spd[0] = self.work.spd[0].wrapping_sub(0x78);
                self.work.routine[2] += u8::from(ended);
                if self.work.spd[0] < 0 {
                    self.work.spd[0] = 0;
                }
            }
            2 | 4 | 5 => {
                self.work.bank = Bank::Room;
                if self.work.routine[2] != 5 {
                    self.work.move_no = 0x11;
                    self.work.move_cnt = 0;
                    self.work.hokan = 3;
                    self.work.routine[2] = 5;
                    self.work.damage_cnt = 0;
                }
                let first = self.joint_move_late(LATE);
                let second = self.joint_move_late(LATE);
                if first || second {
                    self.work.routine[2] = 6;
                    self.work.move_no = 6;
                    self.work.move_cnt = 0;
                    self.work.hokan = 3;
                }
            }
            6 => {
                self.work.bank = Bank::Pld;
                if self.joint_move_late_reversed(0x400, true) {
                    self.work.routine = [MODE_MOVE, 0, 0, 0];
                    self.work.damage_cnt = 0;
                    self.work.neck.flags &= 0xED;
                }
            }
            _ => {}
        }
    }

    /// `FUN_004805e0`'s `Routine_1` 0: thrown back, sliding to a stop.
    fn em2a_thrown(&mut self) {
        const LATE: u16 = 0x400;
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.snd_se_on(0x401_0001);
                    self.work.spd = [-0x258, 0, 0];
                    self.work.move_no = 2;
                    self.work.move_cnt = 0;
                    self.work.hokan = 3;
                    self.work.routine[2] = 1;
                    self.work.damage_cnt |= 0x80;
                    self.work.neck.flags |= 0x12;
                }
                if self.work.hokan == 0 {
                    self.work.routine[2] = 2;
                }
                self.add_speed_xz();
                self.joint_move_late(LATE);
                self.work.spd[0] = self.work.spd[0].wrapping_add(0x70);
            }
            2 | 3 => {
                if self.work.routine[2] == 2 {
                    self.work.move_no = 3;
                    self.work.move_cnt = 0;
                    self.work.hokan = 3;
                    self.work.routine[2] = 3;
                }
                self.add_speed_xz();
                let first = self.joint_move_late(LATE);
                let second = self.joint_move_late(LATE);
                self.work.spd[0] = self.work.spd[0].wrapping_add(0xF);
                self.work.routine[2] += u8::from(first) + u8::from(second);
                if self.work.spd[0] > 0 {
                    self.work.spd[0] = 0;
                }
            }
            4 => {
                self.work.routine = [MODE_MOVE, 0, 0, 0];
                self.work.damage_cnt = 0;
                self.work.neck.flags &= 0xED;
            }
            _ => {}
        }
    }

    /// `FUN_004805e0`'s `Routine_1` 1: hit from behind, turned round, and
    /// back to the player's own clip.
    fn em2a_turned(&mut self) {
        const LATE: u16 = 0x400;
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.snd_se_on(0x402_0001);
                    self.work.move_no = 4;
                    self.work.move_cnt = 0;
                    self.work.hokan = 3;
                    self.work.routine[2] = 1;
                    self.work.spd = [500, 0, 0];
                    self.work.damage_cnt |= 0x80;
                    self.work.neck.flags |= 0x12;
                }
                self.add_speed_xz();
                let ended = self.joint_move_late(LATE);
                self.work.routine[2] += u8::from(ended);
                let slow = if self.work.hokan == 0 { 0x3C } else { 0x1E };
                self.work.spd[0] = self.work.spd[0].wrapping_sub(slow);
                if self.work.spd[0] < 0 {
                    self.work.spd[0] = 0;
                }
            }
            2 | 4 | 5 => {
                if self.work.routine[2] != 5 {
                    self.work.move_no = 1;
                    self.work.move_cnt = 0;
                    self.work.hokan = 3;
                    self.work.routine[2] = 5;
                    self.work.damage_cnt = 0;
                }
                let first = self.joint_move_late(LATE);
                let second = self.joint_move_late(LATE);
                if first || second {
                    self.work.routine[2] = 6;
                    self.work.move_no = 6;
                    self.work.move_cnt = 0;
                    self.work.hokan = 3;
                }
            }
            6 => {
                self.work.bank = Bank::Pld;
                if self.joint_move_late_reversed(0x400, true) {
                    self.work.routine = [MODE_MOVE, 0, 0, 0];
                    self.work.damage_cnt = 0;
                    self.work.neck.flags &= 0xED;
                }
            }
            _ => {}
        }
    }

    /// `FUN_00483410`, `em_damage_table_real[0x1b]`: the Super Tyrant's
    /// blows, on its `pSub1` clips. `Routine_1` 0 is the impale, 2 the blow
    /// from behind that sends the player on round, and any other the blow that
    /// throws them back.
    fn em2b_held(&mut self, held: &Held<'_>) {
        self.work.bank = Bank::Held;
        match self.work.routine[1] {
            0 => self.em2b_impaled(),
            2 => self.em2b_turned(held),
            _ => self.em2b_thrown(held),
        }
    }

    /// `FUN_00483a20`: the speed along the way the Super Tyrant faces, not
    /// the player's own facing.
    fn em2b_add_speed(&mut self, held: &Held<'_>) {
        let (dx, dz) = rotate(
            held.holder_angle,
            i32::from(self.work.spd[0]),
            i32::from(self.work.spd[2]),
        );
        self.player.pos[0] += dx;
        self.player.pos[2] += dz;
    }

    /// `FUN_00483410`'s `Routine_1` 0 (`0x483430`): on the claw. Clip 0 from
    /// the base the Super Tyrant set, facing it, with blood from part 0 for
    /// its first 0x50 frames; it stays on the clip's last frame.
    ///
    /// The blood's place on the part swaps sides every other tick. The
    /// original writes it only on the tick it swaps, and on the others takes
    /// what the stack held, which puts the blood far outside the room: the
    /// same word in every recording of Leon, and another in all of Claire's.
    fn em2b_impaled(&mut self) {
        const LATE: u16 = 0x1000;
        const STACK: [i32; 2] = [-0x7D14, -0x73EC];
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.work.timers[0] = 0;
                    self.work.timers[1] = 0;
                    for dir in [0, 0, 0x800, 0x800] {
                        self.part_effect(0, 6, 0x2300, dir, 0, [250, -300, 0]);
                    }
                    self.work.routine[2] = 1;
                }
                self.held_clip(0, 0);
                self.joint_move_late(LATE);
                self.null_pos_set(0x800);
                self.work.routine[2] += 1;
            }
            2 => {
                self.joint_move_late(LATE);
                if self.work.move_cnt == 0x6C {
                    self.work.routine[2] = 3;
                }
                self.work.timers[1] = self.work.timers[1].wrapping_add(1);
                let mut x = STACK[usize::from(self.tick.id & 1)];
                if self.work.timers[1] == 2 {
                    self.work.timers[1] = 0;
                    x = if self.work.timers[0] == 0 { -250 } else { 250 };
                    self.work.timers[0] ^= 1;
                }
                if self.work.move_cnt < 0x50 {
                    self.part_effect(0, 3, 0x2000, 0, 0, [x, -300, 0]);
                    self.part_effect(0, 6, 0x2000, 0, 0, [x, -300, 0]);
                }
                self.null_pos_set(0x800);
            }
            _ => {}
        }
    }

    /// `FUN_00483410`'s `Routine_1` 2: hit from behind, carried on the way
    /// the Super Tyrant faces while turning to it, and back to the player's
    /// own clip 6 played backwards.
    fn em2b_turned(&mut self, held: &Held<'_>) {
        const LATE: u16 = 0x400;
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.snd_se_on(0x402_0001);
                    self.work.routine[2] = 1;
                    self.work.timers[2] = 1;
                    self.held_clip(6, 3);
                    self.work.timers[1] = 10;
                    self.work.spd[0] = 300;
                    self.work.spd[2] = 0;
                    self.work.damage_cnt |= 0x80;
                    self.work.neck.flags |= 0x12;
                }
                self.em2b_add_speed(held);
                let ended = self.joint_move_late(LATE);
                self.work.timers[1] = self.work.timers[1].wrapping_sub(1);
                self.work.routine[2] += u8::from(ended);
                let slow = if (self.work.timers[1] as i16) < 1 {
                    0x19
                } else {
                    0xF
                };
                self.work.spd[0] = self.work.spd[0].wrapping_sub(slow).max(0);
            }
            2 | 3 => {
                if self.work.routine[2] == 2 {
                    self.held_clip(2, 3);
                    self.work.routine[2] = 3;
                    self.work.timers[2] = 0;
                    self.work.damage_cnt = 0;
                }
                let first = self.joint_move_late(LATE);
                let second = self.joint_move_late(LATE);
                if first || second {
                    self.held_clip(6, 3);
                    self.work.routine[2] += 1;
                }
            }
            4 => {
                self.work.bank = Bank::Pld;
                if self.joint_move_late_reversed(LATE, true)
                    || self.joint_move_late_reversed(LATE, true)
                {
                    self.work.routine = [MODE_MOVE, 0, 0, 0];
                    self.work.damage_cnt = 0;
                    self.work.neck.flags &= 0xED;
                }
            }
            _ => {}
        }
        if self.work.timers[2] != 0 {
            self.player.angle = goto(self.player.angle, held.holder_angle, 0x20);
        }
    }

    /// `FUN_00483410`'s other `Routine_1`s: thrown back the way the Super
    /// Tyrant faces, turning to it, landing with dust at the feet (parts 4
    /// and 7) and sliding to a stop; a wall in the way (`Sca_info`'s 1) takes
    /// the slam instead, the sit against it and the getting up, ending in the
    /// player's own clip 6 played backwards.
    fn em2b_thrown(&mut self, held: &Held<'_>) {
        const LATE: u16 = 0x400;
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.held_clip(3, 3);
                    self.snd_se_on(0x401_0001);
                    self.work.timers = [5, 0, 1];
                    self.work.spd[0] = 700;
                    self.work.spd[2] = 0;
                    self.work.routine[2] = 1;
                    self.work.damage_cnt |= 0x80;
                    self.work.neck.flags |= 0x12;
                }
                self.em2b_add_speed(held);
                if self.work.timers[1] == 0 {
                    let ended = self.joint_move_late(LATE) || self.joint_move_late(LATE);
                    self.work.timers[1] = u16::from(ended);
                }
                self.work.timers[0] = self.work.timers[0].wrapping_sub(1);
                if self.work.timers[0] == 0 {
                    self.work.routine[2] += 1;
                }
                self.work.spd[0] = self.work.spd[0].wrapping_sub(100);
                if self.work.sca_hit {
                    self.work.routine[2] = 5;
                    self.work.timers[2] = 0;
                }
            }
            2 | 3 => {
                if self.work.routine[2] == 2 {
                    self.held_clip(4, 3);
                    self.work.timers[0] = 0;
                    self.work.timers[2] = 0;
                    self.snd_se_on(0x22A_0001);
                    self.work.routine[2] = 3;
                }
                self.em2b_add_speed(held);
                let first = self.joint_move_late(LATE);
                let second = self.joint_move_late(LATE);
                self.work.timers[0] = self.work.timers[0].wrapping_add(1);
                self.work.routine[2] += u8::from(first) + u8::from(second);
                if (6..0xE).contains(&(self.work.timers[0] as i16)) {
                    for part in [4, 7] {
                        self.point_effect(4, 0x55, 0x448, 0, part, [0, 100, 0]);
                    }
                }
                self.work.spd[0] = self.work.spd[0].wrapping_sub(10).max(0);
            }
            4 => {
                self.work.routine = [MODE_MOVE, 0, 0, 0];
                self.work.damage_cnt = 0;
                self.work.neck.flags &= 0xED;
            }
            5 | 6 => {
                if self.work.routine[2] == 5 {
                    self.held_clip(1, 3);
                    self.work.routine[2] = 6;
                    self.snd_se_on(0x402_0001);
                    self.snd_se_on(0x229_0001);
                }
                let first = self.joint_move_late(LATE);
                let second = self.joint_move_late(LATE);
                if first || second {
                    self.work.routine[2] += 1;
                }
            }
            7 | 8 => {
                if self.work.routine[2] == 7 {
                    self.held_clip(5, 3);
                    self.work.routine[2] = 8;
                    self.work.timers[0] = 0;
                }
                self.joint_move_late_reversed(LATE, true);
                let gacha = self.gacha();
                self.work.timers[0] = self.work.timers[0].wrapping_sub(gacha * 5 + 1);
                if (self.work.timers[0] as i16) < 0 {
                    self.work.routine[2] = 9;
                }
            }
            9 | 10 => {
                if self.work.routine[2] == 9 {
                    self.held_clip(2, 3);
                    self.work.routine[2] = 10;
                    self.work.damage_cnt = 0;
                }
                if self.joint_move_late(LATE) {
                    self.work.routine[2] = 0xB;
                    self.held_clip(6, 3);
                }
            }
            0xB => {
                self.work.bank = Bank::Pld;
                if self.joint_move_late_reversed(LATE, true)
                    || self.joint_move_late_reversed(LATE, true)
                {
                    self.work.routine[2] = 4;
                }
            }
            _ => {}
        }
        if self.work.timers[2] != 0 {
            let [x, _, z] = held.holder;
            let target = direction_ck(self.player.pos[0], self.player.pos[2], x, z);
            self.player.angle = goto(self.player.angle, target, 0x20);
        }
    }

    /// `FUN_004817e0`: `Esp_call` at `point` on a part's `Workm`, which the
    /// effect doesn't keep.
    fn point_effect(
        &mut self,
        kind: u8,
        row: u8,
        size: u16,
        dir: i16,
        part: usize,
        point: [i16; 3],
    ) {
        let at = self
            .drawn_part(part)
            .map_or(self.player.pos.map(|axis| axis as i16), |matrix| {
                crate::esp2::apply_matrix(&matrix, point)
            });
        self.work.effects.push(EffectCall {
            kind,
            row,
            size,
            dir,
            at,
            motion: None,
            on: None,
            turn: None,
            generation: None,
        });
    }

    /// `FUN_004805e0`'s `Routine_1` 2: lifted and killed. It turns to face him,
    /// or away if it faces his way, and some of its frames wait for the
    /// other draw buffer.
    fn em2a_killed(&mut self, held: &mut Held<'_>) {
        const LATE: u16 = 0x400;
        let same_way = held
            .holder_angle
            .wrapping_sub(self.player.angle)
            .wrapping_add(0x400)
            & 0xFFF
            < 0x800;
        let [x, _, z] = held.holder;
        let sound = (u32::from(same_way) + 1) << 16 | 0x400_0001;
        let turn = |mover: &mut Self, rate: i32| {
            let target = direction_ck(mover.player.pos[0], mover.player.pos[2], x, z);
            let rate = if same_way { -rate } else { rate };
            mover.player.angle = goto(mover.player.angle, target, rate);
        };
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.work.routine[2] = 1;
                    self.work.move_no = 3 + (self.work.routine[1] & 1);
                    self.work.move_cnt = 0;
                    self.work.hokan = 3;
                    self.work.be_flg |= 0xA;
                    self.work.timers[0] = 0;
                    self.snd_se_on(sound);
                    self.work.neck.flags |= 0x12;
                }
                turn(self, 0x40);
                if self.work.move_cnt < 6 || held.draw_buffer != 0 {
                    self.joint_move_late(LATE);
                }
                if self.work.move_cnt == 0x1A {
                    self.work.routine[2] = 2;
                }
            }
            2 | 3 => {
                if self.work.routine[2] == 2 {
                    self.snd_se_on(sound);
                    self.work.move_no = 0;
                    self.work.move_cnt = 0x10;
                    self.work.hokan = 3;
                    self.work.routine[2] = 3;
                }
                turn(self, 0x10);
                let ended = self.joint_move_late(LATE);
                self.work.routine[2] += u8::from(ended);
            }
            4 => {
                self.work.timers[0] = self.work.timers[0].wrapping_add(1);
                if self.work.timers[0] as i16 > 0x23 {
                    self.work.routine[2] = 5;
                }
            }
            5 | 6 => {
                if self.work.routine[2] == 5 {
                    self.snd_se_on(sound);
                    self.work.move_no = 5;
                    self.work.move_cnt = 0;
                    self.work.hokan = 3;
                    self.work.routine[2] = 6;
                }
                let ended = self.joint_move_late(LATE);
                self.work.routine[2] += u8::from(ended);
                if self.work.move_cnt == 0xC {
                    self.work.routine[2] += 1;
                }
            }
            _ => {}
        }
    }

    /// `Em20_pldie`: thrown down, behind the dog.
    fn em20_pldie(&mut self) {
        match self.work.routine[1] {
            0 => {
                self.work.routine[1] = 1;
                self.work.bank = Bank::Held;
                self.held_clip(0, 0x1F);
                self.work.neck.flags |= 1;
            }
            1 => {
                self.null_pos_set(0x800);
                self.player.pos[1] = self.drawn_ground();
                if self.joint_move_late(0x80) {
                    self.work.routine[1] = 2;
                }
            }
            _ => {}
        }
    }

    /// `Esp_call`'s blood from a body part, on a turned offset.
    fn held_blood(&mut self, size: u16, part: usize, point: [i32; 3], rnd: u8) {
        let back = u16::from(self.work.routine[1] & 1);
        let dir = (u16::from(rnd).wrapping_add(back * 0x400) * 2)
            .wrapping_sub(0x100)
            .wrapping_add(self.player.angle);
        self.part_effect(0, 0, size, dir as i16, part, point);
    }

    /// `Esp_call` on a part's `Workm` as the last draw left it
    /// ([`Mover::drawn_part`]) and a vector on it: the effect keeps the part,
    /// and follows it if its blocks say so.
    fn part_effect(
        &mut self,
        kind: u8,
        row: u8,
        size: u16,
        dir: i16,
        part: usize,
        point: [i32; 3],
    ) {
        let point = point.map(|axis| axis as i16);
        let call = match self.drawn_part(part) {
            Some(matrix) => EffectCall {
                kind,
                row,
                size,
                dir,
                at: crate::esp2::apply_matrix(&matrix, point),
                motion: None,
                on: Some((part as u8, matrix, point)),
                turn: None,
                generation: None,
            },
            None => EffectCall {
                kind,
                row,
                size,
                dir,
                at: self.player.pos.map(|axis| axis as i16),
                motion: None,
                on: None,
                turn: None,
                generation: None,
            },
        };
        self.work.effects.push(call);
    }

    /// The held states' first tick: the clip, facing the enemy, and the turn
    /// that the clip's movement takes if it comes from behind.
    fn held_start(&mut self, held: &Held<'_>, clip: u8) {
        self.work.routine[2] = 1;
        self.work.timers[0] = 0x800;
        self.work.bank = Bank::Held;
        self.work.move_no = clip;
        self.work.move_cnt = 0;
        self.work.hokan = 0xF;
        let [x, _, z] = held.holder;
        let target = direction_ck(self.player.pos[0], self.player.pos[2], x, z);
        self.player.angle = goto(self.player.angle, target, 0x800);
        if self.work.routine[1] & 1 != 0 {
            self.player.angle = self.player.angle.wrapping_add(0x800);
            self.work.timers[0] = 0;
        }
    }

    fn held_clip(&mut self, clip: u8, hokan: u8) {
        self.work.move_no = clip;
        self.work.move_cnt = 0;
        self.work.hokan = hokan;
    }

    /// The stain a kill leaves on part 8. Nothing draws it, but its words lie
    /// at the part's `+0x98`, which on the head is its turn (yaw, then pitch).
    fn mark_head(&mut self, size: i16) {
        self.work.neck.turn = [size, 0];
    }

    fn held_null_pos(&mut self) {
        let turn = self.work.timers[0];
        self.null_pos_set(turn);
    }

    /// The hold ending: `Be_flg`'s bits on the enemy go with the caller's
    /// [`released`].
    fn held_end(&mut self, held: &mut Held<'_>) {
        self.work.routine = [MODE_MOVE, 0, 0, 0];
        self.work.damage_cnt &= 0x7F;
        self.work.neck.flags &= 0xED;
        self.work.be_flg &= !0x1004;
        self.work.bank = Bank::Weapon;
        held.released = true;
    }

    /// `em_die_table[0x30]`'s `Routine_1` 0 (`0x48f7d0`): killed by G1's
    /// charge, on its clip 7, with blood at the player's chest (part 8) at
    /// once and, below frame 10, at parts 0 and 8 on each frame, a `Rnd` for
    /// the row of each. (The `Be_flg` 0x80 its frame 5 gives those two parts
    /// draws nothing; the words written beside it on part 8 are
    /// [`Self::mark_head`]'s.) Its `Routine_1` 2 and 3, which the charge
    /// doesn't start, aren't ported.
    fn em30_killed(&mut self, held: &mut Held<'_>) {
        const LATE: u16 = 0x400;
        if self.work.routine[1] != 0 {
            return;
        }
        match self.work.routine[2] {
            0 => {
                self.work.bank = Bank::Held;
                self.work.move_no = 7;
                self.work.move_cnt = 0;
                self.work.hokan = DAMAGE_BLEND;
                self.work.routine[2] = 1;
                self.work.neck.flags = 1;
                self.work.damage_cnt |= DAMAGE_LOCK;
                *held.life = -1;
                self.part_effect(0, 2, 0x1000, self.player.angle as i16, 8, [0; 3]);
                self.snd_se_on(0x402_0001);
            }
            1 => {}
            _ => return,
        }
        if self.work.move_cnt == 0x17 {
            self.snd_se_on(0x403_0001);
        }
        if self.work.move_cnt < 10 {
            for part in [0, 8] {
                let row = held.rnd.draw() & 1;
                self.part_effect(0, row, 0x1000, self.player.angle as i16, part, [0; 3]);
            }
        }
        if self.work.move_cnt == 5 {
            self.mark_head(0x40);
        }
        self.work.bank = Bank::Held;
        if self.joint_move_late(LATE) {
            self.work.be_flg |= 2;
            self.work.routine[2] = 2;
        }
    }

    /// `FUN_0047cf90`, `em_damage_table[0x29]`: cockroaches on the player.
    /// `Pl_Em_damage` hands it the player's `pSub1` bank, which a roach's
    /// landing set to its own model's second bank; a player whose `Id` is
    /// 0xF plays clip 0xF of the room's bank instead. Each first tick goes on
    /// into the next one's `Joint_move`; the roaches end it themselves.
    fn em29_held(&mut self) {
        const LATE: u16 = 0x400;
        const ROOM_CLIP: u8 = 0xF;
        if self.tick.id == ROOM_CLIP {
            match self.work.routine[2] {
                0 => {
                    self.work.bank = Bank::Room;
                    self.held_clip(ROOM_CLIP, 0);
                    self.snd_se_on(0x400_0001);
                    self.work.routine[2] = 1;
                }
                1 => {}
                _ => return,
            }
            self.joint_move_late(LATE);
            return;
        }
        self.work.bank = Bank::Held;
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.held_clip(0, 0);
                    self.snd_se_on(0x400_0001);
                    self.work.routine[2] = 1;
                }
                if self.joint_move_late(LATE) {
                    self.held_clip(1, 0);
                    self.work.routine[2] += 1;
                }
            }
            2 => {
                self.joint_move_late(LATE);
            }
            _ => {}
        }
    }

    /// `Em36_pldie00` (`0x4a7140`): killed by G5's body, which
    /// `em_die_table[0x36]` (`Pldie_Em136`, `0x4a7120`) runs for `Routine_1`
    /// 0, the one the body sends. On clip 0 of the body's second bank at
    /// 0x200 the player goes half the way to the base each tick, turning to
    /// `Timer1` (the body's facing turned half round) by 0x100, to the
    /// clip's frame 8, with a sound at the start and one there; from there
    /// the clip places them from the base (`Null_pos_set` turned half
    /// round) until it ends, and they are left as it leaves them.
    /// `em_damage_table[0x36]` (`Pldamage_Em136`, `0x4a7100`) has the same
    /// routine for a `Routine_1` of 1 and none for 0; nothing sends the
    /// player there.
    fn em36_killed(&mut self) {
        if self.work.routine[0] != MODE_HELD_DIE || self.work.routine[1] != 0 {
            return;
        }
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.work.bank = Bank::Held;
                    self.held_clip(0, 7);
                    self.work.routine[2] = 1;
                    self.work.neck.flags = 1;
                    self.work.damage_cnt |= DAMAGE_LOCK;
                    self.snd_se_on(0x401_0001);
                }
                let [base_x, _, base_z] = self.work.base.map(i32::from);
                let pos = &mut self.player.pos;
                pos[0] += (base_x - pos[0]) >> 1;
                pos[2] += (base_z - pos[2]) >> 1;
                let to = self.work.timers[1];
                self.player.angle = goto(self.player.angle, to, 0x100);
                self.work.bank = Bank::Held;
                self.joint_move_late(0x200);
                if self.work.move_cnt == 8 {
                    self.work.routine[2] = 2;
                    self.player.angle = to;
                    self.snd_se_on(0x401_0001);
                }
            }
            2 => {
                self.work.bank = Bank::Held;
                self.null_pos_set(0x800);
                if self.joint_move_late(0x200) {
                    self.work.routine[2] = 3;
                }
            }
            _ => {}
        }
    }

    /// `Pldamage_Em37` (`0x4ab9a0`), `em_damage_table[0x37]`: struck by one
    /// of G5's tentacles, by `Routine_1`. 0 and 1 (a strike or a lash at a
    /// player who faces the tentacle's way, so from behind, or at one who
    /// doesn't) stagger the player on their own clip 3 or 4, knocked 800
    /// towards the body (`enemy_work[0]`) and half as far each tick after.
    /// 2 is a strike from far off, which throws them
    /// ([`Self::em37_thrown`]); 3 and 4 are the stab
    /// ([`Self::em37_stabbed`]). The original jumps through five entries
    /// (`0x52b4a4`) with no test of `Routine_1`, and nothing sends a sixth:
    /// here one staggers. `em_die_table[0x37]` (`Pldie_Em37`, `0x4ac160`)
    /// jumps through a table nothing fills (`0x689778`), and nothing of
    /// G5's sends the player there.
    fn em37_held(&mut self, held: &mut Held<'_>) {
        match self.work.routine[1] {
            2 => return self.em37_thrown(),
            3 | 4 => return self.em37_stabbed(held),
            _ => {}
        }
        match self.work.routine[2] {
            0 => {
                let side = self.work.routine[1] & 1;
                self.work.routine[2] = 1;
                self.work.bank = Bank::Pld;
                self.held_clip(3 + side, 3);
                self.work.damage_cnt |= DAMAGE_LOCK;
                self.snd_se_on(0x400_0001 | (u32::from(side) + 1) << 16);
                self.work.neck.flags |= 0x12;
                self.em37_knocked(held, 800);
            }
            1 => {}
            2 => {
                self.work.routine = [MODE_MOVE, 0, 0, 0];
                self.work.damage_cnt = 0;
                self.work.neck.flags &= 0xED;
                self.work.bank = Bank::Weapon;
                return;
            }
            _ => return,
        }
        self.work.bank = Bank::Pld;
        let ended = self.joint_move_late(0x200);
        self.work.routine[2] += u8::from(ended);
        self.em37_slide();
    }

    /// The speed a tentacle's blow gives: `speed` towards G5's body
    /// (`Direction_ck` to `enemy_work[0]`, turned by `RotMatrix` and
    /// `ApplyMatrixSV` into `Spd_x`, `Spd_y` and `Spd_z`).
    fn em37_knocked(&mut self, held: &Held<'_>, speed: i32) {
        let [x, _, z] = held.work0;
        let to = direction_ck(self.player.pos[0], self.player.pos[2], x, z);
        let (dx, dz) = rotate(to, speed, 0);
        self.work.spd = [dx as i16, 0, dz as i16];
    }

    /// A tick of that speed, in the room's own x and z, and half of it left.
    fn em37_slide(&mut self) {
        self.player.pos[0] += i32::from(self.work.spd[0]);
        self.player.pos[2] += i32::from(self.work.spd[2]);
        self.work.spd[0] >>= 1;
        self.work.spd[2] >>= 1;
    }

    /// `Pldamage_Em37`'s `Routine_1` 2: thrown by a strike from more than
    /// 6000 off, facing the way the strike turned them. On clip 2 of the
    /// tentacle's second bank from its frame 6, out of the pushes, they fly
    /// back at 800 a tick (`Add_speedXZ` turned half round) and 100 along
    /// -x, for five ticks at least and until a wall stops them
    /// (`Sca_info`'s 1); then clips 0 and 1 against it, and their own clip
    /// 6 played backwards stands them up. Every tick but the landing's
    /// adds the speed, which the landing zeroes.
    fn em37_thrown(&mut self) {
        const LATE: u16 = 0x400;
        let two = self.work.routine[2];
        if two == 0 {
            self.work.bank = Bank::Held;
            self.held_clip(2, 3);
            self.work.move_cnt = 6;
            self.work.routine[2] = 1;
            self.work.spd[0] = 800;
            self.work.spd[2] = 0;
            self.work.damage_cnt |= DAMAGE_LOCK;
            self.work.neck.flags = 1;
            self.work.be_flg |= 2;
            self.snd_se_on(0x401_0001);
            self.work.timers[2] = 5;
        }
        match two {
            0..=2 => {
                if two < 2 {
                    self.work.bank = Bank::Held;
                    let ended = self.joint_move_late(LATE);
                    self.work.routine[2] += u8::from(ended);
                }
                self.player.pos[0] -= 100;
                if self.work.timers[2] != 0 {
                    self.work.timers[2] -= 1;
                }
                if self.work.sca_hit && self.work.timers[2] == 0 {
                    self.work.routine[2] = 3;
                    self.work.bank = Bank::Held;
                    self.held_clip(0, 3);
                    self.work.spd[0] = 0;
                    self.snd_se_on(0x402_0001);
                    self.snd_se_on(0x229_0001);
                }
            }
            3 => {
                self.work.bank = Bank::Held;
                if self.joint_move_late(LATE) {
                    self.held_clip(1, 3);
                    self.work.routine[2] = 4;
                }
            }
            4 => {
                self.work.bank = Bank::Held;
                if self.joint_move_late(LATE) {
                    self.held_clip(6, 7);
                    self.work.routine[2] = 5;
                    self.em37_let_go();
                }
            }
            5 => {
                self.work.bank = Bank::Pld;
                if self.joint_move_late_reversed(0x200, true) {
                    self.work.routine = [MODE_MOVE, 0, 0, 0];
                    self.work.bank = Bank::Weapon;
                }
            }
            _ => {}
        }
        self.add_speed_xz_at(0x800);
    }

    /// The end of a throw or a stab, before the player stands up: in the
    /// pushes again, the next blow let in, the neck free and `fg_status`'s
    /// `0x40` dropped.
    fn em37_let_go(&mut self) {
        self.work.be_flg &= !2;
        self.work.damage_cnt &= 0x7F;
        self.work.neck.flags = 0;
        self.work.holds_game = false;
    }

    /// `Pldamage_Em37`'s `Routine_1` 3 and 4: stabbed while no blow held
    /// them (clip 4 of the tentacle's second bank from its frame 7) or
    /// while one did (clip 5). Knocked 600 towards the body and half as far
    /// each tick after while that clip plays, with a footfall on frames 3
    /// and 11 of the second; then clip 3 for sixteen ticks, clip 1, and
    /// their own clip 6 played backwards.
    fn em37_stabbed(&mut self, held: &mut Held<'_>) {
        let again = self.work.routine[1] == 4;
        let two = self.work.routine[2];
        if two == 0 {
            self.work.bank = Bank::Held;
            if again {
                self.held_clip(5, 7);
            } else {
                self.held_clip(4, 7);
                self.work.move_cnt = 7;
            }
            self.work.routine[2] = 1;
            self.work.damage_cnt |= DAMAGE_LOCK;
            self.snd_se_on(0x402_0001);
            self.work.neck.flags |= 0x12;
            self.em37_knocked(held, 600);
        }
        match two {
            0 | 1 => {
                self.work.bank = Bank::Held;
                if self.joint_move_late(0x100) {
                    self.held_clip(3, 3);
                    self.work.routine[2] = 2;
                    self.work.timers[0] = 0xF;
                }
                self.em37_slide();
                if again && matches!(self.work.move_cnt, 3 | 0xB) {
                    self.foot_down(2, true);
                }
            }
            2 => {
                self.work.bank = Bank::Held;
                self.joint_move_late(0x400);
                let left = self.work.timers[0];
                self.work.timers[0] = left.wrapping_sub(1);
                if left == 0 {
                    self.held_clip(1, 3);
                    self.work.routine[2] = 3;
                }
            }
            3 => {
                self.work.bank = Bank::Held;
                if self.joint_move_late(0x400) {
                    self.held_clip(6, 7);
                    self.work.routine[2] = 4;
                    self.em37_let_go();
                }
            }
            4 => {
                self.work.bank = Bank::Pld;
                if self.joint_move_late_reversed(0x200, true) {
                    self.work.routine = [MODE_MOVE, 0, 0, 0];
                    self.work.bank = Bank::Weapon;
                }
            }
            _ => {}
        }
    }

    /// `FUN_004afac0`, the moth's `em_damage_table[0x3a]` (its init sets it,
    /// at `0x9886e0`): in its grip on its clips, by `Routine_1`. 0 and 1 play
    /// clip 1 into clip 2, which 2 holds while the moth squeezes, now and
    /// then raising scales at part 8, 9 or 12; the moth's 3 plays clip 3 to the
    /// player's own move. The moth's `Routine_2` 1 plays the grip's sound.
    fn em3a_held(&mut self, held: &mut Held<'_>) {
        const LATE: u16 = 0x100;
        const PARTS: [usize; 4] = [8, 9, 8, 12];
        match self.work.routine[1] {
            0 | 1 => {
                if self.work.routine[1] == 0 {
                    self.work.routine[1] = 1;
                    self.work.bank = Bank::Held;
                    self.held_clip(1, 0xF);
                    // The head follows the clips (`Neck_flg`'s 1).
                    self.work.neck.flags |= 1;
                }
                if self.joint_move_late(LATE) {
                    self.work.routine[1] = 2;
                    self.held_clip(2, 0xF);
                }
            }
            2 => {
                self.joint_move_late(LATE);
                if held.rnd.draw() & 7 == 0 {
                    let part = PARTS[usize::from(held.rnd.draw() & 3)];
                    // `FUN_004b0080`'s row 2 at the part as last drawn. It
                    // aims by the work's `+0x218`: a moth's own target, but
                    // past the player's work that's `poison_status`. So the
                    // way is from the player's place to the player's (0x400),
                    // or, poisoned, to `splayer_work`'s.
                    let [x, _, z] = self.player.pos;
                    let to = if self.work.poisoned {
                        held.splayer
                    } else {
                        [x, z]
                    };
                    let dir = direction_ck(x, z, to[0], to[1]) as i16;
                    if let Some(drawn) = self.drawn_part(part) {
                        self.work.effects.push(EffectCall {
                            kind: 0,
                            row: 1,
                            size: 0x1800,
                            dir,
                            at: drawn.t.map(|axis| axis as i16),
                            motion: None,
                            on: None,
                            turn: None,
                            generation: None,
                        });
                    }
                }
            }
            3 | 4 => {
                if self.work.routine[1] == 3 {
                    self.work.routine[1] = 4;
                    self.held_clip(3, 0xF);
                }
                if self.joint_move_late(LATE) {
                    self.work.bank = Bank::Weapon;
                    self.work.neck.flags &= !1;
                    self.work.damage_cnt &= 0x7F;
                    self.work.be_flg &= !0x42;
                    self.work.routine = [MODE_MOVE, 0, 0, 0];
                }
            }
            _ => {}
        }
        if self.work.routine[2] != 0 {
            self.work.routine[2] = 0;
            self.snd_se_on(0x402_0001);
        }
    }

    /// `FUN_004960d0`, `em_damage_table[0x31]`'s `Routine_1` 0: in G2's hand
    /// on its clip 0, turning to it, while G2's grab carries the player.
    /// Its `Routine_1` 2 to 4, the kill, aren't ported.
    fn em31_held(&mut self, held: &mut Held<'_>) {
        if matches!(self.work.routine[1], 2..=4) {
            return;
        }
        match self.work.routine[2] {
            0 => {
                self.work.bank = Bank::Held;
                self.held_clip(0, 3);
                self.work.routine[2] = 1;
                self.work.neck.flags = 1;
                self.snd_se_on(0x400_0001);
            }
            1 => {}
            _ => return,
        }
        self.work.bank = Bank::Held;
        self.work.move_cnt = 0;
        self.joint_move_late(0x400);
        let [x, _, z] = held.holder;
        let target = direction_ck(self.player.pos[0], self.player.pos[2], x, z);
        self.player.angle = goto(self.player.angle, target, 0x100);
    }

    /// `0x49a790`, `em_damage_table[0x33]`'s `Routine_1` 0 and 1: knocked
    /// back by G3's swipe on the player's own clip 3 or 4 (`+0x108` and
    /// `+0x17c`, the model's bank, not G3's), sliding at 600 and slowing by
    /// 90 a tick, toward `0x800` for `Routine_1` 0 and 0 for 1 (`Add_speedXZ`
    /// adds the turn to `Cdir_y`, so `Timer0` is the heading). `Routine_1`
    /// 2 and 3 are [`Self::em33_gripped`].
    fn em33_held(&mut self, held: &mut Held<'_>) {
        let side = self.work.routine[1];
        if side > 1 {
            self.em33_gripped(held);
            return;
        }
        match self.work.routine[2] {
            0 => {
                self.work.neck.flags |= 1;
                self.work.spd[1] = 0;
                self.work.spd[2] = 0;
                self.work.routine[2] = 1;
                self.work.bank = Bank::Pld;
                self.held_clip(3 + side, 0xF);
                self.work.timers[0] = if side == 0 { 0x800 } else { 0 };
                self.work.spd[0] = 600;
                self.snd_se_on(0x400_0001 | (u32::from(side & 1) + 1) << 16);
            }
            1 => {}
            _ => return,
        }
        self.work.bank = Bank::Pld;
        if self.joint_move_late(0x100) {
            self.work.neck.flags &= !1;
            self.work.damage_cnt &= 0x7F;
            self.work.routine = [MODE_MOVE, 0, 0, 0];
            self.work.bank = Bank::Weapon;
        }
        let (dx, dz) = rotate(self.work.timers[0], i32::from(self.work.spd[0]), 0);
        self.player.pos[0] += dx;
        self.player.pos[2] += dz;
        self.work.spd[0] = (self.work.spd[0] - 0x5A).max(0);
    }

    /// `0x49a890`, `em_damage_table[0x33]`'s `Routine_1` 2 and 3: struck by
    /// G3's second swipes, on the player's own clip 3 or 4, held where G3's
    /// frame grips them (the part `BYTE_0052a817` names, as it was drawn).
    fn em33_gripped(&mut self, held: &mut Held<'_>) {
        match self.work.routine[2] {
            0 => {
                self.work.routine[2] = 1;
                self.work.neck.flags |= 1;
                self.work.bank = Bank::Pld;
                self.held_clip(self.work.routine[1] + 1, 0xF);
                self.joint_move_late(0x100);
                let side = u32::from(self.work.timers[0].wrapping_add(1));
                self.snd_se_on(0x400_0001 | side << 16);
            }
            1 => {
                self.work.bank = Bank::Pld;
                if self.joint_move_late(0x100) {
                    self.work.neck.flags &= !1;
                    self.work.damage_cnt &= 0x7F;
                    self.work.routine = [MODE_MOVE, 0, 0, 0];
                    self.work.bank = Bank::Weapon;
                    return;
                }
            }
            _ => return,
        }
        if let Some([x, z]) = held.holder_grip {
            self.player.pos[0] = x;
            self.player.pos[2] = z;
        }
    }

    /// `FUN_0049a980`, `em_die_table[0x33]`: killed in G3's grip, on its
    /// clip 6 from its own frame less one, from `Null_pos_set` turned half
    /// round, with a life of -1. On each of the clip's frames with `0x10000`
    /// (0x78 to 0x86) the neck bleeds, and the first takes the head off, with
    /// Claire's ponytail. The stains (`Be_flg`'s `0x80` on parts 0, 9 and
    /// 13) draw nothing, as `MarniOut` is empty.
    fn em33_killed(&mut self, held: &mut Held<'_>) {
        if self.work.routine[1] == 0 {
            self.work.routine[1] = 1;
            self.work.neck.flags |= 1;
            *held.life = -1;
            held.die = true;
            self.work.bank = Bank::Held;
            let (cnt, carry) = held.holder_move_cnt.overflowing_add(0xFF);
            self.work.move_no = 6;
            self.work.move_cnt = cnt;
            self.work.hokan = 0xE + u8::from(carry);
        }
        if self.work.routine[1] == 1 {
            self.work.bank = Bank::Held;
            self.null_pos_set(0x800);
            let ended = self.joint_move_late(0x100);
            self.work.routine[1] += u8::from(ended);
        }
        if self.work.now_seq & FRAME_BITTEN == 0 {
            return;
        }
        // `FUN_0049add0`, whose `Direction_ck` is from the player to the
        // player: `0x400`, for no distance at all.
        if let Some(head) = self.drawn_part(NECK_JOINT) {
            self.work.effects.push(EffectCall {
                kind: 0,
                row: 1,
                size: 0x1800,
                dir: 0x400,
                at: head.t.map(|axis| axis as i16),
                motion: None,
                on: None,
                turn: None,
                generation: None,
            });
        }
        self.work.hidden_parts |= 1 << NECK_JOINT;
        if self.tick.id & 1 != 0 {
            self.work.hidden_parts |= 0xF << crate::hair2::FIRST_PART;
        }
    }

    /// `FUN_004a2860`, `em_damage_table[0x34]`: in the jaws of G4's second
    /// form. On clip 1 of G4's second bank the player closes half the way to
    /// the base G4's bite set each tick, turning to `Timer1` (G4's back), up
    /// to frame 8; then the clip from `Null_pos_set` turned half round to its
    /// end. Clip 2 throws them clear behind them at half as much again as its
    /// speed, with blood from part 0 for its first ten frames (five `Rnd`s),
    /// and their own clip 6 played backwards stands them up.
    fn em34_held(&mut self, held: &mut Held<'_>) {
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.work.bank = Bank::Held;
                    self.held_clip(1, 7);
                    self.work.routine[2] = 1;
                    self.work.neck.flags = 1;
                    self.work.damage_cnt |= DAMAGE_LOCK;
                }
                let [base_x, _, base_z] = self.work.base.map(i32::from);
                let pos = &mut self.player.pos;
                pos[0] += (base_x - pos[0]) >> 1;
                pos[2] += (base_z - pos[2]) >> 1;
                let to = self.work.timers[1];
                self.player.angle = goto(self.player.angle, to, 0x100);
                self.work.bank = Bank::Held;
                self.joint_move_late(0x200);
                if self.work.move_cnt == 8 {
                    self.work.routine[2] = 2;
                    self.player.angle = to;
                    self.snd_se_on(0x401_0001);
                }
            }
            2 => {
                self.work.bank = Bank::Held;
                self.null_pos_set(0x800);
                if self.joint_move_late(0x200) {
                    self.work.routine[2] = 3;
                }
            }
            3 | 4 => {
                if self.work.routine[2] == 3 {
                    self.player.angle = self.player.angle.wrapping_add(300);
                    self.work.bank = Bank::Held;
                    self.held_clip(2, 0);
                    self.work.routine[2] = 4;
                    self.work.be_flg &= !BE_NO_SCA;
                }
                if self.work.move_cnt < 10 {
                    let point: [i32; 3] =
                        std::array::from_fn(|_| 0x100 - i32::from(held.rnd.draw()) * 2);
                    let size = u16::from(held.rnd.draw()) * 2 + 0x830;
                    let row = held.rnd.draw() & 1;
                    let dir = self.player.angle as i16;
                    self.part_effect(0, row, size, dir, 0, point);
                }
                self.work.bank = Bank::Held;
                self.spd_get();
                self.work.spd[0] = (self.work.spd[0] >> 1).wrapping_add(self.work.spd[0]);
                let ended = self.joint_move_late(0x400);
                self.work.routine[2] += u8::from(ended);
                self.add_speed_xz_at(0x800);
                if self.work.move_cnt == 3 {
                    self.snd_se_on(0x402_0001);
                }
                self.throw_footfall();
            }
            5 | 6 => {
                if self.work.routine[2] == 5 {
                    self.work.routine[2] = 6;
                    self.held_clip(6, 7);
                }
                self.work.bank = Bank::Pld;
                if self.joint_move_late_reversed(0x200, true) {
                    self.work.routine = [MODE_MOVE, 0, 0, 0];
                    self.work.neck.flags = 0;
                    self.work.damage_cnt &= 0x7F;
                    self.work.bank = Bank::Weapon;
                    // It drops `fg_status`'s `0x40` itself (`0x4a2b1c`).
                    self.work.holds_game = false;
                }
            }
            _ => {}
        }
    }

    /// `0x4a2b50`, `em_die_table[0x34]`'s `Routine_1` 0 and 1: killed by
    /// G4's swipe, the `Routine_1` being the arm that struck. The player
    /// falls on clip 0 of G4's second bank at 0x200, moving by the clip.
    /// Arm 0 takes the head: part 8 isn't drawn any more, and what bleeds
    /// off it does so 600 and 300 off G4's part 0x12. The first tick has
    /// a gush and two sprays where the arm struck, and three more down the
    /// body for arm 1; then each odd frame up to 0x3b bleeds, at part 8 and part 0 for
    /// arm 0 and at part 1 for arm 1. At the clip's end `Routine_2` 2 leaves
    /// them lying. The stains (`Be_flg`'s `0x80`) draw nothing, as
    /// `MarniOut` is empty.
    fn em34_killed(&mut self, held: &mut Held<'_>) {
        let arm = self.work.routine[1];
        if arm == 2 {
            self.em34_bitten(held);
            return;
        }
        if arm > 1 {
            return;
        }
        match self.work.routine[2] {
            0 => {
                self.work.bank = Bank::Held;
                self.held_clip(0, 7);
                self.work.routine[2] = 1;
                self.work.damage_cnt |= DAMAGE_LOCK;
                self.work.neck.flags = 1;
                self.em34_struck(arm, held.holder_slot);
            }
            1 => {}
            _ => return,
        }
        let count = self.work.move_cnt;
        if count <= 0x3B && count & 1 != 0 {
            let dir = self.player.angle as i16;
            let mut bleed = |by: u16, size: u16, dir: i16, part: usize, point: [i32; 3]| {
                let size = u16::from(held.rnd.draw()) * by + size;
                let row = held.rnd.draw() & 1;
                self.part_effect(0, row, size, dir, part, point);
            };
            if arm == 0 {
                bleed(4, 0x7D0, 0, NECK_JOINT, [0; 3]);
                bleed(8, 0x7D0, dir, 0, [0, -600, 0]);
            } else {
                bleed(8, 0xFA0, dir, 1, [0; 3]);
            }
        }
        self.work.bank = Bank::Held;
        self.spd_get();
        if self.joint_move_late(0x200) {
            self.work.routine[2] = 2;
        }
        self.add_speed_xz();
    }

    /// The kill's first tick: a gush (row 0) and two sprays (row 2), the way
    /// the player faces and back, where the arm has struck. Arm 0 strikes at
    /// the neck, and the head goes with the claw of `holder`; arm 1 strikes
    /// the chest, and parts 8, 9 and 12 gush too.
    fn em34_struck(&mut self, arm: u8, holder: Option<u8>) {
        let front = self.player.angle as i16;
        let back = front.wrapping_add(0x800);
        let neck = self.relative(NECK_JOINT).unwrap_or_default();
        let (part, gush, spray) = match arm {
            0 => (0, neck.map(i32::from), neck.map(i32::from)),
            _ => (1, [0, -300, 0], [0; 3]),
        };
        self.part_effect(0, 0, 0x1F40, front, part, gush);
        self.part_effect(0, 2, 0x1F40, front, part, spray);
        self.part_effect(0, 2, 0x1F40, back, part, spray);
        if arm != 0 {
            for part in [NECK_JOINT, 9, 12] {
                self.part_effect(0, 0, 0x1F40, front, part, [0; 3]);
            }
            return;
        }
        self.work.unseen_parts |= 1 << NECK_JOINT;
        self.work.hung = holder.map(|on_slot| crate::zombie2::Hung {
            part: NECK_JOINT as u8,
            on_slot,
            on_part: 0x12,
            at: [0, 600, 300],
            in_play: true,
        });
    }

    /// `0x4a2ec0`, `em_die_table[0x34]`'s `Routine_1` 2: killed in the jaws
    /// of G4's second form. It starts as the bite's hold does (clip 1 of
    /// G4's second bank, half the way to the base each tick, turning to
    /// `Timer1`, to frame 8), with `Be_flg`'s 2 and a first sound; the clip
    /// then plays out from `Null_pos_set` turned half round (sound
    /// `0x4000001` at its frame 0x1e, where the stains on seven parts aren't
    /// drawn, but part 8's is [`Self::mark_head`]'s). Clip 2 throws them clear
    /// at its own speed, with the hold's blood on its first ten frames (five
    /// `Rnd`s), to its frame 0x23, and their own clip 2 from its frame 0x55
    /// leaves them lying.
    fn em34_bitten(&mut self, held: &mut Held<'_>) {
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.work.bank = Bank::Held;
                    self.held_clip(1, 7);
                    self.work.routine[2] = 1;
                    self.work.neck.flags = 1;
                    self.work.damage_cnt |= DAMAGE_LOCK;
                    self.snd_se_on(0x401_0001);
                    self.work.be_flg |= 2;
                }
                let [base_x, _, base_z] = self.work.base.map(i32::from);
                let pos = &mut self.player.pos;
                pos[0] += (base_x - pos[0]) >> 1;
                pos[2] += (base_z - pos[2]) >> 1;
                let to = self.work.timers[1];
                self.player.angle = goto(self.player.angle, to, 0x100);
                self.work.bank = Bank::Held;
                self.joint_move_late(0x200);
                if self.work.move_cnt == 8 {
                    self.work.routine[2] = 2;
                    self.player.angle = to;
                    self.snd_se_on(0x401_0001);
                }
            }
            2 => {
                self.work.bank = Bank::Held;
                self.null_pos_set(0x800);
                if self.joint_move_late(0x200) {
                    self.work.routine[2] = 3;
                }
                if self.work.move_cnt == 0x1E {
                    self.snd_se_on(0x400_0001);
                    self.mark_head(0x30);
                }
            }
            3 | 4 => {
                if self.work.routine[2] == 3 {
                    self.player.angle = self.player.angle.wrapping_add(100);
                    self.work.bank = Bank::Held;
                    self.held_clip(2, 0);
                    self.work.routine[2] = 4;
                    self.work.be_flg &= !BE_NO_SCA;
                }
                if self.work.move_cnt < 10 {
                    let point: [i32; 3] =
                        std::array::from_fn(|_| 0x100 - i32::from(held.rnd.draw()) * 2);
                    let size = u16::from(held.rnd.draw()) * 2 + 0x830;
                    let row = held.rnd.draw() & 1;
                    let dir = self.player.angle as i16;
                    self.part_effect(0, row, size, dir, 0, point);
                }
                if self.work.move_cnt == 3 {
                    self.snd_se_on(0x402_0001);
                }
                self.throw_footfall();
                self.work.bank = Bank::Held;
                self.spd_get();
                self.joint_move_late(0x400);
                self.add_speed_xz_at(0x800);
                if self.work.move_cnt == 0x23 {
                    self.work.routine[2] = 5;
                    self.work.move_no = 2;
                    self.work.move_cnt = 0x55;
                    self.work.hokan = 0xF;
                }
            }
            5 => {
                self.work.bank = Bank::Pld;
                let ended = self.joint_move_late_reversed(0x100, false);
                self.work.routine[2] += u8::from(ended);
            }
            _ => {}
        }
    }

    /// `FUN_00496180`, `em_die_table[0x31]`'s `Routine_1` 0: killed in G2's
    /// claws, on its clip 0 from `Null_pos_set` turned half round, then 30
    /// ticks' wait. The player bleeds at the waist (part 0) on each fourth
    /// frame from frame 8, and twice more as their feet hit the floor, on
    /// frames 0x59 and 0x62, each a footfall. (The `Be_flg` 0x80 its frame 10
    /// gives parts 0 and 8 draws nothing; the words written beside it on part 8
    /// are [`Self::mark_head`]'s.)
    fn em31_killed(&mut self, held: &mut Held<'_>) {
        if self.work.routine[1] != 0 {
            return;
        }
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    self.work.bank = Bank::Held;
                    self.held_clip(0, 7);
                    self.work.damage_cnt |= DAMAGE_LOCK;
                    self.work.neck.flags = 1;
                    self.work.routine[2] = 1;
                }
                if self.work.move_cnt == 10 {
                    self.snd_se_on(0x403_0001);
                    self.mark_head(0x30);
                }
                self.work.bank = Bank::Held;
                self.null_pos_set(0x800);
                let ended = self.joint_move_late(0x200);
                self.work.routine[2] += u8::from(ended);
                let count = self.work.move_cnt;
                let mut rnd = || i32::from(held.rnd.draw());
                if count > 6 && count & 3 == 0 {
                    let (y, z) = (0x148 - rnd(), 0x100 - rnd() * 2);
                    let size = (rnd() * 4 + 0x1000) as u16;
                    let dir = self.player.angle as i16;
                    self.part_effect(0, 0, size, dir, 0, [0xC8, y, z]);
                }
                if count == 0x59 || count == 0x62 {
                    self.foot_down(2, true);
                    for row in [0, 1] {
                        let at = [0x80 - rnd(), 0x148 - rnd(), 0x80 - rnd()];
                        let dir = (rnd() << 4) as i16;
                        let size = (rnd() * 4 + 0x1000) as u16;
                        self.part_effect(0, row, size, dir, 0, at);
                    }
                }
            }
            2 | 3 => {
                if self.work.routine[2] == 2 {
                    self.work.timers[0] = 0x1E;
                    self.work.routine[2] = 3;
                }
                let was = self.work.timers[0];
                self.work.timers[0] = was.wrapping_sub(1);
                if was == 0 {
                    self.work.routine[2] = 4;
                }
            }
            _ => {}
        }
    }

    /// `FUN_0045a880`: held from the front or the back, standing.
    fn held_standing(&mut self, held: &mut Held<'_>) {
        const CLIPS: [u8; 2] = [0, 3];
        // `FUN_0045a880`'s `awStack_c`: from the front, then from behind.
        const POINTS: [[i32; 3]; 2] = [[0, 200, 100], [-100, 100, -200]];
        let back = usize::from(self.work.routine[1] & 1);
        let clip = CLIPS[back];
        if self.work.routine[2] == 0 {
            self.held_start(held, clip);
            self.work.timers[2] = 0;
            let rnd = held.rnd.draw();
            self.snd_se_on(u32::from(rnd & 1) << 17 | 0x400_0001);
            self.work.timers[1] = 0;
            self.work.neck.flags |= 0x12;
        }
        match self.work.routine[2] {
            1 => {
                self.held_null_pos();
                let ended = self.joint_move_late(0x100);
                self.work.routine[2] += u8::from(ended);
            }
            2 | 3 => {
                if self.work.routine[2] == 2 {
                    self.work.routine[2] = 3;
                    self.held_clip(clip + 1, 0);
                }
                if self.work.move_cnt == 0xF {
                    let rnd = held.rnd.draw();
                    self.held_blood(0x17D0, 8, POINTS[back], rnd);
                    self.work.timers[2] = 0;
                }
                self.held_null_pos();
                self.joint_move_late(0x100);
            }
            4 | 5 => {
                if self.work.routine[2] == 4 {
                    self.work.routine[2] = 5;
                    self.held_clip(clip + 2, 7);
                    if self.work.timers[2] != 0 {
                        let rnd = held.rnd.draw();
                        self.held_blood(0x17D0, 8, POINTS[back], rnd);
                    }
                }
                self.held_null_pos();
                let ended = self.joint_move_late(0x200);
                self.work.routine[2] += u8::from(ended);
                if (9..0xE).contains(&self.work.move_cnt) {
                    held.knocks |= shove_knocks(self.work.at_em_flg, self.work.timers[1]);
                    self.work.timers[1] |= self.work.at_em_flg;
                }
            }
            6 => self.held_end(held),
            _ => {}
        }
    }

    /// `FUN_0045aca0`: a crawling zombie has hold of the player's legs.
    fn held_low(&mut self, held: &mut Held<'_>) {
        const CLIPS: [u8; 2] = [6, 10];
        const POINTS: [[i32; 3]; 2] = [[-400, -100, 0], [200, -100, 0]];
        let back = usize::from(self.work.routine[1] & 1);
        let clip = CLIPS[back];
        self.work.be_flg |= 4;
        if self.work.routine[2] == 0 {
            self.held_start(held, clip);
            self.snd_se_on(0x400_0001);
            self.work.neck.flags |= 0x12;
        }
        match self.work.routine[2] {
            1 => {
                self.held_null_pos();
                let ended = self.joint_move_late(0x100);
                self.work.routine[2] += u8::from(ended);
            }
            2 | 3 => {
                if self.work.routine[2] == 2 {
                    self.work.routine[2] = 3;
                    self.held_clip(clip + 1, 0);
                }
                if self.work.move_cnt == 0 {
                    let rnd = held.rnd.draw();
                    self.held_blood(0xFD0, 3, POINTS[back], rnd);
                }
                if self.work.move_cnt == 3 {
                    let rnd = held.rnd.draw();
                    self.held_blood(0x17D0, 3, POINTS[back], rnd);
                }
                self.held_null_pos();
                self.joint_move_late(0x100);
            }
            4 | 5 => {
                if self.work.routine[2] == 4 {
                    self.work.routine[2] = 5;
                    self.held_clip(clip + 2, 7);
                }
                self.held_null_pos();
                let ended = self.joint_move_late(0x200);
                self.work.routine[2] += u8::from(ended);
            }
            6 | 7 => {
                if self.work.routine[2] == 6 {
                    self.held_clip(9, 0);
                    self.work.routine[2] = 7;
                    if back != 0 {
                        self.player.angle = self.player.angle.wrapping_add(0x800);
                        self.work.timers[0] = 0x800;
                    }
                }
                self.held_null_pos();
                let ended = self.joint_move_late(0x200);
                self.work.routine[2] += u8::from(ended);
            }
            8 => self.held_end(held),
            _ => {}
        }
    }

    /// `FUN_0045b070`: the player dies in the enemy's hands, and the last
    /// blood's frames stain the head ([`Self::mark_head`]).
    fn held_dying(&mut self, held: &mut Held<'_>) {
        const CLIPS: [u8; 2] = [0xD, 0xF];
        match self.work.routine[2] {
            0 | 1 => {
                if self.work.routine[2] == 0 {
                    let back = usize::from(self.work.routine[1] & 1);
                    self.work.routine[2] = 1;
                    self.work.timers[0] = if back != 0 { 0 } else { 0x800 };
                    self.work.bank = Bank::Held;
                    self.held_clip(CLIPS[back], 0xF);
                    self.snd_se_on(0x403_0001);
                    self.work.neck.flags |= 0x13;
                }
                self.held_null_pos();
                let ended = self.joint_move_late(0x100);
                let count = self.work.move_cnt;
                self.work.routine[2] += u8::from(ended);
                if count > 0x28 && count < 99 && count & 1 == 0 {
                    let dir = u16::from(held.rnd.draw()) << 4;
                    let size = u16::from(held.rnd.draw()) * 8 + 0xBD0;
                    self.held_part_blood(size, dir);
                }
                if count > 99 && count < 0x69 {
                    let dir = u16::from(held.rnd.draw()) << 4;
                    self.held_part_blood(0x17D0, dir);
                    let dir = u16::from(held.rnd.draw()) << 4;
                    self.held_part_blood(0x1BD0, dir);
                    self.mark_head(0x40);
                }
            }
            2 | 3 => {
                if self.work.routine[2] == 2 {
                    self.work.routine[2] = 3;
                    self.work.move_cnt = 0;
                    self.work.move_no += 1;
                    *held.life = i16::MIN;
                }
                self.work.hokan = 10;
                let ended = self.joint_move_late(0x100);
                self.work.routine[2] += u8::from(ended);
            }
            4 | 5 => {
                if self.work.routine[2] == 4 {
                    self.work.routine[2] = 5;
                    self.work.timers[2] = u16::from(held.rnd.draw() & 0x1F) + 3;
                }
                let left = self.work.timers[2];
                self.work.timers[2] = left.wrapping_sub(1);
                if left == 0 {
                    self.work.routine[2] = 3;
                }
            }
            6 => self.work.routine = [7, 0, 0, 0],
            _ => {}
        }
    }

    fn held_part_blood(&mut self, size: u16, dir: u16) {
        self.part_effect(0, 0, size, dir as i16, 8, [0; 3]);
    }

    /// `Snd_se_walk` on a frame marked as a footfall, with the noise
    /// (`0x989EEE`) its caller makes there: [`NOISE_STEP`] or [`NOISE_RUN`].
    fn footfall(&mut self, sound_type: u8, noise: u8) {
        if self.work.now_seq & FRAME_FOOTSTEP != 0 {
            self.work.noise |= noise;
        }
        self.footstep(sound_type);
    }

    /// `Snd_se_walk` on a frame marked as a footfall.
    pub(crate) fn footstep(&mut self, sound_type: u8) {
        if self.work.now_seq & FRAME_FOOTSTEP != 0 {
            // The callers' foot: part 4 or 7 by the frame's other bit.
            let right = self.work.now_seq & FRAME_FOOTSTEP_ALT != 0;
            self.foot_down(sound_type, right);
        }
    }

    /// `Snd_se_on(word, &w->Pos_x)`: it is panned here, before the tick's walls
    /// push the player back.
    fn snd_se_on(&mut self, word: u32) {
        let pos = self.player.pos;
        self.work.sounds.push(PlacedSound { word, pos });
    }

    /// `Snd_se_walk(2, 0, w)` on a frame of the throw's clip with
    /// [`FRAME_THROWN_STEP`] (`0x4A2AB5` and `0x4A31B0`). The foot, 0, isn't
    /// part 4, which makes it the right one.
    fn throw_footfall(&mut self) {
        if self.work.now_seq & FRAME_THROWN_STEP != 0 {
            self.foot_down(2, true);
        }
    }

    /// `Snd_se_walk(sound_type, 4 or 7, w)`: a footfall of the left foot
    /// (part 4) or the right (part 7), with its ripples in water.
    pub(crate) fn foot_down(&mut self, sound_type: u8, right: bool) {
        let water = self.work.water != 0;
        self.player
            .emit_footstep_in(self.work.move_cnt, sound_type, water, right);
        if water {
            self.water_ripples(sound_type, right);
        }
    }

    /// `Snd_se_walk`'s `Water` path: three ripples (`Esp_call` kind 0x1a) on
    /// part 1's matrix, at the water's level beside the foot. The matrix and
    /// the water are the walker's, but the heading is the player's `Cdir_y`
    /// (`DAT_00989f66`) whoever walks.
    fn water_ripples(&mut self, sound_type: u8, right: bool) {
        /// `Snd_se_walk`'s smaller character, whose ripples are smaller.
        const SMALL_ID: u8 = 0x0F;
        let small = self.tick.id == SMALL_ID;
        // `[first size, other size, first vx]` of the walk and the run.
        let (first, other, ahead): (u16, u16, i32) = match (sound_type, small) {
            (0, false) => (0xE00, 0xC00, 200),
            (0, true) => (0xE00, 0xC00, 100),
            (1, false) => (0x1600, 0x1100, 600),
            (1, true) => (0x1200, 0xE00, 300),
            _ => return,
        };
        // `Workm` as the last draw left it, not this tick's pose.
        let Some(part) = self.drawn_part(1) else {
            return;
        };
        let mut up = i32::from(self.work.water) - part.t[1];
        if small {
            up += 100;
        }
        let side = if right { 0xA0 } else { -0xA0 };
        let dir = self.tick.player_angle.unwrap_or(self.player.angle);
        for (size, ahead, turn) in [(first, ahead, 0), (other, 0, 0x400), (other, 0, 0xC00)] {
            self.part_effect(
                0x1A,
                0,
                size,
                dir.wrapping_add(turn) as i16,
                1,
                [ahead, up, side],
            );
        }
    }

    /// `Add_speedXZ`.
    /// `FUN_004c2bc0`: the clip's next frame, without posing it.
    pub(crate) fn skip_frame(&mut self) {
        let (clips, _) = self.tick.banks.get(self.work.bank);
        let Some(clip) = clips.get(usize::from(self.work.move_no)) else {
            return;
        };
        if let Some(frame) = clip.frames.get(usize::from(self.work.move_cnt)) {
            self.work.now_seq = frame.flags;
        }
        self.work.move_cnt = self.work.move_cnt.wrapping_add(1);
        if usize::from(self.work.move_cnt) >= clip.frames.len() {
            self.work.move_cnt = 0;
        }
    }

    /// The flags of the frame `Joint_move` played last.
    pub(crate) fn now_seq(&self) -> u32 {
        self.work.now_seq
    }

    /// `Add_speedXZ` with its `Add_dir`.
    pub(crate) fn add_speed_xz_at(&mut self, dir: u16) {
        let (dx, dz) = rotate(
            self.player.angle.wrapping_add(dir),
            i32::from(self.work.spd[0]),
            i32::from(self.work.spd[2]),
        );
        self.player.pos[0] += dx;
        self.player.pos[2] += dz;
    }

    pub(crate) fn add_speed_xz(&mut self) {
        let (dx, dz) = rotate(
            self.player.angle,
            i32::from(self.work.spd[0]),
            i32::from(self.work.spd[2]),
        );
        self.player.pos[0] += dx;
        self.player.pos[2] += dz;
    }

    /// `Add_speedXYZ` for a body that doesn't lean.
    pub(crate) fn add_speed_xyz(&mut self) {
        self.add_speed_xz();
        self.player.pos[1] += i32::from(self.work.spd[1]);
    }

    /// `Spl_Scenario`: a script's motion. A motion with `Sce_flg` bit `0x10`
    /// plays every other tick, which bit `0x20` counts. Bits 1 and 2 then
    /// keep a foot (part 4 or 7) where it was, so the clip walks the body:
    /// `Foot_set_pl` (`0x4b2b00`) reads that from the foot's `Workm`, as the
    /// last draw left it, so a script's `pos_set` just before is undone
    /// (Leon's, in room 409's scene with Annette).
    pub(crate) fn scenario(&mut self) {
        let feet = FEET.map(|(_, part)| Some(self.drawn_part(part)?.t));
        if self.work.sce_flg & 0x30 != 0x30 {
            self.spl_sce();
        }
        self.work.sce_flg ^= 0x20;
        for ((bit, part), was) in FEET.into_iter().zip(feet) {
            if self.work.sce_flg & bit == 0 {
                continue;
            }
            if let (Some(was), Some(now)) = (was, self.part_point(part, [0; 3])) {
                self.player.pos[0] += was[0] - now[0];
                self.player.pos[2] += was[2] - now[2];
            }
        }
    }

    fn spl_sce(&mut self) {
        let id = self.tick.id;
        match self.work.routine[1] {
            0x00 => self.spl_sce_mv00(Bank::Room),
            0x01 => self.spl_sce_mv00(Bank::Pld),
            0x02 | 0x03 => self.spl_sce_mv00(Bank::Weapon),
            0x04 => self.spl_walk(by_id(id, &SCE_WALK_SPEED, &SPL_WALK_SPEED), 0),
            0x12 => self.spl_sce12(by_id(id, &SCE_WALK_SPEED, &SPL_WALK_SPEED)),
            0x05 => self.spl_walk(by_id(id, &SCE_RUN_SPEED, &SPL_RUN_SPEED), 1),
            0x06 => {
                if self.work.routine[2] == 0 {
                    self.start_motion(Bank::Weapon, IDLE_CLIPS[0]);
                }
                self.joint_move();
            }
            0x07 => self.spl_back(by_id(id, &SCE_BACK_SPEED, &SPL_BACK_SPEED), 0),
            0x08 => self.spl_back(by_id(id, &SCE_BACK_RUN_SPEED, &SPL_BACK_RUN_SPEED), 1),
            0x09 => self.spl_sce09(),
            0x0A => self.spl_sce_mv04(Bank::Room),
            0x0B => self.spl_sce_mv04(Bank::Pld),
            0x0C | 0x0D => self.spl_sce_mv04(Bank::Weapon),
            0x15 => self.spl_sce15(),
            SCE_STAIRS => self.aida_mv07(),
            0x16..=0x19 => self.scene_climb_step(),
            0x20 => self.spl_sce20(),
            _ => {}
        }
    }

    /// `FUN_004f6800`: in a zombie's hands, on the clips of its grab, losing
    /// blood. The height it changes, `Null_pos_set` overwrites.
    fn spl_sce20(&mut self) {
        match self.work.routine[2] {
            0 => {
                self.work.routine[2] = 1;
                self.work.bank = Bank::Held;
                self.held_clip(0xD, 0xF);
                self.work.neck.flags |= 1;
                self.work.timers[0] = 0x800;
            }
            1 => {}
            _ => return,
        }
        self.held_null_pos();
        let ended = self.joint_move_late(0x100);
        self.work.routine[2] += u8::from(ended);
        let count = self.work.move_cnt;
        let spray = match count {
            0x29..=98 if count & 1 == 0 => false,
            100..=104 => true,
            _ => return,
        };
        self.work.sce_blood = Some(spray);
    }

    /// `Spl_sce_mv00`: a clip on the spot.
    fn spl_sce_mv00(&mut self, bank: Bank) {
        if self.work.routine[2] == 0 {
            self.work.routine[2] = 1;
            self.work.hokan = if self.work.sce_flg & 0x40 != 0 {
                0
            } else {
                FULL_BLEND
            };
        } else if self.work.routine[2] != 1 {
            return;
        }
        self.work.bank = bank;
        if self.joint_move() {
            self.motion_ended();
            return;
        }
        if self.work.sce_flg & 8 != 0 && self.joint_move() {
            self.motion_ended();
        }
        self.player.angle = turned(self.player.angle, self.work.sce_free[0]);
    }

    /// The end of a script's clip: it holds, or loops with `Sce_flg` bit 4, and
    /// `Sce_free1` turns the player.
    fn motion_ended(&mut self) {
        self.work.routine[2] = if self.work.sce_flg & 4 != 0 { 1 } else { 2 };
        self.player.angle = turned(self.player.angle, self.work.sce_free[1]);
    }

    /// `Spl_sce_mv04`: a clip that moves the player by its own root motion.
    fn spl_sce_mv04(&mut self, bank: Bank) {
        if self.work.routine[2] == 0 {
            self.work.routine[2] = 1;
            self.work.bank = bank;
            self.work.hokan = if self.work.sce_flg & 0x40 != 0 {
                0
            } else {
                FULL_BLEND
            };
            if self.work.sce_flg & 0x100 != 0 {
                self.spd_get();
            }
        } else if self.work.routine[2] != 1 {
            return;
        }
        self.footfall(0, NOISE_STEP);
        self.spd_get();
        if self.joint_move() {
            self.motion_ended();
            self.add_speed_xyz();
            return;
        }
        self.add_speed_xyz();
        if self.work.sce_flg & 8 != 0 {
            if self.joint_move() {
                self.motion_ended();
            }
            self.add_speed_xyz();
        }
        self.player.angle = turned(self.player.angle, self.work.sce_free[0]);
    }

    /// `Spl_sce04`, `05` and `12`: turn to face the destination on the walk's
    /// clip, then go there on `clip`, and `Flg_on` at the end.
    fn spl_walk(&mut self, speed: i16, clip: u8) {
        if self.work.routine[2] == 2 {
            // `Spl_sce04` and `05` look for a box or an edge first, and walk
            // on this tick whatever it found; an arrival writes their own
            // `Routine_1` back.
            let walk = self.work.routine[1];
            let found = matches!(walk, 4 | 5) && self.scene_updown_ck();
            if self.spl_sce_mv02() {
                if found {
                    self.work.routine[1] = walk;
                }
                self.arrive();
            }
            return;
        }
        if self.work.routine[2] == 0 {
            self.work.spd[0] = speed;
            self.work.spd[2] = 0;
            self.start_motion(Bank::Weapon, 0);
        } else if self.work.routine[2] != 1 {
            return;
        }
        if self.spl_sce_mv01() {
            self.work.routine[2] = 2;
            if clip != 0 {
                self.work.move_no = clip;
                self.work.move_cnt = 0;
                self.work.hokan = FULL_BLEND;
            }
        }
    }

    /// `Oma_Spl_updown_ck` for a scene character that has it.
    fn scene_updown_ck(&mut self) -> bool {
        let Some(hook) = self.scene_climb.take() else {
            return false;
        };
        let found = hook.updown_ck(self);
        self.scene_climb = Some(hook);
        found
    }

    /// `Routine_1` 0x16 and 0x18 (`Aida_mv08`), 0x17 and 0x19 (`Aida_mv09`),
    /// for a scene character that has them: nothing for any other.
    fn scene_climb_step(&mut self) {
        let Some(hook) = self.scene_climb.take() else {
            return;
        };
        if self.work.routine[1] & 1 == 0 {
            hook.climb(self);
        } else {
            hook.jump_down(self);
        }
        self.scene_climb = Some(hook);
    }

    /// `Spl_sce07` and `08`: a scripted walk backwards. `Spl_sce08`'s run
    /// writes the speed as a dword (`0x4f64eb`), so the negated byte's sign
    /// fills `Spd_y` too: -1 for any speed but 0.
    fn spl_back(&mut self, speed: i16, clip: u8) {
        if self.work.routine[2] == 0 {
            self.work.spd[0] = speed.wrapping_neg();
            if clip == 1 {
                self.work.spd[1] = -i16::from(speed != 0);
            }
            self.work.spd[2] = 0;
            self.start_motion(Bank::Pld, clip);
        } else if self.work.routine[2] != 1 {
            return;
        }
        if self.spl_sce_mv02() {
            self.arrive();
        }
    }

    /// `Spl_sce12` (`0x4F6680`): `Spl_sce04`'s walk, but on its way it takes
    /// stairs in front of it (`Sca_hit_stairs`) where `Spl_sce04` checks for
    /// an object to climb.
    fn spl_sce12(&mut self, speed: i16) {
        if self.work.routine[2] == 2
            && let Some(stairs) = self.stairs_ahead()
            && self.sca_hit_stairs(stairs)
        {
            return;
        }
        self.spl_walk(speed, 0);
    }

    /// `Aida_mv07` (`0x4F3FA0`), a script's routine 0x1A: `pl_mv_07`'s turn
    /// and steps without its shadow's lead, every step moved by
    /// `Add_speedXYZ`. The last step's end drops `Be_flg`'s 8, raises the
    /// room flag and leaves the body on routine 6, the script's idle, with
    /// no walk off. Its footfalls are a run's.
    fn aida_mv07(&mut self) {
        let climb = STAIRS_CLIPS[usize::from(self.work.timer2 != 0)];
        if self.work.routine[2] == 0 {
            self.work.routine[2] = 1;
            self.work.bank = Bank::Weapon;
            self.work.move_no = 0;
            self.work.move_cnt = 0;
            self.work.hokan = FULL_BLEND;
            self.work.damage_cnt |= DAMAGE_LOCK;
        }
        match self.work.routine[2] {
            1 => {
                let target = self.work.timers[0];
                self.player.angle = goto(self.player.angle, target, STAIRS_TURN);
                let error =
                    (i32::from(target) - i32::from(self.player.angle) + STAIRS_TURN_CLOSE) & 0x0FFF;
                if error < STAIRS_TURN_CLOSE * 2 {
                    self.work.routine[2] = 2;
                    self.player.angle = goto(self.player.angle, target, STAIRS_TURN);
                }
                self.joint_move();
            }
            2 | 3 => {
                if self.work.routine[2] == 2 {
                    self.work.routine[2] = 3;
                    let flight = self.work.timer1 as u8;
                    self.work.floor = if self.work.timer2 == 0 {
                        self.work.floor.wrapping_add(flight)
                    } else {
                        self.work.floor.wrapping_sub(flight)
                    };
                    self.work.bank = Bank::Room;
                    self.work.move_no = climb;
                    self.work.move_cnt = 0;
                    self.work.hokan = STAIRS_FIRST_BLEND;
                }
                self.stairs_step(climb, STAIRS_FIRST_STEP);
            }
            4 => self.stairs_step(climb, BLEND_STEP),
            5 => {
                self.spd_get();
                if self.joint_move() {
                    self.work.damage_cnt &= !DAMAGE_LOCK;
                    self.work.be_flg &= !BE_NO_SCA;
                    self.arrived = Some(self.work.sce_flg_no);
                    self.work.routine[1] = 6;
                    self.work.routine[2] = 0;
                }
                self.add_speed_xyz();
            }
            _ => {}
        }
        self.footfall(1, NOISE_RUN);
    }

    fn spl_sce09(&mut self) {
        if self.work.routine[2] == 0 {
            self.start_motion(Bank::Weapon, 0);
        } else if self.work.routine[2] != 1 {
            return;
        }
        if self.spl_sce_mv01() {
            self.arrive();
        }
    }

    fn spl_sce15(&mut self) {
        if self.work.routine[2] == 0 {
            self.start_motion(Bank::Weapon, 0);
        } else if self.work.routine[2] != 1 {
            return;
        }
        let target = self.work.dest[0] as u16;
        let error = (target.wrapping_sub(self.player.angle) as i32 + TURN_TOLERANCE) & 0x0FFF;
        if error < TURN_TOLERANCE * 2 {
            self.arrive();
            return;
        }
        // `Spl_sce_mv03`.
        self.player.angle = goto(self.player.angle, target, i32::from(self.work.dest[1]));
        self.footfall(0, NOISE_STEP);
        self.joint_move();
    }

    /// `Flg_on`, and the end of the routine: `Sce_flg` bit 4 keeps its last
    /// state running, otherwise the player stands (`Spl_sce06`).
    fn arrive(&mut self) {
        self.arrived = Some(self.work.sce_flg_no);
        if self.work.sce_flg & 4 != 0 {
            self.work.routine[2] = 2;
        } else {
            self.work.routine[1] = 6;
            self.work.routine[2] = 0;
        }
    }

    fn dest_position(&self) -> (i32, i32) {
        (i32::from(self.work.dest[0]), i32::from(self.work.dest[1]))
    }

    /// `Spl_sce_mv01`: turn to face the destination. True once it does.
    fn spl_sce_mv01(&mut self) -> bool {
        let (x, z) = self.dest_position();
        let target = direction_ck(self.player.pos[0], self.player.pos[2], x, z);
        let error = (i32::from(target.wrapping_sub(self.player.angle)) + FACING_TOLERANCE) & 0x0FFF;
        if error < FACING_TOLERANCE * 2 {
            return true;
        }
        self.player.angle = goto(self.player.angle, target, i32::from(self.work.sce_free[0]));
        self.footfall(0, NOISE_STEP);
        self.joint_move();
        false
    }

    /// `Spl_sce_mv02`: walk at the set speed, steering to the destination.
    /// True on arriving.
    fn spl_sce_mv02(&mut self) -> bool {
        let (x, z) = self.dest_position();
        let target = direction_ck(self.player.pos[0], self.player.pos[2], x, z);
        let sign = if self.work.spd[0] < 0 { -1 } else { 1 };
        self.player.angle = goto(
            self.player.angle,
            target,
            sign * i32::from(self.work.sce_free[0]),
        );
        self.add_speed_xz();
        let run = self.work.routine[1] == 5;
        self.footfall(u8::from(run), if run { NOISE_RUN } else { NOISE_STEP });
        self.joint_move();
        let dx = self.player.pos[0].wrapping_sub(x);
        let dz = self.player.pos[2].wrapping_sub(z);
        // `0x4F6C57`: the 32-bit sum into `SquareRoot0`, whose table root
        // of 10000 is 99, so a body 100 away is there.
        square_root0(dx.wrapping_mul(dx).wrapping_add(dz.wrapping_mul(dz))) < ARRIVE_DISTANCE
    }
}

/// `Cdir_y += Sce_free0` (or `Sce_free1`), as `Spl_sce_mv00` and
/// `Spl_sce_mv04` do it: the word isn't masked, and a room's script reads
/// it back past 0x1000 (room 704's `main_06` turns until it is over 4096).
fn turned(angle: u16, by: i16) -> u16 {
    angle.wrapping_add(by as u16)
}

/// `Sce_Damage`: the player stands in a damage area whose box is
/// `[x, z, width, depth]`, with its `kind` and `damage` operands. Dying leaves
/// the player in `Pl_dead`; otherwise it's pushed away from the box's centre
/// and `Pl_damage` starts. `Game_loop` draws after `Sce_at`, so the head and
/// the parts are on the pushed body on the hit's own tick.
pub fn sce_damage(
    work: &mut Work,
    pos: &mut [i32; 3],
    zone: [i16; 4],
    kind: u8,
    damage: i16,
    life: &mut i16,
) {
    if work.damage_cnt & DAMAGE_LOCK != 0 {
        return;
    }
    if work.status_flg & STATUS_RECOVERED != 0 {
        work.status_flg &= !STATUS_RECOVERED;
        return;
    }
    work.damage_cnt |= DAMAGE_LOCK;
    *life = life.wrapping_sub(damage);
    if *life < 0 {
        if work.routine[0] != MODE_DEAD {
            work.routine = [MODE_DEAD, 0, 0, 0];
        }
        return;
    }
    work.routine = [MODE_DAMAGE, kind, 0, 0];
    let centre_x = i32::from((zone[2] as u16) >> 1) + i32::from(zone[0]);
    let centre_z = i32::from((zone[3] as u16) >> 1) + i32::from(zone[1]);
    let away = direction_ck(centre_x, centre_z, pos[0], pos[2]);
    work.spd[0] = STAGGER_SPEED;
    let (dx, dz) = rotate(away, i32::from(work.spd[0]), i32::from(work.spd[2]));
    pos[0] += dx;
    pos[2] += dz;
    follow_pushes(work, *pos);
}

/// `rsin`: this executable's sine table, `4096 * sin` rounded to the nearest
/// unit. It reaches a full 4096, which RE1's table doesn't.
pub(crate) fn rsin(angle: i32) -> i32 {
    let step = angle & 0x7FF;
    let step = if step < 0x400 { step } else { 0x800 - step };
    let value = (f64::from(step) * std::f64::consts::PI / 2048.0).sin() * 4096.0;
    let value = value.round() as i32;
    if angle & 0x800 != 0 { -value } else { value }
}

/// `rcos`.
pub(crate) fn rcos(angle: i32) -> i32 {
    rsin(angle + 0x400)
}

/// `RotMatrixY` of an identity matrix.
pub(crate) fn rot_matrix_y(angle: i32) -> [[i32; 3]; 3] {
    let (sin, cos) = (rsin(angle), rcos(angle));
    [[cos, 0, sin], [0, 0x1000, 0], [-sin, 0, cos]]
}

/// `MulMatrix0`: every element is narrowed to a `short`.
pub(crate) fn mul_matrix(a: &[[i16; 3]; 3], b: &[[i16; 3]; 3]) -> [[i16; 3]; 3] {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            let sum: i32 = (0..3)
                .map(|k| i32::from(a[row][k]) * i32::from(b[k][column]))
                .sum();
            (sum >> 12) as i16
        })
    })
}

/// `RotMatrix`: Z, then Y, then X, onto the identity.
pub(crate) fn rot_matrix(angle: [i16; 3]) -> [[i16; 3]; 3] {
    let (sin, cos) = (
        |a: i16| rsin(i32::from(a)) as i16,
        |a: i16| rcos(i32::from(a)) as i16,
    );
    let (sx, cx) = (sin(angle[0]), cos(angle[0]));
    let (sy, cy) = (sin(angle[1]), cos(angle[1]));
    let (sz, cz) = (sin(angle[2]), cos(angle[2]));
    let z = [[cz, -sz, 0], [sz, cz, 0], [0, 0, 0x1000]];
    let y = [[cy, 0, sy], [0, 0x1000, 0], [-sy, 0, cy]];
    let x = [[0x1000, 0, 0], [0, cx, -sx], [0, sx, cx]];
    mul_matrix(&x, &mul_matrix(&y, &z))
}

/// A turn seen with Y flipped (`F·M·F`, `F` = diag(1, -1, 1)): between the
/// game's matrices and the draw's.
pub(crate) fn flip_y(m: [[i32; 3]; 3]) -> [[i32; 3]; 3] {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            let value = m[row][column];
            if (row == 1) != (column == 1) {
                -value
            } else {
                value
            }
        })
    })
}

/// `Em10Dm00`'s, `FUN_00457e60`'s and `Em10Dm02`'s lean after `Joint_move`:
/// `R`, the `RotMatrix` of `by`, turns the first part's `M` on its own side
/// (`MulMatrix`) and its transpose the second's on its parent's
/// (`MulMatrix2`). `Em10Dm00` hands the second `RotMatrix` of `-lean`, which
/// for a turn about z alone is the same transpose.
pub(crate) fn lean(local: &mut [Option<Matrix>], by: [i16; 3]) {
    if by == [0; 3] {
        return;
    }
    let turn = rot_matrix(by);
    let back: [[i16; 3]; 3] =
        std::array::from_fn(|row| std::array::from_fn(|column| turn[column][row]));
    if let Some(Some(first)) = local.get_mut(0) {
        first.m = mul_matrix(&first.m, &turn);
    }
    if let Some(Some(second)) = local.get_mut(1) {
        second.m = mul_matrix(&back, &second.m);
    }
}

/// A pose as the skeleton holds it: each part's matrix on its parent's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PoseTree {
    root: Matrix,
    /// By part, `None` for a part the pose doesn't reach.
    local: Vec<Option<Matrix>>,
    children: Vec<Vec<u8>>,
    /// A part whose `pSuper` isn't its parent's matrix but one of its own.
    hung: Option<(usize, Matrix)>,
}

impl PoseTree {
    /// The parts of a model as `PartsWork_link` and `Init_Parts_work` leave
    /// them: each at its own place on its parent, unturned.
    pub(crate) fn at_rest(skeleton: &Skeleton) -> Self {
        let local = |t: &[i16; 3]| {
            Some(Matrix {
                m: rot_matrix([0; 3]),
                t: t.map(i32::from),
            })
        };
        Self {
            root: Matrix::default(),
            local: skeleton.relative.iter().map(local).collect(),
            children: skeleton.children.clone(),
            hung: None,
        }
    }

    /// Whether it has no part, as a body's that no clip has posed.
    pub(crate) fn is_empty(&self) -> bool {
        self.local.is_empty()
    }

    /// `part` hangs from `on`, wherever its parent is.
    pub(crate) fn hang(&mut self, part: usize, on: Matrix) {
        self.hung = Some((part, on));
    }

    /// A part's `M`: its matrix on its parent's.
    pub(crate) fn local(&self, part: usize) -> Option<Matrix> {
        self.local.get(part).copied().flatten()
    }

    /// Move the body the tree stands on.
    pub(crate) fn move_root(&mut self, by: [i32; 3]) {
        for (axis, by) in self.root.t.iter_mut().zip(by) {
            *axis += by;
        }
    }

    /// The same pose on a body turned by `turn` at `pos`.
    pub(crate) fn place(&mut self, turn: [[i16; 3]; 3], pos: [i32; 3]) {
        self.root = Matrix { m: turn, t: pos };
    }

    /// The root's turn.
    pub(crate) fn turn(&self) -> [[i16; 3]; 3] {
        self.root.m
    }

    /// Put a part at `t` on its parent; whether that moves it.
    pub(crate) fn put(&mut self, part: usize, t: [i32; 3]) -> bool {
        match self.local.get_mut(part) {
            Some(Some(local)) if local.t != t => {
                local.t = t;
                true
            }
            _ => false,
        }
    }

    /// `ko_joint_trans2` for a part with `Be_flg`'s `0x800`: its place on its
    /// parent is scaled `by` (0x1000 the whole of it) before it is composed.
    pub(crate) fn stretch(&mut self, part: usize, by: [i32; 3]) {
        if let Some(Some(local)) = self.local.get_mut(part) {
            for (axis, by) in local.t.iter_mut().zip(by) {
                *axis = by.wrapping_mul(*axis) >> 12;
            }
        }
    }

    /// `part`'s matrix on its parent's, for other modules' tests.
    #[cfg(test)]
    pub(crate) fn set_local(&mut self, part: usize, local: Matrix) {
        self.local[part] = Some(local);
    }

    /// A tree of `parts` parts, each the child of the one before, unturned
    /// and in place, for other modules' tests.
    #[cfg(test)]
    pub(crate) fn chain(parts: usize) -> Self {
        let still = Matrix {
            m: rot_matrix([0; 3]),
            t: [0; 3],
        };
        Self {
            root: still,
            local: vec![Some(still); parts],
            children: (0..parts)
                .map(|part| {
                    if part + 1 < parts {
                        vec![(part + 1) as u8]
                    } else {
                        Vec::new()
                    }
                })
                .collect(),
            hung: None,
        }
    }

    /// `part`'s `Workm` on part 0's and the root, whatever part 0's own is.
    fn on_first(&self, part: usize) -> Option<Matrix> {
        let first = self.root.comp(self.local.first()?.as_ref()?);
        match part {
            0 => Some(first),
            _ => Some(first.comp(self.local.get(part)?.as_ref()?)),
        }
    }

    /// Every part's `Workm`, as `Joint_trans2` composes them from the root,
    /// with some parts off the skeleton at their own (`ko_joint_trans2`'s
    /// parts down, a pulled arm, a kicked head): those and the parts under
    /// them are composed from it.
    pub(crate) fn compose(&self, detached: &[(u8, Matrix)]) -> Vec<Option<Matrix>> {
        self.compose_drawn(detached, 0, &[])
    }

    /// [`Self::compose`] for a draw: a part that isn't drawn (`hidden`, bit 0
    /// of its `Be_flg` clear) keeps the `Workm` the last draw left it
    /// (`previous`), and the parts under it are composed from that.
    pub(crate) fn compose_drawn(
        &self,
        detached: &[(u8, Matrix)],
        hidden: u32,
        previous: &[Option<Matrix>],
    ) -> Vec<Option<Matrix>> {
        // No pose (a body with no clip yet): the last draw's stay.
        if self.local.is_empty() {
            return previous.to_vec();
        }
        let mut parts = vec![None; self.local.len()];
        let mut stack = vec![(0usize, self.root)];
        while let Some((part, parent)) = stack.pop() {
            let Some(Some(local)) = self.local.get(part) else {
                continue;
            };
            let parent = match self.hung {
                Some((hung, on)) if hung == part => on,
                _ => parent,
            };
            let kept = (hidden.checked_shr(part as u32).unwrap_or(0) & 1 != 0)
                .then(|| previous.get(part).copied().flatten())
                .flatten();
            let world = kept.unwrap_or_else(|| {
                detached
                    .iter()
                    .find(|(own, _)| usize::from(*own) == part)
                    .map_or_else(|| parent.comp(local), |(_, own)| *own)
            });
            parts[part] = Some(world);
            for &child in self.children.get(part).map_or(&[][..], Vec::as_slice) {
                stack.push((usize::from(child), world));
            }
        }
        parts
    }
}

/// A `MATRIX`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Matrix {
    pub(crate) m: [[i16; 3]; 3],
    pub(crate) t: [i32; 3],
}

impl Matrix {
    /// The matrix as the draw has its joints, turned with Y flipped.
    pub(crate) fn drawn(&self) -> crate::anim::Mat4x3 {
        crate::anim::Mat4x3 {
            r: flip_y(self.m.map(|row| row.map(i32::from))),
            t: self.t,
        }
    }

    /// The matrix [`Self::drawn`] made `joint` from.
    pub(crate) fn of_drawn(joint: &crate::anim::Mat4x3) -> Self {
        Self {
            m: flip_y(joint.r).map(|row| row.map(|entry| entry as i16)),
            t: joint.t,
        }
    }

    /// `MulLMatrix`: `self` as seen from `root`.
    pub(crate) fn relative_to(&self, root: &Matrix) -> Matrix {
        let transposed: [[i16; 3]; 3] =
            std::array::from_fn(|row| std::array::from_fn(|column| root.m[column][row]));
        let by: [i32; 3] = std::array::from_fn(|axis| self.t[axis] - root.t[axis]);
        Matrix {
            m: mul_matrix(&transposed, &self.m),
            t: std::array::from_fn(|row| {
                let sum: i32 = (0..3)
                    .map(|k| i32::from(transposed[row][k]).wrapping_mul(by[k]))
                    .fold(0, i32::wrapping_add);
                sum >> 12
            }),
        }
    }

    /// `RotMatrix`, then `MulMatrix`.
    pub(crate) fn turned(&self, angle: [i16; 3]) -> Matrix {
        Matrix {
            m: mul_matrix(&self.m, &rot_matrix(angle)),
            t: self.t,
        }
    }

    /// `CompMatrix`, whose `ApplyMatrixLV` floors.
    pub(crate) fn comp(&self, child: &Matrix) -> Matrix {
        Matrix {
            m: mul_matrix(&self.m, &child.m),
            t: std::array::from_fn(|row| {
                let sum: i32 = (0..3)
                    .map(|k| i32::from(self.m[row][k]).wrapping_mul(child.t[k]))
                    .fold(0, i32::wrapping_add);
                (sum >> 12).wrapping_add(self.t[row])
            }),
        }
    }
}

/// Where `FUN_0045bb80` rings the water around a body: `under` part 0 (its
/// `Workm` after the function's `CompM`, `root`) at the water's level, and
/// 300 `ahead` of that along the body's `M` (`ApplyMatrixSV` of `(300, 0, 0)`
/// on `turn`, which leaves `M`'s place out). Shorts, as the original's
/// `SVECTOR`s.
pub(crate) fn ring_places(root: &Matrix, turn: &[[i16; 3]; 3], water: i16) -> ([i16; 3], [i16; 3]) {
    let under = [root.t[0] as i16, water, root.t[2] as i16];
    let ahead = std::array::from_fn(|axis| {
        let along = (i32::from(turn[axis][0]) * 300) >> 12;
        under[axis].wrapping_add(along as i16)
    });
    (under, ahead)
}

/// `HMatrix` (`0x4C1BD0`): `from`, `weight` of 0x1000 of the way to `to`, each
/// term `>> 12` apart, then [`normal_matrix`]'s first two rows. On the way the
/// rows aren't at right angles.
pub(crate) fn blend_matrix(from: &[[i16; 3]; 3], to: &[[i16; 3]; 3], weight: i32) -> [[i16; 3]; 3] {
    let mixed: [[i16; 3]; 3] = std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            // The original's `IMUL`s wrap.
            let left = i32::from(from[row][column]).wrapping_mul(0x1000 - weight) >> 12;
            let right = i32::from(to[row][column]).wrapping_mul(weight) >> 12;
            (left as i16).wrapping_add(right as i16)
        })
    });
    normal_matrix(&mixed, 1)
}

/// `RotMatrix(0, angle, 0)` then `ApplyMatrixSV`: its products floor rather
/// than truncate, and the result is narrowed to a `short`.
/// The clip and frame `Joint_move` reads for frame `count` of clip `clip`
/// when that is past the clip's end: the clips' frames lie one after another,
/// so it is a frame of a later clip. `None` within the clip, or past the last.
fn frame_past_end(clips: &[Clip], clip: usize, count: u8) -> Option<(usize, usize)> {
    let mut left = usize::from(count).checked_sub(clips.get(clip)?.frames.len())?;
    for (next, after) in clips.iter().enumerate().skip(clip + 1) {
        if left < after.frames.len() {
            return Some((next, left));
        }
        left -= after.frames.len();
    }
    None
}

/// [`frame_past_end`] for a clip played backwards, whose frame `count` lies
/// that far before its last: past its start it is a frame of an earlier clip.
/// Room 608's `main_0C` starts Annette's 90-frame clip 16 so at count 120,
/// which is frame 9 of her clip 15. `None` within the clip, or before the
/// first, where the caller wraps the count into the clip.
fn frame_before_start(clips: &[Clip], clip: usize, count: u8) -> Option<(usize, usize)> {
    let mut left = usize::from(count).checked_sub(clips.get(clip)?.frames.len())?;
    for (other, before) in clips[..clip].iter().enumerate().rev() {
        if left < before.frames.len() {
            return Some((other, before.frames.len() - 1 - left));
        }
        left -= before.frames.len();
    }
    None
}

/// Word `index` of the EDD the clips were parsed from: a clip's count and
/// offset within the table, a frame's word after it. The parsed clips stand in
/// for the bytes, laid end to end after their table as the shipped models have
/// them. `None` past the last frame.
fn clip_word(clips: &[Clip], index: usize) -> Option<u32> {
    let table = clips.len();
    if index < table {
        let before: usize = clips[..index].iter().map(|clip| clip.frames.len()).sum();
        let offset = (table + before) * 4;
        return Some(clips[index].frames.len() as u32 | (offset as u32) << 16);
    }
    let frame = clips
        .iter()
        .flat_map(|clip| &clip.frames)
        .nth(index - table)?;
    Some((u32::from(frame.keyframe) | frame.flags) | u32::from(frame.timing) << 16)
}

/// `get_null_pos` on a clip past the table (`Mot_play_init`'s `0xFF`): the
/// original reads the EDD's bytes as they lie, so a frame's word is taken as
/// the clip's count and offset ([`clip_word`]).
fn stray_keyframe(clips: &[Clip], move_no: u8, move_cnt: u8) -> Option<u16> {
    let word = |index| clip_word(clips, index);
    let mut at = (word(usize::from(move_no))? >> 16) as usize / 4 + usize::from(move_cnt);
    while word(at)? & FRAME_SKIPPED != 0 {
        at += 1;
    }
    Some(word(at)? as u16 & 0xFFF)
}

/// The clips up to `move_no`, a clip past the table, with only that one in
/// them, as `Joint_move` and `J_seq` read it: a frame's word is its count and
/// offset ([`clip_word`]), and the frames there may be the table's own words.
/// Room 601's `main_17` has Sherry play clip 15 of a room bank of two: word
/// 15 is 13 frames from offset 0. No clips when the word is past the bytes.
fn stray_clips(clips: &[Clip], move_no: u8) -> Vec<Clip> {
    let Some(header) = clip_word(clips, usize::from(move_no)) else {
        return Vec::new();
    };
    let first = (header >> 16) as usize / 4;
    // `J_seq` poses a frame before it tests the count.
    let count = (header & 0xFFFF).max(1) as usize;
    let frames = (first..first + count)
        .map_while(|at| clip_word(clips, at))
        .map(|word| ClipFrame {
            keyframe: (word & 0xFFF) as u16,
            timing: (word >> 16) as u16,
            flags: word & !0xFFF,
        })
        .collect();
    let mut stray = vec![Clip::default(); usize::from(move_no)];
    stray.push(Clip { frames });
    stray
}

pub(crate) fn rotate(angle: u16, x: i32, z: i32) -> (i32, i32) {
    let (cos, sin) = (rcos(i32::from(angle)), rsin(i32::from(angle)));
    (
        i32::from(((cos * x + sin * z) >> 12) as i16),
        i32::from(((cos * z - sin * x) >> 12) as i16),
    )
}

/// `catan`, on the original's x87: `atan(v / 4096) * 2048 / 3.14`, truncated.
/// The divisor is the executable's own constant, not a full-precision pi.
pub(crate) fn catan(value: i32) -> i32 {
    const ONE_OVER_PI: f64 = 0.318_471_337_579_617_8;
    ((f64::from(value) * 0.000_244_140_625).atan() * 2048.0 * ONE_OVER_PI) as i32
}

/// `SquareRoot0`'s table (`0x5269F8`, from entry 0x40: the argument scaled
/// to its top bits is 0x40 to 0xFF).
const SQRT_TABLE: [u16; 192] = [
    4096, 4127, 4159, 4190, 4222, 4252, 4283, 4314, 4344, 4374, 4404, 4434, 4463, 4492, 4521, 4550,
    4579, 4608, 4636, 4664, 4692, 4720, 4748, 4775, 4802, 4830, 4857, 4884, 4910, 4937, 4964, 4990,
    5016, 5042, 5068, 5094, 5120, 5145, 5170, 5196, 5221, 5246, 5271, 5296, 5320, 5345, 5369, 5394,
    5418, 5442, 5466, 5490, 5514, 5538, 5561, 5585, 5608, 5632, 5655, 5678, 5701, 5724, 5747, 5769,
    5792, 5815, 5837, 5860, 5882, 5904, 5926, 5948, 5970, 5992, 6014, 6036, 6058, 6079, 6101, 6122,
    6144, 6165, 6186, 6207, 6228, 6249, 6270, 6291, 6312, 6333, 6353, 6374, 6394, 6415, 6435, 6456,
    6476, 6496, 6516, 6536, 6556, 6576, 6596, 6616, 6636, 6656, 6675, 6695, 6714, 6734, 6753, 6773,
    6792, 6811, 6830, 6850, 6869, 6888, 6907, 6926, 6945, 6963, 6982, 7001, 7020, 7038, 7057, 7075,
    7094, 7112, 7131, 7149, 7168, 7186, 7204, 7222, 7240, 7258, 7276, 7294, 7312, 7330, 7348, 7366,
    7384, 7401, 7419, 7437, 7454, 7472, 7489, 7507, 7524, 7542, 7559, 7576, 7594, 7611, 7628, 7645,
    7662, 7680, 7697, 7714, 7731, 7747, 7764, 7781, 7798, 7815, 7832, 7848, 7865, 7882, 7898, 7915,
    7931, 7948, 7964, 7981, 7997, 8014, 8030, 8046, 8062, 8079, 8095, 8111, 8127, 8143, 8159, 8175,
];

/// The 256 words before [`SQRT_TABLE`]'s base (`0x5267F8` to `0x5269F6`,
/// the tail of the table before it in `.data`), which `SquareRoot0` reads
/// for a negative argument: its scaled index is -0x100 to -0x40.
const SQRT_TABLE_BEFORE: [u16; 256] = [
    3624, 3627, 3630, 3633, 3636, 3639, 3642, 3644, 3647, 3650, 3653, 3656, 3659, 3661, 3664, 3667,
    3670, 3673, 3675, 3678, 3681, 3684, 3686, 3689, 3692, 3695, 3697, 3700, 3703, 3705, 3708, 3711,
    3713, 3716, 3719, 3721, 3724, 3727, 3729, 3732, 3734, 3737, 3739, 3742, 3745, 3747, 3750, 3752,
    3755, 3757, 3760, 3762, 3765, 3767, 3770, 3772, 3775, 3777, 3779, 3782, 3784, 3787, 3789, 3791,
    3794, 3796, 3798, 3801, 3803, 3805, 3808, 3810, 3812, 3815, 3817, 3819, 3822, 3824, 3826, 3828,
    3831, 3833, 3835, 3837, 3839, 3842, 3844, 3846, 3848, 3850, 3852, 3854, 3857, 3859, 3861, 3863,
    3865, 3867, 3869, 3871, 3873, 3875, 3877, 3879, 3881, 3883, 3885, 3887, 3889, 3891, 3893, 3895,
    3897, 3899, 3901, 3903, 3905, 3907, 3909, 3910, 3912, 3914, 3916, 3918, 3920, 3921, 3923, 3925,
    3927, 3929, 3930, 3932, 3934, 3936, 3937, 3939, 3941, 3943, 3944, 3946, 3948, 3949, 3951, 3953,
    3954, 3956, 3958, 3959, 3961, 3962, 3964, 3965, 3967, 3969, 3970, 3972, 3973, 3975, 3976, 3978,
    3979, 3981, 3982, 3984, 3985, 3987, 3988, 3989, 3991, 3992, 3994, 3995, 3996, 3998, 3999, 4001,
    4002, 4003, 4005, 4006, 4007, 4008, 4010, 4011, 4012, 4014, 4015, 4016, 4017, 4019, 4020, 4021,
    4022, 4023, 4024, 4026, 4027, 4028, 4029, 4030, 4031, 4032, 4034, 4035, 4036, 4037, 4038, 4039,
    4040, 4041, 4042, 4043, 4044, 4045, 4046, 4047, 4048, 4049, 4050, 4051, 4052, 4053, 4053, 4054,
    4055, 4056, 4057, 4058, 4059, 4060, 4060, 4061, 4062, 4063, 4064, 4064, 4065, 4066, 4067, 4067,
    4068, 4069, 4070, 4070, 4071, 4072, 4072, 4073, 4074, 4074, 4075, 4076, 4076, 4077, 4077, 4078,
];

/// `SquareRoot0` (`0x451780`): the table's root of `value` scaled to its
/// top six or seven bits, shifted back by half the scale. A negative value
/// (a 32-bit sum of squares that wrapped) keeps its sign through the shift
/// and reads before the table.
pub(crate) fn square_root0(value: i32) -> i32 {
    if value == 0 || value == -1 {
        return 0;
    }
    let lead = 31 - value.unsigned_abs().leading_zeros() as i32;
    let scale = (31 - lead) & !1;
    let index = if scale < 24 {
        value >> (24 - scale)
    } else {
        value << (scale - 24)
    };
    let root = u32::from(if index < 0 {
        SQRT_TABLE_BEFORE[(index + 0x100).clamp(0, 0xFF) as usize]
    } else {
        SQRT_TABLE[(index as usize).clamp(0x40, 0xFF) - 0x40]
    });
    ((root << ((31 - scale) >> 1)) >> 12) as i32
}

/// `Direction_ck`: the 12-bit yaw from one point to another, as `i16`s.
pub(crate) fn direction_ck(from_x: i32, from_z: i32, to_x: i32, to_z: i32) -> u16 {
    let dx = i32::from(to_x as i16) - i32::from(from_x as i16);
    let dz = i32::from(to_z as i16) - i32::from(from_z as i16);
    if dx == 0 {
        return if dz > 0 { 0xC00 } else { 0x400 };
    }
    let half_turn = if dx < 0 { 0x800 } else { 0 };
    ((-(catan(dz.wrapping_mul(0x1000) / dx) + half_turn)) & 0x0FFF) as u16
}

/// The turn in `Goto00` (`0x4B23C0`) and `Goto01` (`0x4B24A0`): step `rate`
/// toward `target`, landing on it when close. A negative rate faces away from
/// it. Only the error is taken to twelve bits: the step is added to or taken
/// from the whole word, so a body that turns past 0 or 0x1000 keeps a
/// `Cdir_y` outside them, which a script's `member_cmp` reads.
pub(crate) fn goto(angle: u16, target: u16, rate: i32) -> u16 {
    let (target, rate) = if rate < 0 {
        (target.wrapping_sub(0x800) & 0x0FFF, -rate)
    } else {
        (target, rate)
    };
    let error = (i32::from(target) - i32::from(angle) + rate) & 0x0FFF;
    if error < rate * 2 {
        return target;
    }
    let stepped = i32::from(angle) - rate;
    let stepped = if error <= 0x800 {
        stepped + rate * 2
    } else {
        stepped
    };
    stepped as u16
}

/// A value of the tables `Spl_sce*` and `Plc_dest` keep by character.
fn by_id(id: u8, low: &[i16; 16], high: &[i16; 32]) -> i16 {
    match id {
        0..0x10 => low[usize::from(id)],
        0x40..0x60 => high[usize::from(id - 0x40)],
        _ => 0,
    }
}

/// `Plc_dest`: start routine `routine`, walking to `(x, z)`, raising room flag
/// `flag` there. The turn rate depends on the routine and the character.
pub fn plc_dest(work: &mut Work, id: u8, routine: u8, flag: u8, x: i16, z: i16) {
    if work.sce_flg & 4 == 0 || work.routine[1] != routine {
        work.routine = [MODE_SCENARIO, routine, 0, 0];
    }
    match routine {
        0x04 | 0x12 => work.sce_free[0] = by_id(id, &DEST_WALK_TURN, &SPL_DEST_WALK_TURN),
        0x05 => work.sce_free[0] = by_id(id, &DEST_RUN_TURN, &SPL_DEST_RUN_TURN),
        0x07 => work.sce_free[0] = by_id(id, &DEST_BACK_TURN, &SPL_DEST_BACK_TURN),
        0x08 => work.sce_free[0] = by_id(id, &DEST_BACK_RUN_TURN, &SPL_DEST_BACK_RUN_TURN),
        0x09 => work.sce_free[0] = by_id(id, &DEST_ROTATE_TURN, &SPL_DEST_ROTATE_TURN),
        _ => {}
    }
    work.sce_flg_no = flag;
    work.sce_flg = 0;
    work.sce_free[1] = 0;
    work.dest = [x, z];
    // `Sce_free2` and `Sce_free3` take the point too: a `_Spl` work's
    // `Root_ck` copies them into `Dest` every tick.
    work.sce_free[2] = x;
    work.sce_free[3] = z;
}

/// `Plc_motion`: start clip `clip` of routine `routine`'s bank.
pub fn plc_motion(work: &mut Work, routine: u8, clip: u8, flags: u8) {
    work.routine = [MODE_SCENARIO, routine, 0, 0];
    work.move_no = clip;
    work.move_cnt = 0;
    work.sce_flg = u16::from(flags);
    work.sce_free[..2].fill(0);
}

/// `Spl_Init`'s `Atd[0]` heights in units of 18 (`At_h`, and `-Ofs_y`), by id
/// from 0x40: the tables it builds on its stack (`0x4ef3c6` to `0x4ef7cf`).
pub const CHARACTER_HEIGHTS: [u8; 28] = [
    85, 75, 85, 75, 86, 45, 86, 75, 85, 75, 85, 75, 0, 75, 0, 45, 85, 75, 85, 75, 85, 75, 85, 75,
    85, 75, 85, 85,
];

/// `Atd[0]`'s `At_h` of character `id`: 810 for Sherry, 0x5FA for most.
pub fn character_height(id: u8) -> u16 {
    id.checked_sub(0x40)
        .and_then(|index| CHARACTER_HEIGHTS.get(usize::from(index)))
        .map_or(0x5FA, |&height| u16::from(height) * 18)
}

/// `Spl_Init`: a script's character, whose first pose is the first frame of
/// its model's first clip, and which then waits for the script. The partner
/// (`partner`, `Type`'s `0x400` with `fg_status`'s partner bit) keeps
/// `Spl_Auto`'s routine, and `Spl_in45` has her look at the player before the
/// head turns. `kind` is the `Type` after `Spl_Init` raised its bits: `0x4000`
/// sends the character to `Spl_Scenario`.
pub fn spl_init(
    work: &mut Work,
    player: &mut PlayerState,
    tick: &Tick<'_>,
    kind: u16,
    partner: bool,
) {
    work.routine = if kind & 0x4000 != 0 {
        [MODE_SCENARIO, 6, 0, 0]
    } else {
        [MODE_MOVE, 0, 0, 0]
    };
    work.bank = Bank::Pld;
    work.move_no = 0;
    work.move_cnt = 0;
    work.hokan = 0;
    work.neck.flags = 0x92;
    if partner {
        work.neck.flags = 0;
        work.neck.target = Some(0);
    }
    // The rates stay as they are: the ones `Emd_load` left the work with
    // ([`character_neck_rates`]), or a `plc_neck`'s before this.
    let index = tick.id.checked_sub(0x40).map(usize::from);
    work.parts0_y = index
        .and_then(|index| CHARACTER_PARTS0_Y.get(index))
        .map_or(0x1000, |&scale| i32::from(scale));
    let mut mover = Mover {
        work,
        player,
        tick,
        rnd: crate::zombie2::Rnd::default(),
        arrived: None,
        stairs: None,
        scene_climb: None,
    };
    mover.joint_move_late(SPL_INIT_STEP);
    // `_Spl` turns the head after whichever routine ran.
    mover.rot_neck();
}

/// `_Spl`'s routine for the partner, `Spl_Auto`, then its `Rot_neck`.
pub(crate) fn spl_auto(
    work: &mut Work,
    player: &mut PlayerState,
    tick: &Tick<'_>,
    run: impl FnOnce(&mut Mover<'_, '_>),
) {
    let mut mover = Mover::new(work, player, tick);
    run(&mut mover);
    mover.rot_neck();
    mover.work.neck.body = Some(mover.player.pos);
}

/// `_Spl`'s `Spl_Sp_Move` (`Routine_0` 8), a character's own scene: `run`
/// on its mover, then `Rot_neck`, and the parts as this tick leaves them.
pub(crate) fn spl_special<T>(
    work: &mut Work,
    player: &mut PlayerState,
    tick: &Tick<'_>,
    run: impl FnOnce(&mut Mover<'_, '_>) -> T,
) -> T {
    let mut mover = Mover::new(work, player, tick);
    let out = run(&mut mover);
    mover.rot_neck();
    mover.work.neck.body = Some(mover.player.pos);
    mover.latch_parts();
    out
}

/// Whether `_Spl`'s routine is `Spl_Sp_Move`'s.
pub fn in_special(work: &Work) -> bool {
    work.routine[0] == MODE_SPECIAL
}

/// Whether `_Spl`'s routine is `Spl_Auto`'s.
pub fn in_auto(work: &Work) -> bool {
    work.routine[0] == MODE_MOVE
}

/// `_Spl`'s `Routine_0` 2, `Spl_Damage`.
pub fn in_damage(work: &Work) -> bool {
    work.routine[0] == MODE_DAMAGE
}

/// Whether `_Spl`'s routine is a death: `Spl_Die`, or `Spl_Damage`'s
/// `Routine_1` 4, the same `Spl_die00`.
pub fn in_death(work: &Work) -> bool {
    work.routine[0] == MODE_DEAD || in_damage(work) && work.routine[1] == 4
}

/// Whether `_Spl`'s routine is `Spl_Dead`, which does nothing.
pub fn in_dead_body(work: &Work) -> bool {
    work.routine[0] == MODE_DEAD_BODY
}

impl Work {
    /// A part's `Workm` as the last tick left it ([`Work::parts`]), the
    /// neck's turn included, or `None` before any tick has left one.
    pub(crate) fn workm(&self, part: usize) -> Option<Matrix> {
        self.parts.get(part).copied().flatten()
    }
}

/// `Workm` of a work's part, as the last tick left it.
pub(crate) fn part_world(
    work: &mut Work,
    player: &mut PlayerState,
    tick: &Tick<'_>,
    part: usize,
) -> Option<Matrix> {
    let mover = Mover {
        work,
        player,
        tick,
        rnd: crate::zombie2::Rnd::default(),
        arrived: None,
        stairs: None,
        scene_climb: None,
    };
    mover.part_matrix(part)
}

/// The player is in `pl_mv06`, the crouching pick-up.
pub fn crouching(work: &Work) -> bool {
    work.routine[..2] == [MODE_MOVE, MOVE_ITEM]
}

/// Whether it has no routine yet, which `_Spl` starts with `Spl_Init`.
pub fn uninitialised(work: &Work) -> bool {
    work.routine[0] == 0
}

/// Whether a script is steering it: `_Spl`'s `Spl_Scenario`, the only routine
/// a character has so far.
pub fn in_scenario(work: &Work) -> bool {
    work.routine[0] == MODE_SCENARIO
}

/// `Em_init_move`'s second `_Spl`, for a character the room places mid-clip:
/// the routine and clip it plays, and its `Sce_flg`.
pub fn spl_start(work: &mut Work, start: u16, flags: u16) {
    work.routine = [
        MODE_SCENARIO,
        ((start & 0xFF00).wrapping_sub(0x100) >> 8) as u8,
        0,
        0,
    ];
    work.move_no = start as u8;
    work.sce_flg = flags;
}

/// `Plc_ret`: back to the pad.
pub fn plc_ret(work: &mut Work) {
    work.routine = [MODE_MOVE, MOVE_IDLE, 0, 0];
    work.neck.flags = 0;
}

/// `Plc_stop`: hold the routine, or give it back.
pub fn plc_stop(work: &mut Work) {
    if work.routine == STOPPED_ROUTINE {
        work.routine = work.stopped;
    } else {
        work.stopped = work.routine;
        work.routine = STOPPED_ROUTINE;
    }
}

/// `Load_member_branch` for the fields that live in [`Work`].
pub fn member(work: &Work, member: u8) -> Option<i32> {
    Some(match member {
        // `Be_flg`'s low and high words.
        0 => i32::from(work.be_flg as u16),
        1 => i32::from((work.be_flg >> 16) as u16),
        2..=5 => i32::from(work.routine[usize::from(member) - 2]),
        7 => i32::from(work.kind),
        // `Cdir_x` and `Cdir_z`: room 400's scene rolls Sherry off the lift.
        0x0E => i32::from(work.tilt[0]),
        0x10 => i32::from(work.tilt[1]),
        0x11 => i32::from(work.floor),
        0x14 => i32::from(work.dest[0]),
        0x15 => i32::from(work.dest[1]),
        0x16 => i32::from(work.sce_flg),
        // `Sce_free0` to `Sce_free3` (`+0x1d4` to `+0x1da`).
        0x17..=0x1A => i32::from(work.sce_free[usize::from(member) - 0x17]),
        0x1B => i32::from(work.spd[0] as u8),
        0x1C => i32::from(work.spd[0]),
        0x1D => i32::from(work.spd[1]),
        0x1E => i32::from(work.spd[2]),
        0x1F => i32::from(work.hokan),
        0x26 => i32::from(work.parts0_y as i16),
        0x2B => i32::from(work.damage_cnt),
        _ => return None,
    })
}

/// `Member_set_branch` for the fields that live in [`Work`]. False for another.
pub fn set_member(work: &mut Work, member: u8, value: i32) -> bool {
    match member {
        0 => work.be_flg = (work.be_flg & 0xFFFF_0000) | u32::from(value as u16),
        1 => work.be_flg = (work.be_flg & 0xFFFF) | u32::from(value as u16) << 16,
        2..=5 => work.routine[usize::from(member) - 2] = value as u8,
        7 => work.kind = value as u16,
        0x0E => work.tilt[0] = value as i16,
        0x10 => work.tilt[1] = value as i16,
        // `nFloor`: 112's weak floor drops the player a level and its script
        // sets his floor where he lands (`main_11`'s `member_set(17, 0)`).
        0x11 => work.floor = value as u8,
        0x14 => work.dest[0] = value as i16,
        0x15 => work.dest[1] = value as i16,
        0x16 => work.sce_flg = value as u16,
        0x17..=0x1A => work.sce_free[usize::from(member) - 0x17] = value as i16,
        0x1B => work.spd[0] = (work.spd[0] & !0xFF) | i16::from(value as u8),
        0x1C => work.spd[0] = value as i16,
        0x1D => work.spd[1] = value as i16,
        0x1E => work.spd[2] = value as i16,
        0x1F => work.hokan = value as u8,
        // `Parts0_pos_y` (`+0x1de`), `J_seq`'s scale of the first part's
        // height: room 300's scene with Irons (`ROOM3001`'s `main_06` and
        // `main_16`) sets his 0xF38 and then 0x1000 over `Spl_Init`'s 0x107B.
        0x26 => work.parts0_y = i32::from(value as i16),
        // `Damage_cnt`: 0x80 keeps every hit off the player through room
        // 112's window scene (`main_34`), and 0 lets them in again.
        0x2B => work.damage_cnt = value as u8,
        _ => return false,
    }
    true
}

/// `Type`'s bit that keeps `Game_loop` from calling `Player_move` at all.
pub const KIND_NOT_MOVED: u16 = 0x8000;

#[cfg(test)]
mod weapon_tests {
    use super::*;

    fn weapon(id: u8) -> Weapon {
        Weapon {
            id,
            loaded: true,
            spare: true,
            rounds: 100,
            infinite: false,
            manual: false,
            free_aim: false,
            handgun: HandgunFrame::default(),
        }
    }

    #[test]
    fn the_grenade_launcher_fires_effects_rather_than_a_shot() {
        for id in [GRENADES, 0xA, ACID_ROUNDS] {
            let launcher = weapon(id);
            assert!(launcher.aims());
            assert!(launcher.shoots_effects());
            assert_eq!(launcher.frames(), [0x8A, 0x8C, 26]);
        }
        assert!(!weapon(8).shoots_effects());
        // The grenade rounds' five come from `grenades`; the other rounds make
        // their three calls from the table.
        assert!(weapon(GRENADES).shot_effects(1).is_empty());
        assert_eq!(weapon(0xA).shot_effects(1)[0].calls.len(), 3);
    }

    #[test]
    fn each_gun_has_its_own_timing_and_leg() {
        assert!(
            [
                KNIFE,
                2,
                3,
                CUSTOM_HANDGUN,
                5,
                6,
                7,
                8,
                9,
                0xC,
                COLT,
                SPARK,
                ROCKET,
                GATLING,
                BERETTA
            ]
            .iter()
            .all(|&id| weapon(id).aims())
        );
        assert!(![0, 0x14].iter().any(|&id| weapon(id).aims()));
        // The knife's row: a slash let go of past frame 0x32 stops at once.
        assert!(weapon(KNIFE).is_knife() && !weapon(2).is_knife());
        assert_eq!(weapon(KNIFE).fire_cancel_frame(), 0x32);
        assert_eq!(weapon(2).fire_cancel_frame(), 8);
        assert_eq!(weapon(CUSTOM_HANDGUN).fire_cancel_frame(), 15);
        assert_eq!(weapon(7).fire_cancel_frame(), 28);
        assert_eq!(weapon(8).tilt_down_frame(), 8);
        assert_eq!(weapon(5).foot_chain(0), &AIM_FOOT_CHAIN);
        assert_eq!(weapon(7).foot_chain(0), &AIM_OTHER_FOOT_CHAIN);
    }

    #[test]
    fn a_matrix_comes_back_from_under_another() {
        let parent = Matrix {
            m: rot_matrix([0x123, 0x456, 0x789]),
            t: [1000, -2000, 3000],
        };
        let child = Matrix {
            m: rot_matrix([0x321, 0x654, 0x87]),
            t: [100, 569, -40],
        };
        let back = parent.comp(&child).relative_to(&parent);
        for axis in 0..3 {
            assert!((back.t[axis] - child.t[axis]).abs() <= 3, "{back:?}");
        }
        assert_eq!(child.turned([0, 0, 0]).m, child.m);
    }

    #[test]
    fn the_big_magnum_looks_for_a_body_longer() {
        assert_eq!(weapon(5).shot_ticks(), 1);
        assert_eq!(weapon(6).shot_ticks(), 0b111);
        assert_eq!(weapon(7).shot_ticks(), 0b1_0101);
        assert_eq!(weapon(8).shot_ticks(), 0b101_0101);
    }

    /// `DAT_0053a305`'s rows: the Colt tilts up past frame 6 and a shot let
    /// go of stops past 5; the Beretta's are the handguns'. Both look for a
    /// body on the shot's first tick alone, as the handguns do.
    #[test]
    fn the_colt_and_the_beretta_have_the_tables_rows() {
        assert_eq!(weapon(COLT).frames(), [0x85, 0x86, 5]);
        // The raise turns to its target 0x120 a tick with the Colt.
        assert_eq!(weapon(COLT).enemy_turn(), 0x120);
        assert_eq!(weapon(BERETTA).enemy_turn(), 0xD8);
        assert_eq!(weapon(2).enemy_turn(), 0xD8);
        assert_eq!(weapon(BERETTA).frames(), weapon(2).frames());
        for id in [COLT, BERETTA] {
            assert_eq!(weapon(id).shot_ticks(), 1);
            assert!(!weapon(id).shoots_effects());
            assert_eq!(weapon(id).foot_chain(0), &AIM_FOOT_CHAIN);
        }
    }

    /// `pl_mv05_w_tbl` sends the sub-machine gun and the flamethrower to
    /// `pl_mv05_w2`, with `DAT_0053a305`'s rows and their own clips.
    #[test]
    fn the_bursts_have_their_own_clips_and_rows() {
        for id in [SMG, FLAMETHROWER] {
            let weapon = weapon(id);
            assert!(weapon.aims() && weapon.bursts());
            assert_eq!(weapon.frames(), [0x87, 0x88, 0]);
            assert_eq!(weapon.hold_clips(), [0x12, 0x0C, 0x0F]);
            assert_eq!(weapon.reload_clip(), 0x13);
            assert_eq!(weapon.enemy_turn(), 0xD8);
        }
        assert_eq!(weapon(2).hold_clips(), AIM_HOLD_CLIPS);
        assert_eq!(weapon(2).reload_clip(), AIM_RELOAD_CLIP);
        assert!(
            ![2, COLT, 0x11, BERETTA]
                .iter()
                .any(|&id| weapon(id).bursts())
        );
    }

    /// `Weapon_at_ck`'s walk: the sub-machine gun's sequence looks on the
    /// first tick and every third after; the flamethrower's never does.
    #[test]
    fn the_smgs_sequence_looks_every_third_tick_and_the_flames_never() {
        let walk = |id: u8| -> Vec<bool> {
            let sequence = weapon(id).burst_sequence();
            let mut attw = (0, sequence[0].1);
            (0..10)
                .map(|_| {
                    let (next, looks) = attw_step(sequence, attw);
                    attw = next;
                    looks
                })
                .collect()
        };
        let every_third: Vec<bool> = (0..10).map(|tick| tick % 3 == 0).collect();
        assert_eq!(walk(SMG), every_third);
        assert_eq!(walk(FLAMETHROWER), [false; 10]);
        // The handguns' one look, then none.
        let handgun = [(0, 1), (0, 0xFF)];
        let mut attw = (0, 1);
        let looks: Vec<bool> = (0..3)
            .map(|_| {
                let (next, looks) = attw_step(&handgun, attw);
                attw = next;
                looks
            })
            .collect();
        assert_eq!(looks, [true, false, false]);
    }

    /// `FUN_004d6560` makes its calls on the shot's second frame, at three
    /// points up the barrel; the Beretta's are `pl_w02_t2_move`'s.
    #[test]
    fn the_colt_flashes_on_its_second_frame_and_the_beretta_as_the_handgun() {
        let words = |id: u8, frame: u8| -> Vec<([i32; 3], u32, Option<i16>)> {
            weapon(id)
                .shot_effects(frame)
                .iter()
                .flat_map(|effect| {
                    effect
                        .calls
                        .iter()
                        .map(|&(word, dir)| (effect.point, word, dir))
                })
                .collect()
        };
        assert!(words(COLT, 1).is_empty());
        assert_eq!(
            words(COLT, 2),
            [
                ([0x82, 0x2DA, 0], 0x100_1000, None),
                ([0x82, 0x118, 0], 0x104_1000, None),
                ([0x82, 0x118, 0], 0x106_1000, Some(0x800)),
                ([0x82, 0x118, 0], 0x30A_0C00, None),
                ([0x82, 0x33E, 0], 0x30C_1000, None),
            ]
        );
        assert!(words(COLT, 3).is_empty(), "no case: the Colt keeps them");
        for frame in 1..6 {
            assert_eq!(words(BERETTA, frame), words(2, frame), "frame {frame}");
        }
        assert_eq!(words(BERETTA, 3).len(), 3);
    }

    #[test]
    fn each_gun_has_its_own_flash_and_case() {
        let calls = |id: u8, frame: u8| -> usize {
            weapon(id)
                .shot_effects(frame)
                .iter()
                .map(|effect| effect.calls.len())
                .sum()
        };
        assert_eq!(calls(2, 1), 2);
        assert_eq!(calls(5, 1), 2);
        assert_eq!(calls(6, 1), 3);
        assert_eq!(calls(7, 1), 6);
        assert_eq!(calls(8, 1), 10);
        assert_eq!(calls(7, 0x1A), 2);
        assert_eq!(calls(8, 5), 2);
        assert_eq!(calls(2, 5), 0);
    }
}

/// `At_em_flg`'s bit for the body in `slot`: `Oba_ck_em2` (`0x4CC6D0`) shifts
/// `0x8000` right once for each entry of `player_work` it passes, hit or
/// not: the player's own, `splayer_work`'s (`0x4000`), then the enemy slots',
/// so slot 13 has the last and a slot past it pushes with none.
pub(crate) fn at_em_bit(slot: usize) -> u16 {
    if slot == crate::scd2::host::SPLAYER_SLOT {
        return 0x4000;
    }
    u32::try_from(slot)
        .ok()
        .and_then(|slot| 0x2000u16.checked_shr(slot))
        .unwrap_or(0)
}

/// The enemy slots `FUN_0045a880`'s shove throws back this tick, a bit each:
/// those in `At_em_flg` that its `Timer1` doesn't have. It keeps the word's
/// own bits there (slot `s` at `13 - s`) but tests bit `2 + s`, the place in
/// `player_work`: so a slot touched again isn't left alone, and slot `s` is
/// where `11 - s` was touched on an earlier tick (12 where the partner was).
fn shove_knocks(at_em_flg: u16, timer1: u16) -> u32 {
    (0..14)
        .filter(|&slot| at_em_flg & at_em_bit(slot) != 0 && timer1 & 1 << (2 + slot) == 0)
        .fold(0, |knocks, slot| knocks | 1 << slot)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Kage_work_set`'s `Half_x` and `Half_z` where each G's init writes
    /// them: `0x12C0190`, `0x5140514`, `0x2BC0320` and `0x3200384`.
    #[test]
    fn the_gs_shadows_have_their_own_sizes() {
        assert_eq!(character_shadow(0x27), (400, 300));
        assert_eq!(character_shadow(0x28), (1300, 1300));
        assert_eq!(character_shadow(0x30), (800, 700));
        assert_eq!(character_shadow(0x31), (900, 800));
    }

    /// The arm the script of room 101 drops off slot 4 (`sweep_101_claire_a_area_02_4_26`, ticks 384
    /// to 391): how far apart the original's drops of blood at (0, 0, -180) and (-180, 0, 0) on its
    /// `Workm` are while it turns to its rest. Its second row isn't put back at a right angle to the
    /// first, and its third isn't made as long as they are.
    #[test]
    fn a_falling_parts_turn_normalises_two_rows_each_by_itself() {
        let gaps: [[i32; 3]; 8] = [
            [139, -118, 163],
            [163, -109, 120],
            [193, -96, 64],
            [220, -76, 3],
            [230, -55, -55],
            [223, -35, -101],
            [208, -20, -136],
            [195, -10, -158],
        ];
        let rest = rot_matrix([0; 3]);
        let mut m = [
            [-360, -2502, -3222],
            [-3636, 1662, -887],
            [1851, 2781, -2369],
        ];
        for (tick, gap) in gaps.into_iter().enumerate() {
            m = blend_matrix(&m, &rest, 0x100 * (tick as i32 + 1));
            for (row, expected) in m.iter().zip(gap) {
                let apart = (i32::from(row[0]) - i32::from(row[2])) * 180 / 0x1000;
                // Each drop's place is cut to a whole unit before they are taken from each other.
                assert!(
                    (apart - expected).abs() <= 1,
                    "tick {tick}: {apart} for {expected}"
                );
            }
        }
        // A row of nothing stays so.
        let none = blend_matrix(&[[0; 3]; 3], &[[0; 3]; 3], 0x800);
        assert_eq!(none, [[0; 3]; 3]);
    }

    /// `forced_keys`: an enemy's write of `Key` reaches this move's pad and
    /// no later one; a dropped fire takes the action with it (one bit in
    /// `Key`), and a raised bit is held, not pressed.
    #[test]
    fn an_enemys_keys_are_this_moves_only() {
        let mut work = Work {
            key_or: KEY_AIM | KEY_FIRE,
            ..Work::default()
        };
        let pad = forced_keys(&mut work, Input::default());
        assert!(pad.aim && pad.fire && !pad.fire_pressed);
        assert_eq!((work.key_or, work.key_clear), (0, 0));
        let pad = forced_keys(&mut work, Input::default());
        assert!(!pad.aim && !pad.fire);
        work.key_clear = KEY_FIRE;
        let held = Input {
            aim: true,
            fire: true,
            fire_pressed: true,
            action_held: true,
            action_pressed: true,
            ..Input::default()
        };
        let pad = forced_keys(&mut work, held);
        assert!(pad.aim && !pad.fire && !pad.fire_pressed);
        assert!(!pad.action_held && !pad.action_pressed);
        work.key_clear = KEY_AIM;
        let pad = forced_keys(&mut work, held);
        assert!(!pad.aim && pad.fire && pad.action_held);
    }
    use crate::model::{Clip, ClipFrame, Keyframe};
    use crate::state::RoomId;

    /// Clips whose frames each move `step` along the root.
    fn bank(clips: usize, frames: usize, step: i16) -> (Vec<Clip>, Vec<Keyframe>) {
        let keyframes = (0..frames)
            .map(|index| Keyframe {
                offset: [0; 3],
                vertex: [step * (index as i16 + 1), 0, 0],
                rotations: Vec::new(),
            })
            .collect();
        let clip = Clip {
            frames: (0..frames)
                .map(|index| ClipFrame {
                    keyframe: index as u16,
                    timing: 0,
                    flags: 0,
                })
                .collect(),
        };
        (vec![clip; clips], keyframes)
    }

    #[test]
    fn plc_dest_turn_by_id() {
        // Routine 9's turn: Leon's 96, Ada's 88, Sherry's 80; the walks'
        // are everyone's, and Sherry's runs (5, and 8 backwards) turn slower.
        for (id, rotate, run, back_run) in [
            (0, 96, 72, 48),
            (1, 96, 72, 48),
            (0xE, 88, 72, 48),
            (0xF, 80, 64, 40),
        ] {
            let turn = |routine| {
                let mut work = Work::default();
                plc_dest(&mut work, id, routine, 0, 100, 200);
                work.sce_free[0]
            };
            assert_eq!(turn(9), rotate, "id {id:#x}");
            assert_eq!(turn(4), 48);
            assert_eq!(turn(7), 48);
            assert_eq!(turn(5), run, "id {id:#x}");
            assert_eq!(turn(8), back_run, "id {id:#x}");
        }
    }

    struct Setup {
        work: Work,
        player: PlayerState,
        room: RoomState,
        skeleton: Skeleton,
        weapon: Weapon,
        clips: Vec<Clip>,
        keyframes: Vec<Keyframe>,
        neck_targets: Vec<NeckTarget>,
        /// What the shots see of the enemy slots.
        targets: Vec<crate::weapon2::Target>,
        /// `BYTE_00989eeb`, else as many as `neck_targets`.
        enemies: Option<u8>,
        /// `fg_status`'s `0x2000`.
        pushing: bool,
        /// `Pad_set`'s last `Key`, for [`Self::tick`]'s `Key_trg`.
        last_key: u16,
        /// The room's objects.
        objects: Vec<crate::objects::ObjectRecord>,
        bodies: Vec<crate::zombie2::Oba>,
        /// `Rnd`.
        rnd: crate::zombie2::Rnd,
        /// The character id, `Id`.
        id: u8,
        options: Options,
    }

    /// `angle` from the player, as far as `distance`.
    fn neck_target(index: usize, kind: u16, angle: f64, distance: u32) -> NeckTarget {
        let pos = [
            (angle.cos() * f64::from(distance)) as i32,
            0,
            (-angle.sin() * f64::from(distance)) as i32,
        ];
        NeckTarget {
            index,
            kind,
            pos,
            neck: pos,
            distance,
            life: 100,
            angle: 0,
        }
    }

    #[test]
    fn poison_clr_ends_the_poison_and_restarts_the_idle() {
        let mut work = Work {
            poisoned: true,
            poison_timer: 7,
            routine: [MODE_MOVE, 3, 1, 2],
            ..Work::default()
        };
        poison_clr(&mut work);
        assert!(!work.poisoned);
        assert_eq!(work.poison_timer, 0);
        assert_eq!(work.routine, [1, 0, 0, 0]);
        let mut life = 50;
        for _ in 0..64 {
            poison_tick(&mut work, &mut life);
        }
        assert_eq!(life, 50, "cured: no life is taken");
    }

    #[test]
    fn poison_takes_a_life_every_31_ticks_but_never_the_last() {
        let mut work = Work {
            poisoned: true,
            poison_timer: 0x1E,
            ..Work::default()
        };
        let mut life = 2;
        for _ in 0..0x1E {
            poison_tick(&mut work, &mut life);
        }
        assert_eq!(life, 2);
        poison_tick(&mut work, &mut life);
        assert_eq!((life, work.poison_timer), (1, 0x1E));
        for _ in 0..0x1F {
            poison_tick(&mut work, &mut life);
        }
        assert_eq!(life, 1);
    }

    #[test]
    fn the_life_levels_read_danger_before_poison() {
        assert_eq!(life_level(DANGER_LIFE - 1, false), 2);
        assert_eq!(life_level(DANGER_LIFE - 1, true), 2);
        assert_eq!(life_level(CAUTION_LIFE - 1, false), 1);
        assert_eq!(life_level(CAUTION_LIFE, true), 1);
        assert_eq!(life_level(CAUTION_LIFE, false), 0);
    }

    #[test]
    fn pl_neck_looks_every_so_often_at_the_nearest_it_can_see() {
        let mut setup = Setup::new(0);
        setup.player.pos = [0; 3];
        setup.player.angle = 0;
        let ahead = 0.0;
        let behind = std::f64::consts::PI;
        setup.neck_targets = vec![
            neck_target(2, 0, behind, 500),
            neck_target(3, 0, ahead, 3000),
            neck_target(4, 0, ahead, 2000),
            neck_target(5, 0xC000, ahead, 100),
            neck_target(6, 0x2000, ahead, 100),
            neck_target(7, 0, ahead, 8000),
        ];
        setup.work.neck.wait = 1;
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.neck.target, None, "not time to look yet");
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.neck.target, Some(4), "the nearest standing");
        assert_eq!(setup.work.neck.wait, NECK_WAIT);

        setup
            .neck_targets
            .retain(|target| target.index != 3 && target.index != 4);
        setup.work.neck.wait = 0;
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.neck.target, Some(6), "else someone on the floor");

        setup.neck_targets.clear();
        setup.work.neck.wait = 0;
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.neck.target, None, "else its own");
    }

    /// Game mode 3's `Player_move` as a screen hands the room back counts the
    /// look's wait down, and looks when it has run out.
    #[test]
    fn a_screens_return_counts_pl_necks_wait_down_and_looks() {
        let mut setup = Setup::new(0);
        setup.player.pos = [0; 3];
        setup.player.angle = 0;
        setup.neck_targets = vec![neck_target(3, 0, 0.3, 3000)];
        setup.work.neck.wait = 1;
        pl_init(&mut setup.work);
        setup.with_mover(|mover| return_pose(mover.work, mover.player, mover.tick));
        assert_eq!(setup.work.neck.wait, 0);
        assert_eq!(setup.work.neck.target, None);

        pl_init(&mut setup.work);
        setup.with_mover(|mover| return_pose(mover.work, mover.player, mover.tick));
        assert_eq!(setup.work.neck.wait, NECK_WAIT);
        assert_eq!(setup.work.neck.target, Some(3));
    }

    /// A new game's first look comes on its 44th tick: `route_claire_a_fight`'s
    /// head has a target on 43 and none on 42.
    #[test]
    fn a_new_games_first_look_is_on_its_44th_tick() {
        let mut setup = Setup::new(0);
        setup.player.pos = [0; 3];
        setup.player.angle = 0;
        setup.neck_targets = vec![neck_target(3, 0, 0.0, 3000)];
        setup.work.neck = Work::default().neck;
        for _ in 0..43 {
            setup.tick(Input::default(), 200);
        }
        assert_eq!(setup.work.neck.target, None);
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.neck.target, Some(3));
    }

    /// `Set_room`'s `Pl_neck` after `Pl_init`: the wait counts down, and when
    /// it has run out it starts again at 0x2D.
    #[test]
    fn a_loads_pl_neck_counts_its_wait_down() {
        let mut work = Work::default();
        work.neck.wait = 2;
        work = work.entering_room();
        work.load_pl_neck();
        assert_eq!(work.neck.wait, 1);
        work.neck.wait = 0;
        work.load_pl_neck();
        assert_eq!(work.neck.wait, NECK_WAIT);
    }

    /// `pl_br_00` (0x4D9D60): the button going down, with no stairs and no
    /// climb to take it, raises `fg_status`'s 0x200000 for `Sce_at`; held,
    /// it doesn't, and the aim (`pl_mv05`) never does.
    #[test]
    fn a_new_press_while_standing_asks_for_the_check() {
        let mut setup = Setup::new(0);
        setup.work.routine = [MODE_MOVE, MOVE_IDLE, 1, 0];
        let fire = Input {
            fire: true,
            ..Input::default()
        };
        setup.tick(fire, 200);
        assert!(setup.work.check);
        setup.tick(fire, 200);
        assert!(!setup.work.check, "held");
        setup.tick(Input::default(), 200);
        assert!(!setup.work.check);
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 1, 0];
        setup.tick(fire, 200);
        assert!(!setup.work.check, "aiming");
    }

    /// The check takes `Pad_set`'s (0x4D0F30) `Key_trg`. Under
    /// `fg_stop & 0x1000000` (a door, the get-item close, a check's message)
    /// `Pad_set` keeps only `Key & 0x3C00`, and the first frame after the stop
    /// sets the last key to this one's (`DWORD_0098860c = Key`), so fire held
    /// through the stop is no new press. One released and pressed again is.
    #[test]
    fn a_button_held_through_a_stop_asks_for_no_check() {
        let mut setup = Setup::new(0);
        setup.work.routine = [MODE_MOVE, MOVE_IDLE, 1, 0];
        let mut pad = crate::scd2::host::Re2State::default();
        // One of `tick_room_timed`'s ticks: `Pad_set`, then the input a stop
        // blanks, then `Player_move`.
        let tick = |setup: &mut Setup, pad: &mut crate::scd2::host::Re2State, held: bool| {
            let raw = Input {
                fire: held,
                ..Input::default()
            };
            pad.set_key(key_word(&raw));
            let input = if pad.input_stopped() {
                Input::default()
            } else {
                raw
            };
            pad.door_key_stop = false;
            setup.tick_trg(input, pad.key_trg & key_word(&input), 200);
            setup.work.check
        };
        assert!(tick(&mut setup, &mut pad, true));
        // A door's stop, then a message's stop word, each held through.
        pad.door_key_stop = true;
        assert!(!tick(&mut setup, &mut pad, true));
        assert!(!tick(&mut setup, &mut pad, true), "the door's stop ended");
        *pad.fg_stop_mut() |= 0xFFFF << 16;
        assert!(!tick(&mut setup, &mut pad, true));
        assert!(!tick(&mut setup, &mut pad, true));
        *pad.fg_stop_mut() &= 0xFFFF;
        assert!(
            !tick(&mut setup, &mut pad, true),
            "the message's stop ended"
        );
        assert!(!tick(&mut setup, &mut pad, true));
        // Let go during the stop, and a press after it is new. The
        // first frame after it raises nothing, even for a press on that frame.
        *pad.fg_stop_mut() |= 0xFFFF << 16;
        assert!(!tick(&mut setup, &mut pad, false));
        *pad.fg_stop_mut() &= 0xFFFF;
        assert!(
            !tick(&mut setup, &mut pad, true),
            "pressed as the stop ended"
        );
        assert!(!tick(&mut setup, &mut pad, false));
        assert!(
            tick(&mut setup, &mut pad, true),
            "a new press after the stop"
        );
    }

    /// `pl_mv_01`: in water more than 500 over the ground (room 402's channel,
    /// -700) each step is a third shorter; room 302's -180 isn't deep enough.
    #[test]
    fn deep_water_takes_a_third_off_the_walk() {
        let walked = |water: i16| {
            let mut setup = Setup::new(30);
            setup.player.pos = [0; 3];
            setup.player.angle = 0;
            setup.work.water = water;
            let up = Input {
                up: true,
                ..Input::default()
            };
            for _ in 0..12 {
                setup.tick(up, 200);
            }
            setup.player.pos[0]
        };
        let dry = walked(0);
        assert!(dry > 0);
        assert_eq!(walked(-180), dry);
        let deep = walked(-700);
        assert!(deep < dry && deep * 3 >= dry * 2 - 30, "{deep} of {dry}");
    }

    /// `pl_mv_09`'s fall with the water over the ground: `Pl_water`'s four
    /// rings on each of its first five ticks (`Timer3` 0x85), then none.
    #[test]
    fn a_fall_into_water_splashes_on_five_ticks() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(10, 40, 0);
        setup.player.pos = [0, -3600, 0];
        setup.work.water = -700;
        setup.work.routine = [MODE_MOVE, MOVE_JUMP_DOWN, 2, 2];
        let mut rings = Vec::new();
        while setup.work.routine[3] < 4 {
            setup.tick(Input::default(), 200);
            let effects = std::mem::take(&mut setup.work.effects);
            rings.push(effects.iter().filter(|call| call.kind == 0x1A).count());
        }
        assert!(rings.len() > 6, "{rings:?}");
        assert_eq!(rings[..5], [4; 5]);
        assert!(rings[5..].iter().all(|&count| count == 0), "{rings:?}");
        // Out of water, none.
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(10, 40, 0);
        setup.player.pos = [0, -3600, 0];
        setup.work.routine = [MODE_MOVE, MOVE_JUMP_DOWN, 2, 2];
        setup.tick(Input::default(), 200);
        assert!(setup.work.effects.is_empty());
    }

    /// `pl_mv_08` raises `Be_flg`'s 4 (no push out of the other bodies) as it
    /// starts and 8 on frame 0x11, and drops both on frame 0x31; the jump down
    /// holds the 4 until it lands.
    #[test]
    fn the_climb_and_the_jump_are_not_pushed_out_of_bodies() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(10, 60, 0);
        setup.player.angle = 0;
        setup.work.routine = [MODE_MOVE, MOVE_CLIMB, 0, 0];
        let mut seen = Vec::new();
        while setup.work.routine[1] == MOVE_CLIMB && seen.len() < 200 {
            setup.tick(Input::default(), 200);
            seen.push(setup.work.be_flg & (BE_NO_PUSH | BE_NO_SCA));
        }
        assert_eq!(seen[0], BE_NO_PUSH);
        assert!(seen.contains(&(BE_NO_PUSH | BE_NO_SCA)));
        assert_eq!(seen.last(), Some(&0));
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(10, 40, 0);
        setup.player.pos = [0, -1800, 0];
        setup.work.routine = [MODE_MOVE, MOVE_JUMP_DOWN, 2, 0];
        let mut pushed = Vec::new();
        while setup.work.routine[1] == MOVE_JUMP_DOWN && pushed.len() < 200 {
            setup.tick(Input::default(), 200);
            pushed.push((setup.work.routine[3], setup.work.be_flg & BE_NO_PUSH));
        }
        // Up from the first step to the landing's (`Routine_3` 4 runs next).
        let held = |step: u8| (1..=4).contains(&step);
        assert!(
            pushed.iter().all(|&(step, bit)| (bit != 0) == held(step)),
            "{pushed:?}"
        );
    }

    /// Sherry's climb (`0x4DB7F9`): on frame 0x39 a draw of `Rnd` with either
    /// of its low bits sends the clip on to 0x56, blended in over five
    /// frames; the walls push again from frame 0x77, before her clip ends.
    #[test]
    fn sherrys_climb_skips_on_three_draws_in_four_and_is_pushed_before_its_end() {
        let climb = |rnd: u16| {
            let mut setup = Setup::new(0);
            (setup.clips, setup.keyframes) = bank(10, 140, 0);
            setup.id = SMALL_ID;
            setup.rnd = crate::zombie2::Rnd(rnd);
            setup.player.angle = 0;
            setup.work.routine = [MODE_MOVE, MOVE_CLIMB, 0, 0];
            let mut seen = Vec::new();
            while setup.work.routine[1] == MOVE_CLIMB && seen.len() < 300 {
                setup.tick(Input::default(), 200);
                seen.push((
                    setup.work.move_cnt,
                    setup.work.hokan,
                    setup.work.routine[3],
                    setup.work.be_flg & BE_NO_SCA != 0,
                ));
            }
            (seen, setup.rnd)
        };
        // 0x6CA4 draws 0x7D: the skip.
        let (seen, rnd) = climb(0x6CA4);
        assert_ne!(rnd, crate::zombie2::Rnd(0x6CA4));
        let at = seen.iter().position(|&(frame, ..)| frame == 0x39).unwrap();
        assert_eq!(seen[at + 1].0, 0x57, "{seen:?}");
        assert_eq!(seen[at + 1].1, 4, "{seen:?}");
        assert!(
            seen.iter()
                .all(|&(frame, ..)| !(0x3A..0x57).contains(&frame))
        );
        // 0x0102 draws 4: the clip plays on, and the draw is kept.
        let (seen, rnd) = climb(0x0102);
        assert_eq!(rnd, crate::zombie2::Rnd(0x0204));
        let at = seen.iter().position(|&(frame, ..)| frame == 0x39).unwrap();
        assert_eq!(seen[at + 1].0, 0x3A, "{seen:?}");
        // The walls are skipped from frame 0x11 up to 0x77 and push for the
        // clip's rest.
        let from = seen.iter().position(|&(frame, ..)| frame == 0x12).unwrap();
        let end = seen.iter().position(|&(frame, ..)| frame == 0x78).unwrap();
        assert!(seen[..from].iter().all(|&(.., walls)| !walls), "{seen:?}");
        assert!(seen[from..end].iter().all(|&(.., walls)| walls), "{seen:?}");
        assert!(!seen[end].3, "{seen:?}");
    }

    /// `pl_br_03` (0x4DA6C0) asks for the check while backing up, and
    /// `pl_br_09` (0x4DB930) once the landing has run four frames.
    #[test]
    fn backing_up_and_landing_ask_for_the_check_too() {
        let mut setup = Setup::new(0);
        setup.work.routine = [MODE_MOVE, MOVE_BACKWARD, 1, 0];
        let input = Input {
            down: true,
            fire: true,
            ..Input::default()
        };
        setup.tick(input, 200);
        assert!(setup.work.check);
        let mut setup = Setup::new(0);
        setup.work.routine = [MODE_MOVE, MOVE_JUMP_DOWN, 0, 5];
        setup.tick(
            Input {
                fire: true,
                ..Input::default()
            },
            200,
        );
        assert!(setup.work.check);
    }

    #[test]
    fn the_neck_turns_to_plc_necks_aim_and_back() {
        let mut setup = Setup::new(0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; NECK_JOINT + 1];
        }
        plc_neck(&mut setup.work, 2, [0, 0, -200], [50, 50]);
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.neck.turn, [0, -50]);
        for _ in 0..4 {
            setup.tick(Input::default(), 200);
        }
        assert_eq!(setup.work.neck.turn, [0, -200]);

        let mut pose = setup.keyframes[0].clone();
        setup.work.neck.apply(&mut pose);
        assert_eq!(pose.rotations[NECK_JOINT], [0, 0, -200]);

        // With nothing to look at it goes back at the joint's own rate.
        plc_ret(&mut setup.work);
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.neck.turn, [0, -104]);
        for _ in 0..2 {
            setup.tick(Input::default(), 200);
        }
        assert_eq!(setup.work.neck.turn, [0, 0]);
    }

    /// `FUN_00459b60` (a zombie shot dead while it gets up) raises
    /// `Neck_flg`'s bit 1, and from then `Rot_neck_em` does nothing: the
    /// head is drawn on its pose alone, its turn kept but not added. The
    /// blood on its head in `esp_gatling_equip_118` moved with the turn
    /// from tick 687 until this.
    #[test]
    fn a_neck_held_still_draws_its_head_without_the_turn() {
        let neck = Neck {
            turn: [-86, 12],
            ..Neck::default()
        };
        let mut pose = Keyframe {
            rotations: vec![[0x10, 0x20, 0x30]; NECK_JOINT + 1],
            ..Keyframe::default()
        };
        neck.apply(&mut pose);
        assert_eq!(pose.rotations[NECK_JOINT], [0x10, 0x20 - 86, 0x30 + 12]);

        let held = Neck { flags: 1, ..neck };
        let mut pose = Keyframe {
            rotations: vec![[0x10, 0x20, 0x30]; NECK_JOINT + 1],
            ..Keyframe::default()
        };
        held.apply(&mut pose);
        assert_eq!(pose.rotations[NECK_JOINT], [0x10, 0x20, 0x30]);
        assert_eq!(held.turn, [-86, 12], "the turn is kept");
    }

    /// A tick of Extreme Battle's door draws the player's clip, and the head's
    /// `Workm` goes with it, where the room's ticks would have put it.
    #[test]
    fn an_ex_doors_draw_places_the_neck() {
        let mut setup = Setup::new(0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; NECK_JOINT + 1];
        }
        setup.skeleton.relative = vec![[0; 3]; NECK_JOINT + 1];
        setup.skeleton.relative[NECK_JOINT] = [100, -700, 0];
        setup.player.pos = [1000, 0, 2000];
        setup.player.angle = 0;
        setup.work.neck.position = Some([1, 2, 3]);
        let head = setup.with_mover(|mover| {
            ex_door_draw(mover.work, mover.player, mover.tick);
            mover.chain_position(&[0, NECK_JOINT])
        });
        assert!(head.is_some());
        assert_eq!(setup.work.neck.position, head);
    }

    #[test]
    fn the_neck_is_placed_on_the_pushed_body() {
        let mut setup = Setup::new(0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; NECK_JOINT + 1];
        }
        setup.skeleton.relative = vec![[0; 3]; NECK_JOINT + 1];
        setup.skeleton.relative[NECK_JOINT] = [100, -700, 0];
        setup.player.pos = [1000, 0, 2000];
        setup.player.angle = 0;
        let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            input: Input::default(),
            options: Options::default(),
            id: 0,
            life: 200,
            poisoned: false,
            stopped: false,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &setup.neck_targets,
            enemies: setup.neck_targets.len() as u8,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        let mut mover = Mover::new(&mut setup.work, &mut setup.player, &tick);
        mover.place_neck();
        let before = mover.work.neck.position.expect("a head on the pose");
        // `Oba_ck_em` and `Sca_ck_em` push the body.
        mover.player.pos[0] += 18;
        mover.player.pos[2] -= 14;
        mover.place_neck();
        assert_eq!(
            mover.work.neck.position,
            Some([before[0] + 18, before[1], before[2] - 14])
        );
        // A hit's lean (`Em10Dm00`) turns part 0 about its own z, and the
        // head on it, 700 up and 100 along, with it: a quarter turn puts it
        // on the side.
        mover.work.lean = [0, 0, 0x400];
        mover.place_neck();
        assert_eq!(
            mover.work.neck.position,
            Some([before[0] + 18 + 600, before[1] + 800, before[2] - 14])
        );
        // The yaw alone (`FUN_00457E60`'s first tick) turns it about y.
        mover.work.lean = [0, 0x400, 0];
        mover.place_neck();
        assert_eq!(
            mover.work.neck.position,
            Some([before[0] + 18 - 100, before[1], before[2] - 14 - 100])
        );

        // Drawn there, then bitten off: `Joint_trans2` passes the part over,
        // and the joint stays, wherever the body goes on its next moves.
        let drawn = mover.work.neck.position;
        mover.work.draw_neck();
        mover.player.pos[0] += 50;
        mover.place_neck();
        assert_ne!(mover.work.neck.position, drawn);
        mover.work.hidden_parts |= 1 << NECK_JOINT;
        mover.work.draw_neck();
        assert_eq!(mover.work.neck.position, drawn, "hidden after its move");
        mover.player.pos[0] += 50;
        mover.rot_neck_em(None, None);
        mover.place_neck();
        assert_eq!(mover.work.neck.position, drawn);
        // Shown again it is with the body.
        mover.work.hidden_parts = 0;
        mover.place_neck();
        assert_ne!(mover.work.neck.position, drawn);
    }

    /// `Game_loop`'s `Ground` of the player takes the top of an object under
    /// their shadow's `pPos`: part 0 as the last draw left it, or the point
    /// the stairs aim it at, `Kage_ofs` along the way they face.
    #[test]
    fn the_players_ground_takes_the_objects_under_their_shadow() {
        let mut pillar = crate::objects::ObjectRecord {
            pos: [1000, 0, 0],
            be_flg: 1,
            atd2: crate::objects::ObjectAtd {
                ofs: [0, 0, 0],
                at_w: 300,
                at_h: 900,
                at_d: 300,
            },
            ..crate::objects::ObjectRecord::default()
        };
        pillar.set_ofs();
        let top = crate::objects::object_top(&pillar);
        let sca = crate::state::Sca::default();
        let mut work = Work::default();
        let mut ground = |set: &dyn Fn(&mut Work)| {
            set(&mut work);
            work.find_ground(Some(&sca), &[pillar], 0);
            i32::from(work.ground)
        };
        assert_eq!(ground(&|_| ()), 0, "no draw yet: the room's origin");
        assert_eq!(ground(&|work| work.kage_at = [1000, top, 0]), top);
        assert_eq!(ground(&|work| work.kage_at = [3000, top, 0]), 0);
        assert_eq!(ground(&|work| work.kage_pos = Some([1000, top, 0])), top);
        assert_eq!(ground(&|work| work.kage_ofs = 400), 0);
    }

    /// Room 400's load: `Kami_rot05` puts the head on the pose where the
    /// scene's `pos_set` moved the body, turned as the last draw left `M`
    /// (the facing before the door), not the door's new facing.
    #[test]
    fn kami_rot05_places_the_head_with_the_last_drawn_turn() {
        let mut setup = Setup::new(0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; NECK_JOINT + 1];
        }
        setup.skeleton.relative = vec![[0; 3]; NECK_JOINT + 1];
        setup.skeleton.relative[NECK_JOINT] = [100, -700, 0];
        setup.player.pos = [1000, 0, 2000];
        setup.player.angle = 1024;
        let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            input: Input::default(),
            options: Options::default(),
            id: 0,
            life: 200,
            poisoned: false,
            stopped: false,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &setup.neck_targets,
            enemies: setup.neck_targets.len() as u8,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        // The last draw faced 0; the door then turned the body to 1024 and
        // a script moved it.
        Mover::new(&mut setup.work, &mut setup.player, &tick).place_neck();
        assert_eq!(setup.work.drawn_turn, Some(rot_matrix([0, 1024, 0])));
        setup.work.drawn_turn = Some(rot_matrix([0, 0, 0]));
        setup.player.pos = [-7512, -7200, -24259];
        kami_rot05_neck(&mut setup.work, &mut setup.player, &tick);
        assert_eq!(setup.work.neck.position, Some([-7412, -7900, -24259]));
        // Before any draw, `M` is the body's own turn.
        setup.work.drawn_turn = None;
        kami_rot05_neck(&mut setup.work, &mut setup.player, &tick);
        assert_eq!(setup.work.neck.position, Some([-7512, -7900, -24359]));
    }

    /// `Neck_Dir_ZY` aims from the neck's `Workm.t` (`+0x5C`) as the last
    /// draw left it: a head drawn 600 units off its pose turns as a body
    /// standing there would, not as the pose would. In `leon_a_106_108` this
    /// is the crawler's -144 to -135 where the pose gave -158.
    #[test]
    fn the_neck_aims_from_where_it_was_last_drawn() {
        fn turn(pos: [i32; 3], drawn: Option<[i32; 3]>) -> i16 {
            let mut setup = Setup::new(0);
            for keyframe in &mut setup.keyframes {
                keyframe.rotations = vec![[0; 3]; NECK_JOINT + 1];
            }
            setup.skeleton.relative = vec![[0; 3]; NECK_JOINT + 1];
            setup.skeleton.relative[NECK_JOINT] = [0, -700, 0];
            setup.player.pos = pos;
            setup.player.angle = 0;
            let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
            let tick = Tick {
                room: &setup.room,
                skeleton: &setup.skeleton,
                morphs: &[],
                banks: Banks {
                    pld: bank,
                    weapon: bank,
                    room: bank,
                    held: bank,
                },
                input: Input::default(),
                options: Options::default(),
                id: 0,
                life: 200,
                poisoned: false,
                stopped: false,
                weapon: setup.weapon,
                necks: [None; NECK_WORKS],
                targets: &[],
                neck_targets: &[],
                enemies: 0,
                pushing: false,
                objects: &[],
                bodies: &[],
                key_trg: 0,
                player_angle: None,
            };
            let mut mover = Mover::new(&mut setup.work, &mut setup.player, &tick);
            mover.rot_neck_em(Some([3000, -700, 2000]), drawn);
            mover.work.neck.turn[0]
        }
        let posed = turn([1000, 0, 2000], None);
        let drawn = turn([1000, 0, 2000], Some([1000, -700, 2600]));
        assert_ne!(drawn, posed);
        assert_eq!(drawn, turn([1000, 0, 2600], None));
    }

    /// `FUN_0045f5b0` on `calls` ticks for a dog at the origin facing along
    /// x, its two neck joints last drawn at `drawn`: the neck it leaves.
    fn dog_neck(calls: usize, drawn: [Option<[i32; 3]>; 2], target: [i32; 3]) -> Neck {
        dog_neck_then(calls, drawn, target, |_| {})
    }

    /// [`dog_neck`], and then what `after` has its routine do.
    fn dog_neck_then(
        calls: usize,
        drawn: [Option<[i32; 3]>; 2],
        target: [i32; 3],
        after: impl FnOnce(&mut Mover<'_, '_>),
    ) -> Neck {
        let mut setup = Setup::new(0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; 5];
        }
        setup.skeleton.relative = vec![[0; 3]; 5];
        setup.player.pos = [0, 0, 0];
        setup.player.angle = 0;
        let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            input: Input::default(),
            options: Options::default(),
            id: 0x20,
            life: 88,
            poisoned: false,
            stopped: false,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &[],
            enemies: 0,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        let mut mover = Mover::new(&mut setup.work, &mut setup.player, &tick);
        for _ in 0..calls {
            mover.rot_neck_dog(Some(target), drawn);
        }
        after(&mut mover);
        mover.work.neck
    }

    /// `Em_31` adds `Rot_neck_em_n`'s turn to part 3 as `turn & 0xfff`, less
    /// 0xfff above 0x800.
    #[test]
    fn a_folded_turn_to_the_left_is_a_unit_short() {
        let drawn = |turn, folded| {
            let mut pose = Keyframe {
                rotations: vec![[0; 3]; 4],
                ..Keyframe::default()
            };
            let neck = Neck {
                joint: Some(3),
                turn: [turn, 0],
                folded,
                ..Neck::default()
            };
            neck.apply(&mut pose);
            pose.rotations[3][1]
        };
        assert_eq!((drawn(100, true), drawn(-100, true)), (100, -99));
        assert_eq!((drawn(100, false), drawn(-100, false)), (100, -100));
    }

    /// `Rot_neck`'s pitch toward a point, at the alligator's rate of 20 to its
    /// limit of 312, and it's drawn with the yaw only until the next
    /// `Joint_move`: `Rot_neck_em` turns the yaw alone.
    #[test]
    fn a_neck_joint_pitches_toward_a_point_within_its_limit() {
        let pitch = |calls: usize, target: [i32; 3]| {
            let neck = dog_neck_then(0, [None; 2], [0; 3], |mover| {
                for _ in 0..calls {
                    mover.rot_neck_joint_pitch(2, Some([0; 3]), target, 20, 312);
                }
            });
            neck.turn[1]
        };
        let below = [1000, 3000, 0];
        assert_eq!([1, 10, 40].map(|calls| pitch(calls, below)), [20, 200, 312]);
        assert_eq!(
            [1, 40].map(|calls| pitch(calls, [1000, -3000, 0])),
            [-20, -312]
        );
        assert_eq!(pitch(40, [3000, 0, 0]), 0);

        let drawn = |joint_turned| {
            let mut pose = Keyframe {
                rotations: vec![[0; 3]; 6],
                ..Keyframe::default()
            };
            let neck = Neck {
                joint: Some(5),
                turn: [100, 50],
                joint_turned,
                ..Neck::default()
            };
            neck.apply(&mut pose);
            pose.rotations[5]
        };
        assert_eq!(drawn(None), [0, 100, 0]);
        assert_eq!(drawn(Some([true, false])), [0, 100, 0]);
        assert_eq!(drawn(Some([true, true])), [0, 100, 50]);
        assert_eq!(drawn(Some([false; 2])), [0; 3]);
        let moved = dog_neck_then(0, [None; 2], [0; 3], |mover| {
            mover.work.neck.joint_turned = Some([true; 2]);
            mover.joint_move_late(0);
        });
        assert_eq!(moved.joint_turned, Some([false; 2]));
    }

    /// `Em20_Init` gives parts 2 and 3 a turn rate of 0x20 and a limit of
    /// 0x180 (their `+0x9C` and `+0xA0`), not the zombie's 0x60 and 0x200:
    /// toward a player a quarter turn off, each joint goes 0x20 a tick and
    /// stops at 0x180.
    #[test]
    fn the_dogs_neck_joints_turn_at_em20_inits_rate_within_its_limit() {
        let at = [Some([0, -1000, 0]); 2];
        let aside = [0, -1000, -3000];
        let neck = dog_neck(1, at, aside);
        assert_eq!((neck.turn[0], neck.turn_two), (0x20, Some(0x20)));
        let neck = dog_neck(11, at, aside);
        assert_eq!((neck.turn[0], neck.turn_two), (0x160, Some(0x160)));
        for calls in [12, 13, 40] {
            let neck = dog_neck(calls, at, aside);
            assert_eq!((neck.turn[0], neck.turn_two), (0x180, Some(0x180)));
        }
    }

    /// Each joint aims from its own `Workm.t` as the last draw left it
    /// (`Neck_Dir_ZY` on `+0x5C` of part `Neck_no`, 2 and then 3), so two
    /// joints drawn apart settle on different turns toward one point.
    #[test]
    fn each_of_the_dogs_neck_joints_aims_from_where_it_was_drawn() {
        let target = [3000, -1000, -1000];
        let neck = dog_neck(40, [Some([0, -1000, 0]), Some([1000, -1000, 0])], target);
        let aim = |from: [i32; 3]| neck_direction(from, target)[0] as i16;
        assert_eq!(neck.turn[0], aim([0, -1000, 0]));
        assert_eq!(neck.turn_two, Some(aim([1000, -1000, 0])));
        assert_ne!(Some(neck.turn[0]), neck.turn_two);
    }

    /// `Joint_move` makes a part's matrix from its pose, and `Rot_neck_em`
    /// makes the neck joints' again with their turns: once the dog's routine
    /// plays a frame without running `FUN_0045f5b0` (a hit's, its death's)
    /// the head is drawn without the turns, which are kept for the next tick
    /// it does. A tick that runs neither leaves the head as it was drawn.
    #[test]
    fn the_dogs_head_is_drawn_turned_until_its_next_joint_move() {
        let (at, aside) = ([Some([0, -1000, 0]); 2], [0, -1000, -3000]);
        let neck = dog_neck(3, at, aside);
        assert!(neck.two_turned);
        // Its neck's flag 1 holds the turn, and nothing makes the matrices again.
        let held = dog_neck_then(3, at, aside, |mover| {
            mover.work.neck.flags |= 1;
            mover.rot_neck_dog(Some(aside), at);
        });
        assert!(held.two_turned);
        assert_eq!((held.turn[0], held.turn_two), (0x60, Some(0x60)));
        // A frame played and then the neck, as the routines that turn it do.
        let turned = dog_neck_then(3, at, aside, |mover| {
            mover.joint_move_late(BLEND_STEP);
            mover.rot_neck_dog(Some(aside), at);
        });
        assert!(turned.two_turned);
        let played = dog_neck_then(3, at, aside, |mover| {
            mover.joint_move_late(BLEND_STEP);
        });
        assert!(!played.two_turned);
        assert_eq!((played.turn[0], played.turn_two), (0x60, Some(0x60)));
        let rest = Keyframe {
            offset: [0; 3],
            vertex: [0; 3],
            rotations: vec![[0, 5, 0]; 5],
        };
        let mut pose = rest.clone();
        neck.apply(&mut pose);
        let turned: Vec<i16> = pose.rotations.iter().map(|rotation| rotation[1]).collect();
        assert_eq!(turned, [5, 5, 0x65, 0x65, 5]);
        let neck = played;
        let mut pose = rest.clone();
        neck.apply(&mut pose);
        assert_eq!(pose, rest);
        assert_eq!((neck.turn[0], neck.turn_two), (0x60, Some(0x60)));
    }

    /// The hair faces the way `Op_PartsSort05` adds up: the body's yaw, part
    /// 0's, part 8's and, unless `Neck_flg`'s 1 leaves it out, the neck's
    /// turn. Sherry's leaves part 8 out.
    #[test]
    fn the_hair_faces_the_way_of_the_body_and_its_head() {
        let mut setup = Setup::new(0);
        setup.skeleton.relative = vec![[0; 3]; NECK_JOINT + 1];
        setup.skeleton.children = vec![vec![NECK_JOINT as u8]];
        let mut rotations = vec![[0; 3]; NECK_JOINT + 1];
        rotations[0] = [7, 100, 0];
        rotations[NECK_JOINT] = [9, 20, 0];
        let clip = Clip {
            frames: vec![ClipFrame::default()],
        };
        let pose = Keyframe {
            offset: [0; 3],
            vertex: [0; 3],
            rotations,
        };
        setup.player.angle = 1000;
        setup.work.neck.turn = [3, 0];
        let clips = vec![clip.clone(), clip.clone(), clip];
        let keyframes = vec![pose];
        let bank: (&[Clip], &[Keyframe]) = (&clips, &keyframes);
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            input: Input::default(),
            options: Options::default(),
            id: 1,
            life: 200,
            poisoned: false,
            stopped: false,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &[],
            enemies: 0,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        let mut yaws = |flags: u8| {
            setup.work.neck.flags = flags;
            pose_init(&mut setup.work, &mut setup.player, &tick);
            setup.work.hair_yaws
        };
        assert_eq!(yaws(0), [100, 23]);
        assert_eq!(yaws(1), [100, 20]);
        assert_eq!(hair_yaw(Some(Hair::Ponytail), [100, 23], 1000), 1123);
        assert_eq!(hair_yaw(Some(Hair::Waist), [100, 23], 1000), 1100);
        assert_eq!(hair_yaw(None, [100, 23], 1000), 1100);
    }

    /// `Pl_init` runs on a door and as the status screen closes: the hair
    /// stops ([`crate::hair2::Strands::init`]).
    #[test]
    fn pl_init_stops_the_hair() {
        let mut work = Work::default();
        for at in 0..4 {
            let parent = Matrix {
                m: rot_matrix([0; 3]),
                t: [at * 100, 0, 0],
            };
            work.hair.swing(Some(Hair::Ponytail), Some(parent), 50);
        }
        let mut stopped = work.hair.clone();
        stopped.init();
        assert_ne!(stopped, work.hair);
        assert_eq!(work.entering_room().hair, stopped);
        pl_init(&mut work);
        assert_eq!(work.hair, stopped);
    }

    #[test]
    fn pl_init_points_the_player_at_themself() {
        let mut work = Work {
            aim_target: Some(1),
            ..Work::default()
        };
        pl_init(&mut work);
        assert_eq!(work.aim_target, None);
    }

    /// `Pl_init` stands the player on the weapon bank's idle, not the body's:
    /// Claire's handgun's (keyframe 50) has her hips 15 units higher than
    /// her PLD's clip 2 and rolled, which puts her head where the original's
    /// is at a new game, through a door and after the get-item window.
    #[test]
    fn pl_init_poses_the_idle_of_the_weapons_bank() {
        let mut setup = Setup::new(0);
        setup.skeleton.relative = vec![[0; 3]; NECK_JOINT + 1];
        setup.skeleton.relative[0] = [0, -1709, 0];
        setup.skeleton.relative[NECK_JOINT] = [-21, -623, 0];
        setup.skeleton.children = vec![vec![NECK_JOINT as u8]];
        setup.player.pos = [18802, 0, -2932];
        setup.player.angle = 2048;
        let idle = |offset: i16, roll: i16, keyframe: u16| {
            let mut rotations = vec![[0; 3]; NECK_JOINT + 1];
            rotations[0] = [0, 0, roll];
            let clip = Clip {
                frames: vec![ClipFrame {
                    keyframe,
                    ..ClipFrame::default()
                }],
            };
            let pose = Keyframe {
                offset: [0, offset, 0],
                vertex: [0; 3],
                rotations,
            };
            (vec![Clip::default(), Clip::default(), clip], pose)
        };
        let (pld_clips, pld_pose) = idle(-1708, 4077, 0);
        let (weapon_clips, weapon_pose) = idle(-1723, 4077, 1);
        let keyframes = vec![pld_pose, weapon_pose.clone()];
        assert_eq!(idle_pose(&weapon_clips, &keyframes), Some(&weapon_pose));
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: (&pld_clips, &keyframes),
                weapon: (&weapon_clips, &keyframes),
                room: (&pld_clips, &keyframes),
                held: (&pld_clips, &keyframes),
            },
            input: Input::default(),
            options: Options::default(),
            id: 1,
            life: 200,
            poisoned: false,
            stopped: false,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &[],
            enemies: 0,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        // A turned pose's `Workm`s, as the status screen's open left them.
        let stale = Matrix {
            m: rot_matrix([0, 1024, 0]),
            t: [1, 2, 3],
        };
        setup.work.parts = vec![Some(stale); 16];
        pose_init(&mut setup.work, &mut setup.player, &tick);
        assert_eq!(setup.work.parts_at, Some(setup.player.pos));
        assert!(setup.work.parts.iter().flatten().next().is_some());
        assert!(
            !setup.work.parts.contains(&Some(stale)),
            "the parts are on the reset pose"
        );
        let [x, y, z] = setup.work.neck.position.expect("a head on the pose");
        // The original's at Claire's new game: 18841, -2346, -2932.
        assert_eq!((x - 18802, y, z), (39, -2346, -2932));
    }

    /// `FUN_0046acf0`'s second step: six bloods on parts 3 to 5, rows 1, 2
    /// and 1 toward 0x536 and rows 2, 0 and 0 a quarter round, each at its
    /// part's point; there is no fourth step.
    #[test]
    fn the_alligators_drag_bleeds_on_three_parts_a_step() {
        let mut setup = Setup::new(0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; 7];
        }
        setup.skeleton.relative = std::iter::once([0; 3])
            .chain(std::iter::repeat_n([0, -100, 0], 6))
            .collect();
        setup.skeleton.children = (1..7u8).map(|child| vec![child]).collect();
        setup.skeleton.children.push(Vec::new());
        setup.player.pos = [1000, 0, 2000];
        setup.player.angle = 0;
        let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            input: Input::default(),
            options: Options::default(),
            id: 0,
            life: 200,
            poisoned: false,
            stopped: false,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &setup.neck_targets,
            enemies: setup.neck_targets.len() as u8,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        let mut mover = Mover::new(&mut setup.work, &mut setup.player, &tick);
        mover.em23_drag_blood(1);
        let calls: Vec<_> = std::mem::take(&mut mover.work.effects)
            .iter()
            .map(|call| (call.kind, call.row, call.size, call.dir, call.at))
            .collect();
        let (near, far) = ([1000, -100, 2000], [1000, -300, 2000]);
        assert_eq!(
            calls,
            [
                (0, 1, 0x1800, 0x536, near),
                (0, 2, 0x1000, 0x536, near),
                (0, 1, 0x1800, 0x536, far),
                (0, 2, 0x2000, 0x936, near),
                (0, 0, 0x1800, 0x936, near),
                (0, 0, 0x1000, 0x936, far),
            ]
        );
        mover.em23_drag_blood(3);
        assert!(mover.work.effects.is_empty());
    }

    /// `FUN_0046a710`'s drag into the jaws plays the alligator's clip 0 from
    /// its frame 3 (the banks `FUN_0046a710` is given), not the weapon's: the
    /// head of `alligator_drag_40a`'s player is thrown about by it. Caught at
    /// the corridor's end, the player stands on its own clip 2 (`0x46A76E`)
    /// until the alligator sets its `Timer0`, and then plays the alligator's.
    #[test]
    fn the_alligator_drags_the_player_in_and_takes_it_on_their_own_clips() {
        let held_on = |routine: [u8; 4]| {
            let mut setup = Setup::new(0);
            setup.player.pos = [1000, 0, 0];
            setup.work.bank = Bank::Weapon;
            setup.work.routine = routine;
            let mut rnd = crate::zombie2::Rnd(0x1234);
            let mut life = -1;
            let mut held = Held {
                holder: [0; 3],
                holder_angle: 0,
                holder_aim: 0,
                holder_id: crate::zombie2::ALLIGATOR_ID,
                holder_move_cnt: 0,
                holder_grip: None,
                holder_slot: None,
                work0: [0; 3],
                splayer: [0; 2],
                draw_buffer: 0,
                rnd: &mut rnd,
                life: &mut life,
                released: false,
                die: false,
                knocks: 0,
            };
            setup.with_mover(|mover| {
                mover.em23_held(&mut held);
                let first = (mover.work.bank, mover.work.move_no);
                let sounds = mover.work.sounds.clone();
                mover.work.timers[0] = 1;
                mover.em23_held(&mut held);
                mover.em23_held(&mut held);
                (first, sounds, (mover.work.bank, mover.work.move_no))
            })
        };
        let (dragged, sounds, _) = held_on([5, 1, 0, 0]);
        assert_eq!(dragged, (Bank::Held, 0));
        assert_eq!(sounds, [0x403_0001]);
        let (caught, sounds, taken) = held_on([5, 0, 0, 0]);
        assert_eq!(caught, (Bank::Pld, 2));
        assert!(sounds.is_empty());
        assert_eq!(taken, (Bank::Held, 1));
    }

    /// The turns that add a half to the player's facing leave the whole word:
    /// the one a hold from behind starts with (`FUN_0045a880`), and the one a
    /// crawling zombie's lets go with (`FUN_0045aca0`'s step 6); so does
    /// arklay's quick turn, eight steps of 0x100 (#1208).
    #[test]
    fn the_half_turns_and_the_quick_turn_keep_the_whole_word() {
        let hold = |low: bool, routine: [u8; 4], angle: u16| {
            let mut setup = Setup::new(0);
            setup.player.angle = angle;
            setup.work.bank = Bank::Held;
            setup.work.routine = routine;
            let mut rnd = crate::zombie2::Rnd(0x1234);
            let mut life = 100;
            let mut held = Held {
                // Along +x, the way 0 faces.
                holder: [1000, 0, 0],
                holder_angle: 0,
                holder_aim: 0,
                holder_id: 0x10,
                holder_move_cnt: 0,
                holder_grip: None,
                holder_slot: Some(3),
                work0: [0; 3],
                splayer: [0; 2],
                draw_buffer: 0,
                rnd: &mut rnd,
                life: &mut life,
                released: false,
                die: false,
                knocks: 0,
            };
            setup.player.pos = [0; 3];
            setup.with_mover(|mover| match low {
                true => mover.held_low(&mut held),
                false => mover.held_standing(&mut held),
            });
            setup.player.angle
        };
        // The start turns to the holder first; within the turn's reach the
        // word is the holder's way, 0.
        assert_eq!(hold(false, [5, 1, 0, 0], 0xFFF0), 0x800);
        // From a facing a full turn up, the turn lands on 0 as well.
        assert_eq!(hold(false, [5, 0, 0, 0], 0xFFF0), 0);
        // Letting go of the legs from behind turns the player round.
        assert_eq!(hold(true, [5, 1, 6, 0], 0xFD0), 0x17D0);
        assert_eq!(
            hold(true, [5, 1, 6, 0], 0xFC40),
            0x440,
            "a negative one wraps"
        );
        assert_eq!(
            hold(true, [5, 0, 6, 0], 0xFD0),
            0xFD0,
            "from the front, none"
        );

        let mut setup = Setup::new(0);
        setup.player.angle = 0xF80;
        setup.work.routine = [MODE_MOVE, MOVE_QUICK_TURN, 0, 0];
        for step in 1..=8 {
            setup.with_mover(|mover| mover.mv_quick_turn());
            assert_eq!(setup.player.angle, 0xF80 + step * 0x100);
        }
    }

    /// `Snd_se_walk` in water: the footfall plays the water's sound, and three
    /// ripples (`Esp_call` kind 0x1a) start on part 1 at the water's level.
    #[test]
    fn a_footfall_in_water_starts_three_ripples() {
        let mut setup = Setup::new(0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; 2];
        }
        setup.skeleton.relative = vec![[0; 3], [0, -900, 0]];
        setup.skeleton.children = vec![vec![1], Vec::new()];
        setup.player.pos = [1000, 0, 2000];
        setup.player.angle = 0x100;
        setup.work.water = -180;
        setup.work.now_seq = FRAME_FOOTSTEP;
        setup.player.take_footsteps();
        let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            input: Input::default(),
            options: Options::default(),
            id: 0,
            life: 200,
            poisoned: false,
            stopped: false,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &setup.neck_targets,
            enemies: setup.neck_targets.len() as u8,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        let mut mover = Mover::new(&mut setup.work, &mut setup.player, &tick);
        mover.footstep(0);
        let effects = std::mem::take(&mut mover.work.effects);
        let calls: Vec<_> = effects
            .iter()
            .map(|call| (call.kind, call.row, call.size, call.dir, call.at[1]))
            .collect();
        assert_eq!(
            calls,
            [
                (0x1A, 0, 0xE00, 0x100, -180),
                (0x1A, 0, 0xC00, 0x500, -180),
                (0x1A, 0, 0xC00, 0xD00, -180),
            ]
        );
        let steps = mover.player.take_footsteps();
        assert_eq!(steps.len(), 1);
        assert!(steps[0].water);
        // Out of the water the same footfall starts nothing.
        mover.work.water = 0;
        mover.footstep(0);
        assert!(mover.work.effects.is_empty());
        let left = mover.player.take_footsteps()[0];
        assert!(!left.water && !left.right);
        // The frame's other bit is the right foot, and a landing's second
        // step is the right foot's.
        mover.work.now_seq = FRAME_FOOTSTEP | FRAME_FOOTSTEP_ALT;
        mover.footstep(0);
        assert!(mover.player.take_footsteps()[0].right);
        mover.work.move_cnt = 6;
        mover.land();
        let landed = mover.player.take_footsteps();
        assert_eq!(landed.len(), 1);
        assert!(landed[0].right && landed[0].sound_type == 1);
        // A walker who isn't the player (a partner, a scene's character) has
        // its ripples headed by the player's angle, not its own.
        let tick = Tick {
            player_angle: Some(0xE80),
            ..tick
        };
        setup.work.water = -180;
        setup.work.now_seq = FRAME_FOOTSTEP;
        let mut mover = Mover::new(&mut setup.work, &mut setup.player, &tick);
        mover.footstep(0);
        let dirs: Vec<_> = mover.work.effects.iter().map(|call| call.dir).collect();
        assert_eq!(dirs, [0xE80, 0x1280, 0x1A80]);
    }

    /// `Pl_water` in the aim: on odd frames up to 5, while the water is above
    /// the ground, four rings at the water's level, each drawing `Rnd` for
    /// its turn and its size.
    #[test]
    fn the_aim_splashes_four_rings_on_odd_frames_in_water() {
        let mut setup = Setup::new(0);
        setup.player.pos = [1000, 0, 2000];
        setup.player.angle = 0x100;
        setup.work.water = -180;
        let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            input: Input::default(),
            options: Options::default(),
            id: 0,
            life: 200,
            poisoned: false,
            stopped: false,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &setup.neck_targets,
            enemies: setup.neck_targets.len() as u8,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        let mut mover = Mover::new(&mut setup.work, &mut setup.player, &tick);
        mover.work.move_cnt = 2;
        let drawn = mover.drawn_parts();
        mover.aim_splashes(300, &drawn);
        assert!(
            mover.work.effects.is_empty(),
            "an even frame splashes nothing"
        );
        mover.work.move_cnt = 3;
        let drawn = mover.drawn_parts();
        mover.aim_splashes(300, &drawn);
        let mut rnd = crate::zombie2::Rnd::default();
        let mut expected = rnd;
        let draws: Vec<u16> = (0..8).map(|_| u16::from(expected.draw())).collect();
        mover.work.water_draws(&mut rnd);
        assert_eq!(rnd, expected);
        let calls: Vec<_> = mover
            .work
            .effects
            .iter()
            .map(|call| (call.kind, call.row, call.size, call.dir as u16, call.at[1]))
            .collect();
        let ring = |n: usize, base: u16| {
            let dir = (0x100 + n as u16 * 0x400).wrapping_sub(draws[n * 2] * 4);
            (0x1A, 0, draws[n * 2 + 1] * 4 + base, dir, -180)
        };
        assert_eq!(
            calls,
            [
                ring(0, 0x818),
                ring(1, 0x818),
                ring(2, 0xC00),
                ring(3, 0xC00)
            ]
        );
        mover.work.move_cnt = 7;
        mover.work.effects.clear();
        let drawn = mover.drawn_parts();
        mover.aim_splashes(300, &drawn);
        assert!(mover.work.effects.is_empty(), "nor does a frame past 5");
    }

    #[test]
    fn tofu_reddens_as_he_is_hurt_and_the_poison_adds_blue() {
        let mut work = Work::default();
        let colour = |work: &mut Work, life: i16| {
            tofu_colour(work, crate::game::pl_change2::TOFU, life, 400);
            work.part_rgb[0]
        };
        work.move_cnt = 1;
        assert_eq!(colour(&mut work, 400), 0x80_8080);
        assert_eq!(colour(&mut work, 220), 0x46_4680);
        assert_eq!(colour(&mut work, 0), 0x80);
        assert_eq!(colour(&mut work, -1), 0x80);
        // The poison steps on the even counts, up to 0x40, and back.
        work.poisoned = true;
        assert_eq!(colour(&mut work, 400), 0x80_8080);
        work.move_cnt = 2;
        assert_eq!(colour(&mut work, 400), 0x81_8080);
        assert_eq!(colour(&mut work, -1), 0x02_0080);
        for _ in 0..0x50 {
            colour(&mut work, 400);
        }
        assert_eq!(colour(&mut work, 220), 0x86_4680);
        work.poisoned = false;
        assert_eq!(colour(&mut work, 220), 0x85_4680);
        // A room's load keeps the colour and the byte.
        work.poisoned = true;
        colour(&mut work, 220);
        let loaded = work.entering_room();
        assert_eq!(loaded.part_rgb, work.part_rgb);
        assert_eq!((loaded.tofu_poison, work.tofu_poison), (0x40, 0x40));
        // No one else is coloured.
        let mut leon = Work::default();
        tofu_colour(&mut leon, 0, 1, 200);
        assert_eq!(leon.part_rgb[0], DEFAULT_PART_RGB);
    }

    #[test]
    fn part_tint_scales_from_0x80() {
        assert_eq!(part_tint(0x0080_8080), [255; 3]);
        assert_eq!(part_tint(0x0070_7070), [224; 3]);
        assert_eq!(part_tint(0), [0; 3]);
        assert_eq!(part_tint(0x0000_00FF), [255, 0, 0]);
        assert_eq!(part_tint(0x0001_207F), [254, 64, 2]);
    }

    #[test]
    fn parts_set_writes_a_parts_colour() {
        let mut work = Work::default();
        parts_set(&mut work, 3, 0, 0x7070, false);
        assert_eq!(work.part_rgb[3], 0x0080_7070);
        parts_set(&mut work, 3, 1, 0x70, false);
        assert_eq!(work.part_rgb[3], 0x0070_7070);
        assert!(
            work.part_rgb
                .iter()
                .enumerate()
                .all(|(n, &rgb)| n == 3 || rgb == DEFAULT_PART_RGB)
        );
        parts_set(&mut work, 4, 0, 0x1234, true);
        parts_set(&mut work, 4, 1, 0x77, true);
        assert_eq!(work.part_rgb[4], 0x0005_0505);
        parts_set(&mut work, -1, 0, 0, false);
        parts_set(&mut work, 40, 2, 0, false);
        for case in 3..=6 {
            parts_set(&mut work, 5, case, 0, false);
        }
        assert_eq!(work.hidden_parts, 0);
        assert_eq!(work.part_rgb[5], DEFAULT_PART_RGB);
    }

    #[test]
    fn parts_set_hides_and_shows_a_part() {
        let mut work = Work::default();
        set_part_flags(&mut work, 11, 0);
        assert_eq!(work.hidden_parts, 1 << 11);
        set_part_flags(&mut work, 11, 1);
        assert_eq!(work.hidden_parts, 0);
    }

    /// Case 2 writes the whole low word of `Be_flg`: with `0x4000` the part
    /// is composed and not drawn, with `0x8000` it is culled by its own place,
    /// and a write without them shows the part again.
    #[test]
    fn parts_set_writes_a_parts_unseen_bit_with_its_first() {
        let mut work = Work::default();
        set_part_flags(&mut work, 6, 0x4001);
        assert_eq!((work.hidden_parts, work.unseen_parts), (0, 1 << 6));
        set_part_flags(&mut work, 6, 1);
        assert_eq!((work.hidden_parts, work.unseen_parts), (0, 0));
        set_part_flags(&mut work, 6, 0x8001);
        assert_eq!((work.unseen_parts, work.own_view_parts), (0, 1 << 6));
        assert_eq!(work.own_light_parts, 0);
        set_part_flags(&mut work, 6, 0x9001u16);
        assert_eq!(work.own_light_parts, 1 << 6, "`0x1000`");
        assert_eq!(work.own_view_parts, 1 << 6);
        work.unseen_parts = 0x3FFFF;
        set_part_flags(&mut work, 6, 0);
        assert_eq!(work.own_view_parts, 0);
        assert_eq!(work.hidden_parts, 1 << 6);
        assert_eq!(work.unseen_parts, 0x3FFFF & !(1 << 6));
    }

    #[test]
    fn a_characters_shadow_follows_spl_inits_table() {
        assert_eq!(character_shadow(0x48), (500, 600));
        assert_eq!(character_shadow(0x41), (0x1A4, 0x208));
        assert_eq!(character_shadow(0x4F), (0x172, 0x1CC));
    }

    /// `Em20_Init` pushes `0x25804B0` to `Kage_work_set` (`0x45C1BC`): the
    /// dog's halves are wider than the default's, as the zombie's
    /// `0x2580190` (`0x451F8F`) gives it `(0x190, 0x258)`.
    #[test]
    fn a_dogs_shadow_is_em20_inits() {
        assert_eq!(character_shadow(0x20), (0x4B0, 0x258));
    }

    /// `pSin_parts_ptr[0].Pos_y`, which `Em10Dm02`'s bounce reads, is the
    /// root's height as `J_seq` leaves it: scaled by the body's `+0x1de`,
    /// then blended with the last scaled height, not the pose's own.
    #[test]
    fn the_roots_height_a_script_reads_is_scaled_and_blended() {
        let mut setup = Setup::new(0);
        setup.keyframes[0].offset = [0, -1681, 0];
        setup.keyframes[1].offset = [0, -1700, 0];
        setup.work.parts0_y = 0xE66;
        setup.work.bank = Bank::Pld;
        let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            input: Input::default(),
            options: Options::default(),
            id: 0,
            life: 200,
            poisoned: false,
            stopped: false,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &[],
            enemies: 0,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        let mut mover = Mover::new(&mut setup.work, &mut setup.player, &tick);
        mover.work.move_no = 0;
        mover.work.move_cnt = 0;
        mover.work.hokan = 0;
        mover.joint_move_late(0x80);
        // -1681 * 0xE66 >> 12.
        assert_eq!(mover.root_y(), -1513);
        mover.work.hokan = 31;
        mover.joint_move_late(0x80);
        // -1700 scaled is -1530; 31 * 0x80 of -1513 and the rest of -1530.
        assert_eq!(mover.root_y(), -1514);
    }

    /// A scene character's head follows its pose only up to `Neck_no`'s limits
    /// (0x138 of pitch), at the rate its part's memory held: Irons's 0x86
    /// takes a pose of 350 (room 308's clip 2) back at once, Ada's 0x10 in
    /// steps.
    #[test]
    fn a_scene_characters_head_is_held_to_its_limits() {
        let turn = |id: u8, pitch: i16| {
            let mut setup = Setup::new(0);
            for keyframe in &mut setup.keyframes {
                keyframe.rotations = vec![[0; 3]; NECK_JOINT + 1];
                keyframe.rotations[NECK_JOINT][2] = pitch;
            }
            let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
            let tick = Tick {
                room: &setup.room,
                skeleton: &setup.skeleton,
                morphs: &[],
                banks: Banks {
                    pld: bank,
                    weapon: bank,
                    room: bank,
                    held: bank,
                },
                input: Input::default(),
                options: Options::default(),
                id,
                life: 200,
                poisoned: false,
                stopped: false,
                weapon: setup.weapon,
                necks: [None; NECK_WORKS],
                targets: &[],
                neck_targets: &[],
                enemies: 0,
                pushing: false,
                objects: &[],
                bodies: &[],
                key_trg: 0,
                player_angle: None,
            };
            setup.work.neck.rates = character_neck_rates(id, |_| false);
            spl_init(&mut setup.work, &mut setup.player, &tick, 0x5000, false);
            let turned = setup.work.neck.turn;
            // `Spl_Init` leaves the rates a `plc_neck` gave before it.
            setup.work.neck.rates = [1, 2];
            spl_init(&mut setup.work, &mut setup.player, &tick, 0x5000, false);
            assert_eq!(setup.work.neck.rates, [1, 2]);
            turned
        };
        assert_eq!(turn(0x40, 350), [0, 0x138 - 350]);
        assert_eq!(turn(0x40, -350), [0, 350 - 0x138]);
        assert_eq!(turn(0x40, 300), [0, 0], "within its limits");
        assert_eq!(turn(0x41, 350), [0, -0x10]);
        // Leon's on the floor of room 404 (clip 0x11).
        assert_eq!(turn(0x50, 388), [0, 0x138 - 388]);
    }

    /// Part 8's `+0xA4` and `+0xA5` as `Emd_load` leaves them, which are bytes
    /// of the EMD it reads: Leon's and Claire's go by their clothes too.
    #[test]
    fn a_scene_characters_neck_rates_are_its_files() {
        let plain = |id: u8| character_neck_rates(id, |_| false);
        let rates: Vec<u16> = (0x40..=0x5A)
            .map(|id| u16::from_be_bytes(plain(id)))
            .collect();
        assert_eq!(
            rates,
            [
                0x0D86, 0x1E10, 0x3387, 0x1E10, 0x36A3, 0x0BC9, 0x36A3, 0x7970, 0x7A43, 0x7970,
                0x7B62, 0x0AE4, 0, 0, 0, 0x06D8, 0x68EC, 0x31CE, 0, 0, 0x68EC, 0x18DF, 0, 0,
                0x10A9, 0x1CCA, 0x377F
            ]
        );
        assert_eq!((plain(0x3F), plain(0x5B)), ([0; 2], [0; 2]));
        let dressed = |id: u8, flags: &[u8]| character_neck_rates(id, |flag| flags.contains(&flag));
        assert_eq!(dressed(0x50, &[5]), [0x10, 0xA9]);
        assert_eq!(dressed(0x54, &[5, 15]), [0x37, 0x7F], "15 is read after 5");
        assert_eq!(dressed(0x51, &[5, 15]), [0x31, 0xCE]);
        assert_eq!(dressed(0x55, &[6]), [0x1C, 0xCA]);
        assert_eq!(dressed(0x50, &[6]), [0x68, 0xEC]);
        assert_eq!(dressed(0x40, &[5, 6, 15]), [0x0D, 0x86]);
    }

    /// `pl_mv05_w1_t2` runs `Weapon_at_ck` before `Pl_water`, so a Beretta
    /// hit's two `Rnd`s come before the splash's. From 0x1234 they are 88
    /// and 160 (the magnum's row, as weapon 6) and the splash's is 49.
    #[test]
    fn a_beretta_hits_draws_come_before_the_splashes() {
        let mut work = Work {
            hit: Some(crate::weapon2::Hit {
                slot: 1,
                id: 0x10,
                weapon: BERETTA,
                high: false,
                band: 1,
                region: 2,
                damage: 15,
                stun: 2,
                count: 5,
                flags: 0x12,
            }),
            effects: vec![EffectCall {
                kind: 0x1A,
                row: 0,
                size: 0,
                dir: 0,
                at: [0; 3],
                motion: None,
                on: None,
                turn: None,
                generation: None,
            }],
            water_draws: vec![WaterDraw {
                effect: 0,
                kind: Draw::Hand,
            }],
            ..Work::default()
        };
        let mut rnd = crate::zombie2::Rnd(0x1234);
        work.shot_draws(&mut rnd, false, 0x118);
        let hit = work.hit.unwrap();
        assert_eq!(
            (hit.weapon, hit.damage, hit.stun, hit.count),
            (6, 900, 1, 15)
        );
        assert_eq!(work.effects[0].size, 49 * 4 + 0x60C);
    }

    #[test]
    fn a_bodys_height_scales_its_first_part_rounding_down() {
        let mut work = Work {
            parts0_y: i32::from(CHARACTER_PARTS0_Y[0x48 - 0x40]),
            ..Work::default()
        };
        let mut pose = Keyframe {
            offset: [7, -1681, 9],
            ..Keyframe::default()
        };
        work.neck.turn = [0; 2];
        work.apply_to_pose(&crate::anim::AnimPlayer::new(0), &mut pose);
        assert_eq!(pose.offset, [7, -1782, 9]);
    }

    #[test]
    fn the_push_routine_squares_the_heading_then_walks() {
        let up = Input {
            up: true,
            ..Input::default()
        };
        let mut setup = Setup::new(0);
        setup.work.routine = [MODE_MOVE, MOVE_FORWARD, 1, 0];
        setup.player.angle = 1100;
        setup.pushing = true;
        // `pl_br_01` takes the bit with forward held, over a held run too.
        setup.tick(Input { run: true, ..up }, 200);
        assert_eq!(setup.work.routine[..2], [MODE_MOVE, MOVE_PUSH]);
        assert_eq!(
            (setup.work.bank, setup.work.move_no),
            (Bank::Weapon, WALK_CLIPS[0])
        );
        // A quarter of `Cdir_y`'s low bits a tick, until square.
        let mut angles = vec![setup.player.angle];
        while setup.work.routine[2] == 1 {
            setup.tick(up, 200);
            angles.push(setup.player.angle);
        }
        assert_eq!(angles, [1081, 1067, 1057, 1024]);
        // The brace, motion 7 of the player's own, to its end.
        let mut ticks = 0;
        while setup.work.routine[2] < 4 {
            setup.tick(up, 200);
            ticks += 1;
            assert_eq!(
                (setup.work.bank, setup.work.move_no),
                (Bank::Pld, PUSH_BRACE_CLIP)
            );
            assert!(ticks < 20);
        }
        // Then motion 8, with the room's sound 4 on its second tick.
        setup.tick(up, 200);
        assert_eq!(setup.work.routine[2], 5);
        assert_eq!(setup.work.move_no, PUSH_CLIP);
        assert!(!setup.work.sounds.iter().any(|s| *s == PUSH_SOUND));
        setup.tick(up, 200);
        assert!(setup.work.sounds.iter().any(|s| *s == PUSH_SOUND));
        // Forward let go: motion 7 backward and sound 0, then the stand.
        setup.work.sounds.clear();
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.routine[2], 6);
        assert!(setup.work.sounds.iter().any(|s| *s == PUSH_END_SOUND));
        assert_eq!(setup.work.move_no, PUSH_BRACE_CLIP);
        let mut ticks = 0;
        while setup.work.routine[1] == MOVE_PUSH {
            setup.tick(Input::default(), 200);
            ticks += 1;
            assert!(ticks < 20);
        }
        assert_eq!(setup.work.routine[1], MOVE_IDLE);
    }

    #[test]
    fn the_push_ends_when_the_object_stops_giving_way() {
        let up = Input {
            up: true,
            ..Input::default()
        };
        let mut setup = Setup::new(0);
        setup.work.routine = [MODE_MOVE, MOVE_PUSH, 5, 0];
        setup.work.bank = Bank::Pld;
        setup.work.move_no = PUSH_CLIP;
        setup.pushing = true;
        setup.tick(up, 200);
        assert_eq!(setup.work.routine[2], 5);
        setup.pushing = false;
        setup.tick(up, 200);
        assert_eq!(setup.work.routine[2], 6);
    }

    #[test]
    fn the_neck_stays_within_its_limits() {
        let mut setup = Setup::new(0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; NECK_JOINT + 1];
        }
        plc_neck(&mut setup.work, 2, [0, 0x7ff, -0x7ff], [0xff, 0xff]);
        for _ in 0..10 {
            setup.tick(Input::default(), 200);
        }
        assert_eq!(
            setup.work.neck.turn,
            [NECK_LIMITS[0] as i16, -NECK_LIMITS[1] as i16]
        );
    }

    impl Setup {
        fn new(step: i16) -> Self {
            let room = RoomState::default();
            let (clips, keyframes) = bank(10, 8, step);
            Self {
                work: Work::default(),
                player: player::spawn(RoomId::parse("1000").unwrap(), &room),
                room,
                skeleton: Skeleton::default(),
                weapon: Weapon::default(),
                clips,
                keyframes,
                neck_targets: Vec::new(),
                targets: Vec::new(),
                enemies: None,
                pushing: false,
                last_key: 0,
                objects: Vec::new(),
                bodies: Vec::new(),
                rnd: crate::zombie2::Rnd::default(),
                id: 0,
                options: Options::default(),
            }
        }

        /// A tick with no stop: `Key_trg` is what `input` adds to the last
        /// tick's keys.
        fn tick(&mut self, input: Input, life: i32) -> Option<u8> {
            let key = key_word(&input);
            let key_trg = key & !std::mem::replace(&mut self.last_key, key);
            self.tick_trg(input, key_trg, life)
        }

        /// `f` on a [`Mover`] of this setup, on a tick with no input.
        fn with_mover<R>(&mut self, f: impl FnOnce(&mut Mover<'_, '_>) -> R) -> R {
            let bank = (self.clips.as_slice(), self.keyframes.as_slice());
            let tick = Tick {
                room: &self.room,
                skeleton: &self.skeleton,
                morphs: &[],
                banks: Banks {
                    pld: bank,
                    weapon: bank,
                    room: bank,
                    held: bank,
                },
                input: Input::default(),
                options: Options::default(),
                id: self.id,
                life: 200,
                poisoned: false,
                stopped: false,
                weapon: self.weapon,
                necks: [None; NECK_WORKS],
                targets: &self.targets,
                neck_targets: &self.neck_targets,
                enemies: 0,
                pushing: false,
                objects: &self.objects,
                bodies: &self.bodies,
                key_trg: 0,
                player_angle: None,
            };
            f(&mut Mover::new(&mut self.work, &mut self.player, &tick))
        }

        /// A tick whose `Pad_set` gave `key_trg`.
        fn tick_trg(&mut self, input: Input, key_trg: u16, life: i32) -> Option<u8> {
            let bank = (self.clips.as_slice(), self.keyframes.as_slice());
            let tick = Tick {
                room: &self.room,
                skeleton: &self.skeleton,
                morphs: &[],
                banks: Banks {
                    pld: bank,
                    weapon: bank,
                    room: bank,
                    held: bank,
                },
                input,
                options: self.options,
                id: self.id,
                life,
                poisoned: false,
                stopped: false,
                weapon: self.weapon,
                necks: [None; NECK_WORKS],
                targets: &self.targets,
                neck_targets: &self.neck_targets,
                enemies: self.enemies.unwrap_or(self.neck_targets.len() as u8),
                pushing: self.pushing,
                objects: &self.objects,
                bodies: &self.bodies,
                key_trg,
                player_angle: None,
            };
            player_move(&mut self.work, &mut self.player, &tick, &mut self.rnd)
        }

        /// [`seed_pose`] in this setup's banks.
        fn seed(&mut self) {
            let bank = (self.clips.as_slice(), self.keyframes.as_slice());
            let tick = Tick {
                room: &self.room,
                skeleton: &self.skeleton,
                morphs: &[],
                banks: Banks {
                    pld: bank,
                    weapon: bank,
                    room: bank,
                    held: bank,
                },
                input: Input::default(),
                options: Options::default(),
                id: 0,
                life: 200,
                poisoned: false,
                stopped: false,
                weapon: self.weapon,
                necks: [None; NECK_WORKS],
                targets: &[],
                neck_targets: &self.neck_targets,
                enemies: 0,
                pushing: false,
                objects: &[],
                bodies: &[],
                key_trg: 0,
                player_angle: None,
            };
            seed_pose(&mut self.work, &mut self.player, &tick);
        }

        /// [`Mover::joint_trans2`] in this setup.
        fn joint_trans2(&mut self, hidden: u32, parts: &mut Vec<Option<Matrix>>) {
            let bank = (self.clips.as_slice(), self.keyframes.as_slice());
            let tick = Tick {
                room: &self.room,
                skeleton: &self.skeleton,
                morphs: &[],
                banks: Banks {
                    pld: bank,
                    weapon: bank,
                    room: bank,
                    held: bank,
                },
                input: Input::default(),
                options: Options::default(),
                id: 0,
                life: 200,
                poisoned: false,
                stopped: false,
                weapon: self.weapon,
                necks: [None; NECK_WORKS],
                targets: &[],
                neck_targets: &self.neck_targets,
                enemies: 0,
                pushing: false,
                objects: &[],
                bodies: &[],
                key_trg: 0,
                player_angle: None,
            };
            let mover = Mover {
                work: &mut self.work,
                player: &mut self.player,
                tick: &tick,
                rnd: crate::zombie2::Rnd::default(),
                arrived: None,
                stairs: None,
                scene_climb: None,
            };
            mover.joint_trans2(hidden, parts);
        }
    }

    #[test]
    fn a_hidden_part_keeps_last_ticks_matrix() {
        let mut setup = Setup::new(0);
        setup.skeleton.relative = vec![[0; 3], [100, 0, 0], [0, 50, 0]];
        setup.skeleton.children = vec![vec![1], vec![2], vec![]];
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; 3];
        }
        setup.seed();
        let start = setup.player.pos;
        let at = |parts: &[Option<Matrix>], part: usize| parts[part].unwrap().t;
        let mut parts = Vec::new();
        setup.joint_trans2(0, &mut parts);
        assert_eq!(parts.len(), 3);
        let part1 = at(&parts, 1);
        assert_eq!(at(&parts, 2), [part1[0], part1[1] + 50, part1[2]]);
        setup.player.pos[0] += 1000;
        setup.joint_trans2(1 << 1, &mut parts);
        assert_eq!(at(&parts, 0)[0], start[0] + 1000, "the root moves");
        assert_eq!(at(&parts, 1), part1, "the hidden part stays");
        assert_eq!(
            at(&parts, 2),
            [part1[0], part1[1] + 50, part1[2]],
            "on the stale parent"
        );
        setup.joint_trans2(0, &mut parts);
        assert_eq!(at(&parts, 1)[0], part1[0] + 1000);
    }

    #[test]
    fn a_new_games_joints_start_on_the_idle_frame_it_shows() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(IDLE_CLIPS[0] as usize + 1, 4, 0);
        for (index, keyframe) in setup.keyframes.iter_mut().enumerate() {
            keyframe.rotations = vec![[index as i16 * 10, 0, 0]; 2];
        }
        assert!(setup.player.anim.applied_pose().is_none());
        setup.seed();
        // `Pl_init`'s frame, the idle clip's first.
        assert_eq!(
            setup.player.anim.applied_pose(),
            Some(setup.keyframes[0].clone())
        );
        // Whatever clip and count a script has set by then (`plc_motion`,
        // `plc_cnt`): the joints still hold `Pl_init`'s frame.
        let mut scripted = Setup::new(0);
        (scripted.clips, scripted.keyframes) = (setup.clips.clone(), setup.keyframes.clone());
        scripted.work.move_no = 1;
        scripted.work.move_cnt = 3;
        scripted.seed();
        assert_eq!(
            scripted.player.anim.applied_pose(),
            Some(setup.keyframes[0].clone())
        );
        // A door keeps the pose the last room left.
        setup.work = setup.work.entering_room();
        setup
            .player
            .anim
            .set_applied_pose(Some(setup.keyframes[3].clone()));
        setup.seed();
        assert_eq!(
            setup.player.anim.applied_pose(),
            Some(setup.keyframes[3].clone())
        );
    }

    /// Runs a dead player's hold until `done`, or panics.
    fn run_held(setup: &mut Setup, life: &mut i16, done: impl Fn(&Work) -> bool) {
        run_held_by(setup, life, 0x10, done);
    }

    /// Runs a hold by an enemy of id `holder_id` until `done`, or panics.
    fn run_held_by(setup: &mut Setup, life: &mut i16, holder_id: u8, done: impl Fn(&Work) -> bool) {
        let mut rnd = crate::zombie2::Rnd::default();
        run_held_with(setup, life, holder_id, &mut rnd, done);
    }

    /// [`run_held_by`] drawing from `rnd`.
    fn run_held_with(
        setup: &mut Setup,
        life: &mut i16,
        holder_id: u8,
        rnd: &mut crate::zombie2::Rnd,
        done: impl Fn(&Work) -> bool,
    ) {
        run_held_at(setup, life, holder_id, [[0; 3]; 2], rnd, done);
    }

    /// A hold by one of G5's tentacles, which stands at `9000, 0, 9000`
    /// with the body (`enemy_work[0]`) at the room's origin.
    fn run_held_by_arm(setup: &mut Setup, life: &mut i16, done: impl Fn(&Work) -> bool) {
        let mut rnd = crate::zombie2::Rnd::default();
        let places = [[9000, 0, 9000], [0; 3]];
        let arm = crate::zombie2::G5_ARM_ID;
        run_held_at(setup, life, arm, places, &mut rnd, done);
    }

    /// [`run_held_with`] with the holder at `places[0]` and `enemy_work[0]`
    /// at `places[1]`.
    fn run_held_at(
        setup: &mut Setup,
        life: &mut i16,
        holder_id: u8,
        places: [[i32; 3]; 2],
        rnd: &mut crate::zombie2::Rnd,
        done: impl Fn(&Work) -> bool,
    ) {
        run_held_ticks(setup, life, holder_id, (places, false), rnd, done);
    }

    /// [`run_held_at`], under a stop or not.
    fn run_held_ticks(
        setup: &mut Setup,
        life: &mut i16,
        holder_id: u8,
        (places, stopped): ([[i32; 3]; 2], bool),
        rnd: &mut crate::zombie2::Rnd,
        done: impl Fn(&Work) -> bool,
    ) {
        let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            input: Input::default(),
            options: Options::default(),
            id: 0,
            life: 0,
            poisoned: false,
            stopped,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &[],
            enemies: 0,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        for _ in 0..200 {
            let mut held = Held {
                holder: places[0],
                holder_angle: 0,
                holder_aim: 0,
                holder_id,
                holder_move_cnt: 0,
                holder_grip: None,
                holder_slot: Some(3),
                work0: places[1],
                splayer: [0; 2],
                draw_buffer: 0,
                rnd: &mut *rnd,
                life,
                released: false,
                die: false,
                knocks: 0,
            };
            player_held(&mut setup.work, &mut setup.player, &tick, &mut held);
            if done(&setup.work) {
                return;
            }
        }
        panic!("never got there: {:?}", setup.work.routine);
    }

    /// `FUN_0045a880`'s loop over `At_em_flg` as the original runs it, on
    /// every pair of a touched slot and one touched before.
    #[test]
    fn a_shove_tests_its_timer_by_another_order_than_it_keeps_it() {
        let original = |flags: u16, timer: u16| {
            let (mut knocks, mut index, mut mask) = (0u32, 2u32, flags << 2);
            while mask != 0 {
                if mask & 0x8000 != 0 && (1i32 << index) & i32::from(timer as i16) == 0 {
                    knocks |= 1 << (index - 2);
                }
                index += 1;
                mask <<= 1;
            }
            knocks
        };
        let partner = crate::scd2::host::SPLAYER_SLOT;
        for now in (0..16).chain([partner]) {
            for before in (0..16).chain([partner]) {
                let (flags, timer) = (at_em_bit(now), at_em_bit(before));
                assert_eq!(
                    shove_knocks(flags, timer),
                    original(flags, timer),
                    "{now} after {before}"
                );
            }
        }
        // Slot 0 touched again is thrown again; it is left alone after slot 11.
        assert_eq!(shove_knocks(at_em_bit(0), at_em_bit(0)), 1);
        assert_eq!(shove_knocks(at_em_bit(0), at_em_bit(11)), 0);
        assert_eq!(shove_knocks(at_em_bit(12), at_em_bit(partner)), 0);
        assert_eq!(shove_knocks(at_em_bit(partner), 0), 0);
        assert_eq!(shove_knocks(at_em_bit(14), 0), 0);
    }

    /// `Spl_Damage`'s stagger: `Routine_1` 2 plays the main bank's clip 3
    /// with `Spd_x` -200 (the 32-bit word's -1 in `Spd_y`), 3 plays clip 4 at
    /// 200, both locking `+0x1D3` and raising `+0x1C0`'s 0x12 on the first
    /// tick only; the clip's end gives `Routine_0` 1 back and clears them.
    #[test]
    fn a_partners_bite_staggers_her_on_her_main_banks_clip() {
        for (kind, clip, spd) in [(2, 3, [-200, -1]), (3, 4, [200, 0])] {
            let mut setup = Setup::new(0);
            setup.work.routine = [MODE_DAMAGE, kind, 0, 0];
            setup.work.bank = Bank::Weapon;
            assert!(setup.with_mover(|mover| mover.spl_damage()));
            assert_eq!((setup.work.move_no, setup.work.bank), (clip, Bank::Pld));
            assert_eq!(setup.work.spd[..2], spd);
            assert_eq!(setup.work.damage_cnt, DAMAGE_LOCK);
            assert_eq!(setup.work.neck.flags & 0x12, 0x12);
            assert_ne!(setup.player.pos[0], 0, "kind {kind}");
            let mut ticks = 0;
            while setup.work.routine[0] == MODE_DAMAGE {
                assert!(!setup.with_mover(|mover| mover.spl_damage()));
                ticks += 1;
                assert!(ticks < 100, "kind {kind} never ended");
            }
            assert_eq!(setup.work.routine, [MODE_MOVE, 0, 0, 0]);
            assert_eq!(setup.work.damage_cnt, 0);
            assert_eq!(setup.work.neck.flags & 0x12, 0);
        }
    }

    /// `Spl_die00`: the first tick takes the speed, locks `+0x1D3`, leaves
    /// `Neck_flg` 1 and plays clip 2's first frame on the main bank, the
    /// clip's end moves `Routine_2` on, and the tick after it leaves
    /// `Routine_0` 7. `Spl_Damage`'s `Routine_1` 4 is the same routine.
    #[test]
    fn a_partners_death_falls_on_clip_2_and_ends_in_spl_dead() {
        for routine in [[MODE_DEAD, 0, 0, 0], [MODE_DAMAGE, 4, 0, 0]] {
            let mut setup = Setup::new(0);
            setup.work.routine = routine;
            setup.work.bank = Bank::Weapon;
            setup.work.move_cnt = 9;
            setup.work.spd = [-200, -1, 3];
            setup.work.damage_cnt = 2;
            setup.work.neck.flags = 0x93;
            let die = |setup: &mut Setup| {
                setup.with_mover(|mover| {
                    if routine[0] == MODE_DEAD {
                        mover.spl_die()
                    } else {
                        mover.spl_damage()
                    }
                })
            };
            assert!(die(&mut setup));
            assert_eq!(setup.work.routine[..2], routine[..2]);
            assert_eq!(
                (setup.work.move_no, setup.work.bank),
                (FALL_CLIP, Bank::Pld)
            );
            assert_eq!(setup.work.hokan, FULL_BLEND - 1, "the first tick plays");
            assert_eq!(setup.work.spd, [0; 3]);
            assert_eq!(setup.work.damage_cnt, DAMAGE_LOCK | 2);
            assert_eq!(setup.work.neck.flags, 1);
            let mut ticks = 0;
            while setup.work.routine[2] == 1 {
                assert!(!die(&mut setup), "it starts once");
                ticks += 1;
                assert!(ticks < 300, "it never ended");
            }
            assert_eq!(setup.work.routine, [routine[0], routine[1], 2, 0]);
            assert!(!die(&mut setup));
            assert_eq!(setup.work.routine, [MODE_DEAD_BODY, 0, 0, 0]);
        }
        // `Spl_Die`'s `Routine_1` 1 is a routine that does nothing.
        let mut setup = Setup::new(0);
        setup.work.routine = [MODE_DEAD, 1, 0, 0];
        assert!(!setup.with_mover(|mover| mover.spl_die()));
        assert_eq!(setup.work.routine, [MODE_DEAD, 1, 0, 0]);
    }

    /// Each kill that stains part 8, the head, leaves it turned by the stain's
    /// size from that tick on, and not on the tick before: the embryo going
    /// in (`FUN_00476c60`), the zombie's (`FUN_0045b070`), G1's charge
    /// (`0x48f7d0`), G2's claws (`FUN_00496180`) and G4's jaws (`0x4a2ec0`).
    #[test]
    fn a_kill_that_marks_the_head_leaves_it_turned() {
        type Kill = fn(&mut Mover<'_, '_>, &mut Held<'_>);
        const EMBRYO: Kill = |mover, held| mover.em27_held(held);
        const ZOMBIE: Kill = |mover, held| mover.held_dying(held);
        const G1: Kill = |mover, held| mover.em30_killed(held);
        const G2: Kill = |mover, held| mover.em31_killed(held);
        const G4: Kill = |mover, held| mover.em34_bitten(held);
        const BEFORE: [i16; 2] = [0x123, -0x45];
        for (name, kill, state, frame, turn) in [
            ("embryo, its bite", EMBRYO, 4, 0, BEFORE),
            ("embryo, in", EMBRYO, 6, 0, [0x40, 0]),
            ("embryo, after", EMBRYO, 7, 0, BEFORE),
            ("zombie", ZOMBIE, 1, 99, BEFORE),
            ("zombie", ZOMBIE, 1, 100, [0x40, 0]),
            ("zombie", ZOMBIE, 1, 0x69, BEFORE),
            ("G1", G1, 1, 4, BEFORE),
            ("G1", G1, 1, 5, [0x40, 0]),
            ("G2", G2, 1, 9, BEFORE),
            ("G2", G2, 1, 10, [0x30, 0]),
            ("G4", G4, 2, 0x1D, BEFORE),
            ("G4", G4, 2, 0x1E, [0x30, 0]),
        ] {
            let mut setup = Setup::new(0);
            // With no clip to play, the frame stays where it is.
            setup.clips.clear();
            setup.work.routine = [MODE_HELD_DIE, 0, state, 0];
            setup.work.move_cnt = frame;
            setup.work.neck.turn = BEFORE;
            let mut rnd = crate::zombie2::Rnd(0x1234);
            let mut life = 0;
            let mut held = Held {
                holder: [0; 3],
                holder_angle: 0,
                holder_aim: 0,
                holder_id: 0,
                holder_slot: None,
                holder_move_cnt: 0,
                holder_grip: None,
                work0: [0; 3],
                splayer: [0; 2],
                draw_buffer: 0,
                rnd: &mut rnd,
                life: &mut life,
                released: false,
                die: false,
                knocks: 0,
            };
            setup.with_mover(|mover| kill(mover, &mut held));
            assert_eq!(setup.work.neck.turn, turn, "{name}, frame {frame}");
        }
    }

    /// `FUN_0045bb80` on a held player: four rings, each drawing its turn
    /// off the facing and then its size; the first two 300 ahead along `M`'s
    /// first column and the last two under part 0, at the water's height. The
    /// kill's (`FUN_0045b000`) adds the splash `0x2020001`.
    #[test]
    fn a_held_players_water_rings_draw_turn_then_size_ahead_then_under() {
        let mut setup = Setup::new(0);
        setup.work.water = -100;
        setup.work.move_cnt = 0x11;
        setup.player.pos = [1000, 0, 2000];
        setup.player.angle = 0;
        setup.work.drawn_turn = None;
        let mut rnd = crate::zombie2::Rnd(0x1234);
        let mut expected = crate::zombie2::Rnd(0x1234);
        let mut life = 100;
        let mut held = Held {
            holder: [0; 3],
            holder_angle: 0,
            holder_aim: 0,
            holder_id: 0x10,
            holder_move_cnt: 0,
            holder_grip: None,
            holder_slot: None,
            work0: [0; 3],
            splayer: [0; 2],
            draw_buffer: 0,
            rnd: &mut rnd,
            life: &mut life,
            released: false,
            die: false,
            knocks: 0,
        };
        setup.with_mover(|mover| mover.held_water(&mut held, None, true));
        let under = [1000, -100, 2000];
        let ahead = [1300, -100, 2000];
        let rings: Vec<_> = setup
            .work
            .effects
            .iter()
            .map(|call| (call.kind, call.dir, call.size, call.at))
            .collect();
        let want: Vec<_> = [(0, ahead), (0x400, ahead), (0x800, under), (0xC00, under)]
            .into_iter()
            .map(|(quarter, at)| {
                let turn = i16::from(expected.draw()) * 4;
                let size = u16::from(expected.draw()) * 4 + 0xC00;
                (0x1A, (quarter as i16).wrapping_sub(turn), size, at)
            })
            .collect();
        assert_eq!(rings, want);
        assert_eq!(setup.work.sounds, [0x202_0001]);
        // Out of step (`Move_cnt & 0xF` not 1) nothing rings or draws.
        let mut setup = Setup::new(0);
        setup.work.water = -100;
        setup.work.move_cnt = 2;
        let mut rnd = crate::zombie2::Rnd(0x1234);
        let mut held = Held {
            holder: [0; 3],
            holder_angle: 0,
            holder_aim: 0,
            holder_id: 0x10,
            holder_move_cnt: 0,
            holder_grip: None,
            holder_slot: None,
            work0: [0; 3],
            splayer: [0; 2],
            draw_buffer: 0,
            rnd: &mut rnd,
            life: &mut life,
            released: false,
            die: false,
            knocks: 0,
        };
        setup.with_mover(|mover| mover.held_water(&mut held, None, true));
        assert!(setup.work.effects.is_empty() && setup.work.sounds.is_empty());
        assert_eq!(rnd.0, 0x1234);
    }

    /// `FUN_0045bb80`'s `CompM(M, part 0's M)` runs between two draws: the
    /// rings are around part 0 where the body stands now, on this tick's
    /// pose, with `M` turned as the last draw left it, and not where the last
    /// draw left part 0 (`sweep_400_leon_b_idle`, tick 353: a zombie's rings
    /// were at the place of the tick before).
    #[test]
    fn the_water_rings_are_around_part_0_on_the_body_as_it_stands_now() {
        let mut setup = Setup::new(0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; 1];
            keyframe.offset = [40, -900, 12];
        }
        setup.skeleton.relative = vec![[0; 3]; 1];
        setup.work.water = -100;
        setup.work.move_cnt = 0x11;
        // The last draw faced a quarter turn at another place; the routine
        // has since turned the body to 0 and moved it here.
        setup.work.drawn_turn = Some(rot_matrix([0, 0x400, 0]));
        setup.player.angle = 0;
        setup.player.pos = [1000, 0, 2000];
        let (root, turn) = setup.with_mover(|mover| mover.root_on_drawn_turn());
        assert_eq!(turn, rot_matrix([0, 0x400, 0]));
        assert_eq!(root.t, [1012, -900, 1960]);
        let (under, ahead) = ring_places(&root, &turn, -100);
        assert_eq!((under, ahead), ([1012, -100, 1960], [1012, -100, 1660]));

        let drawn = Matrix {
            m: rot_matrix([0, 0x400, 0]),
            t: [900, -900, 1900],
        };
        let mut rnd = crate::zombie2::Rnd(0x1234);
        let mut life = 100;
        let mut held = Held {
            holder: [0; 3],
            holder_angle: 0,
            holder_aim: 0,
            holder_id: 0x10,
            holder_move_cnt: 0,
            holder_grip: None,
            holder_slot: None,
            work0: [0; 3],
            splayer: [0; 2],
            draw_buffer: 0,
            rnd: &mut rnd,
            life: &mut life,
            released: false,
            die: false,
            knocks: 0,
        };
        setup.with_mover(|mover| mover.held_water(&mut held, Some(drawn), false));
        let rings: Vec<_> = setup.work.effects.iter().map(|call| call.at).collect();
        assert_eq!(rings, [ahead, ahead, under, under]);
        // The `CompM` wrote part 0's `Workm`: the shadow's probe reads it.
        assert_eq!(setup.work.root, Some(root));
        // The test for the water's depth still reads the drawn part: one
        // drawn 500 or more under the water's level (y points down) rings
        // nothing, and leaves part 0 alone.
        setup.work.effects.clear();
        setup.work.root = None;
        let deep = Matrix {
            t: [900, 400, 1900],
            ..drawn
        };
        setup.with_mover(|mover| mover.held_water(&mut held, Some(deep), false));
        assert!(setup.work.effects.is_empty());
        assert_eq!(setup.work.root, None);

        // A zombie's rings (`Em_Zombie`'s calls) are placed the same way,
        // whatever its part 0 was last drawn at, and leave it the `Workm`.
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.drawn = vec![Some(drawn)];
        let places = setup.with_mover(|mover| zombie.ring_places(mover, -100));
        assert_eq!(places, (under, ahead));
        assert_eq!(zombie.drawn[0], Some(root));
    }

    /// `FUN_0045a820`'s end: a zombie's hold in water rings it four times
    /// (`FUN_0045bb80`) on a frame with `Move_cnt & 0xF` 1, two draws each;
    /// out of the water it never does.
    #[test]
    fn a_zombies_hold_in_water_rings_it_every_sixteenth_frame() {
        let mut setup = Setup::new(0);
        setup.tick(Input::default(), 190);
        (setup.clips, setup.keyframes) = bank(0x11, 4, 0);
        setup.work.routine = [MODE_HELD, 0, 0, 0];
        setup.work.water = -100;
        let mut life = 190;
        run_held(&mut setup, &mut life, |work| {
            work.effects.iter().any(|call| call.kind == 0x1A)
        });
        let rings: Vec<_> = setup
            .work
            .effects
            .iter()
            .filter(|call| call.kind == 0x1A)
            .collect();
        assert_eq!(rings.len(), 4);
        assert_eq!(setup.work.move_cnt & 0xF, 1);
        assert!(
            rings
                .iter()
                .all(|call| call.at[1] == -100 && call.size >= 0xC00)
        );

        let mut dry = Setup::new(0);
        dry.tick(Input::default(), 190);
        (dry.clips, dry.keyframes) = bank(0x11, 4, 0);
        dry.work.routine = [MODE_HELD, 0, 0, 0];
        let mut life = 190;
        let ticks = std::cell::Cell::new(0);
        run_held(&mut dry, &mut life, |work| {
            assert!(work.effects.iter().all(|call| call.kind != 0x1A));
            ticks.set(ticks.get() + 1);
            ticks.get() == 40
        });
    }

    /// The original has one `Timer0` (`0x98A048`) for every routine of the
    /// player: a zombie's hold writes over what standing counted there, and a
    /// room's load (`Pl_init`) leaves it as it is.
    #[test]
    fn the_players_timer0_is_one_word_that_a_door_keeps() {
        let mut setup = Setup::new(0);
        setup.tick(Input::default(), 190);
        let start = setup.work.timers[0];
        for _ in 0..3 {
            setup.tick(Input::default(), 190);
        }
        assert_eq!(setup.work.timers[0], start + 3, "standing counts");
        setup.work.timers[1] = 7;
        assert_eq!(setup.work.entering_room().timers, [start + 3, 7, 0]);
        (setup.clips, setup.keyframes) = bank(0x11, 4, 0);
        setup.work.routine = [MODE_HELD, 0, 0, 0];
        let mut life = 190;
        run_held(&mut setup, &mut life, |_| true);
        assert_eq!(setup.work.timers[0], 0x800);
    }

    /// `Pl_Em_damage` raises `fg_status`'s `0x40` on each held tick, so a hold
    /// that starts from a free stance refuses START too, not only one that
    /// catches the player aiming. `zombies_207_grabs` checks it against the
    /// original: START opens the status screen on a grab's tick, not ten
    /// ticks after it or on the tick after the free, and opens it again two
    /// ticks after the free.
    #[test]
    fn a_zombies_hold_holds_the_game_on_every_held_tick() {
        let mut setup = Setup::new(0);
        setup.tick(Input::default(), 190);
        assert!(!setup.work.holds_game);
        (setup.clips, setup.keyframes) = bank(0x11, 4, 0);
        setup.work.routine = [MODE_HELD, 0, 0, 0];
        let mut life = 190;
        run_held(&mut setup, &mut life, |_| true);
        assert!(setup.work.holds_game);
        // The free tick's hold raises it once more; the next tick, free of
        // the hold from its start, drops it.
        setup.work.routine = [MODE_MOVE, MOVE_IDLE, 0, 0];
        setup.tick(Input::default(), 190);
        assert!(!setup.work.holds_game);
    }

    /// `FUN_004afac0`: the moth's grip raises `Neck_flg`'s 1 with clip 1, so
    /// the head follows the clips, and drops it with the free at clip 3's end.
    #[test]
    fn the_moths_grip_keeps_the_head_on_the_clips() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(4, 4, 0);
        setup.work.routine = [MODE_HELD, 0, 0, 0];
        let mut life = 200;
        let moth = crate::zombie2::MOTH_ID;
        run_held_by(&mut setup, &mut life, moth, |work| work.routine[1] == 2);
        assert_eq!(setup.work.neck.flags & 1, 1);
        setup.work.routine[1] = 3;
        run_held_by(&mut setup, &mut life, moth, |work| {
            work.routine[0] == MODE_MOVE
        });
        assert_eq!(setup.work.neck.flags & 1, 0);
        assert_eq!(setup.work.bank, Bank::Weapon);
    }

    /// `FUN_004afac0`'s 2: the squeeze's blood aims by the word past the
    /// player's work, `poison_status`: at the player itself (0x400), or once
    /// a moth has poisoned them at `splayer_work`, 0, 0 with nobody in it.
    #[test]
    fn a_poisoned_players_blood_in_the_moths_grip_aims_at_the_partner() {
        for (poisoned, dir) in [
            (false, 0x400),
            (true, direction_ck(-12848, -18411, 0, 0) as i16),
        ] {
            let mut setup = Setup::new(0);
            (setup.clips, setup.keyframes) = bank(4, 4, 0);
            for keyframe in &mut setup.keyframes {
                keyframe.rotations = vec![[0; 3]; 13];
            }
            setup.skeleton.relative = vec![[0; 3]; 13];
            setup.skeleton.children = (1..13u8).map(|child| vec![child]).collect();
            setup.skeleton.children.push(Vec::new());
            setup.player.pos = [-12848, 0, -18411];
            setup.work.poisoned = poisoned;
            setup.work.routine = [MODE_HELD, 0, 0, 0];
            setup.work.effects.clear();
            let mut life = 200;
            let moth = crate::zombie2::MOTH_ID;
            run_held_by(&mut setup, &mut life, moth, |work| !work.effects.is_empty());
            let blood = &setup.work.effects[0];
            assert_eq!((blood.kind, blood.row, blood.size), (0, 1, 0x1800));
            assert_eq!(blood.dir, dir, "poisoned: {poisoned}");
        }
    }

    /// `FUN_00483410`: the Super Tyrant's slash throws the player back the
    /// way it faces (clip 3 of its `pSub1` bank, 700 a tick less 100 for
    /// five ticks), lands them (clip 4, sound `0x22a0001`) and hands them
    /// back; `Damage_cnt`'s `0x80` holds through the fall.
    #[test]
    fn the_super_tyrants_slash_throws_the_player_back() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(7, 4, 0);
        setup.work.routine = [MODE_HELD, 1, 0, 0];
        setup.work.sounds.clear();
        let mut life = 200;
        let tyrant = crate::zombie2::TYRANT_ID;
        let from = setup.player.pos;
        run_held_by(&mut setup, &mut life, tyrant, |_| true);
        let work = &setup.work;
        assert_eq!(work.routine, [MODE_HELD, 1, 1, 0]);
        assert_eq!((work.bank, work.move_no), (Bank::Held, 3));
        assert_eq!(work.sounds, [0x401_0001]);
        assert_eq!((work.spd[0], work.damage_cnt & 0x80), (600, 0x80));
        assert_eq!(setup.player.pos[0] - from[0], 700);
        run_held_by(&mut setup, &mut life, tyrant, |work| work.routine[2] == 2);
        assert_eq!(setup.player.pos[0] - from[0], 700 + 600 + 500 + 400 + 300);
        run_held_by(&mut setup, &mut life, tyrant, |work| {
            work.routine[0] == MODE_MOVE
        });
        assert_eq!(setup.work.sounds, [0x401_0001, 0x22A_0001]);
        assert_eq!(setup.work.damage_cnt, 0);
        assert_eq!(life, 200);
    }

    /// The landing's dust (`FUN_004817e0`, effect 4, row 0x55) comes from
    /// both feet (parts 4 and 7), 100 down each part's own y, on the
    /// landing's ticks 6 to 13.
    #[test]
    fn the_super_tyrants_throw_lands_in_dust_at_the_feet() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(7, 40, 0);
        setup.work.routine = [MODE_HELD, 1, 0, 0];
        let mut life = 200;
        let tyrant = crate::zombie2::TYRANT_ID;
        run_held_by(&mut setup, &mut life, tyrant, |work| work.routine[2] == 2);
        // The feet as the last draw left them: a quarter turn about z puts
        // the part's y along the world's x.
        let foot = |x: i32| Matrix {
            m: rot_matrix([0, 0, 1024]),
            t: [x, -50, 7],
        };
        let feet = || {
            let mut parts = vec![None; 8];
            parts[4] = Some(foot(1000));
            parts[7] = Some(foot(2000));
            parts
        };
        setup.work.parts = feet();
        let down = crate::esp2::apply_matrix(&foot(0), [0, 100, 0]);
        assert_ne!(down, [0, -50, 7]);
        setup.work.effects.clear();
        let mut dust = Vec::new();
        for _ in 0..20 {
            run_held_by(&mut setup, &mut life, tyrant, |_| true);
            dust.push(setup.work.effects.len());
            if setup.work.routine[2] != 3 {
                break;
            }
            setup.work.parts = feet();
        }
        // Two a tick from the sixth tick to the thirteenth.
        assert_eq!(dust[..14], [0, 0, 0, 0, 0, 2, 4, 6, 8, 10, 12, 14, 16, 16]);
        let effects = &setup.work.effects;
        assert!(
            effects
                .iter()
                .all(|e| (e.kind, e.row, e.size) == (4, 0x55, 0x448))
        );
        assert_eq!(effects[0].at, [down[0] + 1000, down[1], down[2]]);
        assert_eq!(effects[1].at, [down[0] + 2000, down[1], down[2]]);
        assert!(effects.iter().all(|e| e.on.is_none()));
    }

    /// A wall in the throw's way (`Sca_info`'s 1) takes the slam instead:
    /// clip 1 with sounds `0x4020001` and `0x2290001`, a tick of the sit
    /// against it (clip 5), the getting up (clip 2) and the player's own
    /// clip 6.
    #[test]
    fn the_super_tyrants_throw_ends_against_a_wall() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(7, 4, 0);
        setup.work.routine = [MODE_HELD, 1, 0, 0];
        setup.work.sounds.clear();
        setup.work.sca_hit = true;
        let mut life = 200;
        let tyrant = crate::zombie2::TYRANT_ID;
        run_held_by(&mut setup, &mut life, tyrant, |_| true);
        assert_eq!(setup.work.routine, [MODE_HELD, 1, 5, 0]);
        run_held_by(&mut setup, &mut life, tyrant, |_| true);
        assert_eq!((setup.work.routine[2], setup.work.move_no), (6, 1));
        assert_eq!(setup.work.sounds, [0x401_0001, 0x402_0001, 0x229_0001]);
        // The sit's count starts at 0, so one tick of clip 5 ends it.
        run_held_by(&mut setup, &mut life, tyrant, |work| work.routine[2] == 9);
        assert_eq!((setup.work.move_no, setup.work.move_cnt), (5, 1));
        run_held_by(&mut setup, &mut life, tyrant, |work| work.routine[2] == 10);
        assert_eq!((setup.work.move_no, setup.work.damage_cnt), (2, 0));
        run_held_by(&mut setup, &mut life, tyrant, |work| work.routine[2] == 0xB);
        assert_eq!(setup.work.move_no, 6);
        run_held_by(&mut setup, &mut life, tyrant, |_| true);
        assert_eq!(setup.work.bank, Bank::Pld);
        run_held_by(&mut setup, &mut life, tyrant, |work| {
            work.routine[0] == MODE_MOVE
        });
        assert_eq!(setup.work.neck.flags & 0x12, 0);
    }

    /// A blow from behind (`Routine_1` 2) carries the player forward at 300
    /// a tick less 15 on clip 6 (sound `0x4020001`), then gets them up.
    #[test]
    fn the_super_tyrants_blow_from_behind_carries_the_player_on() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(7, 4, 0);
        setup.work.routine = [MODE_HELD, 2, 0, 0];
        setup.work.sounds.clear();
        let mut life = 200;
        let tyrant = crate::zombie2::TYRANT_ID;
        let from = setup.player.pos;
        run_held_by(&mut setup, &mut life, tyrant, |_| true);
        let work = &setup.work;
        assert_eq!(
            (work.routine[2], work.bank, work.move_no),
            (1, Bank::Held, 6)
        );
        assert_eq!(work.sounds, [0x402_0001]);
        assert_eq!((work.spd[0], work.damage_cnt & 0x80), (285, 0x80));
        assert_eq!(setup.player.pos[0] - from[0], 300);
        run_held_by(&mut setup, &mut life, tyrant, |work| work.routine[2] == 3);
        assert_eq!((setup.work.move_no, setup.work.damage_cnt), (2, 0));
        run_held_by(&mut setup, &mut life, tyrant, |work| {
            work.routine[0] == MODE_MOVE
        });
        assert_eq!(setup.work.sounds, [0x402_0001]);
    }

    /// The impale (`Routine_1` 0) plays clip 0 to frame `0x6c` and stays
    /// there: nothing hands the player back.
    #[test]
    fn the_super_tyrants_impale_keeps_the_player() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(7, 0x70, 0);
        setup.work.routine = [MODE_HELD, 0, 0, 0];
        let mut life = -1;
        let tyrant = crate::zombie2::TYRANT_ID;
        run_held_by(&mut setup, &mut life, tyrant, |_| true);
        assert_eq!((setup.work.bank, setup.work.move_no), (Bank::Held, 0));
        assert_eq!(setup.work.routine, [MODE_HELD, 0, 2, 0]);
        // Blood from the wound on the first tick: four of row 6.
        assert_eq!(setup.work.effects.len(), 4);
        assert!(setup.work.effects.iter().all(|effect| effect.row == 6));
        // Then two a tick, off one side or the other every second tick and
        // outside the room on the ticks between.
        let mut sides = Vec::new();
        for _ in 0..6 {
            setup.work.effects.clear();
            setup.work.parts = vec![Some(Matrix {
                m: rot_matrix([0; 3]),
                t: [0; 3],
            })];
            run_held_by(&mut setup, &mut life, tyrant, |_| true);
            let calls = &setup.work.effects;
            assert_eq!([calls[0].row, calls[1].row], [3, 6]);
            sides.push(calls[1].on.unwrap().2[0]);
        }
        assert_eq!(sides, [-32020, -250, -32020, 250, -32020, -250]);
        run_held_by(&mut setup, &mut life, tyrant, |work| work.routine[2] == 3);
        assert_eq!(setup.work.move_cnt, 0x6C);
        for _ in 0..5 {
            run_held_by(&mut setup, &mut life, tyrant, |_| true);
            assert_eq!(setup.work.routine, [MODE_HELD, 0, 3, 0]);
            assert_eq!(setup.work.move_cnt, 0x6C);
        }
    }

    /// `FUN_0047cf90`: a cockroach's landing starts clip 0 of the hold's bank
    /// (`pSub1`) with sound `0x4000001`, going on into its `Joint_move` in
    /// the same tick, then clip 1, which loops until the roaches end it.
    #[test]
    fn cockroaches_on_the_player_play_clip_0_then_loop_clip_1() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(2, 4, 0);
        setup.work.routine = [MODE_HELD, 0, 0, 0];
        setup.work.sounds.clear();
        let mut life = 200;
        let roach = crate::zombie2::ROACH_ID;
        run_held_by(&mut setup, &mut life, roach, |_| true);
        let work = &setup.work;
        assert_eq!(work.routine, [MODE_HELD, 0, 1, 0]);
        assert_eq!((work.bank, work.move_no, work.move_cnt), (Bank::Held, 0, 1));
        assert_eq!(work.sounds, [0x400_0001]);
        run_held_by(&mut setup, &mut life, roach, |work| work.routine[2] == 2);
        assert_eq!((setup.work.move_no, setup.work.move_cnt), (1, 0));
        for _ in 0..10 {
            run_held_by(&mut setup, &mut life, roach, |_| true);
            assert_eq!(setup.work.routine, [MODE_HELD, 0, 2, 0]);
            assert_eq!(setup.work.move_no, 1);
        }
        assert_eq!(setup.work.sounds, [0x400_0001]);
        assert_eq!(life, 200);
    }

    /// The ivy's kill (`em_die_table[0x2e]`, `0x529fc8`) runs its hold
    /// table's rows 3 to 5: pulled in on clip 3, then swallowed on clip 0,
    /// whose first tick goes on into the frame (`0x487f70`), and clip 1, and
    /// eaten on clip 2.
    #[test]
    fn an_ivy_eats_the_player_on_its_hold_tables_last_rows() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(4, 4, 0);
        setup.work.routine = [MODE_HELD_DIE, 0, 0, 0];
        let mut life = -1;
        let ivy = crate::zombie2::IVY_ID;
        run_held_by(&mut setup, &mut life, ivy, |_| true);
        assert_eq!((setup.work.routine[2], setup.work.move_no), (1, 3));
        setup.work.routine = [MODE_HELD_DIE, 1, 0, 0];
        run_held_by(&mut setup, &mut life, ivy, |_| true);
        let work = &setup.work;
        assert_eq!(
            (work.routine, work.move_no, work.move_cnt),
            ([MODE_HELD_DIE, 1, 1, 0], 0, 1)
        );
        run_held_by(&mut setup, &mut life, ivy, |work| work.routine[2] == 2);
        assert_eq!(setup.work.move_no, 1);
        run_held_by(&mut setup, &mut life, ivy, |work| work.routine[1] == 2);
        run_held_by(&mut setup, &mut life, ivy, |_| true);
        assert_eq!((setup.work.routine[2], setup.work.move_no), (1, 2));
        assert_ne!(setup.work.be_flg & 8, 0);
        assert_eq!(life, -1);
    }

    /// `em_die_table[0x30]`'s `Routine_1` 0 (`0x48f7d0`): G1's charge bleeds
    /// the player at the chest (part 8, row 2) as it kills them, and on each
    /// frame below 10 at parts 0 and 8, each on row 0 or 1 by a `Rnd` of its
    /// own.
    #[test]
    fn g1s_charge_bleeds_the_player_it_kills() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(8, 0x20, 0);
        setup.skeleton.relative = vec![[0; 3]; 9];
        setup.skeleton.children = vec![Vec::new(); 9];
        setup.skeleton.children[0] = (1..9).collect();
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; 9];
        }
        setup.work.routine = [MODE_HELD_DIE, 0, 0, 0];
        setup.player.angle = 0x300;
        let mut life = -1;
        let mut rnd = crate::zombie2::Rnd::default();
        let mut expected = crate::zombie2::Rnd::default();
        for tick in 0..14 {
            let frame = match tick {
                0 => 0,
                _ => setup.work.move_cnt,
            };
            let mut blood = Vec::new();
            if tick == 0 {
                blood.push((0, 2, 0x1000, 0x300, 8));
            }
            if frame < 10 {
                for part in [0, 8] {
                    blood.push((0, expected.draw() & 1, 0x1000, 0x300, part));
                }
            }
            setup.work.effects.clear();
            run_held_with(
                &mut setup,
                &mut life,
                crate::zombie2::G1_ID,
                &mut rnd,
                |_| true,
            );
            let made: Vec<_> = setup
                .work
                .effects
                .iter()
                .map(|call| {
                    let part = call.on.expect("follows its part").0;
                    (call.kind, call.row, call.size, call.dir, part)
                })
                .collect();
            assert_eq!(made, blood, "frame {frame}");
            assert_eq!(rnd.0, expected.0, "frame {frame}");
        }
        assert!(setup.work.move_cnt >= 10);
    }

    /// `FUN_00496180`: the player bleeds at part 0 in G2's claws on each
    /// fourth frame from frame 8, off a point and at a size of their `Rnd`s,
    /// and as their feet hit the floor, on frames 0x59 and 0x62, twice more,
    /// each way and size of `Rnd`s too.
    #[test]
    fn g2s_claws_bleed_the_player_and_drop_their_feet() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(1, 0x70, 0);
        setup.skeleton.relative = vec![[0; 3]];
        setup.skeleton.children = vec![Vec::new()];
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]];
        }
        setup.work.routine = [MODE_HELD_DIE, 0, 0, 0];
        setup.player.angle = 0x300;
        let mut life = -1;
        let mut rnd = crate::zombie2::Rnd::default();
        let mut expected = crate::zombie2::Rnd::default();
        let mut steps = Vec::new();
        while setup.work.routine[2] < 2 {
            setup.work.effects.clear();
            setup.player.take_footsteps();
            run_held_with(
                &mut setup,
                &mut life,
                crate::zombie2::G2_ID,
                &mut rnd,
                |_| true,
            );
            let count = setup.work.move_cnt;
            let mut draw = || i32::from(expected.draw());
            let mut blood = Vec::new();
            if count > 6 && count & 3 == 0 {
                let at = [0xC8, 0x148 - draw(), 0x100 - draw() * 2];
                blood.push((0, draw() * 4 + 0x1000, 0x300, at));
            }
            let step = count == 0x59 || count == 0x62;
            if step {
                for row in [0, 1] {
                    let at = [0x80 - draw(), 0x148 - draw(), 0x80 - draw()];
                    let dir = draw() * 16;
                    blood.push((row, draw() * 4 + 0x1000, dir, at));
                }
                steps.push(count);
            }
            let made = setup.work.effects.iter().map(|call| {
                let (part, _, at) = call.on.expect("follows its part");
                assert_eq!((call.kind, part), (0, 0));
                let (size, dir) = (i32::from(call.size), i32::from(call.dir));
                (call.row, size, dir, at.map(i32::from))
            });
            assert_eq!(made.collect::<Vec<_>>(), blood, "frame {count}");
            assert_eq!(rnd.0, expected.0, "frame {count}");
            let steps_taken = setup.player.take_footsteps();
            let made: Vec<_> = steps_taken
                .iter()
                .map(|step| (step.sound_type, step.right))
                .collect();
            let expected = if step { vec![(2, true)] } else { vec![] };
            assert_eq!(made, expected, "frame {count}");
        }
        assert_eq!(steps, [0x59, 0x62]);
    }

    /// `em_die_table[0x34]` (`0x4a2b50`): G4's swipe kills the player on
    /// clip 0 of its second bank, whichever arm struck (`Routine_1` 0 or 1),
    /// moving by the clip, to `Routine_2` 2, with the life the swipe left.
    /// A tick that starts on an odd frame up to 0x3b bleeds: four `Rnd`s
    /// for arm 0 and two for arm 1, and none on the even frames or past 0x3b.
    #[test]
    fn g4s_swipe_kills_the_player_on_its_banks_clip_0() {
        let g4 = crate::zombie2::G4_ID;
        for arm in [0, 1] {
            let mut setup = Setup::new(0);
            (setup.clips, setup.keyframes) = bank(1, 0x44, 7);
            setup.work.routine = [MODE_HELD_DIE, arm, 0, 0];
            let mut life = -15;
            let mut rnd = crate::zombie2::Rnd::default();
            let mut expected = crate::zombie2::Rnd::default();
            let start = setup.player.pos;
            let mut frames = Vec::new();
            while setup.work.routine[2] != 2 {
                // The frame the tick's `Joint_move` starts on; the first tick takes clip 0's first.
                let frame = match setup.work.routine[2] {
                    0 => 0,
                    _ => setup.work.move_cnt,
                };
                if frame <= 0x3B && frame & 1 != 0 {
                    for _ in 0..[4, 2][usize::from(arm)] {
                        expected.draw();
                    }
                }
                run_held_with(&mut setup, &mut life, g4, &mut rnd, |_| true);
                assert_eq!(rnd.0, expected.0, "arm {arm} frame {frame:#x}");
                let work = &setup.work;
                assert_eq!((work.bank, work.move_no), (Bank::Held, 0));
                assert_ne!(work.damage_cnt & DAMAGE_LOCK, 0);
                assert_eq!(work.neck.flags, 1);
                frames.push(frame);
                assert!(frames.len() < 200, "arm {arm} never ended");
            }
            for frame in [0, 1, 0x3A, 0x3B, 0x3C, 0x3D] {
                assert!(
                    frames.contains(&frame),
                    "arm {arm} frame {frame:#x} {frames:?}"
                );
            }
            assert_ne!(setup.player.pos, start, "the clip moves them");
            assert_eq!(life, -15);
        }
        // `Routine_1` 2 is the bite's kill, and the ones past it aren't ported.
        let mut setup = Setup::new(0);
        setup.work.routine = [MODE_HELD_DIE, 3, 0, 0];
        let mut life = -15;
        run_held_by(&mut setup, &mut life, g4, |_| true);
        assert_eq!(setup.work.routine, [MODE_HELD_DIE, 3, 0, 0]);
    }

    /// Where the swipe's kill bleeds: the kind and the row, the size, the way
    /// and the part of each effect, on its first tick and on frame 1. Arm 0
    /// takes the head with it.
    #[test]
    fn g4s_swipe_bleeds_where_it_struck_and_arm_0_takes_the_head() {
        let g4 = crate::zombie2::G4_ID;
        let neck = [-21, -623, 5];
        let bleed = |arm: u8| {
            let mut setup = Setup::new(0);
            (setup.clips, setup.keyframes) = bank(1, 0x44, 7);
            setup.skeleton.relative = vec![[0; 3]; 15];
            setup.skeleton.relative[NECK_JOINT] = neck;
            setup.player.angle = 0x100;
            setup.work.routine = [MODE_HELD_DIE, arm, 0, 0];
            let mut calls = Vec::new();
            for _ in 0..2 {
                setup.work.parts = vec![Some(Matrix::default()); 15];
                run_held_by(&mut setup, &mut -15, g4, |_| true);
                calls.push(
                    std::mem::take(&mut setup.work.effects)
                        .iter()
                        .map(|call| {
                            let (part, _, point) = call.on.unwrap();
                            assert_eq!(call.kind, 0);
                            (call.row, call.dir, part, point)
                        })
                        .collect::<Vec<_>>(),
                );
            }
            (setup.work, calls)
        };
        let (work, calls) = bleed(1);
        assert_eq!(
            calls[0],
            [
                (0, 0x100, 1, [0, -300, 0]),
                (2, 0x100, 1, [0; 3]),
                (2, 0x900, 1, [0; 3]),
                (0, 0x100, 8, [0; 3]),
                (0, 0x100, 9, [0; 3]),
                (0, 0x100, 12, [0; 3]),
            ]
        );
        assert_eq!((calls[1].len(), calls[1][0].2), (1, 1));
        assert_eq!((work.unseen_parts, work.hung), (0, None));
        let (work, calls) = bleed(0);
        assert_eq!(
            calls[0],
            [
                (0, 0x100, 0, neck),
                (2, 0x100, 0, neck),
                (2, 0x900, 0, neck),
            ]
        );
        let places: Vec<_> = calls[1]
            .iter()
            .map(|call| (call.1, call.2, call.3))
            .collect();
        assert_eq!(places, [(0, 8, [0; 3]), (0x100, 0, [0, -600, 0])]);
        assert_eq!(work.unseen_parts, 1 << NECK_JOINT);
        let hung = work.hung.unwrap();
        assert_eq!((hung.part, hung.on_slot, hung.on_part), (8, 3, 0x12));
        assert_eq!(hung.at, [0, 600, 300]);
    }

    /// A part hung on another work's stands there with its own turn, and the
    /// ones under it with it; the rest stay.
    #[test]
    fn a_hung_part_and_those_under_it_leave_the_body() {
        let quarter = rot_matrix([0, 0x400, 0]);
        let mut work = Work {
            parts_pose: PoseTree::chain(4),
            parts_at: Some([10, 0, 20]),
            ..Work::default()
        };
        let place = |t| {
            let m = rot_matrix([0; 3]);
            Some(Matrix { m, t })
        };
        work.parts_pose.local[2] = place([0, -5, 0]);
        work.parts_pose.local[3] = place([0, 0, 7]);
        let on = Matrix {
            m: quarter,
            t: [1000, -500, 0],
        };
        hang_part(&mut work, Some(on));
        assert!(work.parts.is_empty(), "nothing hangs");
        work.hung = Some(crate::zombie2::Hung {
            part: 2,
            on_slot: 0,
            on_part: 0x12,
            at: [0, 600, 300],
            in_play: true,
        });
        hang_part(&mut work, Some(on));
        let at: Vec<_> = work.parts.iter().map(|part| part.unwrap().t).collect();
        assert_eq!(
            at,
            [[10, 0, 20], [10, 0, 20], [1300, 100, 0], [1307, 100, 0]]
        );
    }

    /// `em_die_table[0x34]`'s `Routine_1` 2 (`0x4a2ec0`): killed in the jaws
    /// of G4's second form. The player closes on the bite's base on clip 1
    /// of its second bank as the hold does, with `Be_flg`'s 2 and a sound at
    /// once and another at frame 8, plays the clip out (sound `0x4000001` at
    /// frame 0x1e), is thrown clear on clip 2 with five `Rnd`s of blood a
    /// tick on its first ten frames, to frame 0x23, and lies on their own
    /// clip 2 from its frame 0x55.
    #[test]
    fn g4s_bite_kills_the_player_in_its_jaws() {
        let g4 = crate::zombie2::G4_ID;
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(7, 0x60, 7);
        setup.work.routine = [MODE_HELD_DIE, 2, 0, 0];
        setup.work.base = [1024, 0, -512];
        setup.work.timers[1] = 0x400;
        setup.work.be_flg |= BE_NO_SCA;
        setup.work.sounds.clear();
        setup.player.pos = [0, 0, 0];
        setup.player.angle = 0;
        let mut life = -45;
        let mut rnd = crate::zombie2::Rnd::default();
        let mut expected = crate::zombie2::Rnd::default();
        run_held_with(&mut setup, &mut life, g4, &mut rnd, |_| true);
        let work = &setup.work;
        assert_eq!(work.routine, [MODE_HELD_DIE, 2, 1, 0]);
        assert_eq!((work.bank, work.move_no), (Bank::Held, 1));
        assert_eq!(
            (
                work.neck.flags,
                work.damage_cnt & DAMAGE_LOCK,
                work.be_flg & 2
            ),
            (1, DAMAGE_LOCK, 2)
        );
        assert_eq!(work.sounds, [0x401_0001]);
        assert_eq!(setup.player.pos, [512, 0, -256]);
        assert_eq!(setup.player.angle, 0x100);
        run_held_with(&mut setup, &mut life, g4, &mut rnd, |work| {
            work.routine[2] == 2
        });
        assert_eq!(setup.work.move_cnt, 8);
        assert_eq!(setup.player.angle, 0x400, "it faces G4's back at once");
        assert_eq!(setup.work.sounds, [0x401_0001, 0x401_0001]);
        run_held_with(&mut setup, &mut life, g4, &mut rnd, |work| {
            work.routine[2] == 3
        });
        assert_eq!(setup.work.sounds.last().unwrap(), &0x400_0001);
        assert_eq!(rnd.0, expected.0, "no blood in the jaws");
        // The throw's frames 4 and 9 are footfalls, of the right foot; the
        // walks' mark, on frame 6, isn't one here.
        for (frame, mark) in [(4, 0x10000), (6, FRAME_FOOTSTEP), (9, 0x10000)] {
            setup.clips[2].frames[frame].flags = mark;
        }
        setup.player.take_footsteps();
        let mut frames = Vec::new();
        let mut cried_at = None;
        while setup.work.routine[2] != 5 {
            let frame = match setup.work.routine[2] {
                3 => 0,
                _ => setup.work.move_cnt,
            };
            if frame < 10 {
                for _ in 0..5 {
                    expected.draw();
                }
            }
            let from = setup.player.pos;
            run_held_with(&mut setup, &mut life, g4, &mut rnd, |_| true);
            assert_eq!(rnd.0, expected.0, "frame {frame:#x}");
            // The clip's own speed (7 a frame), away from the way they face.
            let spd = setup.work.spd;
            assert!(matches!(spd, [7 | 14, 0, 0]), "frame {frame:#x}: {spd:?}");
            let (dx, dz) = rotate(0x400 + 100 + 0x800, i32::from(spd[0]), 0);
            let pos = setup.player.pos;
            assert_eq!(
                [pos[0] - from[0], pos[2] - from[2]],
                [dx, dz],
                "frame {frame:#x}"
            );
            // They cry out before that tick's move.
            if frame == 3 {
                cried_at = Some(from);
            }
            frames.push(frame);
            assert!(frames.len() < 100, "the throw never ended");
        }
        let steps = setup.player.take_footsteps();
        let steps: Vec<_> = steps.iter().map(|s| (s.sound_type, s.right)).collect();
        assert_eq!(steps, [(2, true); 2]);
        assert_eq!(frames.len(), 0x23, "{frames:?}");
        assert_eq!(setup.player.angle, 0x400 + 100);
        assert_eq!(setup.work.be_flg & BE_NO_SCA, 0);
        let mut sounds = setup.work.sounds.iter();
        let cry = sounds.find(|s| **s == 0x402_0001).unwrap();
        assert_eq!(Some(cry.pos), cried_at);
        let work = &setup.work;
        assert_eq!((work.move_no, work.move_cnt, work.hokan), (2, 0x55, 0xF));
        run_held_with(&mut setup, &mut life, g4, &mut rnd, |work| {
            work.routine[2] == 6
        });
        assert_eq!(setup.work.bank, Bank::Pld);
        assert_eq!(setup.work.routine, [MODE_HELD_DIE, 2, 6, 0]);
        assert_eq!(rnd.0, expected.0);
        assert_eq!(life, -45);
        assert!(setup.work.holds_game);
    }

    /// `em_damage_table[0x34]` (`FUN_004a2860`): in the jaws of G4's second
    /// form the player closes half the way to the base its bite set each
    /// tick on clip 1 of its second bank, turning to `Timer1`, until the
    /// clip's frame 8 (sound `0x4010001`); clip 2 then throws them clear,
    /// with five `Rnd`s of blood a tick on its first ten frames and sound
    /// `0x4020001`, and their own clip 6 backwards ends the hold.
    #[test]
    fn g4s_bite_holds_the_player_and_throws_them_clear() {
        let g4 = crate::zombie2::G4_ID;
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(7, 0x18, 7);
        setup.work.routine = [MODE_HELD, 0, 0, 0];
        setup.work.base = [1024, 0, -512];
        setup.work.timers[1] = 0x400;
        setup.work.be_flg |= BE_NO_SCA;
        setup.work.sounds.clear();
        setup.player.pos = [0, 0, 0];
        setup.player.angle = 0;
        let mut life = 100;
        let mut rnd = crate::zombie2::Rnd::default();
        let mut expected = crate::zombie2::Rnd::default();
        run_held_with(&mut setup, &mut life, g4, &mut rnd, |_| true);
        let work = &setup.work;
        assert_eq!(work.routine, [MODE_HELD, 0, 1, 0]);
        assert_eq!((work.bank, work.move_no), (Bank::Held, 1));
        assert_eq!(
            (work.neck.flags, work.damage_cnt & DAMAGE_LOCK),
            (1, DAMAGE_LOCK)
        );
        assert_eq!(setup.player.pos, [512, 0, -256]);
        assert_eq!(setup.player.angle, 0x100);
        assert!(setup.work.holds_game);
        run_held_with(&mut setup, &mut life, g4, &mut rnd, |work| {
            work.routine[2] == 2
        });
        assert_eq!(setup.work.move_cnt, 8);
        assert_eq!(setup.player.angle, 0x400, "it faces G4's back at once");
        assert_eq!(setup.work.sounds, [0x401_0001]);
        let [x, _, z] = setup.player.pos;
        assert!((1024 - x).abs() < 8 && (z + 512).abs() < 8, "{x} {z}");
        assert_eq!(rnd.0, expected.0, "no blood in the jaws");
        run_held_with(&mut setup, &mut life, g4, &mut rnd, |work| {
            work.routine[2] == 4
        });
        assert_eq!((setup.work.bank, setup.work.move_no), (Bank::Held, 2));
        assert_eq!(setup.player.angle, 0x400 + 300);
        assert_eq!(setup.work.be_flg & BE_NO_SCA, 0);
        for _ in 0..5 {
            expected.draw();
        }
        assert_eq!(rnd.0, expected.0, "the thrown clip's first tick bleeds");
        // As above: two footfalls, and the walks' mark is none.
        for (frame, mark) in [(4, 0x10000), (6, FRAME_FOOTSTEP), (9, 0x10000)] {
            setup.clips[2].frames[frame].flags = mark;
        }
        setup.player.take_footsteps();
        let thrown_from = setup.player.pos;
        // They cry out after that tick's move.
        run_held_with(&mut setup, &mut life, g4, &mut rnd, |work| {
            work.move_cnt == 3
        });
        let cried_at = setup.player.pos;
        run_held_with(&mut setup, &mut life, g4, &mut rnd, |work| {
            work.routine[2] == 5
        });
        let steps = setup.player.take_footsteps();
        let steps: Vec<_> = steps.iter().map(|s| (s.sound_type, s.right)).collect();
        assert_eq!(steps, [(2, true); 2]);
        run_held_with(&mut setup, &mut life, g4, &mut rnd, |work| {
            work.routine[0] == MODE_MOVE
        });
        let work = &setup.work;
        assert_eq!(work.routine, [MODE_MOVE, 0, 0, 0]);
        assert_eq!((work.bank, work.neck.flags), (Bank::Weapon, 0));
        assert_eq!(work.damage_cnt & DAMAGE_LOCK, 0);
        let cry = work.sounds.iter().find(|s| **s == 0x402_0001).unwrap();
        assert_eq!(cry.pos, cried_at);
        assert!(!work.holds_game, "it drops fg_status's 0x40 itself");
        assert_ne!(setup.player.pos, thrown_from, "the clip throws them");
        assert_eq!(life, 100);
    }

    /// `Em36_pldie00`: killed by G5's body. The player closes on the kill's
    /// base on clip 0 of its second bank at 0x200, half the way a tick,
    /// turning by 0x100 to the facing the body gave them, with a sound at
    /// once and another on frame 8, where they face that way at once; then
    /// the clip places them from the base, turned half round, to its end,
    /// and they lie as it leaves them. Only `Routine_1` 0 has a routine.
    #[test]
    fn g5s_body_kills_the_player_on_its_clip() {
        let g5 = crate::zombie2::G5_ID;
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(7, 0x20, 7);
        setup.work.routine = [MODE_HELD_DIE, 0, 0, 0];
        setup.work.base = [1024, 0, -512];
        setup.work.timers[1] = 0x400;
        setup.work.sounds.clear();
        setup.work.neck.flags = 0;
        setup.player.pos = [0, 0, 0];
        setup.player.angle = 0;
        let mut life = -500;
        run_held_by(&mut setup, &mut life, g5, |_| true);
        let work = &setup.work;
        assert_eq!(work.routine, [MODE_HELD_DIE, 0, 1, 0]);
        assert_eq!((work.bank, work.move_no), (Bank::Held, 0));
        assert_eq!(
            (work.neck.flags, work.damage_cnt & DAMAGE_LOCK),
            (1, DAMAGE_LOCK)
        );
        assert_eq!(work.sounds, [0x401_0001]);
        assert_eq!(setup.player.pos, [512, 0, -256]);
        assert_eq!(setup.player.angle, 0x100);
        assert_eq!(setup.player.anim.blend_step, 0x200);
        run_held_by(&mut setup, &mut life, g5, |work| work.routine[2] == 2);
        assert_eq!(setup.work.move_cnt, 8);
        assert_eq!(setup.player.angle, 0x400);
        assert_eq!(setup.work.sounds, [0x401_0001, 0x401_0001]);
        // Frame 8 of the clip is 63 along its own x.
        run_held_by(&mut setup, &mut life, g5, |_| true);
        let (x, z) = rotate(0x400 + 0x800, 63, 0);
        assert_eq!(setup.player.pos, [1024 + x, 0, -512 + z]);
        assert_eq!(setup.work.bank, Bank::Held);
        run_held_by(&mut setup, &mut life, g5, |work| work.routine[2] == 3);
        let lying = (setup.player.pos, setup.work.move_cnt);
        run_held_by(&mut setup, &mut life, g5, |_| true);
        assert_eq!((setup.player.pos, setup.work.move_cnt), lying);
        assert_eq!(setup.work.sounds.len(), 2);
        assert_eq!(life, -500);
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(7, 0x20, 7);
        setup.work.routine = [MODE_HELD_DIE, 1, 0, 0];
        run_held_by(&mut setup, &mut life, g5, |_| true);
        assert_eq!(setup.work.routine, [MODE_HELD_DIE, 1, 0, 0]);
        setup.work.routine = [MODE_HELD, 0, 0, 0];
        run_held_by(&mut setup, &mut life, g5, |_| true);
        assert_eq!(setup.work.routine, [MODE_HELD, 0, 0, 0]);
    }

    /// `Pldamage_Em37`'s `Routine_1` 0 and 1: a tentacle's blow staggers
    /// the player on their own clip 3 (from behind: they face the
    /// tentacle's way) or 4, at 0x200, with its sound,
    /// knocked 800 towards G5's body, wherever the tentacle is, and half as
    /// far on each tick after, until the clip's end lets them go.
    #[test]
    fn g5s_tentacle_staggers_the_player_towards_the_body() {
        for side in [0u8, 1] {
            let mut setup = Setup::new(0);
            (setup.clips, setup.keyframes) = bank(7, 6, 0);
            setup.work.routine = [MODE_HELD, side, 0, 0];
            setup.work.sounds.clear();
            setup.work.neck.flags = 0;
            setup.player.pos = [3000, 0, 0];
            let mut life = 100;
            run_held_by_arm(&mut setup, &mut life, |_| true);
            let work = &setup.work;
            assert_eq!(work.routine, [MODE_HELD, side, 1, 0]);
            assert_eq!((work.bank, work.move_no), (Bank::Pld, 3 + side));
            assert_eq!(setup.player.anim.blend_step, 0x200);
            assert_eq!(work.sounds, [0x400_0001 | (u32::from(side) + 1) << 16]);
            assert_eq!(
                (work.neck.flags, work.damage_cnt & DAMAGE_LOCK),
                (0x12, DAMAGE_LOCK)
            );
            assert_eq!((setup.player.pos, work.spd), ([2200, 0, 0], [-400, 0, 0]));
            run_held_by_arm(&mut setup, &mut life, |_| true);
            assert_eq!(setup.player.pos, [1800, 0, 0]);
            run_held_by_arm(&mut setup, &mut life, |work| work.routine[0] == MODE_MOVE);
            let work = &setup.work;
            assert_eq!(work.routine, [MODE_MOVE, 0, 0, 0]);
            assert_eq!((work.damage_cnt, work.neck.flags), (0, 0));
            assert!(setup.player.pos[0] < 1500, "{:?}", setup.player.pos);
            assert_eq!(life, 100);
        }
        // Along the room's z too, by where the body is.
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(7, 6, 0);
        setup.work.routine = [MODE_HELD, 0, 0, 0];
        setup.player.pos = [0, 0, -3000];
        let mut life = 100;
        run_held_by_arm(&mut setup, &mut life, |_| true);
        assert_eq!(setup.player.pos, [0, 0, -2200]);
    }

    /// `Pldamage_Em37`'s `Routine_1` 2: a strike from far off throws the
    /// player on clip 2 of the tentacle's bank from its frame 6 (at 0x400),
    /// out of the pushes, back from the way they face at
    /// 800 and 100 along the room's -x a tick, for five ticks at least and
    /// then until a wall stops them, during the clip or after it; clips 0
    /// and 1 against it, and their own clip 6, played backwards at 0x200,
    /// stands them up.
    #[test]
    fn g5s_far_strike_throws_the_player_until_a_wall() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(7, 0x18, 0);
        setup.work.routine = [MODE_HELD, 2, 0, 0];
        setup.work.sounds.clear();
        setup.player.pos = [9000, 0, 0];
        setup.player.angle = 0;
        // The last frame of their own clip 6, which standing up starts on.
        setup.clips[6].frames[0x17].flags = 1;
        let mut life = 100;
        run_held_by_arm(&mut setup, &mut life, |_| true);
        let work = &setup.work;
        assert_eq!(work.routine, [MODE_HELD, 2, 1, 0]);
        assert_eq!((work.bank, work.move_no, work.move_cnt), (Bank::Held, 2, 7));
        assert_eq!(setup.player.anim.blend_step, 0x400);
        assert_eq!(work.sounds, [0x401_0001]);
        assert_eq!((work.neck.flags, work.be_flg & 2), (1, 2));
        assert_eq!(
            (work.damage_cnt & DAMAGE_LOCK, work.timers[2]),
            (DAMAGE_LOCK, 4)
        );
        // 100 along -x, and 800 back from facing +x.
        assert_eq!(setup.player.pos, [9000 - 900, 0, 0]);
        // A wall in the first five ticks doesn't stop them.
        setup.work.sca_hit = true;
        for tick in 2..=4 {
            run_held_by_arm(&mut setup, &mut life, |_| true);
            assert!(setup.work.routine[2] < 3, "tick {tick}");
            assert_eq!(setup.player.pos[0], 9000 - 900 * tick);
        }
        // On the fifth it does: they stop where the tick's 100 leaves them.
        run_held_by_arm(&mut setup, &mut life, |_| true);
        let work = &setup.work;
        assert_eq!(work.routine, [MODE_HELD, 2, 3, 0]);
        assert_eq!((work.move_no, work.move_cnt, work.spd[0]), (0, 0, 0));
        assert_eq!(work.sounds[1..], [0x402_0001, 0x229_0001]);
        assert_eq!(setup.player.pos, [9000 - 3600 - 100, 0, 0]);
        let stopped = setup.player.pos;
        run_held_by_arm(&mut setup, &mut life, |work| work.routine[2] == 4);
        assert_eq!((setup.work.bank, setup.work.move_no), (Bank::Held, 1));
        assert_eq!(setup.work.be_flg & 2, 2);
        run_held_by_arm(&mut setup, &mut life, |work| work.routine[2] == 5);
        let work = &setup.work;
        assert_eq!((work.move_no, work.be_flg & 2), (6, 0));
        assert_eq!((work.damage_cnt & DAMAGE_LOCK, work.neck.flags), (0, 0));
        assert!(!work.holds_game, "it drops fg_status's 0x40 itself");
        run_held_by_arm(&mut setup, &mut life, |_| true);
        let work = &setup.work;
        assert_eq!((work.bank, work.move_cnt, work.now_seq), (Bank::Pld, 1, 1));
        assert_eq!(setup.player.anim.blend_step, 0x200);
        run_held_by_arm(&mut setup, &mut life, |work| work.routine[0] == MODE_MOVE);
        assert_eq!(setup.work.bank, Bank::Weapon);
        assert_eq!(setup.player.pos, stopped);
        // With no wall they fly on, past the clip's end, and the next wall
        // stops them all the same.
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(7, 0x18, 0);
        setup.work.routine = [MODE_HELD, 2, 0, 0];
        setup.player.pos = [9000, 0, 0];
        setup.player.angle = 0;
        for _ in 0..40 {
            run_held_by_arm(&mut setup, &mut life, |_| true);
        }
        assert_eq!(setup.work.routine[2], 2);
        assert_eq!(setup.player.pos, [9000 - 900 * 40, 0, 0]);
        setup.work.sca_hit = true;
        run_held_by_arm(&mut setup, &mut life, |_| true);
        assert_eq!((setup.work.routine[2], setup.work.move_no), (3, 0));
        // Facing along z they fly back along z, and still 100 along -x.
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(7, 0x18, 0);
        setup.work.routine = [MODE_HELD, 2, 0, 0];
        setup.player.pos = [9000, 0, 0];
        setup.player.angle = 0x400;
        run_held_by_arm(&mut setup, &mut life, |_| true);
        let (_, back) = rotate(0xC00, 800, 0);
        assert_eq!(back.abs(), 800);
        assert_eq!(setup.player.pos, [9000 - 100, 0, back]);
    }

    /// `Pldamage_Em37`'s `Routine_1` 3 and 4: a stab knocks the player 600
    /// towards the body, wherever the tentacle is, on clip 4 of the
    /// tentacle's bank from its frame 7, or on clip 5 for one another blow
    /// held, whose feet come down on its frames 3 and 11 (at 0x100); then
    /// clip 3 for sixteen ticks and clip 1 (at 0x400),
    /// and their own clip 6 played backwards.
    #[test]
    fn g5s_stab_knocks_the_player_down() {
        for (one, clip, frame) in [(3u8, 4u8, 8u8), (4, 5, 1)] {
            let mut setup = Setup::new(0);
            (setup.clips, setup.keyframes) = bank(7, 0x10, 0);
            setup.clips[6].frames[0xF].flags = 1;
            setup.work.routine = [MODE_HELD, one, 0, 0];
            setup.work.sounds.clear();
            setup.work.neck.flags = 0;
            setup.player.pos = [3000, 0, 0];
            let mut life = 100;
            run_held_by_arm(&mut setup, &mut life, |_| true);
            let work = &setup.work;
            assert_eq!(work.routine, [MODE_HELD, one, 1, 0]);
            assert_eq!(
                (work.bank, work.move_no, work.move_cnt),
                (Bank::Held, clip, frame)
            );
            assert_eq!(setup.player.anim.blend_step, 0x100);
            assert_eq!(work.sounds, [0x402_0001]);
            assert_eq!(
                (work.neck.flags, work.damage_cnt & DAMAGE_LOCK),
                (0x12, DAMAGE_LOCK)
            );
            assert_eq!((setup.player.pos, work.spd), ([2400, 0, 0], [-300, 0, 0]));
            setup.player.take_footsteps();
            run_held_by_arm(&mut setup, &mut life, |work| work.routine[2] == 2);
            assert_eq!((setup.work.move_no, setup.work.timers[0]), (3, 0xF));
            // Both clips pass frame 11; only the second's has the footfalls.
            // Their foot is 0, which counts as the right one.
            let steps = setup.player.take_footsteps();
            assert_eq!(steps.len(), if one == 4 { 2 } else { 0 });
            assert!(steps.iter().all(|step| step.right));
            for left in (0..0xF).rev() {
                run_held_by_arm(&mut setup, &mut life, |_| true);
                assert_eq!((setup.work.routine[2], setup.work.timers[0]), (2, left));
            }
            run_held_by_arm(&mut setup, &mut life, |_| true);
            assert_eq!((setup.work.routine[2], setup.work.move_no), (3, 1));
            run_held_by_arm(&mut setup, &mut life, |work| work.routine[2] == 4);
            let work = &setup.work;
            assert_eq!((work.move_no, work.neck.flags), (6, 0));
            assert_eq!(work.damage_cnt & DAMAGE_LOCK, 0);
            assert!(!work.holds_game);
            run_held_by_arm(&mut setup, &mut life, |_| true);
            let work = &setup.work;
            assert_eq!((work.bank, work.move_cnt, work.now_seq), (Bank::Pld, 1, 1));
            assert_eq!(setup.player.anim.blend_step, 0x200);
            run_held_by_arm(&mut setup, &mut life, |work| work.routine[0] == MODE_MOVE);
            assert_eq!(setup.work.bank, Bank::Weapon);
            assert_eq!(life, 100);
        }
    }

    #[test]
    fn a_player_dying_in_a_zombies_hands_ends_with_lifes_mark() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(0x11, 4, 0);
        setup.work.routine = [MODE_HELD_DIE, 1, 0, 0];
        let mut life = -20;
        run_held(&mut setup, &mut life, |work| work.routine[2] == 1);
        assert_eq!(setup.work.move_no, 0xF);
        assert_eq!(life, -20);
        run_held(&mut setup, &mut life, |work| work.routine[2] == 3);
        assert_eq!(setup.work.move_no, 0x10);
        assert_eq!(life, i16::MIN);
    }

    #[test]
    fn a_crows_release_keeps_the_last_frame_of_its_own_bank() {
        let keyframes = |rotation: i16, count: usize| -> Vec<Keyframe> {
            (0..count)
                .map(|index| Keyframe {
                    offset: [0; 3],
                    vertex: [0; 3],
                    rotations: vec![[rotation + index as i16, 0, 0]],
                })
                .collect()
        };
        let setup = Setup::new(0);
        let (held_clips, _) = bank(3, 2, 0);
        let held_keyframes = keyframes(100, 2);
        let weapon_keyframes = keyframes(3000, 2);
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: (&held_clips, &weapon_keyframes),
                weapon: (&held_clips, &weapon_keyframes),
                room: (&held_clips, &weapon_keyframes),
                held: (&held_clips, &held_keyframes),
            },
            input: Input::default(),
            options: Options::default(),
            id: 0,
            life: 200,
            poisoned: false,
            stopped: false,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &[],
            enemies: 0,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        let Setup {
            mut work,
            mut player,
            ..
        } = setup;
        // `FUN_00463210`'s peck, on its last frame.
        work.routine = [MODE_HELD, 0, 4, 0];
        work.neck.flags = 0x12;
        work.damage_cnt = DAMAGE_LOCK;
        work.bank = Bank::Held;
        work.move_no = 2;
        work.move_cnt = 1;
        work.hokan = 0;
        let mut rnd = crate::zombie2::Rnd::default();
        let mut life = 200;
        let mut held = Held {
            holder: [0; 3],
            holder_angle: 0,
            holder_aim: 0,
            holder_id: crate::zombie2::CROW_ID,
            holder_move_cnt: 0,
            holder_grip: None,
            holder_slot: None,
            work0: [0; 3],
            splayer: [0; 2],
            draw_buffer: 0,
            rnd: &mut rnd,
            life: &mut life,
            released: false,
            die: false,
            knocks: 0,
        };
        player_held(&mut work, &mut player, &tick, &mut held);
        assert!(held.released);
        assert_eq!(work.bank, Bank::Weapon);
        assert_eq!(work.neck.flags, 0x12);
        assert_eq!(work.damage_cnt, DAMAGE_LOCK);
        let pose = player
            .anim
            .pose_keyframe(&held_clips, &weapon_keyframes)
            .unwrap();
        assert_eq!(pose.rotations, vec![[101, 0, 0]]);
    }

    #[test]
    fn a_dead_players_wait_starts_counting_on_the_tick_it_draws() {
        let mut setup = Setup::new(0);
        setup.work.routine = [MODE_HELD_DIE, 0, 4, 0];
        let mut life = i16::MIN;
        run_held(&mut setup, &mut life, |work| work.routine[2] == 5);
        // `Rnd`'s first draw, 0x7D, gives 0x1D + 3, less the tick just run.
        assert_eq!(setup.work.timers[2], 0x1F);
    }

    /// A back walk from a stand at the origin, facing +x, with `targets`.
    fn backing(targets: Vec<NeckTarget>) -> Setup {
        let mut setup = Setup::new(10);
        (setup.clips, setup.keyframes) = bank(10, 40, 10);
        setup.player.pos = [0; 3];
        setup.player.angle = 0;
        setup.neck_targets = targets;
        setup
    }

    fn back() -> Input {
        Input {
            down: true,
            ..Input::default()
        }
    }

    /// An enemy ahead at `distance`, facing the player.
    fn facing_enemy(distance: u32) -> NeckTarget {
        NeckTarget {
            angle: 0x800,
            ..neck_target(2, 0, 0.0, distance)
        }
    }

    #[test]
    fn a_turns_footfall_is_a_steps_noise() {
        let mut setup = Setup::new(10);
        (setup.clips, setup.keyframes) = bank(10, 40, 10);
        for clip in &mut setup.clips {
            for frame in &mut clip.frames {
                frame.flags = FRAME_FOOTSTEP;
            }
        }
        let left = Input {
            left: true,
            ..Input::default()
        };
        setup.tick(left, 200);
        assert_eq!(setup.work.routine[1], MOVE_ROTATE);
        assert_ne!(setup.work.noise & 2, 0, "a footfall's noise");
    }

    /// A setup in water `water` whose skeleton has parts 11 and 14 (the
    /// hands) on the root, at heights `hand11` and `hand14`.
    fn wading(water: i16, hand11: i16, hand14: i16) -> Setup {
        let mut setup = Setup::new(10);
        (setup.clips, setup.keyframes) = bank(10, 40, 10);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; 15];
        }
        setup.skeleton.relative = vec![[0; 3]; 15];
        setup.skeleton.relative[11] = [-200, hand11, 0];
        setup.skeleton.relative[14] = [200, hand14, 0];
        setup.skeleton.children = vec![Vec::new(); 15];
        setup.skeleton.children[0] = vec![11, 14];
        setup.work.water = water;
        setup.seed();
        setup
    }

    /// Runs `ticks` ticks of `input` and gives, for each, `Move_cnt` after
    /// the move, the `Esp_call`s it made (with their `Rnd` drawn from `rnd`)
    /// and the `Rnd` draws they took.
    fn wade(
        setup: &mut Setup,
        input: Input,
        ticks: usize,
        rnd: &mut crate::zombie2::Rnd,
    ) -> Vec<(u8, Vec<EffectCall>, Vec<u16>)> {
        (0..ticks)
            .map(|_| {
                setup.tick(input, 200);
                let before = *rnd;
                setup.work.water_draws(rnd);
                let effects = std::mem::take(&mut setup.work.effects);
                let mut replay = before;
                let mut draws = Vec::new();
                while replay != *rnd && draws.len() < 16 {
                    draws.push(u16::from(replay.draw()));
                }
                (setup.work.move_cnt, effects, draws)
            })
            .collect()
    }

    fn turn_left() -> Input {
        Input {
            left: true,
            ..Input::default()
        }
    }

    fn walk_forward() -> Input {
        Input {
            up: true,
            ..Input::default()
        }
    }

    /// `pl_mv_01`'s, `_02`'s, `_03`'s and `_04`'s splashes: in water within
    /// 300 of a hand, on each odd `Move_cnt`, one `Esp_call(Rnd() * 4 +
    /// 0x60C | 0x1A000000)` off part 11, then one off part 14, 300 down each
    /// hand's matrix as the last tick drew it, and nothing on even ones.
    #[test]
    fn the_walk_and_the_turn_splash_off_the_hands_on_odd_frames_in_deep_water() {
        let run = Input {
            up: true,
            run: true,
            ..Input::default()
        };
        for (input, routine) in [
            (walk_forward(), MOVE_FORWARD),
            (turn_left(), MOVE_ROTATE),
            (run, MOVE_RUN),
            (back(), MOVE_BACKWARD),
        ] {
            let mut setup = wading(-800, -900, -900);
            setup.player.pos = [1000, 0, 2000];
            setup.seed();
            let mut rnd = crate::zombie2::Rnd::default();
            let mut odd = 0;
            for tick in 0..12 {
                let angle = setup.player.angle;
                let hands = {
                    let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
                    let tick = Tick {
                        room: &setup.room,
                        skeleton: &setup.skeleton,
                        morphs: &[],
                        banks: Banks {
                            pld: bank,
                            weapon: bank,
                            room: bank,
                            held: bank,
                        },
                        input,
                        options: Options::default(),
                        id: 0,
                        life: 200,
                        poisoned: false,
                        stopped: false,
                        weapon: setup.weapon,
                        necks: [None; NECK_WORKS],
                        targets: &[],
                        neck_targets: &[],
                        enemies: 0,
                        pushing: false,
                        objects: &[],
                        bodies: &[],
                        key_trg: 0,
                        player_angle: None,
                    };
                    let mover = Mover::new(&mut setup.work, &mut setup.player, &tick);
                    [
                        mover.part_point(11, [0, 300, 0]),
                        mover.part_point(14, [0, 300, 0]),
                    ]
                };
                let [(move_cnt, effects, draws)] =
                    <[_; 1]>::try_from(wade(&mut setup, input, 1, &mut rnd)).unwrap();
                assert_eq!(setup.work.routine[1], routine, "tick {tick}");
                if move_cnt & 1 == 0 {
                    assert!(
                        effects.is_empty(),
                        "{routine}: an even frame splashes nothing"
                    );
                    assert!(draws.is_empty(), "{routine}: nor draws");
                    continue;
                }
                odd += 1;
                assert_eq!(draws.len(), 2, "{routine}: a draw for each hand");
                let dir = setup.player.angle as i16;
                let expected: Vec<_> = (0..2)
                    .map(|hand| {
                        // The hands the last tick drew, before this
                        // tick's move.
                        let at = hands[hand].expect("a drawn hand");
                        EffectCall {
                            kind: 0x1A,
                            row: 0,
                            size: draws[hand] * 4 + 0x60C,
                            dir,
                            at: at.map(|axis| axis as i16),
                            motion: None,
                            on: None,
                            turn: None,
                            generation: None,
                        }
                    })
                    .collect();
                assert_eq!(effects, expected, "{routine}, tick {tick}");
                if routine != MOVE_ROTATE {
                    assert_eq!(angle as i16, dir, "{routine}: the walks don't turn");
                }
            }
            assert!(odd >= 5, "{routine}: {odd} odd frames");
        }
    }

    /// `pl_mv05_w1_t3` (`0x4d69f0`), lowering the gun: in water each hand
    /// within 300 of it splashes on every tick, the first with the clip's
    /// start, 200 along the hand's matrix as the last tick drew it (not the
    /// other phases' 300), facing as before the turn, one `Rnd` each. Room
    /// 407's probe runs differed from tick 647 for want of these.
    #[test]
    fn lowering_the_gun_in_water_splashes_off_both_hands_every_tick() {
        // Part 14 at -950 is within 300 of the water but not within the
        // fire's 200.
        let mut setup = wading(-700, -900, -950);
        setup.player.pos = [1000, 0, 2000];
        setup.player.angle = 0x100;
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 3, 0];
        let mut rnd = crate::zombie2::Rnd::default();
        for tick in 0..3 {
            let facing = setup.player.angle;
            let hands = setup.with_mover(|mover| {
                let hands = [11, 14].map(|part| mover.part_point(part, [0, 200, 0]));
                let drawn = mover.drawn_parts();
                mover.aim_lower(KEY_LEFT, &drawn);
                hands
            });
            assert_eq!(
                setup.player.angle,
                facing.wrapping_sub(AIM_HOLD_TURN) & 0xFFF,
                "it turns"
            );
            let before = rnd;
            setup.work.water_draws(&mut rnd);
            let mut expected = before;
            let sizes = [0; 2].map(|_: i32| u16::from(expected.draw()) * 4 + 0x60C);
            assert_eq!(rnd, expected, "tick {tick}: one draw a hand");
            let calls: Vec<_> = std::mem::take(&mut setup.work.effects)
                .into_iter()
                .map(|call| (call.kind, call.row, call.size, call.dir, call.at))
                .collect();
            let want: Vec<_> = (0..2)
                .map(|hand| {
                    let at = hands[hand].expect("a drawn hand");
                    (0x1A, 0, sizes[hand], facing as i16, at.map(|v| v as i16))
                })
                .collect();
            assert_eq!(calls, want, "tick {tick}");
        }
        assert_eq!(setup.work.move_no, AIM_RAISE_CLIP);

        // Out of the water, and with the water more than 300 under a hand,
        // nothing splashes and nothing is drawn.
        for (water, splashes) in [(0, 0), (-500, 0), (-620, 1)] {
            let mut setup = wading(water, -900, -950);
            setup.work.routine = [MODE_MOVE, MOVE_AIM, 3, 0];
            setup.with_mover(|mover| {
                let drawn = mover.drawn_parts();
                mover.aim_lower(0, &drawn);
            });
            assert_eq!(setup.work.effects.len(), splashes, "water {water}");
        }
    }

    /// Each hand splashes only while the water is within 300 of it.
    #[test]
    fn a_wading_splash_wants_the_water_within_300_of_the_hand() {
        // Part 11 at -500 (within 300 from -200), part 14 at -900 (from -600).
        for (water, splashes) in [(-400, 1), (-700, 2), (-180, 0), (-150, 0)] {
            let mut setup = wading(water, -500, -900);
            let mut rnd = crate::zombie2::Rnd::default();
            for (move_cnt, effects, draws) in wade(&mut setup, walk_forward(), 6, &mut rnd) {
                let expected = if move_cnt & 1 != 0 { splashes } else { 0 };
                assert_eq!(effects.len(), expected, "water {water}, frame {move_cnt}");
                assert_eq!(draws.len(), expected, "water {water}, frame {move_cnt}");
            }
        }
    }

    /// Out of the water (`Water` 0) the walk and the turn splash nothing and
    /// draw nothing, though `0 < hand + 300` would hold.
    #[test]
    fn out_of_the_water_the_walk_and_the_turn_splash_nothing() {
        for input in [walk_forward(), turn_left()] {
            let mut setup = wading(0, 0, 0);
            let mut rnd = crate::zombie2::Rnd::default();
            for (_, effects, draws) in wade(&mut setup, input, 6, &mut rnd) {
                assert!(effects.is_empty());
                assert!(draws.is_empty());
            }
            assert_eq!(rnd, crate::zombie2::Rnd::default());
        }
    }

    #[test]
    fn the_back_walk_looks_at_an_enemy_in_view_every_15_ticks() {
        let mut setup = backing(vec![facing_enemy(2000)]);
        setup.tick(back(), 200);
        assert_eq!(setup.work.routine[1], MOVE_BACKWARD);
        assert_eq!(setup.work.move_no, BACK_LOOK_CLIP, "seen on the first tick");
        assert_eq!(setup.work.move_cnt, 1, "on the frame it had");
        assert_eq!(setup.work.spd, [10, 0, 0], "a first frame steps as ever");
        assert_ne!(setup.work.noise & 2, 0, "a step's noise");
        assert_eq!(setup.work.back_wait, BACK_LOOK_WAIT - 1);

        setup.neck_targets.clear();
        for _ in 1..BACK_LOOK_WAIT {
            setup.tick(back(), 200);
            assert_eq!(setup.work.move_no, BACK_LOOK_CLIP, "not time to look yet");
        }
        assert_eq!(setup.work.back_wait, 0);
        let frame = setup.work.move_cnt;
        assert_eq!(frame, 15);
        setup.tick(back(), 200);
        assert_eq!(setup.work.move_no, BACK_CLIPS[0], "nobody in view");
        assert_eq!(
            setup.work.move_cnt,
            frame / BACK_LOOK_FRAME_STEP * BACK_LOOK_FRAME_STEP + 1,
            "back on a multiple of 7, then a frame on"
        );
        assert_eq!(setup.work.spd, [0; 3], "a swap mid-clip loses its step");
        assert!(!setup.work.back_look);
        assert_eq!(setup.work.back_wait, BACK_LOOK_WAIT - 1);
    }

    /// `Lim_dir_ck` leaves `pEnemy_ptr` on the nearest it sees, whatever the
    /// slots' order, and on the player when it sees nobody.
    #[test]
    fn the_back_walks_look_points_the_player_at_the_nearest_it_sees() {
        let slot = |slot: usize, distance| NeckTarget {
            index: slot + 2,
            ..facing_enemy(distance)
        };
        let mut setup = backing(vec![slot(3, 3000), slot(5, 1500), slot(6, 2000)]);
        setup.work.aim_target = Some(3);
        setup.tick(back(), 200);
        assert_eq!(setup.work.aim_target, Some(5));

        setup.neck_targets.clear();
        for _ in 1..BACK_LOOK_WAIT {
            setup.tick(back(), 200);
            assert_eq!(setup.work.aim_target, Some(5), "not time to look yet");
        }
        setup.tick(back(), 200);
        assert_eq!(setup.work.aim_target, None);
    }

    #[test]
    fn the_back_walk_looks_only_at_an_enemy_alive_upright_near_in_view_and_facing() {
        let behind = std::f64::consts::PI;
        let cases = [
            (
                "the second player",
                NeckTarget {
                    index: 1,
                    ..facing_enemy(2000)
                },
            ),
            (
                "dead",
                NeckTarget {
                    life: -1,
                    ..facing_enemy(2000)
                },
            ),
            (
                "on the floor",
                NeckTarget {
                    kind: 0x2000,
                    ..facing_enemy(2000)
                },
            ),
            // `SquareRoot0` rounds down: 5000 itself comes out under the reach.
            ("too far", facing_enemy(BACK_LOOK_REACH + 100)),
            (
                "facing away",
                NeckTarget {
                    angle: 0,
                    ..facing_enemy(2000)
                },
            ),
            (
                "behind",
                NeckTarget {
                    angle: 0,
                    ..neck_target(2, 0, behind, 2000)
                },
            ),
        ];
        for (what, target) in cases {
            let mut setup = backing(vec![target]);
            setup.tick(back(), 200);
            assert_eq!(setup.work.move_no, BACK_CLIPS[0], "{what}");
        }
        let mut setup = backing(vec![facing_enemy(BACK_LOOK_REACH - 10)]);
        setup.tick(back(), 200);
        assert_eq!(setup.work.move_no, BACK_LOOK_CLIP, "just within reach");

        let mut setup = backing(vec![facing_enemy(2000)]);
        setup.enemies = Some(0);
        setup.tick(back(), 200);
        assert_eq!(setup.work.move_no, BACK_CLIPS[0], "the room has no enemies");

        let mut setup = backing(vec![facing_enemy(2000)]);
        setup.work.d_life_u = 1;
        setup.tick(back(), 50);
        assert_eq!(
            (setup.work.d_life_u, setup.work.move_no),
            (1, BACK_CLIPS[1]),
            "hurt, it doesn't look"
        );
    }

    fn input(up: bool, right: bool, run: bool) -> Input {
        Input {
            up,
            right,
            run,
            ..Input::default()
        }
    }

    /// A setup holding a handgun, in banks with every stance clip.
    fn armed(loaded: bool, spare: bool) -> Setup {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(0x11, 4, 0);
        setup.weapon = Weapon {
            id: 2,
            loaded,
            spare,
            rounds: u8::from(loaded) * 18,
            infinite: false,
            manual: false,
            free_aim: false,
            handgun: HandgunFrame::default(),
        };
        setup
    }

    fn aiming(fire: bool, fire_pressed: bool) -> Input {
        Input {
            aim: true,
            fire,
            fire_pressed,
            ..Input::default()
        }
    }

    /// A setup at `pos` facing `angle`, with stairs along z over floor 0.
    fn at_stairs(pos: [i32; 3], angle: u16) -> Setup {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(10, 12, 0);
        setup.room.sca = Some(crate::state::Sca {
            records: vec![ScaRect {
                x: 1000,
                z: 1000,
                width: 1000,
                depth: 1000,
                id: 0x8000 | 12,
                kind: 0x906F,
                floor: 3,
            }],
            ..Default::default()
        });
        setup.player.pos = pos;
        setup.player.angle = angle;
        setup
    }

    fn action() -> Input {
        Input {
            action_held: true,
            ..Input::default()
        }
    }

    /// Room 203's box at rest against the shelf (`box_203`): its box's
    /// centre at z -25186, 600 by 675, its top at -1800.
    fn box_203() -> crate::objects::ObjectRecord {
        let mut record = crate::objects::ObjectRecord {
            flag: crate::objects::OBJECT_FLAG_ACTIVE,
            pos: [-18673, 0, -25236],
            rotation: [0, -1024, 0],
            be_flg: 0x181,
            id: 2,
            atd2: crate::objects::ObjectAtd {
                ofs: [50, -900, 0],
                at_w: 675,
                at_h: 900,
                at_d: 600,
            },
            ..crate::objects::ObjectRecord::default()
        };
        record.set_ofs();
        record
    }

    /// Leon in a room with no walls and 203's box, at `pos`, heading `angle`.
    fn by_the_box(pos: [i32; 3], angle: u16) -> Setup {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(10, 60, 0);
        setup.room.sca = Some(crate::state::Sca::default());
        setup.objects = vec![box_203()];
        setup.player.pos = pos;
        setup.player.angle = angle;
        setup.player.radius = 450;
        setup.work.routine = [MODE_MOVE, MOVE_IDLE, 0, 0];
        setup
    }

    /// `box_203`: the action key at the box's +z face, facing it.
    #[test]
    fn the_action_key_climbs_onto_a_box_it_faces() {
        let mut setup = by_the_box([-18700, 0, -24060], 1024);
        setup.tick(action(), 200);
        assert_eq!(setup.work.routine[..3], [MODE_MOVE, MOVE_CLIMB, 0]);
        assert_eq!(setup.work.on_object, Some(0));
        // `Oma_front_ck`'s arm takes no more than 38 degrees.
        let mut setup = by_the_box([-18700, 0, -24060], 1024 + 0x1C0);
        setup.tick(action(), 200);
        assert_ne!(setup.work.routine[1], MOVE_CLIMB);
        // Nor an object that can't be climbed (10C's statues, 216's van).
        let mut setup = by_the_box([-18700, 0, -24060], 1024);
        setup.objects[0].be_flg = 0x81;
        setup.tick(action(), 200);
        assert_ne!(setup.work.routine[1], MOVE_CLIMB);
        assert_eq!(setup.work.on_object, None);
    }

    /// `pl_mv_08`'s `Oma_ob_pull2`: 4 a frame toward the box, nothing once
    /// the player is on its top.
    #[test]
    fn a_climb_onto_an_object_draws_the_player_in() {
        let mut setup = by_the_box([-18700, 0, -24060], 1024);
        setup.work.on_object = Some(0);
        setup.work.routine = [MODE_MOVE, MOVE_CLIMB, 0, 2];
        setup.tick(Input::default(), 200);
        assert_eq!(setup.player.pos, [-18700, 0, -24064]);
        let mut setup = by_the_box([-18700, -1800, -25064], 1024);
        setup.work.on_object = Some(0);
        setup.work.routine = [MODE_MOVE, MOVE_CLIMB, 0, 4];
        setup.tick(Input::default(), 200);
        assert_eq!(setup.player.pos, [-18700, -1800, -25064]);
        assert_eq!(setup.work.routine[1], MOVE_IDLE);
    }

    /// `box_203`'s way down: off the top's +z edge, with no drop record.
    #[test]
    fn the_action_key_jumps_down_off_the_object_stood_on() {
        // As `box_203` presses it, a little off square.
        let mut setup = by_the_box([-18574, -1800, -24736], 3120);
        setup.work.floor = 1;
        setup.work.on_object = Some(0);
        setup.tick(action(), 200);
        assert_eq!(
            setup.work.routine[..3],
            [MODE_MOVE, MOVE_CLIMB, CLIMB_IS_DROP]
        );
        assert_eq!(setup.work.on_object, None);
        // From the middle the point ahead is still over the box.
        let mut setup = by_the_box([-18673, -1800, -25186], 3072);
        setup.work.floor = 1;
        setup.work.on_object = Some(0);
        setup.tick(action(), 200);
        assert_ne!(setup.work.routine[1], MOVE_CLIMB);
        // Off the floor with no object stood on and no drop record, nothing.
        let mut setup = by_the_box([0, -1800, 0], 3072);
        setup.tick(action(), 200);
        assert_ne!(setup.work.routine[1], MOVE_CLIMB);
    }

    /// No jump down onto another object: one 900 high under the landing
    /// point holds it. Its box is stale (`Atd` at the origin), as
    /// `Sca_ck_hit`'s `Oma_set_ofs` finds it.
    #[test]
    fn no_jump_down_onto_another_object() {
        let mut setup = by_the_box([-18574, -1800, -24736], 3120);
        setup.work.floor = 1;
        setup.work.on_object = Some(0);
        setup.objects.push(crate::objects::ObjectRecord {
            flag: crate::objects::OBJECT_FLAG_ACTIVE,
            pos: [-18574, 0, -23736],
            be_flg: 0x81,
            atd2: crate::objects::ObjectAtd {
                ofs: [0, -900, 0],
                at_w: 675,
                at_h: 900,
                at_d: 600,
            },
            ..crate::objects::ObjectRecord::default()
        });
        setup.tick(action(), 200);
        assert_ne!(setup.work.routine[1], MOVE_CLIMB);
        assert_eq!(setup.work.on_object, Some(0));
    }

    /// Nor onto another character (`Oma_obj_ck_all`), but by one clear of
    /// the landing or out of play for the pushes (`Be_flg`'s 2).
    #[test]
    fn no_jump_down_onto_another_character() {
        let jumps = |x: i32, be_flg: u32| {
            let mut setup = by_the_box([-18574, -1800, -24736], 3120);
            setup.work.floor = 1;
            setup.work.on_object = Some(0);
            setup.bodies.push(crate::zombie2::Oba {
                be_flg,
                atd: crate::zombie2::Atd {
                    at_w: 450,
                    at_h: 0x5FA,
                    at: [x, -0x5FA, -23736],
                    ..Default::default()
                },
                ..Default::default()
            });
            setup.tick(action(), 200);
            setup.work.routine[1] == MOVE_CLIMB
        };
        assert!(!jumps(-18574, 1));
        assert!(jumps(-18574 + 1000, 1));
        assert!(jumps(-18574, 3));
    }

    /// `Sca_ck_em` leaves `Sca_info` empty on an object: no stairs.
    #[test]
    fn no_stairs_from_an_object() {
        let mut setup = at_stairs([1500, 0, 700], 0xC00);
        setup.objects = vec![box_203()];
        setup.work.on_object = Some(0);
        setup.tick(action(), 200);
        assert_ne!(setup.work.routine[1], MOVE_STAIRS);
    }

    /// `pl_mv_09` lands on an object's top and stands on it. The landing
    /// takes `Ground` from the draw before (`Game_loop`'s), here under the
    /// body.
    #[test]
    fn a_jump_down_lands_on_an_objects_top() {
        let mut setup = by_the_box([-18673, -3600, -25186 + 1000], 1024);
        setup.work.routine = [MODE_MOVE, MOVE_JUMP_DOWN, 2, 2];
        for _ in 0..100 {
            if setup.work.routine[1] != MOVE_JUMP_DOWN {
                break;
            }
            setup.work.kage_at = setup.player.pos;
            (setup.work).find_ground(None, &setup.objects, setup.player.angle);
            setup.tick(Input::default(), 200);
        }
        assert_eq!(setup.work.on_object, Some(0));
        // The jump's 1000 onto its middle, and one pull of 48 more: on the
        // tick of the jump the box is still where they jumped from, outside
        // the top. Room 603's step down onto its crate is recorded so.
        assert_eq!(setup.player.pos, [-18673, -1800, -25186 - 0x30]);
    }

    #[test]
    fn the_action_key_climbs_stairs_from_the_low_end_and_descends_from_the_high() {
        let mut setup = at_stairs([1500, 0, 700], 0xC00);
        setup.tick(action(), 200);
        assert_eq!(setup.work.routine[1], MOVE_STAIRS);
        assert_eq!(setup.work.timers[0], 0xC00);
        assert_eq!(setup.work.timer2, 0);
        assert!(setup.work.climbing());

        let mut setup = at_stairs([1500, 0, 2300], 0x400);
        setup.tick(action(), 200);
        assert_eq!(setup.work.routine[1], MOVE_STAIRS);
        assert_eq!(setup.work.timers[0], 0x400);
        assert_eq!(setup.work.timer2, 1);
    }

    #[test]
    fn a_climb_steps_floor_the_whole_flight_before_its_first_step() {
        for (pos, angle, start) in [([1500, 0, 700], 0xC00, 0), ([1500, 0, 2300], 0x400, 5)] {
            let mut setup = at_stairs(pos, angle);
            setup.work.floor = start;
            setup.tick(action(), 200);
            let flight = setup.work.timer1 as u8;
            let up = setup.work.timer2 == 0;
            assert!(flight > 0);
            while setup.work.routine[2] < 3 {
                assert_eq!(setup.work.floor, start, "the turn keeps it");
                setup.tick(Input::default(), 200);
            }
            let want = if up { start + flight } else { start - flight };
            assert_eq!(setup.work.floor, want);
            for _ in 0..200 {
                if setup.work.routine[1] != MOVE_STAIRS {
                    break;
                }
                setup.tick(Input::default(), 200);
                assert_eq!(setup.work.floor, want, "not with the height");
            }
        }
    }

    /// A script's walk with stairs (`plc_dest` routine 0x12, `Spl_sce12`)
    /// takes the stairs in front of it by `Aida_mv07` (routine 0x1A), off
    /// the walls (`Be_flg`'s 8) until its last step, which raises the room
    /// flag and leaves the body on routine 6. A plain walk (routine 4)
    /// passes them by.
    #[test]
    fn a_scripts_walk_with_stairs_climbs_them() {
        let mut setup = at_stairs([1500, 0, 700], 0xC00);
        setup.work.routine = [MODE_SCENARIO, 6, 0, 0];
        plc_dest(&mut setup.work, 0, 0x12, 9, 1500, 5000);
        let mut arrived = None;
        for _ in 0..20 {
            arrived = arrived.or(setup.tick(Input::default(), 200));
            if setup.work.routine[1] == SCE_STAIRS {
                break;
            }
        }
        assert_eq!(setup.work.routine[..2], [MODE_SCENARIO, SCE_STAIRS]);
        assert_eq!(setup.work.timers[0], 0xC00);
        assert_ne!(setup.work.be_flg & BE_NO_SCA, 0);
        let flight = setup.work.timer1 as u8;
        assert!(flight > 0);
        for _ in 0..300 {
            arrived = arrived.or(setup.tick(Input::default(), 200));
            if setup.work.routine[1] != SCE_STAIRS {
                break;
            }
            assert_ne!(setup.work.be_flg & BE_NO_SCA, 0, "off the walls on the way");
        }
        assert_eq!(setup.work.routine[..3], [MODE_SCENARIO, 6, 0]);
        assert_eq!(setup.work.be_flg & BE_NO_SCA, 0);
        assert_eq!(setup.work.damage_cnt & DAMAGE_LOCK, 0);
        assert_eq!(arrived, Some(9));
        assert_eq!(setup.work.floor, flight, "a flight up");

        let mut setup = at_stairs([1500, 0, 700], 0xC00);
        setup.work.routine = [MODE_SCENARIO, 6, 0, 0];
        plc_dest(&mut setup.work, 0, 0x04, 9, 1500, 5000);
        for _ in 0..20 {
            setup.tick(Input::default(), 200);
        }
        assert_eq!(setup.work.routine[..2], [MODE_SCENARIO, 0x04]);
    }

    #[test]
    fn stairs_refuse_a_press_too_near_their_side() {
        let mut setup = at_stairs([1100, 0, 700], 0xC00);
        setup.tick(action(), 200);
        assert_eq!(setup.work.routine[1], MOVE_IDLE);
    }

    #[test]
    fn a_climb_plays_its_steps_then_walks_off_into_idle() {
        let mut setup = at_stairs([1500, 0, 700], 0xC00);
        setup.tick(action(), 200);
        let mut clips = Vec::new();
        for _ in 0..200 {
            setup.tick(Input::default(), 200);
            if setup.work.routine[1] != MOVE_STAIRS {
                break;
            }
            if clips.last() != Some(&setup.work.move_no) {
                clips.push(setup.work.move_no);
            }
        }
        assert_eq!(setup.work.routine[1], MOVE_IDLE);
        // These stairs are one flight, with no repeated step.
        assert_eq!(clips, [0, 2, 0]);
        assert!(!setup.work.climbing());
    }

    /// `pl_mv_07` leads the shadow off the body on the stairs, probing its
    /// ground further on, and brings both back to the body for the walk off.
    #[test]
    fn a_climb_leads_the_shadow_and_hands_it_back() {
        let mut setup = at_stairs([1500, 0, 700], 0xC00);
        setup.tick(action(), 200);
        let mut most = 0;
        for _ in 0..200 {
            setup.tick(Input::default(), 200);
            if setup.work.routine[1] != MOVE_STAIRS {
                break;
            }
            most = most.max(setup.work.kage_ofs);
        }
        assert_eq!(most, STAIRS_KAGE_LEAD);
        assert_eq!(setup.work.kage_ofs, 0);
        assert_eq!(setup.work.kage_pos, None);
        // Back on part 0, probed where it is.
        assert_eq!(setup.work.kage_pos(), setup.work.root.map(|root| root.t));
    }

    #[test]
    fn only_a_handgun_raises_into_the_stance() {
        // Ammunition (0x14) is no weapon.
        let mut setup = armed(true, false);
        setup.weapon.id = 0x14;
        setup.tick(aiming(false, false), 200);
        assert_eq!(setup.work.routine[1], MOVE_IDLE);

        let mut setup = armed(true, false);
        setup.tick(aiming(false, false), 200);
        assert_eq!(setup.work.routine, [MODE_MOVE, MOVE_AIM, 0, 1]);
        assert_eq!(setup.work.move_no, AIM_RAISE_CLIP);
        assert_eq!(setup.work.bank, Bank::Weapon);
    }

    #[test]
    fn the_stance_tilts_fires_once_a_press_and_lowers_on_release() {
        let mut setup = armed(true, false);
        for _ in 0..6 {
            setup.tick(aiming(false, false), 200);
        }
        assert_eq!(setup.work.routine[2], 1);
        assert_eq!(setup.work.move_no, AIM_HOLD_CLIPS[1]);

        setup.tick(
            Input {
                up: true,
                ..aiming(false, false)
            },
            200,
        );
        setup.tick(
            Input {
                up: true,
                ..aiming(false, false)
            },
            200,
        );
        assert_eq!(setup.work.move_no, AIM_HOLD_CLIPS[2]);
        setup.tick(aiming(false, false), 200);
        setup.tick(aiming(false, false), 200);
        assert_eq!(setup.work.move_no, AIM_HOLD_CLIPS[1]);

        setup.tick(aiming(true, true), 200);
        assert_eq!(setup.work.routine[2], 2);
        assert!(!setup.work.fired);
        setup.tick(aiming(true, false), 200);
        assert_eq!(setup.work.move_no, AIM_FIRE_CLIPS[1]);
        assert!(setup.work.fired);
        assert!(
            setup.player.take_sounds().is_empty(),
            "a shot doesn't click"
        );

        setup.work.routine = [MODE_MOVE, MOVE_AIM, 1, 1];
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.routine[2], 3);
        for _ in 0..5 {
            setup.tick(Input::default(), 200);
        }
        assert_eq!(setup.work.routine[1], MOVE_IDLE);
    }

    #[test]
    fn an_empty_handgun_reloads_only_on_a_press_with_ammunition() {
        let mut setup = armed(false, false);
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 1, 1];
        setup.work.status_flg = TILT_LEVEL;
        setup.tick(aiming(true, true), 200);
        assert_eq!(setup.work.routine[2], 1, "nothing to reload with");
        let clicks = setup.player.take_sounds();
        assert_eq!(clicks.len(), 1, "an empty gun clicks");
        assert_eq!(clicks[0].id, SOUND_EMPTY);

        let mut setup = armed(false, true);
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 1, 1];
        setup.work.status_flg = TILT_LEVEL;
        setup.tick(aiming(true, false), 200);
        assert_eq!(setup.work.routine[2], 1, "a held button doesn't reload");
        setup.tick(aiming(true, true), 200);
        assert_eq!(setup.work.routine[2], 4);
        // The frame marked for it fills the magazine.
        setup.clips[usize::from(AIM_RELOAD_CLIP)].frames[1].flags = FRAME_RELOAD;
        setup.tick(aiming(false, false), 200);
        assert!(!setup.work.reloaded);
        setup.tick(aiming(false, false), 200);
        assert!(setup.work.reloaded);
    }

    /// [`armed`] with a chain of 15 parts, so that the hand (11) has a
    /// matrix.
    fn armed_with_hands(loaded: bool, spare: bool) -> Setup {
        let mut setup = armed(loaded, spare);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; 15];
        }
        setup.skeleton.relative = std::iter::once([0; 3])
            .chain(std::iter::repeat_n([0, -100, 0], 14))
            .collect();
        setup.skeleton.children = (1..15u8).map(|child| vec![child]).collect();
        setup.skeleton.children.push(Vec::new());
        setup
    }

    /// `pl_w06_t2_move` (`0x4d5cf0`) and `pl_w08_t2_move` (`0x4d5f80`) drop
    /// `fg_status`'s `0x80` on every tick of the custom magnum's and the
    /// custom shotgun's shot, so the cut isn't held while it plays; the
    /// other weapons of the stance keep it held, the hold after the shot
    /// holds it again, and so does the tick a released aim cuts the shot
    /// short on, which returns before the weapon's move.
    #[test]
    fn the_custom_magnums_and_shotguns_shots_free_the_cut() {
        for (id, frees) in [(5, false), (6, true), (7, false), (8, true)] {
            let mut setup = armed_with_hands(true, true);
            // Shots long enough to be cut short: the weapons let go from
            // their frames 25 to 35.
            for clip in &mut setup.clips {
                let last = clip.frames[clip.frames.len() - 1];
                clip.frames.resize(60, last);
            }
            setup.weapon.id = id;
            setup.work.routine = [MODE_MOVE, MOVE_AIM, 1, 1];
            setup.work.status_flg = TILT_LEVEL;
            setup.tick(aiming(false, false), 200);
            assert!(setup.work.holds_view(), "weapon {id} in the hold");
            setup.tick(aiming(true, true), 200);
            assert_eq!(setup.work.routine[2], 2, "weapon {id}");
            // Every tick of the shot, the one its clip ends on too.
            let mut shot = 0;
            while setup.work.routine[2] == 2 {
                setup.tick(aiming(true, false), 200);
                assert_eq!(!setup.work.holds_view(), frees, "weapon {id} tick {shot}");
                shot += 1;
                assert!(shot < 100, "weapon {id}'s shot never ended");
            }
            assert!(shot > 1, "weapon {id}");
            setup.tick(aiming(false, false), 200);
            assert!(setup.work.holds_view(), "weapon {id} after the shot");
            // A shot the released aim cuts short leaves before the weapon's
            // own move: that tick holds the cut.
            setup.tick(aiming(true, true), 200);
            assert_eq!(setup.work.routine[2], 2, "weapon {id}'s second shot");
            let mut cut = 0;
            while setup.work.routine[2] == 2 {
                setup.tick(Input::default(), 200);
                let left = setup.work.routine[2] != 2;
                assert_eq!(
                    !setup.work.holds_view(),
                    frees && !left,
                    "weapon {id} tick {cut} of the shot cut short"
                );
                cut += 1;
                assert!(cut < 100, "weapon {id}'s second shot never ended");
            }
            assert!(cut < shot, "weapon {id}: {cut} ticks of {shot}");
        }
    }

    /// `pl_mv05_w1_t2` (`0x4D5563`) hands `hit_scan_ck` part 0xB's height for
    /// weapon 2 of player ids 8 and 0xA, who fire it with one hand, and part
    /// 0xE's for every other id and weapon.
    #[test]
    fn leons_alternates_aim_the_handgun_by_the_hand_that_holds_it() {
        let level = |id, weapon| {
            let mut setup = armed_with_hands(true, true);
            // Part 11 at the shoulder's height, part 14 hanging under it.
            setup.skeleton.relative = vec![[0; 3]; 15];
            setup.skeleton.relative[11] = [0, -2400, 0];
            setup.skeleton.relative[14] = [0, 900, 0];
            setup.id = id;
            setup.weapon.id = weapon;
            setup.work.routine = [MODE_MOVE, MOVE_AIM, 1, 1];
            setup.work.status_flg = TILT_LEVEL;
            setup.tick(aiming(true, true), 200);
            setup.work.parts0_y = 0x1000;
            setup.tick(aiming(true, false), 200);
            assert!(setup.work.fired);
            setup.work.shot_level
        };
        assert_eq!([level(8, 2), level(0xA, 2)], [1, 1]);
        assert_eq!([level(0, 2), level(0xC, 2)], [0, 0]);
        assert_eq!(level(8, 3), 0, "only weapon 2");
    }

    /// `Pl_weapon_ch` leaves 0x03 in the handgun's first byte for ids 8 and
    /// 0xA: the raise tilts down two frames sooner, on the other foot.
    #[test]
    fn the_raise_tilts_down_past_the_frame_the_handguns_loads_left() {
        let ticks = |handgun: HandgunFrame| {
            let mut setup = armed(true, false);
            // A raise long enough to reach the frame.
            for clip in &mut setup.clips {
                let last = clip.frames[clip.frames.len() - 1];
                clip.frames.resize(60, last);
            }
            setup.weapon.handgun = handgun;
            let down = Input {
                down: true,
                ..aiming(false, false)
            };
            setup.work.routine = [MODE_MOVE, MOVE_AIM, 0, 0];
            let mut ticks = 0;
            while setup.work.status_flg & 0xE000 != TILT_DOWN {
                setup.tick(down, 200);
                ticks += 1;
                assert!(ticks < 40, "never tilted down");
            }
            ticks
        };
        let fresh = HandgunFrame::default();
        let leon = ticks(fresh.equip(0, 2));
        assert_eq!(ticks(fresh.equip(8, 2)), leon - 2);
        assert_eq!(ticks(fresh.equip(8, 2).equip(0, 2)), leon - 2);
        let gun = |id, handgun| Weapon {
            id,
            handgun,
            ..Weapon::default()
        };
        let alternate = fresh.equip(8, 2);
        assert_eq!(gun(2, alternate).foot_chain(8), &AIM_OTHER_FOOT_CHAIN);
        assert_eq!(gun(3, alternate).foot_chain(8), &AIM_FOOT_CHAIN);
    }

    /// The Colt's shot, from the hold: its five calls and `Esp_call3D`'s
    /// turned smoke on the second frame, on the hand.
    #[test]
    fn the_colts_second_frame_makes_its_calls_and_the_turned_smoke() {
        let mut setup = armed_with_hands(true, true);
        setup.weapon.id = COLT;
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 1, 1];
        setup.work.status_flg = TILT_LEVEL;
        setup.tick(aiming(true, true), 200);
        assert_eq!(setup.work.routine[2], 2);
        setup.tick(aiming(true, false), 200);
        assert!(setup.work.fired);
        assert!(setup.work.effects.is_empty(), "nothing on the first frame");
        setup.tick(aiming(true, false), 200);
        let angle = setup.player.angle as i16;
        let calls: Vec<_> = std::mem::take(&mut setup.work.effects)
            .iter()
            .map(|call| {
                (
                    u32::from(call.kind) << 24 | u32::from(call.row) << 16 | u32::from(call.size),
                    call.dir,
                    call.on.map(|(part, _, point)| (part, point)),
                    call.turn,
                )
            })
            .collect();
        let on = |point: [i16; 3]| Some((SHOT_PART as u8, point));
        assert_eq!(
            calls,
            [
                (0x100_1000, 0, on([0x82, 0x2DA, 0]), None),
                (0x104_1000, 0, on([0x82, 0x118, 0]), None),
                (
                    0x106_1000,
                    angle.wrapping_add(0x800),
                    on([0x82, 0x118, 0]),
                    None
                ),
                (0x30A_0C00, 0, on([0x82, 0x118, 0]), None),
                (0x30C_1000, 0, on([0x82, 0x33E, 0]), None),
                (0x107_3000, 0, on([0x82, 0x38E, 0]), Some([0, 0, 0x400])),
            ]
        );
    }

    /// `pl_mv05_w1_t4` with the Colt: the frame the others let the
    /// magazine go on throws the cases out of the hand instead.
    #[test]
    fn the_colts_reload_throws_out_its_cases_rather_than_a_magazine() {
        for (id, cases) in [(COLT, true), (2, false)] {
            let mut setup = armed_with_hands(false, true);
            setup.weapon.id = id;
            setup.work.routine = [MODE_MOVE, MOVE_AIM, 4, 0];
            setup.work.status_flg = TILT_LEVEL | STATUS_MAGAZINE;
            setup.clips[usize::from(AIM_RELOAD_CLIP)].frames[1].flags = FRAME_MAGAZINE;
            setup.tick(aiming(false, false), 200);
            setup.tick(aiming(false, false), 200);
            let thrown: Vec<_> = setup
                .work
                .effects
                .iter()
                .map(|call| {
                    (
                        call.kind,
                        call.row,
                        call.size,
                        call.dir,
                        call.on.map(|on| (on.0, on.2)),
                    )
                })
                .collect();
            if cases {
                let dir = setup.player.angle as i16;
                assert_eq!(
                    thrown,
                    [(
                        2,
                        7,
                        0x800,
                        dir,
                        Some((MAGAZINE_HAND as u8, [0x64, 0xDC, 0]))
                    )]
                );
                assert!(setup.work.magazine.is_none());
            } else {
                assert!(thrown.is_empty());
                assert!(setup.work.magazine.is_some(), "the handgun's magazine");
                let parts = setup
                    .work
                    .weapon_parts(0, id, &setup.work.magazine.unwrap().matrix);
                assert_eq!(
                    parts,
                    [Some(WeaponPart {
                        world: setup.work.magazine.unwrap().matrix,
                        size: None,
                        own_view: false,
                        on_hand: false,
                    })]
                );
            }
            assert_eq!(setup.work.status_flg & STATUS_MAGAZINE, 0);
        }
    }

    /// `Mag_set` drops the flamethrower's tank from its own place on the hand
    /// (`0x4D32B0`), and the others' magazine from theirs.
    #[test]
    fn a_dropped_magazine_starts_where_the_weapon_has_it() {
        for (id, place) in [
            (2, [0, 150, 0]),
            (SMG, [0, 150, 0]),
            (FLAMETHROWER, [-200, 400, 0]),
            (CHRIS_HANDGUN, [0, 0, 0]),
        ] {
            let mut setup = armed_with_hands(false, true);
            setup.weapon.id = id;
            let hand = Matrix {
                m: rot_matrix([0; 3]),
                t: [100, -900, 30],
            };
            setup.with_mover(|mover| mover.mag_set(Some(hand)));
            let magazine = setup.work.magazine.unwrap();
            let at = std::array::from_fn(|axis| hand.t[axis] + place[axis]);
            assert_eq!(magazine.matrix.t, at, "{id:#x}");
        }
    }

    /// `Pl_weapon_ch` starts every part of the weapon with no `Be_flg`: a
    /// magazine on its way down and bolts in the air are gone too.
    #[test]
    fn setting_the_weapon_up_again_clears_all_its_parts() {
        let mut setup = armed_with_hands(false, true);
        let hand = Matrix {
            m: rot_matrix([0; 3]),
            t: [100, -900, 30],
        };
        setup.with_mover(|mover| mover.mag_set(Some(hand)));
        let work = &mut setup.work;
        work.barrel = crate::barrel2::Barrel::of(0, 9);
        work.quiver = Some(Default::default());
        assert!(work.magazine.is_some());
        work.weapon_ch();
        assert_eq!((&work.barrel, &work.quiver), (&None, &None));
        assert!(work.magazine.is_none());
    }

    /// A barrel is on the hand; a magazine that fell out of it isn't.
    #[test]
    fn a_barrel_is_drawn_on_the_hand_and_a_magazine_by_itself() {
        let mut setup = armed_with_hands(false, true);
        let hand = Matrix {
            m: rot_matrix([0; 3]),
            t: [100, -900, 30],
        };
        setup.with_mover(|mover| mover.mag_set(Some(hand)));
        let on_hand = |work: &Work, weapon| {
            let parts = work.weapon_parts(1, weapon, &hand);
            parts[0].map(|part| part.on_hand)
        };
        assert_eq!(on_hand(&setup.work, 9), Some(true));
        assert_eq!(on_hand(&setup.work, 2), Some(false));
    }

    /// `FUN_004d6150` and `FUN_004d6460` open the launcher (`FUN_004d4820`) on
    /// the shot's tenth frame, its ninth on the clip aimed up, whatever its
    /// rounds; no other weapon's shot does.
    #[test]
    fn a_grenades_shot_opens_the_launcher() {
        let tilts = [(TILT_UP, 9), (TILT_LEVEL, 10), (TILT_DOWN, 10)];
        for id in [GRENADES, 0xA, ACID_ROUNDS, 7] {
            for (tilt, frame) in tilts {
                let mut setup = armed_with_hands(true, true);
                (setup.clips, setup.keyframes) = bank(0x14, 26, 0);
                for keyframe in &mut setup.keyframes {
                    keyframe.rotations = vec![[0; 3]; 15];
                }
                setup.weapon.id = id;
                setup.weapon.rounds = 5;
                setup.work.routine = [MODE_MOVE, MOVE_AIM, 2, 0];
                setup.work.status_flg = tilt;
                let mut opened = Vec::new();
                for _ in 0..24 {
                    setup.work.barrel = crate::barrel2::Barrel::of(1, 9);
                    setup.tick(aiming(false, false), 200);
                    if setup.work.barrel.as_ref().unwrap().is_set_going() {
                        opened.push(setup.work.move_cnt);
                    }
                }
                let opens = if id == 7 { vec![] } else { vec![frame] };
                assert_eq!(opened, opens, "weapon {id} at {tilt:#x}");
            }
        }
    }

    /// `FUN_004d6150` and `FUN_004d6460` stop the grenade launcher's shot on
    /// its eighth frame when that was the last round; the bowgun's
    /// `pl_w01_t2_move` only plays sounds, so its last shot plays on.
    #[test]
    fn the_last_grenade_stops_the_shot_and_the_last_bolts_do_not() {
        for (id, rounds, stops) in [
            (GRENADES, 0, true),
            (0xA, 0, true),
            (ACID_ROUNDS, 0, true),
            (GRENADES, 1, false),
            (crate::bow2::BOW, 0, false),
        ] {
            let mut setup = armed_with_hands(true, false);
            (setup.clips, setup.keyframes) = bank(0x14, 26, 0);
            for keyframe in &mut setup.keyframes {
                keyframe.rotations = vec![[0; 3]; 15];
            }
            setup.weapon.id = id;
            setup.work.routine = [MODE_MOVE, MOVE_AIM, 2, 0];
            setup.work.status_flg = TILT_LEVEL;
            setup.tick(aiming(true, true), 200);
            assert_eq!(setup.work.routine[2..], [2, 1]);
            // The round is gone from the next tick on.
            setup.weapon.rounds = rounds;
            setup.weapon.loaded = rounds != 0;
            let mut stopped = None;
            for _ in 0..12 {
                setup.tick(aiming(false, false), 200);
                if setup.work.routine[2] != 2 {
                    stopped = Some(setup.work.move_cnt);
                    break;
                }
            }
            let expected = stops.then_some(8);
            assert_eq!(stopped, expected, "weapon {id} with {rounds} left");
        }
    }

    /// [`armed_with_hands`] holding `id` with `rounds`, on clips long enough
    /// for a burst, aimed level.
    fn bursting(id: u8, rounds: u8) -> Setup {
        let mut setup = armed_with_hands(rounds != 0, true);
        (setup.clips, setup.keyframes) = bank(0x14, 40, 0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; 15];
        }
        setup.weapon.id = id;
        setup.weapon.rounds = rounds;
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 1, 1];
        setup.work.status_flg = TILT_LEVEL;
        setup.work.move_no = BURST_HOLD_CLIPS[1];
        // A press from the hold starts the burst.
        setup.tick(aiming(true, true), 200);
        assert_eq!(setup.work.routine[2], 2);
        setup
    }

    /// Leon's handgun.
    const PISTOL: u8 = 2;

    /// Holding `id` up in the hold, facing slot 0's body with slot 1's to
    /// the right.
    fn switching(id: u8) -> Setup {
        let mut setup = bursting(PISTOL, 18);
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 1, 1];
        setup.work.spd = [0; 3];
        setup.weapon.id = id;
        setup.player.pos = [0; 3];
        setup.player.angle = 0;
        setup.work.aim_target = Some(0);
        let bodies = [neck_target(2, 0, 0.0, 3000), neck_target(3, 0, 1.0, 3000)];
        setup.neck_targets = bodies.to_vec();
        setup.targets = bodies
            .iter()
            .map(|body| crate::weapon2::Target {
                slot: body.index - 2,
                id: 0x1F,
                be_flg: 1,
                life: 100,
                pos: body.pos,
                at: [body.pos[0], body.pos[2]],
                ..Default::default()
            })
            .collect();
        setup
    }

    fn locking(pressed: bool) -> Input {
        Input {
            lock_drop: true,
            lock_pressed: pressed,
            ..aiming(false, false)
        }
    }

    /// `pl_mv05_w1_t5`: the press leaves the hold, the next tick switches the
    /// target and the turn goes on 0xD8 a tick until the player faces it, on
    /// a clip that nothing steps. A button still held does nothing more.
    #[test]
    fn a_press_while_aiming_turns_to_the_next_target_with_every_weapon() {
        for id in [KNIFE, PISTOL, CUSTOM_HANDGUN, SPARK, SMG, GATLING] {
            let mut setup = switching(id);
            let bearing = direction_ck(0, 0, setup.targets[1].pos[0], setup.targets[1].pos[2]);
            setup.tick(locking(true), 200);
            assert_eq!(setup.work.routine, [MODE_MOVE, MOVE_AIM, 5, 0], "{id}");
            assert_eq!((setup.work.aim_target, setup.player.angle), (Some(0), 0));
            let mut angles = Vec::new();
            while setup.work.routine[2] == 5 {
                let held = setup.work.hokan;
                setup.tick(locking(false), 200);
                assert_eq!(setup.work.aim_target, Some(1));
                assert_eq!((setup.work.move_no, setup.work.move_cnt), (9, 3));
                assert!(angles.is_empty() || setup.work.hokan == held);
                angles.push(setup.player.angle);
            }
            // Within 0x10 is near enough: it goes no further.
            assert_eq!(angles, [0xD8, 0x1B0, 0x288], "{id}");
            assert_eq!(bearing, 0x28C);
            assert_eq!(setup.work.routine[2..], [1, 0]);
            for _ in 0..3 {
                setup.tick(locking(false), 200);
                assert_eq!((setup.work.routine[2], setup.player.angle), (1, 0x288));
            }
        }
    }

    /// The turn gives up on a body it can't catch up with after 13 ticks, and
    /// that body stays the target.
    #[test]
    fn the_turn_to_another_target_ends_after_thirteen_ticks() {
        let mut setup = switching(PISTOL);
        setup.tick(locking(true), 200);
        let mut ticks = 0;
        while setup.work.routine[2] == 5 {
            // Always a quarter turn ahead of the player.
            let ahead = f64::from(setup.player.angle.wrapping_add(0x3F0) & 0xFFF);
            let body = neck_target(3, 0, ahead * std::f64::consts::TAU / 4096.0, 3000);
            setup.targets[1].pos = body.pos;
            setup.tick(locking(false), 200);
            ticks += 1;
        }
        assert_eq!(ticks, 13);
        assert_eq!(setup.work.aim_target, Some(1));
    }

    /// A body that goes during the turn leaves its place in its work, and the
    /// turn ends facing it.
    #[test]
    fn the_turn_to_another_target_goes_on_when_the_target_has_gone() {
        let mut setup = switching(PISTOL);
        setup.tick(locking(true), 200);
        setup.tick(locking(false), 200);
        assert_eq!(setup.player.angle, 0xD8);
        setup.targets.pop();
        setup.neck_targets.pop();
        setup.tick(locking(false), 200);
        assert_eq!((setup.work.routine[2], setup.player.angle), (5, 0x1B0));
        setup.tick(locking(false), 200);
        assert_eq!((setup.work.routine[2], setup.player.angle), (1, 0x288));
    }

    /// `Foot_set_pl` puts the foot back where the last draw left it, so an
    /// enemy's bite that has turned and moved the player since pivots them
    /// about it.
    #[test]
    fn a_player_turned_while_aiming_pivots_on_the_foot_last_drawn() {
        for (id, foot) in [(PISTOL, 7), (7, 4)] {
            let mut setup = switching(PISTOL);
            setup.weapon.id = id;
            setup.skeleton.children = vec![Vec::new(); 15];
            for (part, children) in [(0, vec![1]), (1, vec![2, 5]), (2, vec![3]), (3, vec![4])]
                .into_iter()
                .chain([(5, vec![6]), (6, vec![7])])
            {
                setup.skeleton.children[part] = children;
            }
            setup.skeleton.relative[2] = [0, -100, -150];
            setup.skeleton.relative[5] = [200, -100, 150];
            setup.work.aim_target = None;
            setup.tick(aiming(false, false), 200);
            let was = setup.work.parts[foot].unwrap().t;

            setup.player.angle = 0x400;
            setup.player.pos[0] += 70;
            setup.tick(aiming(false, false), 200);
            let now = setup.work.parts[foot].unwrap().t;
            assert!(was[0].abs_diff(now[0]) <= 1 && was[2].abs_diff(now[2]) <= 1);
            assert_eq!(setup.player.angle, 0x400);
            assert!(
                setup.player.pos[0].abs() > 100,
                "{id}: {:?}",
                setup.player.pos
            );
        }
    }

    /// With nobody to take, `pEnemy_ptr` is the player's own work and the
    /// hold is back on the next tick. A fire press on the same tick shoots
    /// instead, and `free_aim` switches nothing, nor turns the raise.
    #[test]
    fn a_switch_with_nobody_in_sight_lets_go_of_the_target() {
        let mut setup = switching(PISTOL);
        for target in &mut setup.targets {
            target.life = -1;
        }
        setup.tick(locking(true), 200);
        setup.tick(locking(false), 200);
        assert_eq!(setup.work.routine[2..], [1, 0]);
        assert_eq!((setup.work.aim_target, setup.player.angle), (None, 0));

        let mut setup = switching(PISTOL);
        let press = Input {
            fire: true,
            fire_pressed: true,
            ..locking(true)
        };
        setup.tick(press, 200);
        assert_eq!(setup.work.routine[2..], [2, 0]);

        let mut setup = switching(PISTOL);
        setup.weapon.free_aim = true;
        setup.tick(locking(true), 200);
        assert_eq!(setup.work.routine[2], 1);
        for free_aim in [false, true] {
            let mut setup = switching(PISTOL);
            setup.weapon.free_aim = free_aim;
            setup.work.routine = [MODE_MOVE, MOVE_AIM, 0, 0];
            setup.player.angle = 0x300;
            setup.tick(aiming(false, false), 200);
            let turned = if free_aim { 0x300 } else { 0x228 };
            assert_eq!(setup.player.angle, turned, "the raise");
        }
    }

    /// The words of this tick's effects, with their turn from the body's.
    fn burst_calls(setup: &mut Setup) -> Vec<(u32, i16, [i16; 3])> {
        let angle = setup.player.angle as i16;
        std::mem::take(&mut setup.work.effects)
            .iter()
            .map(|call| {
                (
                    u32::from(call.kind) << 24 | u32::from(call.row) << 16 | u32::from(call.size),
                    call.dir.wrapping_sub(angle),
                    call.on.map_or([0; 3], |(_, _, point)| point),
                )
            })
            .collect()
    }

    /// `pl_mv05_w2_t2` with the sub-machine gun: the burst on its level clip,
    /// `Tama_decrease_i` on every third frame, the eighth of which takes two
    /// rounds, and `pl_w0f_t2_move`'s flash and smoke on every third frame
    /// and a case on every sixth.
    #[test]
    fn the_smg_bursts_and_spends_two_rounds_in_eight_calls() {
        let mut setup = bursting(SMG, 50);
        let mut spent_at = None;
        for tick in 1..=24u8 {
            setup.tick(aiming(true, false), 200);
            assert_eq!(setup.work.routine[2..], [2, 2], "tick {tick}");
            assert_eq!(setup.work.move_no, BURST_CLIPS[1]);
            assert_eq!(setup.work.noise & 1, 1);
            let frame = setup.work.move_cnt;
            let mut expected = Vec::new();
            // The flash and smoke go out at 0, not along the body.
            let at_zero = (setup.player.angle as i16).wrapping_neg();
            if frame % 3 == 1 {
                for word in SMG_FLASH {
                    expected.push((word, at_zero, [0x46, 1000, -60]));
                }
            }
            if frame % 6 == 1 {
                expected.push((0x201_0900, 0x4B0, [0xAA, 0x118, 0x50]));
            }
            assert_eq!(burst_calls(&mut setup), expected, "frame {frame}");
            if spent_at.is_none() && setup.work.spent != 0 {
                spent_at = Some(tick);
            }
        }
        // Calls on ticks 1, 4, ... 22: the eighth takes two.
        assert_eq!(spent_at, Some(22));
        assert_eq!(setup.work.spent, 2);
        assert_eq!(setup.work.tama_count, 0);
    }

    /// `pl_mv05_w4_t2`: the custom handgun fires on frame 0, then on 3 and 6
    /// while the trigger is held and `Tama_ck_i` finds a round, a round and
    /// a look by `Weapon_at_ck` each; `pl_w04_t2_move` flashes on 1, 4 and 7
    /// and throws a case on 3, 6 and 10. A trigger let go, an empty gun, or
    /// `fg_common`'s 0x7E (MANUAL) up at frame 3 takes it to frame 10 with
    /// hokan 3 instead, and with aim let go it is cut once past frame 15
    /// (`custom_equip_118`, `custom_manual_118`).
    #[test]
    fn the_custom_handgun_bursts_three_unless_let_go_empty_or_manual() {
        const FLASH: [u32; 2] = [0x30A_0D00, 0x100_0D00];
        const CASE: [u32; 3] = [0x308_0900, 0x308_0900, 0x200_0700];
        /// After each tick: the routine's step, the frame and hokan joint
        /// move left, the rounds spent, whether a body was hit, and the
        /// effects' words.
        type Tick = (u8, u8, u8, u8, bool, Vec<u32>);
        let run = |held: u8, aimed: u8, manual: bool, loaded: bool| -> Vec<Tick> {
            let mut setup = bursting(CUSTOM_HANDGUN, 18);
            setup.weapon.manual = manual;
            setup.weapon.loaded = loaded;
            let [x, _, z] = setup.player.pos;
            // Straight ahead of the body at angle 0, in reach.
            setup.targets = vec![crate::weapon2::Target {
                slot: 3,
                id: 0x1F,
                be_flg: 1 | 0x400_0000 | 0x800_0000,
                life: 50,
                pos: [x + 1500, 0, z],
                at: [x + 1500, z],
                at_w: 500,
                neck_y: -1500,
                ..Default::default()
            }];
            setup.player.angle = 0;
            setup.work.hit = None;
            (0..20u8)
                .map(|tick| {
                    let mut input = aiming(tick < held, false);
                    input.aim = tick < aimed;
                    setup.tick(input, 200);
                    let hit = setup.work.hit.take().is_some_and(|hit| {
                        assert_eq!((hit.slot, hit.weapon), (3, CUSTOM_HANDGUN));
                        true
                    });
                    let calls = burst_calls(&mut setup);
                    for &(word, dir, point) in &calls {
                        if FLASH.contains(&word) {
                            assert_eq!((dir, point), (0, [0x78, 600, -0x8A]));
                        } else {
                            assert_eq!(point, [0xA0, 200, 0x3C]);
                            assert_eq!(dir, if word == CASE[2] { 0x514 } else { 0 });
                        }
                    }
                    let words = calls.into_iter().map(|(word, ..)| word).collect();
                    let work = &setup.work;
                    (
                        work.routine[2],
                        work.move_cnt,
                        work.hokan,
                        work.spent,
                        hit,
                        words,
                    )
                })
                .collect()
        };
        let frames = |ticks: &[Tick]| ticks.iter().map(|tick| tick.1).collect::<Vec<_>>();
        let hits = |ticks: &[Tick]| {
            (0..ticks.len())
                .filter(|&tick| ticks[tick].4)
                .collect::<Vec<_>>()
        };
        let spent = |ticks: &[Tick]| ticks.iter().map(|tick| tick.3).collect::<Vec<_>>();
        let words_at = |ticks: &[Tick], frame: u8| {
            ticks
                .iter()
                .find(|tick| tick.1 == frame)
                .map(|tick| tick.5.clone())
        };

        // Held: three shots, each looking on its own tick only.
        let burst = run(20, 20, false, true);
        assert_eq!(frames(&burst), (1..=20).collect::<Vec<_>>());
        assert_eq!(hits(&burst), [0, 3, 6]);
        assert_eq!(spent(&burst)[..8], [1, 1, 1, 2, 2, 2, 3, 3]);
        assert_eq!(burst[19].3, 3);
        for frame in 1..=20 {
            let expected = match frame {
                1 | 4 | 7 => FLASH.to_vec(),
                3 | 6 | 10 => CASE.to_vec(),
                _ => Vec::new(),
            };
            assert_eq!(words_at(&burst, frame), Some(expected), "frame {frame}");
        }
        assert!(burst.iter().all(|tick| tick.0 == 2));

        // Let go before frame 6: two shots, then frame 10's jump, which
        // joint move takes on to 11 with hokan 2.
        let two = run(5, 20, false, true);
        assert_eq!(frames(&two)[..8], [1, 2, 3, 4, 5, 6, 11, 12]);
        assert_eq!(two[6].2, 2);
        assert_eq!(hits(&two), [0, 3]);
        assert_eq!(two[19].3, 2);

        // MANUAL, or an empty gun: the first shot only, jumping at frame 3.
        for (manual, loaded) in [(true, true), (false, false)] {
            let one = run(20, 20, manual, loaded);
            assert_eq!(frames(&one)[..5], [1, 2, 3, 11, 12], "manual {manual}");
            assert_eq!(one[3].2, 2);
            assert_eq!(hits(&one), [0]);
            assert_eq!(one[19].3, 1);
            assert!(one[3..].iter().all(|tick| tick.5.is_empty()));
        }

        // Aim let go: the shot plays on to frame 16 and is cut on the tick
        // after, past `DAT_0053a305`'s 15.
        let cut = run(20, 0, false, true);
        assert!(cut[..16].iter().all(|tick| tick.0 == 2));
        assert_eq!(cut[15].1, 16);
        assert_eq!(cut[16].0, 1);
        assert_eq!(hits(&cut), [0, 3, 6]);
    }

    /// `Tama_decrease_i` returns before the bursts' counter for a gun at
    /// 0xFF (the unlocked sub-machine gun's) or with its bit of the extras
    /// word up: no call takes a round or steps the counter.
    #[test]
    fn a_burst_at_0xff_or_infinite_spends_nothing() {
        for (rounds, infinite) in [(0xFF, false), (50, true)] {
            let mut setup = bursting(SMG, rounds);
            setup.weapon.infinite = infinite;
            for _ in 1..=24u8 {
                setup.tick(aiming(true, false), 200);
            }
            assert_eq!(setup.work.spent, 0, "{rounds} rounds, infinite {infinite}");
            assert_eq!(setup.work.tama_count, 0);
        }
    }

    /// `pl_mv05_w2_t2` with the flamethrower: `Tama_decrease_i` on every
    /// tick, `pl_w10_t2_move`'s flame along the body and its light on every
    /// third frame, and its sounds on the first and the eleventh.
    #[test]
    fn the_flamethrower_spends_every_tick_and_throws_a_flame_every_third() {
        let mut setup = bursting(FLAMETHROWER, 50);
        setup.player.take_sounds();
        let mut sounds = Vec::new();
        for tick in 1..=12u8 {
            setup.tick(aiming(true, false), 200);
            let frame = setup.work.move_cnt;
            let expected: Vec<_> = if frame % 3 == 1 {
                vec![(0x31D_1200, 0, [0x96, 0x4B0, 0])]
            } else {
                Vec::new()
            };
            assert_eq!(burst_calls(&mut setup), expected, "frame {frame}");
            let lit = std::mem::take(&mut setup.work.flame_light);
            assert_eq!(lit, frame % 3 == 1, "frame {frame}");
            sounds.extend(
                setup
                    .player
                    .take_sounds()
                    .into_iter()
                    .map(|sound| (frame, sound.id)),
            );
            if tick == 7 {
                assert_eq!(setup.work.spent, 0);
            }
            if tick == 8 {
                assert_eq!(setup.work.spent, 2);
            }
        }
        assert_eq!(sounds, [(1, SOUND_FLAME_START), (0xB, SOUND_FLAME_GO_ON)]);
    }

    /// `pl_mv05_w2_t2`'s `Weapon_at_ck` with a body in front: the
    /// sub-machine gun's shot looks for it, and hits it, on the burst's first
    /// tick and every third after; the flamethrower's never looks (nor has
    /// it records to look with), as its flames burn what they reach instead.
    #[test]
    fn the_smgs_burst_hits_on_every_third_tick_and_the_flames_never() {
        for id in [SMG, FLAMETHROWER] {
            let mut setup = bursting(id, 50);
            let [x, _, z] = setup.player.pos;
            // Straight ahead of the body at angle 0, in reach.
            let (dx, dz) = (1500, 0);
            setup.targets = vec![crate::weapon2::Target {
                slot: 3,
                id: 0x1F,
                be_flg: 1 | 0x400_0000 | 0x800_0000,
                life: 50,
                pos: [x + dx, 0, z + dz],
                at: [x + dx, z + dz],
                at_w: 500,
                neck_y: -1500,
                ..Default::default()
            }];
            setup.player.angle = 0;
            setup.work.hit = None;
            let mut hits = Vec::new();
            let mut looks = Vec::new();
            for tick in 1..=12u8 {
                // The step this tick's `Weapon_at_ck` takes, after the
                // first tick's `init_Weapon_at` (`Routine_3` 0's clip
                // moves it on to 1, which starts the sequence).
                let sequence = setup.weapon.burst_sequence();
                let attw = if setup.work.routine[3] <= 1 {
                    (0, sequence[0].1)
                } else {
                    setup.work.attw
                };
                if attw_step(sequence, attw).1 {
                    looks.push(tick);
                }
                setup.tick(aiming(true, false), 200);
                assert_eq!(setup.work.routine[2..], [2, 2], "tick {tick}");
                if let Some(hit) = setup.work.hit.take() {
                    assert_eq!((hit.slot, hit.weapon), (3, id));
                    hits.push(tick);
                }
            }
            if id == SMG {
                assert_eq!(hits, [1, 4, 7, 10]);
                assert_eq!(looks, hits);
            } else {
                assert!(looks.is_empty() && hits.is_empty(), "{looks:?} {hits:?}");
            }
        }
    }

    /// [`armed_with_hands`] holding the spark shot with `rounds`, in the
    /// hold, level, on clips long enough for its shot, with a zombie 1500
    /// ahead if `body`.
    fn sparking(rounds: u8, body: bool) -> Setup {
        let mut setup = armed_with_hands(true, false);
        (setup.clips, setup.keyframes) = bank(0x14, 40, 0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; 15];
        }
        setup.weapon.id = SPARK;
        setup.weapon.rounds = rounds;
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 1, 1];
        setup.work.status_flg = TILT_LEVEL;
        setup.work.move_no = BURST_HOLD_CLIPS[1];
        setup.player.angle = 0;
        if body {
            let [x, _, z] = setup.player.pos;
            setup.targets = vec![crate::weapon2::Target {
                slot: 3,
                id: 0x1F,
                be_flg: 1 | 0x400_0000 | 0x800_0000,
                life: 50,
                pos: [x + 1500, 0, z],
                at: [x + 1500, z],
                at_w: 500,
                neck_y: -1500,
                ..Default::default()
            }];
        }
        // A press from the hold starts the shot.
        setup.tick(aiming(true, true), 200);
        assert_eq!(setup.work.routine[2..], [2, 0]);
        setup
    }

    /// The words of this tick's effects, with their turn and their point on
    /// part 11.
    fn spark_calls(setup: &mut Setup) -> Vec<(u32, i16, [i16; 3])> {
        std::mem::take(&mut setup.work.effects)
            .iter()
            .filter(|call| call.kind != 0x1A)
            .map(|call| {
                (
                    u32::from(call.kind) << 24 | u32::from(call.row) << 16 | u32::from(call.size),
                    call.dir,
                    call.on.map_or([0; 3], |(_, _, point)| point),
                )
            })
            .collect()
    }

    /// `Attack_r_ck0` lays a shot's rectangles out with the player's `M`, whose
    /// turn is the last draw's: a script's `Cdir` of this tick doesn't turn
    /// the shot yet. Room 509's scene turns the player to 0x400 from 0x230 on
    /// the tick a shot looks for a body, and the one ahead of the new facing
    /// isn't hit.
    #[test]
    fn a_shot_goes_where_the_last_draw_faced_the_player() {
        let found = |angle: u16, drawn: Option<i16>| {
            let mut setup = sparking(50, true);
            setup.player.angle = angle;
            setup.work.drawn_turn = drawn.map(|angle| rot_matrix([0, angle, 0]));
            setup.work.shot_level = 1;
            setup.with_mover(|mover| {
                mover.shoot();
                (mover.work.hit.as_ref().map(|hit| hit.slot), mover.look(1))
            })
        };
        let hit = (Some(3), Some(3));
        assert_eq!(found(0, Some(0)), hit, "the body ahead");
        assert_eq!(found(0x400, Some(0)), hit, "turned away since the draw");
        assert_eq!(found(0, Some(0x400)), (None, None), "turned to it since");
        assert_eq!(found(0, None), hit, "never drawn: the facing");
    }

    /// `pl_mv05_w3_t2` with a body in reach: its first tick finds it
    /// (`Weapon_at_ck` with `0x8000`, which hurts nothing) and takes a round;
    /// the flash goes out on the first frame of clip 0xA, and the fourth holds
    /// on the body (clip 0xB, no blend) and takes two more, whose first frame
    /// strikes (`Esp_0E`) and frees the cut.
    #[test]
    fn a_spark_shot_holds_on_the_body_it_finds_and_takes_three_rounds() {
        let mut setup = sparking(50, true);
        setup.tick(aiming(true, false), 200);
        assert_eq!(setup.work.routine[2..], [2, 1]);
        assert_eq!((setup.work.move_no, setup.work.move_cnt), (SPARK_CLIP, 1));
        assert_eq!(setup.work.spark_target, Some(3));
        assert!(setup.work.hit.is_none(), "the look hurts nothing");
        assert_eq!(setup.work.spent, 1);
        assert_eq!(setup.work.noise & 1, 1);
        assert_eq!(
            spark_calls(&mut setup),
            [(SPARK_FLASH, 0, SPARK_FLASH_POINT)]
        );
        for frame in 2..4 {
            setup.tick(aiming(true, false), 200);
            assert_eq!(setup.work.move_cnt, frame);
            assert!(spark_calls(&mut setup).is_empty());
        }
        setup.tick(aiming(true, false), 200);
        assert_eq!(setup.work.routine[2..], [2, 2]);
        assert_eq!(
            (setup.work.move_no, setup.work.move_cnt),
            (SPARK_HOLD_CLIP, 0)
        );
        assert_eq!(setup.work.hokan, 0);
        assert_eq!(setup.work.spent, 3);
        assert!(setup.work.holds_view());
        setup.tick(aiming(true, false), 200);
        assert_eq!(setup.work.move_cnt, 1);
        assert_eq!(spark_calls(&mut setup), [(SPARK_STRIKE, 0, SPARK_POINT)]);
        assert!(!setup.work.holds_view(), "the strike frees the cut");
        assert!(setup.work.holds_game);
        // Letting go of the aim past frame 0x14 ends it.
        for _ in 0..0x14 {
            setup.tick(aiming(true, false), 200);
        }
        assert_eq!(setup.work.routine[2..], [2, 2]);
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.routine[2..], [1, 0]);
        assert_eq!(setup.work.spd, [0; 3]);
    }

    /// With nothing in reach the shot throws the miss's sparks (`Esp_3E`)
    /// with its flash, takes its one round and goes back to the hold at the
    /// end of its clip.
    #[test]
    fn a_spark_shot_with_nothing_in_reach_throws_its_sparks() {
        let mut setup = sparking(50, false);
        setup.tick(aiming(true, false), 200);
        assert_eq!(setup.work.spark_target, None);
        assert_eq!(
            spark_calls(&mut setup),
            [
                (SPARK_FLASH, 0, SPARK_FLASH_POINT),
                (SPARK_MISS, 0, SPARK_POINT)
            ]
        );
        for _ in 0..60 {
            if setup.work.routine[2] != 2 {
                break;
            }
            assert_ne!(setup.work.routine[3], 2);
            setup.tick(aiming(true, false), 200);
        }
        assert_eq!(setup.work.routine[2..], [1, 0]);
        assert_eq!(setup.work.spent, 1);
        // A gun at 0xFF has none to take.
        let mut endless = sparking(0xFF, true);
        for _ in 0..6 {
            endless.tick(aiming(true, false), 200);
        }
        assert_eq!(endless.work.routine[3], 2);
        assert_eq!(endless.work.spent, 0);
    }

    /// With two rounds or fewer (`Tama_ck_i`'s for 0xE, [`Weapon::loaded`])
    /// a press in the spark shot's hold reloads, or clicks with nothing to
    /// load (`Tama_reload_ck`).
    #[test]
    fn a_spark_shot_short_of_three_reloads_or_clicks() {
        for spare in [true, false] {
            let mut setup = armed_with_hands(false, spare);
            (setup.clips, setup.keyframes) = bank(0x14, 40, 0);
            setup.weapon.id = SPARK;
            setup.weapon.rounds = 2;
            setup.work.routine = [MODE_MOVE, MOVE_AIM, 1, 1];
            setup.work.status_flg = TILT_LEVEL;
            setup.player.take_sounds();
            setup.tick(aiming(true, true), 200);
            let clicked = setup
                .player
                .take_sounds()
                .iter()
                .any(|sound| sound.id == SOUND_EMPTY);
            if spare {
                assert_eq!(setup.work.routine[2..], [4, 0]);
                assert!(!clicked);
            } else {
                assert_eq!(setup.work.routine[2..], [1, 1]);
                assert!(clicked);
            }
            assert_eq!(setup.work.spent, 0);
        }
    }

    /// The spark shot holds on the bursts' clips, and neither its hold
    /// (`pl_mv05_w2_t1`) nor its raise (`pl_mv05_w1_t0`) takes a tilt.
    #[test]
    fn the_spark_shot_never_tilts() {
        let spark = Weapon {
            id: SPARK,
            ..Weapon::default()
        };
        assert!(spark.aims() && spark.sparks() && !spark.bursts());
        assert_eq!(spark.hold_clips(), BURST_HOLD_CLIPS);
        assert_eq!(spark.frames(), [0x9E, 0x9E, 0x1E]);
        let mut setup = sparking(50, false);
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 1, 1];
        let aim = Input {
            aim: true,
            ..Input::default()
        };
        for held in [Input { up: true, ..aim }, Input { down: true, ..aim }] {
            setup.tick(held, 200);
            assert_eq!(setup.work.status_flg & 0xE000, TILT_LEVEL);
            assert_eq!(setup.work.routine[2..], [1, 1]);
        }
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 0, 0];
        for _ in 0..40 {
            setup.tick(Input { down: true, ..aim }, 200);
            if setup.work.routine[2] != 0 {
                break;
            }
            assert_eq!(setup.work.status_flg & 0xE000, TILT_LEVEL);
        }
        assert_eq!(setup.work.status_flg & 0xE000, TILT_LEVEL);
    }

    /// [`armed_with_hands`] holding the rocket launcher with `rounds`, in the
    /// hold, level, on clips long enough for its shot, with a zombie 1500
    /// ahead.
    fn rocket(rounds: u8) -> Setup {
        let mut setup = armed_with_hands(rounds != 0, false);
        (setup.clips, setup.keyframes) = bank(0x14, 0x60, 0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; 15];
        }
        setup.weapon = Weapon {
            id: ROCKET,
            loaded: rounds != 0,
            spare: false,
            rounds,
            infinite: false,
            manual: false,
            free_aim: false,
            handgun: HandgunFrame::default(),
        };
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 1, 1];
        setup.work.status_flg = TILT_LEVEL;
        setup.work.move_no = AIM_HOLD_CLIPS[1];
        setup.player.angle = 0;
        let [x, _, z] = setup.player.pos;
        setup.targets = vec![crate::weapon2::Target {
            slot: 3,
            id: 0x1F,
            be_flg: 1 | 0x400_0000 | 0x800_0000,
            life: 50,
            pos: [x + 1500, 0, z],
            at: [x + 1500, z],
            at_w: 500,
            neck_y: -1500,
            ..Default::default()
        }];
        setup
    }

    /// `pl_mv05_w1_t2` with the rocket launcher: a round, and on the first
    /// frame `pl_w11_t2_move`'s flash, the rocket along the body's facing and
    /// the smoke at the muzzle, and smoke out of the back. `Weapon_at_ck`'s
    /// sequence for it only waits, so the shot hurts nothing itself, however
    /// near the body.
    #[test]
    fn the_rocket_launcher_fires_its_rocket_and_never_looks() {
        let mut setup = rocket(4);
        setup.tick(aiming(true, true), 200);
        assert_eq!(setup.work.routine[2..], [2, 0]);
        setup.tick(aiming(true, false), 200);
        assert_eq!(setup.work.routine[2..], [2, 1]);
        assert!(setup.work.fired);
        let dir = setup.player.angle as i16;
        let muzzle = [0, 0x44C, 0];
        assert_eq!(
            spark_calls(&mut setup),
            [
                (0x100_2000, 0, muzzle),
                (0x20D_1000, dir, muzzle),
                (0x30A_1A00, 0, muzzle),
                (0x30A_1500, 0, [300, -900, 0]),
            ]
        );
        for _ in 0..0x60 {
            if setup.work.routine[2] != 2 {
                break;
            }
            setup.work.fired = false;
            setup.tick(aiming(true, false), 200);
            assert!(setup.work.hit.is_none());
            assert!(!setup.work.fired);
            assert!(spark_calls(&mut setup).is_empty());
        }
        assert_eq!(setup.work.routine[2], 1, "the shot ran its clip");
    }

    /// `FUN_004d6150` gives `Esp_call` the hand's `Workm` for the five
    /// grenades as for the flash, so `Sce_82`'s kill of the world's effects
    /// passes over them.
    #[test]
    fn the_grenades_are_started_on_the_hand() {
        let mut setup = rocket(4);
        setup.weapon.id = GRENADES;
        setup.tick(aiming(true, true), 200);
        setup.tick(aiming(true, false), 200);
        let calls = &setup.work.effects;
        assert_eq!(calls.len(), 6);
        assert_eq!(calls.iter().filter(|call| call.motion.is_some()).count(), 5);
        let on = calls[0].on;
        assert_eq!(on.map(|(part, ..)| part), Some(SHOT_PART as u8));
        assert!(calls.iter().all(|call| call.on == on));
    }

    /// `pl_mv05_w1_t1` and `pl_mv05_w1_t0` never tilt the rocket launcher,
    /// and each tick of the hold raises `fg_status`'s `0x40000`; letting go
    /// of the aim doesn't.
    #[test]
    fn the_rocket_launcher_never_tilts_and_its_hold_raises_its_status() {
        let gun = |id| Weapon {
            id,
            ..Weapon::default()
        };
        let launcher = gun(ROCKET);
        assert!(launcher.aims() && !launcher.tilts() && !launcher.sparks());
        assert!(!launcher.looks() && !launcher.shoots_effects());
        assert_eq!(launcher.hold_clips(), AIM_HOLD_CLIPS);
        assert_eq!(launcher.frames(), [0x9E, 0x9E, 0x5A]);
        assert!(gun(2).tilts() && gun(2).looks());
        let mut setup = rocket(4);
        let aim = aiming(false, false);
        for held in [Input { up: true, ..aim }, Input { down: true, ..aim }] {
            setup.work.status_raise = 0;
            setup.tick(held, 200);
            assert_eq!(setup.work.status_flg & 0xE000, TILT_LEVEL);
            assert_eq!(setup.work.routine[2..], [1, 1]);
            assert_eq!(setup.work.status_raise, STATUS_ROCKET_HELD);
        }
        setup.work.status_raise = 0;
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.routine[2], 3);
        assert_eq!(setup.work.status_raise, 0);
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 0, 0];
        for _ in 0..40 {
            setup.tick(Input { down: true, ..aim }, 200);
            if setup.work.routine[2] != 0 {
                break;
            }
            assert_eq!(setup.work.status_flg & 0xE000, TILT_LEVEL);
        }
        assert_eq!(setup.work.status_flg & 0xE000, TILT_LEVEL);
    }

    /// A rocket launcher at `0xFF` never runs out: `Tama_ck_i` raises
    /// `fg_status`'s `0x800000` as the trigger is held, and the shot's
    /// `Tama_decrease_i` takes nothing. Empty, it can't reload and clicks.
    #[test]
    fn an_endless_rocket_launcher_keeps_its_count_and_an_empty_one_clicks() {
        let mut setup = rocket(ENDLESS);
        setup.tick(aiming(true, true), 200);
        assert_eq!(setup.work.routine[2..], [2, 0]);
        assert_eq!(setup.work.status_raise, STATUS_ROCKET_HELD | STATUS_ENDLESS);
        setup.tick(aiming(true, false), 200);
        assert_eq!(setup.work.routine[2..], [2, 1]);
        assert!(!setup.work.fired);

        let mut setup = rocket(4);
        setup.tick(aiming(true, true), 200);
        assert_eq!(setup.work.status_raise, STATUS_ROCKET_HELD);

        let mut setup = rocket(0);
        setup.player.take_sounds();
        setup.tick(aiming(true, true), 200);
        assert_eq!(setup.work.routine[2..], [1, 1]);
        assert!(
            setup
                .player
                .take_sounds()
                .iter()
                .any(|sound| sound.id == SOUND_EMPTY)
        );
    }

    /// [`armed_with_hands`] holding the gatling gun, in the bursts' hold,
    /// level, with a zombie 3000 ahead.
    fn gatling() -> Setup {
        let mut setup = armed_with_hands(true, false);
        (setup.clips, setup.keyframes) = bank(0x14, 24, 0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; 15];
        }
        setup.weapon = Weapon {
            id: GATLING,
            loaded: true,
            spare: false,
            rounds: 100,
            infinite: false,
            manual: false,
            free_aim: false,
            handgun: HandgunFrame::default(),
        };
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 1, 1];
        setup.work.status_flg = TILT_LEVEL;
        setup.work.move_no = BURST_HOLD_CLIPS[1];
        setup.player.angle = 0;
        let [x, _, z] = setup.player.pos;
        setup.targets = vec![crate::weapon2::Target {
            slot: 3,
            id: 0x1F,
            be_flg: 1 | 0x400_0000 | 0x800_0000,
            life: 5000,
            pos: [x + 3000, 0, z],
            at: [x + 3000, z],
            at_w: 500,
            neck_y: -1500,
            ..Default::default()
        }];
        setup
    }

    /// The knife's slash as it starts, aimed level, with a body at the hand.
    fn slashing() -> Setup {
        let mut setup = gatling();
        setup.weapon = Weapon {
            id: KNIFE,
            ..setup.weapon
        };
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 2, 0];
        setup.room.sca = Some(crate::state::Sca::default());
        let [x, _, z] = setup.player.pos;
        for target in &mut setup.targets {
            target.be_flg |= 0x80_0000;
            target.pos = [x + 50, 0, z];
            target.at = [x + 50, z];
            target.at_h = 3000;
        }
        setup
    }

    /// `pl_mv05_w0_t2`: from the seventh frame to the eleventh the blade
    /// takes a body's row 1 (3 from a zombie's life); each hit sounds, and
    /// bleeds off the hand on its tick and the next, by the body's floor.
    #[test]
    fn the_knifes_slash_finds_a_body_from_its_seventh_frame_to_its_eleventh() {
        use crate::weapon2::BlastEffect;
        let mut setup = slashing();
        let mut hits = Vec::new();
        let mut bled = Vec::new();
        for _ in 0..18 {
            setup.tick(aiming(true, false), 200);
            let frame = setup.work.move_cnt;
            for effect in std::mem::take(&mut setup.work.slash).effects {
                if let BlastEffect::Hit(hit) = effect {
                    assert_eq!((hit.slot, hit.weapon, hit.damage), (3, KNIFE, 3));
                    assert!(!hit.every);
                    hits.push(frame);
                }
            }
            let sounded = std::mem::take(&mut setup.work.sounds);
            assert_eq!(
                sounded.iter().any(|s| *s == SOUND_KNIFE_HIT),
                hits.contains(&frame)
            );
            for call in std::mem::take(&mut setup.work.effects) {
                assert_eq!((call.kind, call.row, call.size), (0, 0x10, 0xF38));
                let on = call.on.map(|(part, _, at)| (part, at));
                assert_eq!(on, Some((11, [200, 200, 0])));
                bled.push(frame);
            }
        }
        assert_eq!(hits, [7, 8, 9, 10, 11]);
        assert_eq!(bled, [7, 8, 9, 10, 11, 12]);
    }

    /// TOFU's slash drops kind 1's row 0x26 on part 0 on the frames whose
    /// count is a multiple of 8, the clip's last tick (the count back at 0)
    /// among them, after the hit's blood, at a point and a turn drawn from
    /// `Rnd` (four draws); another player's slash draws nothing.
    #[test]
    fn tofus_slash_drops_its_own_effect_on_every_eighth_frame() {
        for (id, drops) in [(TOFU, true), (0xC, false)] {
            let mut setup = slashing();
            setup.id = id;
            let mut dropped = Vec::new();
            // The slash held to its clip's end, whose last tick puts the
            // count back to 0.
            while setup.work.routine[2] == 2 {
                let part = setup.with_mover(|mover| mover.drawn_part(0));
                let mut replay = setup.rnd;
                setup.tick(aiming(true, false), 200);
                let frame = setup.work.move_cnt;
                let effects = std::mem::take(&mut setup.work.effects);
                let (drop, blood): (Vec<&EffectCall>, Vec<&EffectCall>) =
                    effects.iter().partition(|call| call.kind == 1);
                if !drops || frame & 7 != 0 {
                    assert!(drop.is_empty(), "{id:#x}, frame {frame}");
                    assert_eq!(replay, setup.rnd, "no draw without a drop");
                    continue;
                }
                dropped.push(frame);
                let mut draw = || u16::from(replay.draw()) * 2;
                let point = [
                    0x100u16.wrapping_sub(draw()) as i16,
                    0xFD18u16.wrapping_sub(draw()) as i16,
                    0x100u16.wrapping_sub(draw()) as i16,
                ];
                let dir = setup.player.angle.wrapping_add(0x900).wrapping_sub(draw()) as i16;
                assert_eq!(replay, setup.rnd, "four draws");
                let part = part.expect("part 0");
                assert_eq!(drop.len(), 1, "one drop on frame {frame}");
                let drop = drop[0];
                assert_eq!((drop.row, drop.size, drop.dir), (0x26, 0x2000, dir));
                assert_eq!(drop.at, crate::esp2::apply_matrix(&part, point));
                assert_eq!(drop.on, Some((0, part, point)));
                // The blood of the hit on frame 8 comes before it.
                assert_eq!(blood.len(), usize::from(frame == 8));
                assert_eq!(effects.last().map(|call| call.kind), Some(1));
            }
            // The test's clip has 24 frames (the game's 30, with a drop on
            // 24 too): the last is the tick the count goes back to 0 on.
            assert_eq!(dropped, if drops { vec![8, 16, 0] } else { vec![] });
        }
    }

    /// A slash that bounces off a wall ends before the drop: on its eighth
    /// frame TOFU drops nothing and draws nothing.
    #[test]
    fn tofus_slash_that_bounces_on_its_eighth_frame_drops_nothing() {
        let mut setup = slashing();
        setup.id = TOFU;
        setup.targets.clear();
        for _ in 0..7 {
            setup.tick(aiming(true, false), 200);
        }
        assert_eq!((setup.work.routine[2], setup.work.move_cnt), (2, 7));
        setup.work.effects.clear();
        let [x, _, z] = setup.player.pos;
        setup.room.sca = Some(crate::state::Sca {
            records: vec![ScaRect {
                x: (x - 5000) as i16,
                z: (z - 5000) as i16,
                width: 10000,
                depth: 10000,
                id: KNIFE_WALL_MASK,
                kind: 0xFFFF,
                floor: u32::MAX,
            }],
            ..Default::default()
        });
        let rnd = setup.rnd;
        setup.tick(aiming(true, false), 200);
        assert_eq!(setup.work.routine[2], 6, "bounced on frame 8");
        assert!(setup.work.effects.is_empty());
        assert_eq!(setup.rnd, rnd);
    }

    /// In water the slash rings the surface on its frames 1, 3 and 5, and
    /// splashes at the hand while it is under it, with a sound once a slash.
    #[test]
    fn the_knifes_slash_splashes_in_water() {
        let slash = |water: i16| {
            let mut setup = slashing();
            setup.targets.clear();
            setup.work.water = water;
            let mut calls = Vec::new();
            let mut sounds = 0;
            for _ in 0..7 {
                setup.tick(aiming(true, false), 200);
                let made = std::mem::take(&mut setup.work.effects);
                assert!(made.iter().all(|call| (call.kind, call.row) == (0x1A, 0)));
                calls.push((setup.work.move_cnt, made.len()));
                sounds += std::mem::take(&mut setup.work.sounds)
                    .iter()
                    .filter(|&sound| *sound == SOUND_KNIFE_WATER)
                    .count();
            }
            (calls, sounds)
        };
        let rings = [(1, 4), (2, 0), (3, 4), (4, 0), (5, 4), (6, 0), (7, 0)];
        assert_eq!(slash(-1), (rings.to_vec(), 0), "at the feet");
        let deep = rings.map(|(frame, calls)| (frame, calls + 1));
        assert_eq!(slash(-9000), (deep.to_vec(), 1), "over the hand");
    }

    #[test]
    fn the_knife_reaches_further_in_two_rooms_and_their_letter_rooms() {
        let reach = |room| knife_reach(crate::state::RoomId::parse(room).unwrap());
        assert_eq!(["40a0", "d0a0", "7040"].map(reach), [30000; 3]);
        assert_eq!(["30a0", "4040", "g030"].map(reach), [5000; 3]);
    }

    /// The blade's `Sca_ck_hit` tests the room's objects (`param_4` 0): it
    /// bounces off one as off a wall.
    #[test]
    fn the_knife_bounces_off_a_room_object() {
        let slash = |be_flg: u32| {
            let mut setup = slashing();
            setup.targets.clear();
            let mut object = crate::objects::ObjectRecord {
                pos: setup.player.pos,
                be_flg,
                atd2: crate::objects::ObjectAtd {
                    ofs: [0, -4000, 0],
                    at_w: 5000,
                    at_h: 4000,
                    at_d: 5000,
                },
                ..Default::default()
            };
            object.set_ofs();
            setup.objects = vec![object];
            while setup.work.routine[2] == 2 && setup.work.move_cnt < 12 {
                setup.tick(aiming(true, false), 200);
            }
            setup.work.routine[2]
        };
        assert_eq!(slash(1), 6, "bounced");
        assert_eq!(slash(0), 2, "out of play");
    }

    /// A slash that meets a wall as it finds a body takes the body, and
    /// bounces with no hit's sound or blood.
    #[test]
    fn the_knifes_bounce_still_hits_the_body() {
        let mut setup = slashing();
        let [x, _, z] = setup.player.pos;
        setup.room.sca = Some(crate::state::Sca {
            records: vec![ScaRect {
                x: (x - 5000) as i16,
                z: (z - 5000) as i16,
                width: 10000,
                depth: 10000,
                id: KNIFE_WALL_MASK,
                kind: 0xFFFF,
                floor: u32::MAX,
            }],
            ..Default::default()
        });
        while setup.work.routine[2] == 2 && setup.work.move_cnt < 12 {
            setup.work.slash = Slash::default();
            setup.tick(aiming(true, false), 200);
        }
        assert_eq!(setup.work.routine[2], 6, "bounced");
        let hit = |effect: &crate::weapon2::BlastEffect| matches!(effect, crate::weapon2::BlastEffect::Hit(hit) if hit.slot == 3);
        assert!(setup.work.slash.effects.iter().any(hit));
        assert!(!setup.work.sounds.iter().any(|s| *s == SOUND_KNIFE_HIT));
        assert!(setup.work.effects.is_empty());
    }

    /// Aimed down, a body on the player's own floor is hit low.
    #[test]
    fn the_knifes_slash_aimed_down_is_low() {
        for (tilt, low) in [(TILT_LEVEL, false), (TILT_DOWN, true)] {
            let mut setup = slashing();
            setup.work.status_flg = tilt;
            while setup.work.move_cnt < 7 {
                setup.tick(aiming(true, false), 200);
            }
            assert_eq!(setup.work.slash.low, low);
        }
    }

    fn sounds(setup: &mut Setup) -> Vec<u16> {
        setup
            .player
            .take_sounds()
            .iter()
            .map(|sound| sound.id)
            .collect()
    }

    /// `pl_mv05_w5_t2`: a press in the hold spins the gatling gun up (clip
    /// 0xA, sound 0xB) and then fires it (clip 0xB), `Weapon_at_ck` looking
    /// on two ticks in three; letting go of the trigger spins it down (clip
    /// 0xD, sound 0xC) back into the hold. It never takes a round.
    #[test]
    fn the_gatling_gun_spins_up_fires_and_spins_down() {
        let mut setup = gatling();
        setup.work.barrel = crate::barrel2::Barrel::of(0, GATLING);
        let driven = |setup: &mut Setup| {
            let barrel = setup.work.barrel.as_mut().unwrap();
            let driven = barrel.is_set_going();
            barrel.turn();
            driven
        };
        setup.tick(aiming(true, true), 200);
        assert_eq!(setup.work.routine[2..], [2, 0]);
        assert!(!driven(&mut setup));
        assert_eq!(setup.work.status_raise & STATUS_ENDLESS, STATUS_ENDLESS);
        sounds(&mut setup);
        setup.tick(aiming(true, false), 200);
        assert_eq!(setup.work.move_no, GATLING_SPIN_UP_CLIP);
        assert!(driven(&mut setup));
        assert_eq!(sounds(&mut setup), [SOUND_GATLING_SPIN_UP]);
        for _ in 0..40 {
            if setup.work.routine[3] == 2 {
                break;
            }
            setup.tick(aiming(true, false), 200);
            assert!(driven(&mut setup));
        }
        assert_eq!(
            (setup.work.routine[3], setup.work.move_no),
            (2, GATLING_FIRE_CLIP)
        );
        let mut looks = Vec::new();
        for _ in 0..6 {
            setup.tick(aiming(true, false), 200);
            looks.push(setup.work.hit.take().is_some());
            assert_eq!(setup.work.noise & 1, 1);
            assert!(driven(&mut setup));
        }
        assert_eq!(looks, [true, true, false, true, true, false]);
        assert!(!setup.work.fired && setup.work.spent == 0);
        setup.tick(aiming(false, false), 200);
        assert_eq!(setup.work.routine[2..], [2, 3]);
        // The tick that lets go still drives it, and none after.
        assert!(driven(&mut setup));
        setup.tick(aiming(false, false), 200);
        assert!(!driven(&mut setup));
        assert_eq!(
            (setup.work.routine[3], setup.work.move_no),
            (4, GATLING_SPIN_DOWN_CLIP)
        );
        assert!(sounds(&mut setup).contains(&SOUND_GATLING_SPIN_DOWN));
        for _ in 0..40 {
            if setup.work.routine[2] != 2 {
                break;
            }
            setup.tick(aiming(false, false), 200);
        }
        assert_eq!(setup.work.routine[2], 1);
    }

    /// A press in the spin down fires again from its second step (and
    /// `Tama_ck_i` raises `0x800000`); letting go of the aim while it fires
    /// lowers it, with the spin down's sound.
    #[test]
    fn the_gatling_gun_fires_again_from_its_spin_down_and_lowers_with_its_sound() {
        let mut setup = gatling();
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 2, 3];
        setup.tick(aiming(false, false), 200);
        assert_eq!(setup.work.routine[2..], [2, 4]);
        setup.work.status_raise = 0;
        setup.tick(aiming(true, false), 200);
        assert_eq!(setup.work.routine[2..], [2, 1]);
        assert_eq!(setup.work.status_raise, STATUS_ENDLESS);

        let mut setup = gatling();
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 2, 2];
        setup.work.move_no = GATLING_FIRE_CLIP;
        sounds(&mut setup);
        setup.tick(
            Input {
                fire: true,
                ..Input::default()
            },
            200,
        );
        assert_eq!(setup.work.routine[2..], [3, 0]);
        assert_eq!(sounds(&mut setup), [SOUND_GATLING_SPIN_DOWN]);
    }

    /// `pl_w12_t2_move` on part 11: the flash, smoke and turned 3D flash on
    /// frames 1, 4, 7, ..., and the smoke and a case on 1, 7, ..., the case
    /// turned by `(Rnd % 10 + 0x80) * 0x14` once its draw is made.
    #[test]
    fn the_gatling_guns_flash_and_cases_come_every_third_and_sixth_frame() {
        let mut setup = gatling();
        setup.work.routine = [MODE_MOVE, MOVE_AIM, 2, 2];
        setup.work.move_no = GATLING_FIRE_CLIP;
        setup.work.move_cnt = 0;
        let mut by_frame = Vec::new();
        for _ in 0..7 {
            setup.work.effects.clear();
            setup.work.water_draws.clear();
            setup.tick(aiming(true, false), 200);
            let words: Vec<u32> = setup
                .work
                .effects
                .iter()
                .filter(|call| call.kind != 0x1A)
                .map(|call| {
                    u32::from(call.kind) << 24 | u32::from(call.row) << 16 | u32::from(call.size)
                })
                .collect();
            by_frame.push((setup.work.move_cnt, words));
        }
        assert_eq!(by_frame.last().map(|(frame, _)| *frame), Some(7));
        let flash = vec![0x100_1000, 0x30C_0A00, 0x107_5000];
        let mut both = flash.clone();
        both.extend([0x30C_1200, 0x201_0A00]);
        for (frame, words) in &by_frame {
            let want = match frame % 6 {
                1 => both.clone(),
                4 => flash.clone(),
                _ => Vec::new(),
            };
            assert_eq!(words, &want, "frame {frame}");
        }
        let turn = setup
            .work
            .effects
            .iter()
            .find(|call| call.kind == 2)
            .map(|call| call.turn);
        assert_eq!(turn, Some(None));
        let flash3d = setup.work.effects.iter().find(|call| call.size == 0x5000);
        assert_eq!(flash3d.and_then(|call| call.turn), Some(GATLING_FLASH_TURN));
        let angle = setup.player.angle as i16;
        let mut rnd = crate::zombie2::Rnd::default();
        let mut replay = rnd;
        setup.work.water_draws(&mut rnd);
        let case = setup
            .work
            .effects
            .iter()
            .find(|call| call.kind == 2)
            .unwrap();
        let want = (u16::from(replay.draw()) % 10 + 0x80) * 0x14;
        assert_eq!(case.dir, angle.wrapping_add(want as i16));
    }

    /// The bursts' hold (`pl_mv05_w2_t1`) doesn't tilt the gatling gun, and
    /// the trigger held there raises `Tama_ck_i`'s `0x800000`.
    /// `At_tbl_top`'s gatling sequence (`0x539DBC`), as the executable has
    /// it: `00 02 ff 01 fe ff`, pairs of a step and a count.
    #[test]
    fn the_gatling_guns_sequence_is_the_executables() {
        let bytes = [0x00, 0x02, 0xff, 0x01, 0xfe, 0xff];
        let pairs: Vec<(u8, u8)> = bytes.chunks(2).map(|pair| (pair[0], pair[1])).collect();
        let gatling = Weapon {
            id: GATLING,
            ..Weapon::default()
        };
        assert_eq!(gatling.burst_sequence(), pairs.as_slice());
    }

    #[test]
    fn an_endless_sub_machine_gun_raises_the_results_penalty() {
        let gun = |rounds| Weapon {
            id: SMG,
            rounds,
            ..Weapon::default()
        };
        assert!(gun(ENDLESS).endless_flag());
        assert!(!gun(100).endless_flag());
    }

    #[test]
    fn the_gatling_guns_hold_never_tilts() {
        let gun = Weapon {
            id: GATLING,
            ..Weapon::default()
        };
        assert!(gun.aims() && gun.tilts() && !gun.hold_tilts() && gun.endless_flag());
        assert_eq!(gun.hold_clips(), BURST_HOLD_CLIPS);
        assert_eq!(gun.frames(), [0x5A, 0x5A, 0x5A]);
        let mut setup = gatling();
        let aim = aiming(false, false);
        for held in [Input { up: true, ..aim }, Input { down: true, ..aim }] {
            setup.tick(held, 200);
            assert_eq!(setup.work.status_flg & 0xE000, TILT_LEVEL);
            assert_eq!(setup.work.routine[2..], [1, 1]);
            assert_eq!(setup.work.status_raise & STATUS_ENDLESS, 0);
        }
    }

    /// Letting go of the trigger plays the burst's end; a press there fires
    /// again from `pl_mv05_w2_t2`'s second step, and a tilt mid-burst keeps
    /// the frame, the flamethrower with a sound.
    #[test]
    fn a_burst_ends_on_its_own_clip_and_a_tilt_keeps_the_frame() {
        let mut setup = bursting(FLAMETHROWER, 50);
        for _ in 0..4 {
            setup.tick(aiming(true, false), 200);
        }
        let frame = setup.work.move_cnt;
        setup.player.take_sounds();
        setup.tick(
            Input {
                up: true,
                ..aiming(true, false)
            },
            200,
        );
        assert_eq!(setup.work.routine[3], 1);
        assert_eq!(setup.work.status_flg & 0xE000, TILT_UP);
        assert!(
            setup
                .player
                .take_sounds()
                .iter()
                .any(|sound| sound.id == SOUND_FLAME_TILT)
        );
        setup.tick(
            Input {
                up: true,
                ..aiming(true, false)
            },
            200,
        );
        assert_eq!(setup.work.move_no, BURST_CLIPS[2]);
        assert_eq!(setup.work.move_cnt, frame + 2, "the frame goes on");
        assert_eq!(setup.work.routine[3], 2);
        // Let go of the trigger: the end, up.
        setup.tick(
            Input {
                up: true,
                ..aiming(false, false)
            },
            200,
        );
        assert_eq!(setup.work.routine[3], 3);
        setup.tick(
            Input {
                up: true,
                ..aiming(false, false)
            },
            200,
        );
        assert_eq!(setup.work.routine[3], 4);
        assert_eq!(setup.work.move_no, BURST_END_CLIPS[2]);
        // A press fires again.
        setup.tick(
            Input {
                up: true,
                ..aiming(true, true)
            },
            200,
        );
        assert_eq!(setup.work.routine[2..], [2, 1]);
        // Letting go of the aim lowers the gun.
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.routine[2], 3);
    }

    /// `Tama_decrease_i` that finds one round left takes it and stops the
    /// burst; the reload is the bursts' own clip.
    #[test]
    fn a_burst_stops_on_its_last_round_and_reloads_on_its_own_clip() {
        let mut setup = bursting(SMG, 1);
        setup.work.tama_count = 7;
        setup.tick(aiming(true, false), 200);
        assert_eq!(setup.work.spent, 1);
        assert_eq!(setup.work.routine[2..], [2, 3]);
        assert!(setup.work.effects.is_empty(), "no shot");
        setup.weapon.loaded = false;
        setup.weapon.rounds = 0;
        setup.tick(aiming(false, false), 200);
        assert_eq!(setup.work.move_no, BURST_END_CLIPS[1]);
        setup.tick(aiming(true, true), 200);
        assert_eq!(setup.work.routine[2], 4);
        setup.tick(aiming(true, false), 200);
        assert_eq!(setup.work.move_no, BURST_RELOAD_CLIP);
    }

    #[test]
    fn the_crouching_pick_up_crouches_then_opens_the_window() {
        let mut setup = Setup::new(0);
        setup.work.routine = [MODE_MOVE, MOVE_ITEM, 0, 0];
        // `pl_br06` reads no keys: a turn held through the crouch does nothing.
        let turn = Input {
            right: true,
            ..Input::default()
        };
        let angle = setup.player.angle;
        setup.tick(turn, 200);
        assert_eq!(
            (setup.work.bank, setup.work.move_no, setup.work.move_cnt),
            (Bank::Pld, ITEM_CLIP, 1)
        );
        assert_eq!(setup.work.routine[2], 1);
        // The clip's eight frames, then sub 2 opens the window on the next
        // tick, as room 103's 25 do on the 26th.
        let mut ticks = 1;
        while !setup.work.item_window {
            setup.tick(turn, 200);
            ticks += 1;
            assert!(ticks < 20, "the window never opened");
        }
        assert_eq!(ticks, 9);
        assert_eq!(setup.work.routine, [MODE_MOVE, MOVE_ITEM, 3, 0]);
        assert_eq!(setup.player.angle, angle);
        assert!(crouching(&setup.work));
        // Sub 3 holds while the window is up.
        setup.work.item_window = false;
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.routine, [MODE_MOVE, MOVE_ITEM, 3, 0]);
        assert!(!setup.work.item_window);
        // Sub 4 stands back up: the crouch backwards, then routine 1, 0.
        setup.work.routine[2] = 4;
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.routine[2], 5);
        assert!(setup.player.anim.reverse);
        let mut ticks = 1;
        while crouching(&setup.work) {
            setup.tick(Input::default(), 200);
            ticks += 1;
            assert!(ticks < 20, "the stand-up never ended");
        }
        assert_eq!(setup.work.routine, [MODE_MOVE, MOVE_IDLE, 0, 0]);
    }

    fn dropped(y: i32, bounces: u8) -> Work {
        Work {
            magazine: Some(Magazine {
                matrix: Matrix {
                    m: rot_matrix([0; 3]),
                    t: [100, y, 200],
                },
                speed: [3, 30],
                ground: 0,
                fall: 0,
                bounces,
            }),
            ..Work::default()
        }
    }

    #[test]
    fn a_magazine_falls_straight_down_until_it_bounces() {
        let mut work = dropped(-1000, 1);
        let mut rnd = crate::zombie2::Rnd::default();
        let start = rnd;
        assert_eq!(work.mag_down(&mut rnd), None);
        let magazine = work.magazine.unwrap();
        assert_eq!(magazine.fall, 0x14);
        assert_eq!(magazine.matrix.t, [100, -980, 200]);
        assert_eq!(rnd, start, "only a bounce draws");
    }

    #[test]
    fn a_magazines_bounce_draws_sounds_and_sends_it_spinning() {
        let mut work = dropped(-10, 1);
        let mut rnd = crate::zombie2::Rnd::default();
        let start = rnd;
        assert_eq!(work.mag_down(&mut rnd), Some([100, 0, 200]));
        assert_ne!(rnd, start);
        let magazine = work.magazine.unwrap();
        assert_eq!(magazine.fall, -10);
        assert_eq!(magazine.bounces, 0);
        // Either way along the floor, and turned about its own x.
        assert!(matches!(magazine.matrix.t, [103, 0, 230] | [97, 0, 170]));
        assert_eq!(magazine.matrix.m, rot_matrix([0x100, 0, 0]));
    }

    #[test]
    fn a_magazine_goes_at_its_second_landing_with_no_draw() {
        let mut work = dropped(-10, 0);
        let mut rnd = crate::zombie2::Rnd::default();
        let start = rnd;
        assert_eq!(work.mag_down(&mut rnd), None);
        assert_eq!(work.magazine, None);
        assert_eq!(rnd, start);
    }

    /// `Set_room` clears `Status_flg`'s `0x0600` alone; `Player_set` starts
    /// the word over, by the rounds in the gun.
    #[test]
    fn a_door_keeps_the_status_word_and_player_set_starts_it_over() {
        let mut work = dropped(-1000, 1);
        let kept = TILT_DOWN | STATUS_MAGAZINE | STATUS_RECOVERED;
        work.status_flg = kept | STATUS_ON_OBJECT;
        work.near_death = true;
        let mut work = work.entering_room();
        assert_eq!(work.magazine, None);
        assert_eq!((work.status_flg, work.near_death), (kept, true));
        work.player_set(true);
        assert_eq!((work.status_flg, work.near_death), (STATUS_MAGAZINE, false));
        work.player_set(false);
        assert_eq!(work.status_flg, 0);
        work.fit_magazine();
        assert_eq!(work.status_flg, STATUS_MAGAZINE);
    }

    #[test]
    fn rot_matrix_turns_in_the_original_order() {
        assert_eq!(
            rot_matrix([0, 0x400, 0]),
            [[0, 0, 0x1000], [0, 0x1000, 0], [-0x1000, 0, 0]]
        );
        assert_eq!(
            rot_matrix([0x400, 0, 0x400]),
            [[0, -0x1000, 0], [0, 0, -0x1000], [0x1000, 0, 0]]
        );
    }

    #[test]
    fn a_composed_matrix_floors_its_translation() {
        let parent = Matrix {
            m: rot_matrix([0, 0x400, 0]),
            t: [10, 20, 30],
        };
        let child = Matrix {
            m: rot_matrix([0, 0, 0]),
            t: [1, 2, 3],
        };
        assert_eq!(parent.comp(&child).t, [13, 22, 29]);
    }

    #[test]
    fn a_walk_starts_on_the_tick_of_the_press_and_moves_by_root_motion() {
        let mut setup = Setup::new(50);
        setup.player.angle = 0;
        setup.tick(input(true, false, false), 200);
        assert_eq!(setup.work.routine[..2], [MODE_MOVE, MOVE_FORWARD]);
        assert_eq!(setup.work.move_no, WALK_CLIPS[0]);
        assert_eq!(setup.work.move_cnt, 1);
        assert_eq!(setup.work.hokan, FULL_BLEND - 1);
        assert_eq!(setup.work.spd[0], 50);
        assert_eq!(setup.player.pos[0], 50);
        setup.tick(input(true, false, false), 200);
        assert_eq!(setup.player.pos[0], 100);
    }

    #[test]
    fn rotation_uses_the_executables_full_scale_table_and_floors() {
        assert_eq!(rsin(0), 0);
        assert_eq!(rsin(0x400), 4096);
        assert_eq!(rcos(0x800), -4096);
        assert_eq!(rsin(1), 6);
        assert_eq!(rotate(0x800, 82, 0), (-82, 0));
        // -82 * 4095 / 4096 floors away from zero.
        assert_eq!(rotate(0x20, 0, -82).1, -82);
    }

    #[test]
    fn a_backward_steps_negative_x_spills_into_the_speed_base() {
        let mut setup = Setup::new(-50);
        setup.player.angle = 0;
        setup.work.routine[2] = 0;
        setup.tick(input(true, false, false), 200);
        setup.tick(input(true, false, false), 200);
        assert_eq!(setup.work.spd[..2], [-50, 1]);
    }

    #[test]
    fn a_damage_area_knocks_the_player_away_and_plays_the_hit_once() {
        let mut setup = Setup::new(0);
        setup.player.pos = [0, 0, 0];
        setup.work.neck.position = Some([60, -2500, 10]);
        setup.work.neck.body = Some([0, 0, 0]);
        let zone = [-200, -100, 200, 200];
        let mut life = 200;
        let hit = |setup: &mut Setup, life: &mut i16| {
            sce_damage(&mut setup.work, &mut setup.player.pos, zone, 0, 10, life);
        };
        hit(&mut setup, &mut life);
        assert_eq!(setup.work.routine, [MODE_DAMAGE, 0, 0, 0]);
        assert_eq!(setup.player.pos, [200, 0, 0]);
        assert_eq!(setup.work.neck.position, Some([260, -2500, 10]));
        assert_eq!(life, 190);
        // It can't hurt again while the clip plays.
        hit(&mut setup, &mut life);
        assert_eq!(life, 190);
        for _ in 0..8 {
            setup.tick(Input::default(), 190);
        }
        assert_eq!(setup.work.move_no, DAMAGE_CLIP);
        assert_eq!(setup.work.routine[..3], [MODE_DAMAGE, 0, 2]);
        setup.tick(Input::default(), 190);
        assert_eq!(setup.work.routine[..2], [MODE_MOVE, MOVE_IDLE]);
        // The first hit after recovering is forgiven, the next isn't.
        hit(&mut setup, &mut life);
        assert_eq!((setup.work.routine[0], life), (MODE_MOVE, 190));
        hit(&mut setup, &mut life);
        assert_eq!((setup.work.routine[0], life), (MODE_DAMAGE, 180));
    }

    #[test]
    fn an_enemys_hold_holds_the_game_until_a_tick_starts_free() {
        let mut setup = Setup::new(0);
        setup.tick(Input::default(), 190);
        assert!(!setup.work.holds_game);
        setup.work.routine = [MODE_HELD, 0, 0, 0];
        setup.tick(Input::default(), 190);
        assert!(setup.work.holds_game);
        // The next tick that starts free of the hold drops it.
        setup.work.routine = [MODE_MOVE, MOVE_IDLE, 0, 0];
        setup.tick(Input::default(), 190);
        assert!(!setup.work.holds_game);
        // A hit holds it as the hold does.
        setup.work.routine = [MODE_DAMAGE, 0, 0, 0];
        setup.tick(Input::default(), 190);
        assert!(setup.work.holds_game);
    }

    #[test]
    fn the_stairs_and_the_jump_down_hold_the_game_only_while_they_run() {
        let mut setup = Setup::new(0);
        for routine in [MOVE_STAIRS, MOVE_CLIMB, MOVE_JUMP_DOWN] {
            setup.work.routine = [MODE_MOVE, routine, 1, 0];
            assert!(setup.work.holds_game_in_routine() && !setup.work.holds_game_now());
        }
        // Their last tick drops it itself, so a tick that ends idle is free
        // whatever it started in.
        setup.work.routine = [MODE_MOVE, MOVE_IDLE, 0, 0];
        assert!(!setup.work.holds_game_in_routine() && !setup.work.holds_game_now());
    }

    /// `pl_mv_00` to `pl_mv_04` drop `fg_status`'s `0x40` in their case 0,
    /// whoever raised it: the tick tells its caller, once, and a routine
    /// past its case 0 or one that holds the game drops nothing.
    #[test]
    fn the_first_tick_of_a_plain_move_drops_the_game_hold() {
        for routine in [
            MOVE_IDLE,
            MOVE_FORWARD,
            MOVE_RUN,
            MOVE_BACKWARD,
            MOVE_ROTATE,
        ] {
            let mut setup = Setup::new(0);
            setup.work.routine = [MODE_MOVE, routine, 0, 0];
            setup.work.status_drop = 0;
            setup.tick(Input::default(), 190);
            assert_eq!(
                setup.work.status_drop, STATUS_GAME_HOLD,
                "routine {routine}"
            );
        }
        let mut setup = Setup::new(0);
        setup.work.routine = [MODE_MOVE, MOVE_IDLE, 1, 0];
        setup.work.status_drop = 0;
        setup.tick(Input::default(), 190);
        assert_eq!(setup.work.status_drop, 0, "past its case 0");
        setup.work.routine = [MODE_DAMAGE, 0, 0, 0];
        setup.tick(Input::default(), 190);
        assert_eq!(setup.work.status_drop, 0, "a hit");
    }

    #[test]
    fn each_hit_plays_its_own_cry() {
        for (kind, cry) in [
            (0, 0x400_0001),
            (1, 0x401_0001),
            (2, 0x401_0001),
            (3, 0x402_0001),
            (6, 0x403_0001),
        ] {
            let mut setup = Setup::new(0);
            setup.work.routine = [MODE_DAMAGE, kind, 0, 0];
            setup.tick(Input::default(), 190);
            assert_eq!(setup.work.sounds, [cry], "kind {kind}");
            assert_eq!(setup.work.be_flg & 4, 0);
        }
    }

    #[test]
    fn dying_cries_falls_and_lies_still() {
        let mut setup = Setup::new(0);
        setup.work.routine = [MODE_DEAD, 0, 0, 0];
        setup.tick(Input::default(), 0);
        assert_eq!(setup.work.sounds, [0x403_0001]);
        assert_eq!(setup.work.move_no, FALL_CLIP);
        assert_eq!(setup.work.neck.flags & 0x12, 0);
        let mut pools = Vec::new();
        for _ in 0..200 {
            setup.tick(Input::default(), 0);
            pools.push(setup.work.pool);
        }
        assert_eq!(setup.work.routine[..2], [MODE_DEAD_BODY, 2]);
        // `Pl_dead` grows the pool by 8 on each of 61 ticks.
        pools.dedup();
        let grown = (1..=61).map(|tick| Some(tick * 8));
        assert_eq!(
            pools,
            std::iter::once(None).chain(grown).collect::<Vec<_>>()
        );
        assert_eq!(setup.work.sounds.len(), 1);
    }

    #[test]
    fn a_lethal_damage_area_leaves_the_player_dead_where_it_stands() {
        let mut setup = Setup::new(0);
        setup.player.pos = [0, 0, 0];
        let mut life = 5;
        sce_damage(
            &mut setup.work,
            &mut setup.player.pos,
            [-200, -100, 200, 200],
            0,
            10,
            &mut life,
        );
        assert_eq!(setup.work.routine, [MODE_DEAD, 0, 0, 0]);
        assert_eq!(setup.player.pos, [0, 0, 0]);
    }

    #[test]
    fn hurt_clips_follow_health() {
        let mut setup = Setup::new(50);
        setup.work.routine[2] = 0;
        setup.tick(input(true, false, false), 100);
        assert_eq!(setup.work.d_life_u, 1);
        assert_eq!(setup.work.move_no, WALK_CLIPS[1]);
        let mut setup = Setup::new(50);
        setup.work.routine[2] = 0;
        setup.tick(input(true, false, false), 20);
        assert_eq!(setup.work.d_life_u, 2);
        assert_eq!(setup.work.move_no, WALK_CLIPS[2]);
    }

    #[test]
    fn the_action_key_raises_the_shot_bit_too() {
        // `Pad_set`'s row 0 gives raw `0x80` the shot, the action and the
        // confirm, so `Gacha_ch`'s mask sees an action press.
        // The fire key is the same button, so it raises the action bit that
        // `pl_br_*` checks with.
        for input in [
            Input {
                action_pressed: true,
                ..Input::default()
            },
            Input {
                fire: true,
                ..Input::default()
            },
        ] {
            let key = key_word(&input);
            assert_eq!(
                key & (KEY_FIRE | KEY_ACTION | KEY_CONFIRM),
                KEY_FIRE | KEY_ACTION | KEY_CONFIRM
            );
            assert_ne!(key & 0x34F, 0);
        }
    }

    /// Only `pl_br_00` to `pl_br_04`, and `pl_br_09` past its fourth step,
    /// raise `fg_status`'s `0x200000`: aiming or hurt, a press checks
    /// nothing. (A held player runs [`player_held`], with no `pl_br_*`.)
    #[test]
    fn only_the_pads_branches_take_the_check_key() {
        let fire = Input {
            fire: true,
            ..Input::default()
        };
        for (routine, checks) in [
            ([MODE_MOVE, MOVE_IDLE, 1, 0], true),
            ([MODE_MOVE, MOVE_ROTATE, 1, 0], true),
            ([MODE_MOVE, MOVE_AIM, 1, 0], false),
            ([MODE_MOVE, MOVE_JUMP_DOWN, 0, 4], false),
            ([MODE_MOVE, MOVE_JUMP_DOWN, 0, 5], true),
            ([MODE_DAMAGE, 0, 0, 0], false),
        ] {
            let mut setup = Setup::new(0);
            setup.work.routine = routine;
            setup.tick(fire, 200);
            assert_eq!(setup.work.check, checks, "{routine:?}");
        }
    }

    #[test]
    fn a_walk_turns_by_pl_br_01s_rate_for_its_health() {
        for (life, rate) in [(200, 0x28), (100, 0x20), (20, 0x10)] {
            let mut setup = Setup::new(50);
            setup.work.routine[2] = 0;
            setup.player.angle = 0;
            setup.tick(input(true, false, false), life);
            assert_eq!(setup.work.routine[1], MOVE_FORWARD);
            setup.tick(input(true, true, false), life);
            assert_eq!(setup.player.angle, rate, "life {life}");
        }
    }

    /// The keys' turns add to `Cdir_y` and mask nothing, walking
    /// (`pl_br_01`) and aiming (`pl_mv05_w1_t0`): a turn to the left
    /// through 0 leaves the word just under 0x10000, and one to the right
    /// through 0x1000 goes past it.
    #[test]
    fn the_keys_turns_keep_the_facings_whole_word() {
        let left = |input: Input| Input {
            right: false,
            left: true,
            ..input
        };
        for (from, right, to) in [(0x0FF0, true, 0x1018), (0x10, false, 0xFFE8)] {
            let mut setup = Setup::new(50);
            setup.work.routine[2] = 0;
            setup.player.angle = from;
            setup.tick(input(true, false, false), 200);
            assert_eq!(setup.work.routine[1], MOVE_FORWARD);
            let turn = input(true, true, false);
            setup.tick(if right { turn } else { left(turn) }, 200);
            assert_eq!(setup.player.angle, to, "walking from {from:#x}");
        }
        for (from, right, to) in [(0x0FF0, true, 0x1010), (0x10, false, 0xFFF0)] {
            let mut setup = armed(true, false);
            setup.player.angle = from;
            let turn = Input {
                right: true,
                ..aiming(false, false)
            };
            setup.tick(if right { turn } else { left(turn) }, 200);
            assert_eq!(setup.work.routine, [MODE_MOVE, MOVE_AIM, 0, 1]);
            assert_eq!(setup.player.angle, to, "aiming from {from:#x}");
        }
    }

    #[test]
    fn raising_the_gun_looks_again_on_a_tilt_down_not_up() {
        for (down, again) in [(false, false), (true, true)] {
            let mut setup = armed(true, false);
            setup.tick(aiming(false, false), 200);
            assert_eq!(setup.work.routine, [MODE_MOVE, MOVE_AIM, 0, 1]);
            let tilt = Input {
                up: !down,
                down,
                ..aiming(false, false)
            };
            setup.tick(tilt, 200);
            assert_eq!(setup.work.aimed_again, again, "down {down}");
        }
    }

    #[test]
    fn a_run_is_slower_than_its_root_motion_and_only_turns_at_speed() {
        let mut setup = Setup::new(200);
        setup.player.angle = 0;
        setup.tick(input(true, false, true), 200);
        assert_eq!(setup.work.routine[1], MOVE_RUN);
        assert_eq!(setup.work.spd[0], 200 - RUN_SLOWDOWN);
        setup.tick(input(true, true, true), 200);
        assert_eq!(setup.player.angle, RUN_TURN[0]);
        let mut slow = Setup::new(10);
        slow.player.angle = 0;
        slow.tick(input(true, false, true), 200);
        slow.tick(input(true, true, true), 200);
        assert_eq!(slow.player.angle, 0);
    }

    /// Forward, run and aim held.
    fn aiming_run() -> Input {
        Input {
            aim: true,
            ..input(true, false, true)
        }
    }

    /// `pl_br_02`'s end: the aim button raises the weapon out of a run that
    /// goes on, turning or not, unless there is none in hand.
    #[test]
    fn the_weapon_is_raised_out_of_a_run() {
        for right in [false, true] {
            for (id, routine) in [(2, MOVE_AIM), (KNIFE, MOVE_AIM), (0, MOVE_RUN)] {
                let mut setup = armed(true, false);
                (setup.clips, setup.keyframes) = bank(0x11, 4, 200);
                setup.weapon.id = id;
                setup.player.angle = 0;
                setup.tick(input(true, right, true), 200);
                setup.tick(input(true, right, true), 200);
                assert_eq!(setup.work.routine[..2], [MODE_MOVE, MOVE_RUN]);
                assert_eq!(setup.player.angle != 0, right);
                let aim = Input {
                    right,
                    ..aiming_run()
                };
                setup.tick(aim, 200);
                assert_eq!(
                    setup.work.routine[..2],
                    [MODE_MOVE, routine],
                    "weapon {id}, turning {right}"
                );
            }
        }
    }

    /// With the action key too, the stairs and a climb come before the aim,
    /// and stairs that refuse the player (too near their side) keep the
    /// weapon down as well.
    #[test]
    fn the_stairs_and_a_climb_come_before_the_aim_out_of_a_run() {
        let press = Input {
            action_held: true,
            ..aiming_run()
        };
        for (mut setup, routine) in [
            (at_stairs([1500, 0, 700], 0xC00), MOVE_STAIRS),
            (at_stairs([1100, 0, 700], 0xC00), MOVE_RUN),
            (by_the_box([-18700, 0, -24060], 1024), MOVE_CLIMB),
        ] {
            setup.weapon = armed(true, false).weapon;
            setup.work.routine = [MODE_MOVE, MOVE_RUN, 1, 0];
            setup.tick(press, 200);
            assert_eq!(setup.work.routine[..2], [MODE_MOVE, routine]);
        }
    }

    /// The analog stick steers the run, and is the four directions once the
    /// weapon is up, from the tick that raises it.
    #[test]
    fn the_analog_stick_stops_steering_as_the_weapon_is_raised() {
        let mut setup = armed(true, false);
        setup.room.current_cut = 0;
        setup.room.cuts = vec![crate::state::Cut {
            look_at: [0, 0, -1000],
            ..Default::default()
        }];
        setup.options.analog_movement = true;
        setup.player.angle = 0;
        // To the right on the screen, which the pad's own directions say too.
        let stick = Input {
            right: true,
            analog: Some([32767, 0]),
            ..Input::default()
        };
        setup.tick(stick, 200);
        assert_eq!(setup.work.routine[1], MOVE_RUN);
        assert!(setup.player.input.up);
        setup.player.angle = 0x700;
        let aim = Input { aim: true, ..stick };
        setup.tick(aim, 200);
        assert_eq!(setup.work.routine[1], MOVE_AIM);
        let input = setup.player.input;
        assert!(input.right && !input.up && !input.run);
        assert_eq!(setup.player.angle, 0x700 + AIM_RAISE_TURN);
        // And on the tick after.
        setup.tick(aim, 200);
        assert_eq!(setup.work.routine[1], MOVE_AIM);
        assert!(!setup.player.input.up);
        assert_eq!(setup.player.angle, 0x700 + 2 * AIM_RAISE_TURN);
    }

    /// TOFU's run (`pl_mv_02`) drops kind 1's row 0x26 on part 0 on every
    /// eighth frame, on the part's `Workm` as the last tick drew it, at a
    /// point and a turn drawn from `Rnd` (four draws), after the wading
    /// splashes' draws; another player's run draws nothing for it.
    #[test]
    fn tofus_run_drops_its_own_effect_on_every_eighth_frame() {
        // Dry, and wading with both hands in the water.
        for (water, splashes) in [(0, 0), (-800, 2)] {
            for (id, drops) in [(TOFU, true), (0xC, false)] {
                let mut setup = wading(water, -900, -900);
                setup.id = id;
                let mut made = 0;
                for tick in 0..24 {
                    // A new facing each tick: the drop is on last tick's
                    // `Workm`, but turned by this one's `Cdir_y`.
                    setup.player.angle = (tick as u16 * 0x40) & 0xFFF;
                    let part = setup.with_mover(|mover| mover.drawn_part(0));
                    let before = setup.rnd;
                    setup.tick(input(true, false, true), 200);
                    assert_eq!(setup.work.routine[1], MOVE_RUN);
                    let mut effects = std::mem::take(&mut setup.work.effects);
                    let mut rnd = setup.rnd;
                    setup.work.water_draws(&mut rnd);
                    let mut replay = before;
                    let wet = if setup.work.move_cnt & 1 != 0 {
                        splashes
                    } else {
                        0
                    };
                    if !drops || setup.work.move_cnt & 7 != 7 {
                        assert!(effects.iter().all(|effect| effect.kind == 0x1A));
                        assert_eq!(effects.len(), wet, "{id:#x}, tick {tick}");
                        continue;
                    }
                    made += 1;
                    for splash in &effects[..wet] {
                        let size = u16::from(replay.draw()) * 4 + 0x60C;
                        assert_eq!(splash.size, size, "the splashes draw first");
                    }
                    let mut draw = || u16::from(replay.draw()) * 2;
                    let point = [
                        0x100u16.wrapping_sub(draw()) as i16,
                        0xFD18u16.wrapping_sub(draw()) as i16,
                        0x100u16.wrapping_sub(draw()) as i16,
                    ];
                    let dir = setup.player.angle.wrapping_add(0x900).wrapping_sub(draw()) as i16;
                    assert_eq!(replay, setup.rnd, "the move took every draw");
                    assert_eq!(rnd, setup.rnd, "and left none for the owner");
                    let part = part.expect("part 0");
                    let drop = effects.split_off(wet);
                    assert_eq!(
                        drop,
                        [EffectCall {
                            kind: 1,
                            row: 0x26,
                            size: 0x2000,
                            dir,
                            at: crate::esp2::apply_matrix(&part, point),
                            motion: None,
                            on: Some((0, part, point)),
                            turn: None,
                            generation: None,
                        }],
                        "water {water}, tick {tick}"
                    );
                }
                assert_eq!(made, if drops { 3 } else { 0 }, "{id:#x}");
            }
        }
    }

    #[test]
    fn a_stopped_player_keeps_its_frame() {
        let mut setup = Setup::new(50);
        let before = setup.work.clone();
        let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            input: input(true, false, false),
            options: Options::default(),
            id: 0,
            life: 200,
            poisoned: false,
            stopped: true,
            weapon: Weapon::default(),
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &[],
            enemies: 0,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: KEY_FORWARD | KEY_TILT_UP,
            player_angle: None,
        };
        player_move(
            &mut setup.work,
            &mut setup.player,
            &tick,
            &mut Default::default(),
        );
        // `Key_trg` comes from the pad, which goes on being read.
        assert_eq!(setup.work.key_trg, KEY_FORWARD | KEY_TILT_UP);
        setup.work.key_trg = before.key_trg;
        // `Joint_trans2` draws the held pose again, where the body is.
        assert_eq!(setup.work.parts_at, Some(setup.player.pos));
        setup.work.parts_at = before.parts_at;
        // The head is on the body where it stands, for the tick's pushes.
        assert_eq!(setup.work.neck.body, Some(setup.player.pos));
        setup.work.neck.body = before.neck.body;
        assert_eq!(
            setup.work.drawn_turn,
            Some(setup.work.body_rotation(setup.player.angle))
        );
        setup.work.drawn_turn = before.drawn_turn;
        setup.work.parts_pose = before.parts_pose.clone();
        setup.work.parts_angle = before.parts_angle;
        setup.work.parts_tilt = before.parts_tilt;
        assert_eq!(setup.work, before);
    }

    #[test]
    fn the_head_follows_the_bodys_push_and_a_slopes_height() {
        let mut work = Work::default();
        work.neck.position = Some([100, -1700, 200]);
        work.neck.body = Some([0, 0, 0]);
        // A push out in x and z, and a slope's `Sca_hit_slope` raising the
        // body 40: the head is on the moved body.
        follow_pushes(&mut work, [30, -40, -50]);
        assert_eq!(work.neck.position, Some([130, -1740, 150]));
        assert_eq!(work.neck.body, Some([30, -40, -50]));
        // A second push moves it by what the body moved since the first.
        follow_pushes(&mut work, [35, -40, -50]);
        assert_eq!(work.neck.position, Some([135, -1740, 150]));
    }

    /// A zombie's hold that kills ends in the death's slow motion, which stops
    /// two ticks in three; the zombies' boxes push the body on those too, and
    /// the head goes with it (`sweep_20a_claire_a_play_1`, tick 616).
    #[test]
    fn the_head_of_a_held_player_follows_the_pushes_of_a_stopped_tick() {
        let mut setup = Setup::new(0);
        setup.work.routine = [MODE_HELD_DIE, 1, 1, 0];
        setup.player.pos = [-15461, 0, -890];
        setup.work.neck.position = Some([-15620, -189, -1489]);
        let (places, mut rnd) = ([[0; 3]; 2], crate::zombie2::Rnd::default());
        let id = crate::zombie2::G5_ARM_ID;
        run_held_ticks(&mut setup, &mut -15, id, (places, true), &mut rnd, |_| true);
        follow_pushes(&mut setup.work, [-15464, 0, -877]);
        assert_eq!(setup.work.neck.position, Some([-15623, -189, -1476]));
    }

    /// `Joint_trans2` draws a held player where a script or an enemy of a
    /// stopped tick puts them, as it does a free one: the head is on the pose
    /// there, not left behind.
    #[test]
    fn the_head_of_a_held_player_goes_where_a_stopped_tick_puts_the_body() {
        let mut setup = Setup::new(0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; 9];
        }
        setup.skeleton = Skeleton {
            relative: vec![[0, -100, 0]; 9],
            children: (0..9u8)
                .map(|part| (part < 8).then_some(part + 1).into_iter().collect())
                .collect(),
        };
        setup.work.routine = [MODE_HELD_DIE, 1, 1, 0];
        setup.player.pos = [5000, 0, 5000];
        setup.work.neck.position = Some([100, -1700, 200]);
        setup.work.neck.moved = true;
        let (places, mut rnd) = ([[0; 3]; 2], crate::zombie2::Rnd::default());
        let id = crate::zombie2::G5_ARM_ID;
        run_held_ticks(&mut setup, &mut -15, id, (places, true), &mut rnd, |_| true);
        let head = setup.work.neck.position.unwrap();
        assert!(head[0] > 4000 && head[2] > 4000, "{head:?}");
        assert_eq!(setup.work.neck.body, Some([5000, 0, 5000]));
        assert!(!setup.work.neck.moved, "the next tick starts afresh");
    }

    /// `Joint_trans2` draws the parts after the pushes, so the `Workm` an
    /// `Esp_call` copies on the next tick is on the pushed body. In
    /// `spider_shots_302` a wall's push of 15 in x on the shot's tick put the
    /// original's flash at x -15532 where the unpushed hand gave -15517.
    #[test]
    fn the_parts_follow_the_bodys_push() {
        let mut work = Work::default();
        work.neck.body = Some([-14908, 0, -12022]);
        work.parts_at = Some([-14908, 0, -12022]);
        let hand = Matrix {
            m: [[285, -2206, -3440], [-4060, -546, 15], [-470, 3406, -2227]],
            t: [-15188, -2490, -11302],
        };
        work.parts = vec![None, Some(hand)];
        follow_pushes(&mut work, [-14923, 0, -12022]);
        assert_eq!(
            work.parts[1].map(|part| part.t),
            Some([-15203, -2490, -11302])
        );
        assert_eq!(work.parts[1].map(|part| part.m), Some(hand.m));
    }

    /// `MulKage` puts the shadow under the part 0 `Joint_trans2` has just
    /// composed, after the pushes: a player held by a wall keeps their shadow
    /// under them. The next tick's probe of its ground starts there too.
    #[test]
    fn the_shadow_follows_the_bodys_push() {
        let part0 = Matrix {
            m: rot_matrix([0; 3]),
            t: [1010, -900, 2077],
        };
        let mut work = Work {
            root: Some(part0),
            parts: vec![Some(part0)],
            parts_at: Some([1000, 0, 2077]),
            ..Work::default()
        };
        work.neck.body = Some([1000, 0, 2077]);
        // The wall takes the whole step of 77 back.
        follow_pushes(&mut work, [1000, 0, 2000]);
        assert_eq!(work.kage_pos(), Some([1010, -900, 2000]));
        work.keep_kage();
        assert_eq!(work.kage_at, [1010, -900, 2000]);
        // The stairs' own point stays where `pl_mv_07` aims it.
        work.kage_pos = Some([1, 2, 3]);
        follow_pushes(&mut work, [1100, 0, 2000]);
        assert_eq!(work.kage_pos(), Some([1, 2, 3]));
    }

    /// `Set_room` leaves the player's parts where the last room's draw put
    /// them, so the new room's first draw finds the ground there. That draw
    /// puts part 0 on the new place, with no routine run yet, and the next
    /// one finds it there, a push in between included.
    #[test]
    fn a_rooms_first_draw_finds_the_ground_where_the_last_room_left_part_0() {
        let mut setup = Setup::new(0);
        setup.skeleton = Skeleton {
            relative: vec![[0, -900, 0]],
            children: vec![Vec::new()],
        };
        for keyframe in &mut setup.keyframes {
            keyframe.offset = [0, -900, 0];
            keyframe.rotations = vec![[0; 3]];
        }
        setup.tick(Input::default(), 200);
        setup.work.keep_kage();
        let left = setup.work.kage_at;
        assert_eq!(Some(left), setup.work.kage_pos());

        setup.work = setup.work.entering_room();
        assert_eq!(setup.work.kage_at, left);
        setup.work.keep_kage();
        assert_eq!(setup.work.kage_at, left, "nothing drawn yet");

        // The load stands them on the idle pose.
        let idle = setup.keyframes[0].clone();
        setup.player.anim.set_applied_pose(Some(idle));
        setup.player.pos = [7000, -1800, 300];
        let bank = (&setup.clips[..], &setup.keyframes[..]);
        let tick = Tick {
            room: &setup.room,
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            skeleton: &setup.skeleton,
            morphs: &[],
            input: Input::default(),
            options: Options::default(),
            id: 0,
            life: 200,
            poisoned: false,
            stopped: true,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &[],
            enemies: 0,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        place_neck(&mut setup.work, &mut setup.player, &tick);
        assert!(setup.work.parts.is_empty());
        follow_pushes(&mut setup.work, [7100, -1800, 250]);
        setup.work.keep_kage();
        let part0 = setup.work.root.expect("part 0 on the pose").t;
        assert_eq!([part0[0], part0[2]], [7100, 250]);
        assert_eq!(setup.work.kage_at, part0);
    }

    /// Ada's pendant is on from the flag's next `Pl_init`; the others' part 15
    /// is their own.
    #[test]
    fn ada_wears_her_pendant_by_the_flag() {
        let mut re2 = crate::scd2::host::Re2State {
            pl_id: crate::game::pl_change2::ADA,
            ..Default::default()
        };
        wear_pendant(&mut re2);
        assert_eq!(re2.player.hidden_parts, 1 << 15);
        re2.set_flag(crate::scd2::host::SCENARIO_BANK, 0x50, 1);
        wear_pendant(&mut re2);
        assert_eq!(re2.player.hidden_parts, 0);
        re2.set_flag(crate::scd2::host::SCENARIO_BANK, 0x50, 0);
        wear_pendant(&mut re2);
        re2.pl_id = 1;
        wear_pendant(&mut re2);
        assert_eq!(re2.player.hidden_parts, 0);
    }

    /// An enemy may turn the player after their own move, before
    /// `Joint_trans2` draws them: the parts, and the blood on them, turn too.
    /// The alligator turns the player in its jaws by 0x80 a tick
    /// (`alligator_spark_40a`, tick 1222).
    #[test]
    fn the_parts_turn_with_a_body_turned_after_its_move() {
        let still = Matrix {
            m: rot_matrix([0; 3]),
            t: [0; 3],
        };
        let mut work = Work {
            parts_at: Some([0; 3]),
            parts_pose: PoseTree::chain(2),
            ..Work::default()
        };
        work.parts_pose.local[1] = Some(Matrix {
            t: [0, -900, 300],
            ..still
        });
        work.parts = work.parts_pose.compose(&[]);
        move_parts(&mut work, [100, 0, 0], 0);
        assert_eq!(work.parts[1].unwrap().t, [100, -900, 300]);
        move_parts(&mut work, [100, 0, 0], 0x400);
        assert_eq!(work.parts[1].unwrap().t, [400, -900, 0]);
        assert_eq!(work.drawn_turn, Some(rot_matrix([0, 0x400, 0])));
        // So does part 0, which the shadow is under.
        assert_eq!(work.root, work.parts[0]);
        assert_eq!(work.root.unwrap().m, rot_matrix([0, 0x400, 0]));
        // A push after that goes on from there.
        move_parts(&mut work, [150, 0, 20], 0x400);
        assert_eq!(work.parts[1].unwrap().t, [450, -900, 20]);
        // A pitch turns them with the facing as it was: `Joint_trans2` takes
        // all three words.
        work.tilt = [0x400, 0];
        move_parts(&mut work, [0; 3], 0x400);
        let turn = rot_matrix([0x400, 0x400, 0]);
        assert_eq!(work.drawn_turn, Some(turn));
        work.parts_pose.place(turn, [0; 3]);
        assert_eq!(work.parts, work.parts_pose.compose(&[]));
        assert_ne!(work.parts[1].unwrap().t, [300, -900, 0]);
    }

    /// A part that isn't drawn stays where the last draw had it as the body
    /// goes on, and so does the blood on it (`ivy_60b_shots`, tick 1743).
    #[test]
    fn a_hidden_part_stays_as_the_body_moves() {
        let mut work = Work {
            parts_at: Some([0; 3]),
            parts_pose: PoseTree::chain(3),
            ..Work::default()
        };
        work.parts_pose.place(rot_matrix([0; 3]), [0; 3]);
        work.compose_parts();
        let head = work.parts[1].unwrap();
        work.hidden_parts = 1 << 1;
        move_parts(&mut work, [100, 0, 0], 0);
        assert_eq!(work.parts[0].unwrap().t, [100, 0, 0]);
        assert_eq!(work.parts[1], Some(head));
        let under = work.parts_pose.local[2].unwrap();
        assert_eq!(work.parts[2], Some(head.comp(&under)));
        // Drawn again, it is back on the pose with no turn of the body's.
        work.hidden_parts = 0;
        move_parts(&mut work, [120, 0, 0], 0);
        assert_eq!(work.parts, work.parts_pose.compose(&[]));
        assert_eq!(work.parts[1].unwrap().t[0], head.t[0] + 120);
    }

    /// `Op_PartsSort05` composes Claire's head again after the draw, hidden or
    /// not, so the blood on it goes with the body where Leon's stays.
    #[test]
    fn a_hidden_head_with_hair_goes_with_the_body() {
        let mut work = Work {
            parts_at: Some([0; 3]),
            parts_pose: PoseTree::chain(9),
            ..Work::default()
        };
        // Part 8 is on part 0, as a player's head is.
        work.parts_pose.children = vec![Vec::new(); 9];
        work.parts_pose.children[0] = (1..9).collect();
        work.parts_pose.local[8] = Some(Matrix {
            m: rot_matrix([0; 3]),
            t: [0, -1500, 0],
        });
        work.parts_pose.place(rot_matrix([0; 3]), [0; 3]);
        work.compose_parts();
        work.hidden_parts = 1 << 8;
        let drawn = Some([0, -1500, 0]);
        work.neck.drawn_at = drawn;
        work.neck.position = Some([100, -1500, 0]);
        move_parts(&mut work, [100, 0, 0], 0);
        work.draw_neck();
        swing_player_hair(&mut work, 0, None);
        assert_eq!(work.parts[8].unwrap().t, [0, -1500, 0], "Leon's");
        assert_eq!(work.neck.position, drawn);
        swing_player_hair(&mut work, 0, Some(Hair::Ponytail));
        assert_eq!(work.parts[8].unwrap().t, [100, -1500, 0], "Claire's");
        assert_eq!(work.neck.position, Some([100, -1500, 0]));
        // The next draw leaves it there until the hair swings again.
        move_parts(&mut work, [150, 0, 0], 0);
        assert_eq!(work.parts[8].unwrap().t, [100, -1500, 0]);
    }

    /// `Op_PartsSort05` composes the head on the body's pose before the draw
    /// hangs it on G4's claw, at the place it has there: the ponytail swings
    /// by the body, and the head stays on the claw.
    #[test]
    fn a_ponytail_swings_from_the_body_while_the_head_hangs_on_a_claw() {
        let place = |t| Matrix {
            m: rot_matrix([0; 3]),
            t,
        };
        let mut work = Work {
            parts_at: Some([0; 3]),
            parts_pose: PoseTree::chain(9),
            ..Work::default()
        };
        work.parts_pose.children = vec![Vec::new(); 9];
        work.parts_pose.children[0] = (1..9).collect();
        work.parts_pose.local[8] = Some(place([0, -1500, 0]));
        work.hung = Some(crate::zombie2::Hung {
            part: NECK_JOINT as u8,
            on_slot: 0,
            on_part: 0x12,
            at: [0, 600, 300],
            in_play: true,
        });
        move_parts(&mut work, [100, 0, 0], 0);
        hang_part(&mut work, Some(place([5000, -3000, 0])));
        swing_player_hair(&mut work, 0, Some(Hair::Ponytail));
        let mut body = crate::hair2::Strands::default();
        body.swing(Some(Hair::Ponytail), Some(place([100, 600, 300])), 0);
        assert_eq!(work.hair, body);
        assert_eq!(work.parts[NECK_JOINT].unwrap().t, [5000, -2400, 300]);
    }

    /// `FUN_0049a980`: from the first frame of G3's killing clip with
    /// `0x10000` on, the player's head is off, and Claire's ponytail with it;
    /// each such frame bleeds where the head last was.
    #[test]
    fn g3_takes_the_players_head_off() {
        for (id, hidden) in [(0, 1 << 8), (1, 1 << 8 | 0xF << 15)] {
            let mut setup = Setup::new(3);
            setup.id = id;
            for frame in &mut setup.clips[6].frames[2..4] {
                frame.flags |= FRAME_BITTEN;
            }
            setup.work.routine = [MODE_HELD_DIE, 0, 0, 0];
            let mut head = [None; 9];
            head[NECK_JOINT] = Some(Matrix {
                m: rot_matrix([0; 3]),
                t: [700, -1500, 40],
            });
            setup.work.parts = head.to_vec();
            let mut life = 5;
            let mut rnd = crate::zombie2::Rnd::default();
            let mut seen = Vec::new();
            for _ in 0..6 {
                setup.work.effects.clear();
                let mut held = Held {
                    holder: [0; 3],
                    holder_angle: 0,
                    holder_aim: 0,
                    holder_id: crate::zombie2::G3_ID,
                    holder_move_cnt: 1,
                    holder_grip: None,
                    holder_slot: Some(0),
                    work0: [0; 3],
                    splayer: [0; 2],
                    draw_buffer: 0,
                    rnd: &mut rnd,
                    life: &mut life,
                    released: false,
                    die: false,
                    knocks: 0,
                };
                setup.with_mover(|mover| mover.em33_killed(&mut held));
                let calls = setup.work.effects.iter();
                let calls = calls.map(|call| (call.kind, call.row, call.size, call.dir, call.at));
                seen.push((calls.collect::<Vec<_>>(), setup.work.hidden_parts));
            }
            let bleeds = vec![(0, 1, 0x1800, 0x400, [700, -1500, 40])];
            let first = seen.iter().position(|tick| !tick.0.is_empty()).unwrap();
            assert!(first > 0);
            for (tick, (calls, parts)) in seen.into_iter().enumerate() {
                let bitten = (first..first + 2).contains(&tick);
                assert_eq!(
                    calls,
                    if bitten { bleeds.clone() } else { vec![] },
                    "{tick}"
                );
                assert_eq!(parts, if tick < first { 0 } else { hidden }, "{tick}");
            }
            assert_eq!(life, -1);
        }
    }

    /// `Em10Dm00` turns the first part by the lean on its own side
    /// (`MulMatrix(M, Rz)`) and the second by the opposite on its parent's
    /// (`MulMatrix2(Rz', M)`), which for a part turned about more than z isn't
    /// the lean added to its angle.
    #[test]
    fn the_lean_turns_the_first_two_parts_on_either_side() {
        let first = rot_matrix([0x100, 0x200, 0]);
        let second = rot_matrix([0x80, 0, 0x40]);
        let mut local = vec![
            Some(Matrix {
                m: first,
                t: [0; 3],
            }),
            Some(Matrix {
                m: second,
                t: [0, -400, 0],
            }),
            Some(Matrix {
                m: second,
                t: [0; 3],
            }),
        ];
        lean(&mut local, [0, 0, -0x40]);
        assert_eq!(
            local[0].unwrap().m,
            mul_matrix(&first, &rot_matrix([0, 0, -0x40]))
        );
        assert_eq!(
            local[1].unwrap().m,
            mul_matrix(&rot_matrix([0, 0, 0x40]), &second)
        );
        assert_eq!(local[1].unwrap().t, [0, -400, 0]);
        assert_eq!(local[2].unwrap().m, second, "only the first two parts");
        assert_ne!(local[1].unwrap().m, rot_matrix([0x80, 0, 0]));
        assert_ne!(local[0].unwrap().m, rot_matrix([0x100, 0x200, -0x40]));
    }

    /// `FUN_00457e60`'s first tick leans by `RotMatrix(0, 300, lean)`, the
    /// blood's vector left in `local_48`: the first part on its own side, and
    /// the second by its transpose (`TransposeMatrix`, `MulMatrix2`), which
    /// isn't `RotMatrix` of the opposite angles once it turns about y too.
    #[test]
    fn the_rising_lean_turns_about_y_and_takes_the_transpose_back() {
        let first = rot_matrix([0x100, 0x200, 0]);
        let second = rot_matrix([0x80, 0, 0x40]);
        let part = |m| Some(Matrix { m, t: [0; 3] });
        let mut local = vec![part(first), part(second)];
        lean(&mut local, [0, 300, -0x40]);
        let turn = rot_matrix([0, 300, -0x40]);
        let back = std::array::from_fn(|row| std::array::from_fn(|column| turn[column][row]));
        assert_eq!(local[0].unwrap().m, mul_matrix(&first, &turn));
        assert_eq!(local[1].unwrap().m, mul_matrix(&back, &second));
        assert_ne!(
            local[1].unwrap().m,
            mul_matrix(&rot_matrix([0, -300, 0x40]), &second)
        );
        let mut still = vec![part(first), part(second)];
        lean(&mut still, [0, 300, 0]);
        assert_ne!(still[0].unwrap().m, first, "a yaw alone still leans");
    }

    /// `Em10Dm00`'s lean in `street_shoot`: zombie slot 1's part 0 on tick
    /// 45, the root and posed `M` under a lean of -0x240, as arklay's draw
    /// has them. With the lean as `MulMatrix(M, Rz(l))` the blood the hit
    /// started on part 0 at (-140, -483, 0) (slot 62, three ticks old, its
    /// offset (150, -180, 42) turned by 972) is where the original's is on
    /// that tick, (18386, -2519, 2637); without it, it isn't.
    #[test]
    fn a_leaning_zombies_blood_is_where_the_originals_is() {
        let tree = |lean_by: i16| {
            let mut local = vec![Some(Matrix {
                m: [[3852, -1352, 326], [1375, 3844, -319], [-202, 408, 4070]],
                t: [0, -1998, 0],
            })];
            lean(&mut local, [0, 0, lean_by]);
            PoseTree {
                root: Matrix {
                    m: [[333, 0, 4082], [0, 4096, 0], [-4082, 0, 333]],
                    t: [18360, 0, 2416],
                },
                local,
                children: vec![vec![]],
                hung: None,
            }
        };
        let blood = |part: Matrix| {
            let at = crate::esp2::apply_matrix(&part, [-140, -483, 0]);
            let (sin, cos) = (rsin(972), rcos(972));
            let (x, y, z) = (150, -180, 42);
            [
                at[0].wrapping_add(((cos * x + sin * z) >> 12) as i16),
                at[1].wrapping_add(y as i16),
                at[2].wrapping_add(((cos * z - sin * x) >> 12) as i16),
            ]
        };
        let part = tree(-0x240).compose(&[])[0].unwrap();
        assert_eq!(
            part.m,
            [[-159, 273, 4082], [-2100, 3500, -319], [-3513, -2104, 6]]
        );
        assert_eq!(blood(part), [18386, -2519, 2637]);
        let upright = tree(0).compose(&[])[0].unwrap();
        assert_ne!(blood(upright), [18386, -2519, 2637]);
    }

    /// The draw composes a part from where the work has put it under its
    /// parent (`Em_3F`'s parts as it shuts, a morph's children), not from
    /// the skeleton's place; part 0's place is the clip's, whatever the work
    /// holds for it, and a part the model doesn't have is passed by.
    #[test]
    fn a_part_is_drawn_where_the_work_has_put_it() {
        let rest = |part: i32| crate::anim::Mat4x3 {
            r: crate::anim::rotation_matrix(0x100, 0x200, -0x80),
            t: [part, -249, 6],
        };
        let mut local: Vec<_> = (0..3).map(rest).collect();
        let work = Work {
            joint_offsets: vec![(0, [9, 9, 9]), (1, [5, 94, 6]), (7, [1, 2, 3])],
            ..Work::default()
        };
        work.pose_locals(&mut local);
        assert_eq!(local[0], rest(0), "the root's place is the clip's");
        assert_eq!(local[1].t, [5, 94, 6]);
        assert_eq!(local[1].r, rest(1).r, "its turn is the pose's");
        assert_eq!(local[2], rest(2), "a part the work hasn't moved");
    }

    /// A `J_seq2` body is drawn from its eased matrices, not from the
    /// pose's angles: its first parts' drawn `M` are those, y flipped, with
    /// the lean after; a part past them keeps the pose's.
    #[test]
    fn a_jseq2_body_is_drawn_from_its_eased_matrices() {
        let eased = [[3886, 0, 1293], [0, 4096, 0], [-1023, 0, 3073]];
        let posed = crate::anim::rotation_matrix(0x100, 0x200, -0x80);
        let mut local = vec![
            crate::anim::Mat4x3 {
                r: posed,
                t: [0; 3]
            };
            2
        ];
        let mut work = Work {
            jseq2: Some(vec![eased]),
            ..Work::default()
        };
        work.pose_locals(&mut local);
        assert_eq!(local[0].r, flip_y(eased.map(|row| row.map(i32::from))));
        assert_eq!(local[1].r, posed);
        work.lean = [0, 0, -0x40];
        let mut leaning = vec![
            crate::anim::Mat4x3 {
                r: posed,
                t: [0; 3]
            };
            2
        ];
        work.pose_locals(&mut leaning);
        let turned = mul_matrix(&eased, &rot_matrix([0, 0, -0x40]));
        assert_eq!(leaning[0].r, flip_y(turned.map(|row| row.map(i32::from))));
    }

    /// `Em_24`'s init poses through `J_seq`, so its `J_seq2` starts from
    /// each part's raw `RotMatrix`, not one `NormalMatrix_2` made unit.
    #[test]
    fn em24s_jseq2_starts_from_the_raw_rot_matrix() {
        let rotation = [0x100, 0x200, 0x80];
        let raw = rot_matrix(rotation);
        assert_ne!(raw, normal_matrix(&raw, 2), "the two differ here");
        let mut setup = Setup::new(0);
        setup.keyframes = vec![Keyframe {
            offset: [0; 3],
            vertex: [0; 3],
            rotations: vec![rotation],
        }];
        setup.clips = vec![Clip {
            frames: vec![ClipFrame {
                keyframe: 0,
                timing: 0,
                flags: 0,
            }],
        }];
        let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            input: Input::default(),
            options: Options::default(),
            id: 0x24,
            life: 200,
            poisoned: false,
            stopped: false,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &[],
            enemies: 0,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        let mut mover = Mover::new(&mut setup.work, &mut setup.player, &tick);
        mover.work.bank = Bank::Pld;
        mover.work.move_no = 0;
        mover.work.move_cnt = 0;
        mover.work.hokan = 0;
        mover.joint_move_late_reversed(0x1000, false);
        assert_eq!(mover.work.jseq2, None, "the init's step is `J_seq`'s");
        mover.start_jseq2();
        assert_eq!(mover.work.jseq2, Some(vec![raw]));
    }

    /// `FUN_0047bca0` drops `fg_status`'s `0x40` as the G adult's bite ends,
    /// so START is taken on the tick after.
    #[test]
    fn the_adults_bite_lets_go_of_the_game_on_its_last_tick() {
        for clip in [0, 1] {
            let mut setup = Setup::new(0);
            setup.work.routine = [MODE_HELD, clip, 0, 0];
            let adult = crate::zombie2::ADULT_ID;
            run_held_by(&mut setup, &mut 100, adult, |work| {
                let free = work.routine == [MODE_MOVE, 0, 0, 0];
                assert_eq!(work.holds_game, !free, "clip {clip}");
                free
            });
        }
    }

    /// `Em_28`'s death starts `J_seq2` from the matrices its last draw had:
    /// `J_seq`'s `RotMatrix` of each part's angles, and on parts 2 to 4 the
    /// third of the neck's turn its `RotMatrix` added. The fall's first step
    /// then eases those matrices (`HMatrix`), not the angles.
    #[test]
    fn the_adults_jseq2_starts_from_the_turned_matrices() {
        let rotations = vec![
            [0x10, 0x20, 0x30],
            [0x40, 0x50, 0x60],
            [0x70, 0x80, 0x90],
            [0xA0, 0xB0, 0xC0],
            [0xD0, 0xE0, 0xF0],
        ];
        let target: Vec<[i16; 3]> = rotations.iter().map(|r| r.map(|v| v + 0x100)).collect();
        let mut setup = Setup::new(0);
        setup.keyframes = [rotations.clone(), target.clone()]
            .into_iter()
            .map(|rotations| Keyframe {
                offset: [0; 3],
                vertex: [0; 3],
                rotations,
            })
            .collect();
        setup.clips = (0..2)
            .map(|keyframe| Clip {
                frames: vec![ClipFrame {
                    keyframe,
                    timing: 0,
                    flags: 0,
                }],
            })
            .collect();
        let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            input: Input::default(),
            options: Options::default(),
            id: 0x28,
            life: 200,
            poisoned: false,
            stopped: false,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &[],
            enemies: 0,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        let mut mover = Mover::new(&mut setup.work, &mut setup.player, &tick);
        mover.work.bank = Bank::Pld;
        mover.work.neck.thirds = true;
        mover.work.neck.turn = [0x90, 0];
        mover.work.move_no = 0;
        mover.work.move_cnt = 0;
        mover.work.hokan = 0;
        mover.joint_move_late_reversed(0x40, false);
        mover.start_jseq2_turned();
        let turned: Vec<_> = rotations
            .iter()
            .enumerate()
            .map(|(part, &[x, y, z])| {
                let third = if (2..=4).contains(&part) { 0x30 } else { 0 };
                rot_matrix([x, y + third, z])
            })
            .collect();
        assert_eq!(mover.work.jseq2.as_ref(), Some(&turned));
        // The death's `Hokan_flg` 0x3f and `Joint_move2`'s 0x40.
        mover.work.move_no = 1;
        mover.work.move_cnt = 0;
        mover.work.hokan = 0x3F;
        mover.joint_move_late_reversed(0x40, false);
        let eased: Vec<_> = turned
            .iter()
            .zip(&target)
            .map(|(&last, &rotation)| jseq2_matrix(last, rotation, Some(0x40 * 0x3F)))
            .collect();
        assert_eq!(mover.work.jseq2, Some(eased));
        assert_eq!(mover.work.hokan, 0x3E);
    }

    /// The draw's joint matrices are the game's seen with Y flipped, so the
    /// lean the draw composes is the `Workm`'s: the drawn part 0 and 1 under a
    /// lean are the game's flipped, as without one.
    #[test]
    fn the_drawn_lean_is_the_workms_with_y_flipped() {
        let rotations = [[0x100, 0x200, -0x80], [0x80, -0x300, 0x40]];
        for lean_by in [0, -0x240, 0x180] {
            let mut local: Vec<crate::anim::Mat4x3> = rotations
                .iter()
                .map(|[x, y, z]| crate::anim::Mat4x3 {
                    r: crate::anim::rotation_matrix(i32::from(*x), i32::from(*y), i32::from(*z)),
                    t: [0; 3],
                })
                .collect();
            let work = Work {
                lean: [0, 0, lean_by],
                ..Work::default()
            };
            work.lean_locals(&mut local);
            let mut game: Vec<Option<Matrix>> = rotations
                .iter()
                .map(|rotation| {
                    Some(Matrix {
                        m: rot_matrix(*rotation),
                        t: [0; 3],
                    })
                })
                .collect();
            lean(&mut game, [0, 0, lean_by]);
            for (drawn, game) in local.iter().zip(game) {
                let game = flip_y(game.unwrap().m.map(|row| row.map(i32::from)));
                for (a, b) in drawn.r.iter().flatten().zip(game.iter().flatten()) {
                    assert!(
                        (a - b).abs() <= 4,
                        "lean {lean_by}: {:?} against {game:?}",
                        drawn.r
                    );
                }
            }
        }
    }

    /// A part `Joint_trans2` doesn't draw (bit 0 of its `Be_flg` clear)
    /// keeps the `Workm` the last draw left it, and the parts under it are
    /// composed from that: a stomped crawler bleeds from its hidden head
    /// where the head last was.
    #[test]
    fn a_hidden_part_keeps_its_last_workm() {
        let local = |t: [i32; 3]| {
            Some(Matrix {
                m: rot_matrix([0; 3]),
                t,
            })
        };
        let tree = PoseTree {
            root: Matrix {
                m: rot_matrix([0; 3]),
                t: [1000, 0, 0],
            },
            local: vec![
                local([0, -500, 0]),
                local([0, -400, 0]),
                local([0, -100, 0]),
            ],
            children: vec![vec![1], vec![2], vec![]],
            hung: None,
        };
        let drawn = tree.compose(&[]);
        assert_eq!(drawn[2].map(|part| part.t), Some([1000, -1000, 0]));
        let old = Matrix {
            m: rot_matrix([0; 3]),
            t: [900, -800, 50],
        };
        let previous = vec![None, Some(old), None];
        let kept = tree.compose_drawn(&[], 1 << 1, &previous);
        assert_eq!(kept[0].map(|part| part.t), Some([1000, -500, 0]));
        assert_eq!(kept[1], Some(old));
        assert_eq!(kept[2].map(|part| part.t), Some([900, -900, 50]));
    }

    /// `ko_joint_trans2` scales the place of a part with `Be_flg`'s `0x800`
    /// by its parent's sizes (`Size * Pos >> 12`, a shift that floors), and
    /// the parts under it are composed from where that leaves it; a part the
    /// pose doesn't reach, or one past the tree, has nothing to scale.
    #[test]
    fn a_stretched_parts_place_is_scaled_on_its_parent() {
        let local = |t: [i32; 3]| {
            Some(Matrix {
                m: rot_matrix([0; 3]),
                t,
            })
        };
        let mut tree = PoseTree {
            root: Matrix {
                m: rot_matrix([0; 3]),
                t: [1000, 0, 0],
            },
            local: vec![
                local([0; 3]),
                local([400, -101, 30]),
                local([100, 0, 0]),
                None,
            ],
            children: vec![vec![1], vec![2], vec![3], vec![]],
            hung: None,
        };
        tree.stretch(1, [0x1100, 0x800, 0x1000]);
        tree.stretch(3, [0x800; 3]);
        tree.stretch(9, [0x800; 3]);
        let drawn = tree.compose(&[]);
        let at = |part: usize| drawn[part].map(|part| part.t);
        assert_eq!(at(0), Some([1000, 0, 0]));
        assert_eq!(at(1), Some([1000 + 425, -51, 30]));
        assert_eq!(at(2), Some([1000 + 525, -51, 30]));
        assert_eq!(at(3), None);
    }

    /// A body with no pose yet (no clip: `local` empty) draws nothing, so its
    /// parts keep the `Workm` the last draw left them.
    #[test]
    fn a_body_without_a_pose_keeps_its_last_workm() {
        let old = Matrix {
            m: rot_matrix([0; 3]),
            t: [900, -800, 50],
        };
        let previous = vec![Some(old), None, Some(old)];
        let tree = PoseTree::default();
        assert_eq!(tree.compose_drawn(&[], 0, &previous), previous);
        assert_eq!(tree.compose_drawn(&[], u32::MAX, &previous), previous);
    }

    /// `FUN_0045a880`'s `awStack_c`: the blood of a hold from the front is at
    /// (0, 200, 100) on part 8, and from behind at (-100, 100, -200).
    #[test]
    fn a_standing_holds_blood_is_on_its_sides_point() {
        for (back, point) in [(0, [0, 200, 100]), (1, [-100, 100, -200])] {
            let mut setup = Setup::new(0);
            (setup.clips, setup.keyframes) = bank(0x11, 24, 0);
            for keyframe in &mut setup.keyframes {
                keyframe.rotations = vec![[0; 3]; 9];
            }
            setup.skeleton = Skeleton {
                relative: vec![[0, -100, 0]; 9],
                children: (0..9u8)
                    .map(|part| (part < 8).then_some(part + 1).into_iter().collect())
                    .collect(),
            };
            setup.work.routine = [MODE_HELD, back, 0, 0];
            let mut life = 190;
            run_held(&mut setup, &mut life, |work| {
                work.effects.iter().any(|call| call.size == 0x17D0)
            });
            let call = setup
                .work
                .effects
                .iter()
                .find(|call| call.size == 0x17D0)
                .unwrap();
            let (part, _, on) = call.on.expect("on part 8");
            assert_eq!((part, on), (8, point), "back {back}");
        }
    }

    #[test]
    fn the_head_stays_without_a_placed_body() {
        let mut work = Work::default();
        work.neck.position = Some([100, -1700, 200]);
        follow_pushes(&mut work, [30, 0, -50]);
        assert_eq!(work.neck.position, Some([100, -1700, 200]));
        assert_eq!(work.neck.body, None);
    }

    /// A stopped tick doesn't follow what moved the body before it (a
    /// door's new position), but its pushes it does (`Die`'s slow motion).
    #[test]
    fn a_stopped_tick_follows_only_its_own_pushes() {
        let mut setup = Setup::new(50);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0; 3]; 9];
        }
        setup.skeleton = Skeleton {
            relative: vec![[0, -100, 0]; 9],
            children: (0..9u8)
                .map(|part| (part < 8).then_some(part + 1).into_iter().collect())
                .collect(),
        };
        setup.work.neck.position = Some([100, -1700, 200]);
        setup.work.neck.body = Some(setup.player.pos);
        setup.player.pos = [5000, 0, 5000];
        let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            input: Input::default(),
            options: Options::default(),
            id: 0,
            life: 200,
            poisoned: false,
            stopped: true,
            weapon: Weapon::default(),
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &[],
            enemies: 0,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        player_move(
            &mut setup.work,
            &mut setup.player,
            &tick,
            &mut Default::default(),
        );
        assert_eq!(setup.work.neck.body, Some([5000, 0, 5000]));
        follow_pushes(&mut setup.work, [5000, 0, 5000]);
        assert_eq!(setup.work.neck.position, Some([100, -1700, 200]));
        follow_pushes(&mut setup.work, [5000, 0, 4997]);
        assert_eq!(setup.work.neck.position, Some([100, -1700, 197]));
        // A `pos_set` of the tick's own scripts takes the head along.
        setup.work.neck.moved = true;
        player_move(
            &mut setup.work,
            &mut setup.player,
            &tick,
            &mut Default::default(),
        );
        let head = setup.work.neck.position.unwrap();
        assert!(head[0] > 4000 && head[2] > 4000, "{head:?}");
        assert!(!setup.work.neck.moved);
    }

    /// The one frame of each clip marked a footfall in the noise tests.
    const FOOTFALL_FRAME: usize = 3;

    /// Mark frame [`FOOTFALL_FRAME`] of every clip a footfall, and no other.
    fn one_footfall(setup: &mut Setup) {
        for clip in &mut setup.clips {
            for (index, frame) in clip.frames.iter_mut().enumerate() {
                frame.flags = if index == FOOTFALL_FRAME {
                    FRAME_FOOTSTEP
                } else {
                    0
                };
            }
        }
    }

    /// Tick once: whether the frame the routine tests is the footfall (the
    /// one `Joint_move` leaves when `after`, else the one it starts from),
    /// and the noise the tick leaves.
    fn footfall_tick(setup: &mut Setup, after: bool) -> (bool, u8) {
        let before = setup.work.now_seq & FRAME_FOOTSTEP != 0;
        setup.tick(Input::default(), 200);
        let after_move = setup.work.now_seq & FRAME_FOOTSTEP != 0;
        (if after { after_move } else { before }, setup.work.noise)
    }

    /// [`footfall_tick`] while `running` holds, for up to 200 ticks.
    fn footfall_ticks(
        setup: &mut Setup,
        after: bool,
        running: impl Fn(&Work) -> bool,
    ) -> Vec<(bool, u8)> {
        let mut seen = Vec::new();
        for _ in 0..200 {
            if !running(&setup.work) {
                break;
            }
            seen.push(footfall_tick(setup, after));
        }
        seen
    }

    /// `noise` is made on the ticks of `seen` whose frame is the footfall,
    /// and only on them; `seen` has ticks of both kinds.
    fn assert_noise_on_footfalls(seen: &[(bool, u8)], noise: u8, what: &str) {
        assert!(
            seen.iter().any(|&(footfall, _)| footfall),
            "{what}: no footfall: {seen:?}"
        );
        assert!(
            seen.iter().any(|&(footfall, _)| !footfall),
            "{what}: only footfalls: {seen:?}"
        );
        for (tick, &(footfall, made)) in seen.iter().enumerate() {
            assert_eq!(
                made & noise != 0,
                footfall,
                "{what}: tick {tick} of {seen:?}"
            );
        }
    }

    /// `pl_mv_07` tests the frame after `Joint_move`.
    #[test]
    fn a_stairs_footfall_is_a_runs_noise() {
        let mut setup = at_stairs([1500, 0, 700], 0xC00);
        one_footfall(&mut setup);
        setup.tick(action(), 200);
        assert_eq!(setup.work.routine[1], MOVE_STAIRS);
        let seen = footfall_ticks(&mut setup, true, |work| work.routine[1] == MOVE_STAIRS);
        assert_noise_on_footfalls(&seen, NOISE_RUN, "the stairs");
    }

    /// `pl_mv_08` tests the frame after `Joint_move`.
    #[test]
    fn a_climbs_footfall_is_a_runs_noise() {
        let mut setup = Setup::new(0);
        (setup.clips, setup.keyframes) = bank(10, 60, 0);
        one_footfall(&mut setup);
        setup.work.routine = [MODE_MOVE, MOVE_CLIMB, 0, 2];
        let seen = footfall_ticks(&mut setup, true, |work| work.routine[1] == MOVE_CLIMB);
        assert_noise_on_footfalls(&seen, NOISE_RUN, "the climb");
    }

    /// `Spl_sce_mv01`'s turn and `Spl_sce_mv02`'s walk make a step's noise,
    /// and `Spl_sce_mv02`'s run a run's, testing the frame before
    /// `Joint_move`.
    #[test]
    fn a_scripted_walks_footfalls_are_steps_and_a_runs_are_runs() {
        for (routine, noise) in [(4, NOISE_STEP), (5, NOISE_RUN)] {
            let mut setup = Setup::new(50);
            (setup.clips, setup.keyframes) = bank(10, 40, 10);
            one_footfall(&mut setup);
            setup.player.pos = [0, 0, 0];
            setup.player.angle = 0x800;
            plc_dest(&mut setup.work, 0, routine, 7, 4000, 0);
            let mut turn = Vec::new();
            let mut walk = Vec::new();
            for _ in 0..200 {
                if setup.work.routine[0] != MODE_SCENARIO || setup.work.routine[1] != routine {
                    break;
                }
                let phase = setup.work.routine[2];
                let seen = footfall_tick(&mut setup, false);
                if phase == 2 { &mut walk } else { &mut turn }.push(seen);
            }
            assert_noise_on_footfalls(&turn, NOISE_STEP, "the turn");
            assert!(
                walk.iter()
                    .all(|(_, made)| made & (NOISE_STEP | NOISE_RUN) & !noise == 0),
                "the walk makes only its own noise: {walk:?}"
            );
            assert_noise_on_footfalls(&walk, noise, "the walk");
        }
    }

    /// `Spl_sce_mv04`'s clip and `Spl_sce15`'s turn (`Spl_sce_mv03`) make a
    /// step's noise, testing the frame before `Joint_move`.
    #[test]
    fn a_scripted_clip_and_turn_make_a_steps_noise() {
        for routine in [0x0A, 0x15] {
            let mut setup = Setup::new(50);
            (setup.clips, setup.keyframes) = bank(10, 40, 10);
            one_footfall(&mut setup);
            setup.player.angle = 0;
            setup.work.routine = [MODE_SCENARIO, routine, 0, 0];
            setup.work.dest = [0x800, 64];
            let seen = footfall_ticks(&mut setup, false, |work| work.routine[1] == routine);
            assert_noise_on_footfalls(&seen, NOISE_STEP, &format!("{routine:#x}"));
        }
    }

    /// `Spl_sce_mv00` and `Spl_sce_mv04` add `Sce_free0` to `Cdir_y` on each
    /// tick of the clip and `Sce_free1` on the one that ends it, without
    /// masking the word: a facing a script left past 0x1000 stays there,
    /// and a turn carries it further.
    #[test]
    fn a_scripted_clip_keeps_a_facing_past_0x1000() {
        for routine in [0x00, 0x0A] {
            for (turn, end_turn) in [(0, 0), (3, 0), (0, 7), (-2, 5)] {
                let mut setup = Setup::new(50);
                (setup.clips, setup.keyframes) = bank(10, 40, 10);
                setup.player.angle = 5000;
                setup.work.routine = [MODE_SCENARIO, routine, 0, 0];
                setup.work.sce_free[0] = turn;
                setup.work.sce_free[1] = end_turn;
                let mut ticks = 0;
                while setup.work.routine[2] != 2 {
                    let before = setup.player.angle;
                    setup.tick(Input::default(), 200);
                    let by = if setup.work.routine[2] == 2 {
                        end_turn
                    } else {
                        turn
                    };
                    assert_eq!(
                        setup.player.angle,
                        before.wrapping_add(by as u16),
                        "{routine:#x} tick {ticks}"
                    );
                    ticks += 1;
                    assert!(ticks < 100, "{routine:#x}: the clip never ended");
                }
                assert!(ticks > 10, "{routine:#x}: {ticks}");
                assert!(
                    setup.player.angle > 0x1000,
                    "{routine:#x} {turn} {end_turn}"
                );
            }
        }
    }

    #[test]
    fn a_scripted_walk_faces_the_destination_then_arrives_and_raises_its_flag() {
        let mut setup = Setup::new(50);
        setup.player.pos = [0, 0, 0];
        setup.player.angle = 0x800;
        plc_dest(&mut setup.work, 0, 4, 7, 1000, 0);
        let mut raised = None;
        for _ in 0..200 {
            raised = raised.or(setup.tick(Input::default(), 200));
        }
        assert_eq!(raised, Some(7));
        assert_eq!(setup.work.routine[1], 6, "stands at the end");
        let (dx, dz) = (setup.player.pos[0] - 1000, setup.player.pos[2]);
        assert!(
            square_root0(dx * dx + dz * dz) < 100,
            "{:?}",
            setup.player.pos
        );
    }

    /// `Spl_sce08`, the scripted run backwards, writes its speed as a dword:
    /// `Spd_y` takes the negated byte's sign, -1 (219's landing walks Leon
    /// back to (1706, -22016) on it). `Spl_sce07`'s walk writes a word and
    /// leaves `Spd_y` as it was.
    #[test]
    fn a_scripted_run_backwards_sets_speed_y_to_its_sign() {
        for (routine, spd) in [(8, [-0x28, -1, 0]), (7, [-0x46, 5, 0])] {
            let mut setup = Setup::new(50);
            setup.player.pos = [0, 0, 0];
            setup.player.angle = 0;
            setup.work.spd = [0, 5, 7];
            plc_dest(&mut setup.work, 0, routine, 7, -1000, 0);
            setup.tick(Input::default(), 200);
            assert_eq!(setup.work.routine[1], routine);
            assert_eq!(setup.work.spd, spd, "routine {routine}");
        }
    }

    /// `Spl_sce_mv02` measures with `SquareRoot0`, whose root of 10000 is
    /// 99: a walk 100 short of its destination has arrived (Sherry's run in
    /// 10E stops at z -16100 on her way to -16000), and 101 short hasn't.
    #[test]
    fn a_scripted_walk_arrives_within_the_table_roots_hundred() {
        assert_eq!(square_root0(100 * 100), 99);
        assert_eq!(square_root0(101 * 101), 100);
        // A sum that wraps negative reads before the table: (46047, 46633)
        // gives -4398, whose root is 62.
        assert_eq!(
            46047i32
                .wrapping_mul(46047)
                .wrapping_add(46633i32.wrapping_mul(46633)),
            -4398
        );
        assert_eq!(square_root0(-4398), 62);
        for (short, arrives) in [(100, true), (101, false)] {
            let mut setup = Setup::new(0);
            setup.player.pos = [0, 0, 0];
            setup.work.dest = [0, short];
            let there = setup.with_mover(|mover| mover.spl_sce_mv02());
            assert_eq!(there, arrives, "{short} short");
        }
    }

    #[test]
    fn a_character_s_speeds_and_turns_come_by_its_id() {
        const KENDO: u8 = 0x48;
        assert_eq!(by_id(KENDO, &SCE_WALK_SPEED, &SPL_WALK_SPEED), 60);
        assert_eq!(by_id(KENDO, &SCE_RUN_SPEED, &SPL_RUN_SPEED), 160);
        assert_eq!(by_id(KENDO, &SCE_BACK_SPEED, &SPL_BACK_SPEED), 55);
        assert_eq!(by_id(KENDO, &SCE_BACK_RUN_SPEED, &SPL_BACK_RUN_SPEED), 40);
        assert_eq!(by_id(1, &SCE_RUN_SPEED, &SPL_RUN_SPEED), SCE_RUN_SPEED[1]);
        assert_eq!(by_id(0x20, &SCE_RUN_SPEED, &SPL_RUN_SPEED), 0);

        let mut work = Work::default();
        plc_dest(&mut work, KENDO, 9, 33, 0, 0);
        assert_eq!(work.sce_free[0], 88);
        plc_dest(&mut work, KENDO, 5, 33, 0, 0);
        assert_eq!(work.sce_free[0], 60);
        plc_dest(&mut work, KENDO, 8, 33, 0, 0);
        assert_eq!(work.sce_free[0], 40);
    }

    /// Clips of 8, 16 and 4 frames, each frame's flags its clip and index.
    fn uneven_clips() -> Vec<Clip> {
        [8u32, 16, 4]
            .iter()
            .enumerate()
            .map(|(clip, &len)| Clip {
                frames: (0..len)
                    .map(|index| ClipFrame {
                        keyframe: index as u16,
                        timing: 0,
                        flags: (clip as u32) << 20 | index << 8,
                    })
                    .collect(),
            })
            .collect()
    }

    #[test]
    fn a_frame_past_a_clips_end_is_in_the_clips_after_it() {
        let clips = uneven_clips();
        assert_eq!(frame_past_end(&clips, 0, 7), None);
        assert_eq!(frame_past_end(&clips, 0, 8), Some((1, 0)));
        assert_eq!(frame_past_end(&clips, 0, 9), Some((1, 1)));
        assert_eq!(frame_past_end(&clips, 0, 24), Some((2, 0)));
        assert_eq!(frame_past_end(&clips, 0, 28), None, "past the last clip");
        assert_eq!(frame_past_end(&clips, 2, 4), None);
    }

    #[test]
    fn a_frame_before_a_reversed_clips_start_is_in_the_clips_before_it() {
        let clips = uneven_clips();
        assert_eq!(frame_before_start(&clips, 1, 15), None, "its first frame");
        assert_eq!(frame_before_start(&clips, 1, 16), Some((0, 7)));
        assert_eq!(frame_before_start(&clips, 1, 23), Some((0, 0)));
        assert_eq!(frame_before_start(&clips, 1, 24), None, "past the first");
        assert_eq!(frame_before_start(&clips, 2, 20), Some((0, 7)));
        assert_eq!(frame_before_start(&clips, 3, 0), None, "no such clip");
        // Annette's in room 608: 90 frames from count 120, behind 40.
        let clip = |count: usize| Clip {
            frames: vec![ClipFrame::default(); count],
        };
        assert_eq!(
            frame_before_start(&[clip(40), clip(90)], 1, 120),
            Some((0, 9))
        );
    }

    /// The alligator's kill does a `Null_pos_set` while `Mot_play_init` has
    /// its clip at `0xFF`: the original reads a frame's word as the clip's
    /// count and offset, and the frame it lands on skips a held frame.
    #[test]
    fn a_clip_past_the_table_reads_the_frames_as_its_header() {
        let frame = |keyframe, timing, flags| ClipFrame {
            keyframe,
            timing,
            flags,
        };
        let clips = vec![
            Clip {
                frames: vec![frame(10, 0, 0), frame(11, 0x10, 0), frame(12, 0, 0)],
            },
            Clip {
                frames: vec![
                    frame(20, 0, FRAME_SKIPPED),
                    frame(42, 0, 0),
                    frame(22, 0, 0),
                ],
            },
        ];
        // Word 3 is clip 0's frame 1: offset 0x10 is word 4, and one frame on
        // is clip 1's held frame 0, so its frame 1.
        assert_eq!(stray_keyframe(&clips, 3, 1), Some(42));
        assert_eq!(stray_keyframe(&clips, 3, 0), Some(12));
        assert_eq!(stray_keyframe(&clips, 0xFF, 0), None, "past the bytes");
    }

    /// Room 601's `main_17` gives Sherry clip 15 of a room bank of two: the
    /// word there is a frame of clip 0, whose index is the count (13) and whose
    /// upper half the offset (0), so she plays the table's own words and the
    /// frames after it.
    #[test]
    fn a_clip_past_the_table_plays_what_lies_there() {
        let frames = |count: u16| {
            let frame = |keyframe| ClipFrame {
                keyframe,
                timing: 0,
                flags: 0,
            };
            Clip {
                frames: (0..count).map(frame).collect(),
            }
        };
        let clips = vec![frames(30), frames(40)];
        let stray = stray_clips(&clips, 15);
        assert_eq!(stray.len(), 16);
        assert!(stray[..15].iter().all(|clip| clip.frames.is_empty()));
        let played: Vec<u16> = stray[15].frames.iter().map(|f| f.keyframe).collect();
        assert_eq!(played, [30, 40, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        assert!(stray_clips(&clips, 0xFF).is_empty(), "past the bytes");
        assert!(stray_clips(&[], 3).is_empty(), "a bank with no clips");
    }

    /// `Em_25`'s death on a wall starts its 8-frame clip 1 at `Move_cnt` 9:
    /// `Joint_move` reads clip 2's frame 1, and `J_seq` ends the clip.
    #[test]
    fn joint_move_outside_a_clip_reads_its_neighbour_and_ends() {
        let mut setup = Setup::new(0);
        setup.clips = uneven_clips();
        let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            input: Input::default(),
            options: Options::default(),
            id: 0,
            life: 200,
            poisoned: false,
            stopped: false,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &[],
            enemies: 0,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        let mut mover = Mover::new(&mut setup.work, &mut setup.player, &tick);
        mover.work.bank = Bank::Pld;
        mover.work.move_no = 0;
        mover.work.move_cnt = 9;
        assert!(mover.joint_move_late_reversed(0x400, false));
        assert_eq!(mover.work.move_cnt, 0);
        assert_eq!(mover.work.now_seq, 1 << 20 | 1 << 8);
        assert_eq!(mover.player.anim.clip, 0);
        assert!(!mover.joint_move_late_reversed(0x400, false));
        assert_eq!(mover.work.move_cnt, 1);
        assert_eq!(mover.work.now_seq, 0, "then the clip from its start");
        // Backwards, clip 1 from count 18 is clip 0's frame 5, and ends too;
        // then it plays from its own last frame.
        mover.work.move_no = 1;
        mover.work.move_cnt = 18;
        assert!(mover.joint_move_late_reversed(0x400, true));
        assert_eq!(mover.work.move_cnt, 0);
        assert_eq!(mover.work.now_seq, 5 << 8);
        assert!(!mover.joint_move_late_reversed(0x400, true));
        assert_eq!(mover.work.move_cnt, 1);
        assert_eq!(mover.work.now_seq, 1 << 20 | 15 << 8);
        // Clip 3 of these three is the word after the table: one frame, from
        // offset 0, which is clip 0's own entry.
        mover.work.move_no = 3;
        mover.work.move_cnt = 0;
        assert!(mover.joint_move_late_reversed(0x400, false));
        assert_eq!(mover.work.now_seq, 12 << 16);
        assert_eq!(mover.player.anim.clip, 3);
    }

    /// `J_seq2` eases the matrices: from the identity toward a quarter turn
    /// about y with `late * Hokan` 0xC00 kept, `HMatrix` gives row 0
    /// `(3073, 0, 1023)`, which `NormalMatrix_0` makes `(3886, 0, 1293)`, and
    /// row 2 stays `(-1023, 0, 3073)`. Eased angles would give a 0x100 turn,
    /// `(3784, 0, 1567)`. With no blend left `NormalMatrix_2` keeps row 1.
    #[test]
    fn jseq2_eases_the_matrix_and_makes_rows_0_and_1_unit() {
        let identity = rot_matrix([0; 3]);
        let quarter = [0, 0x400, 0];
        assert_eq!(
            jseq2_matrix(identity, quarter, Some(0xC00)),
            [[3886, 0, 1293], [0, 4096, 0], [-1023, 0, 3073]]
        );
        assert_eq!(
            jseq2_matrix(identity, quarter, None),
            [[0, 0, 4096], [0, 4096, 0], [-4096, 0, 0]]
        );
        let skewed = [[3000, 0, 1000], [10, 20, 30], [0, 3000, 1000]];
        assert_eq!(
            normal_matrix(&skewed, 2),
            [[3885, 0, 1295], [10, 20, 30], [0, 3885, 1295]]
        );
    }

    /// A body that plays through `J_seq2` keeps its eased matrices from one
    /// step to the next, so its part's `M` is never `RotMatrix` of an angle:
    /// the second step of a 4-step blend eases from the first's matrix.
    #[test]
    fn a_jseq2_body_poses_its_parts_from_the_eased_matrices() {
        let mut setup = Setup::new(0);
        let still = Keyframe {
            offset: [0; 3],
            vertex: [0; 3],
            rotations: vec![[0; 3]],
        };
        let turned = Keyframe {
            rotations: vec![[0, 0x400, 0]],
            ..still.clone()
        };
        setup.keyframes = vec![still, turned.clone(), turned];
        setup.clips = vec![Clip {
            frames: (0..3)
                .map(|keyframe| ClipFrame {
                    keyframe,
                    timing: 0,
                    flags: 0,
                })
                .collect(),
        }];
        setup.work.jseq2 = Some(Vec::new());
        let bank = (setup.clips.as_slice(), setup.keyframes.as_slice());
        let tick = Tick {
            room: &setup.room,
            skeleton: &setup.skeleton,
            morphs: &[],
            banks: Banks {
                pld: bank,
                weapon: bank,
                room: bank,
                held: bank,
            },
            input: Input::default(),
            options: Options::default(),
            id: 0,
            life: 200,
            poisoned: false,
            stopped: false,
            weapon: setup.weapon,
            necks: [None; NECK_WORKS],
            targets: &[],
            neck_targets: &[],
            enemies: 0,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        };
        let mut mover = Mover::new(&mut setup.work, &mut setup.player, &tick);
        mover.work.bank = Bank::Pld;
        mover.work.move_no = 0;
        mover.work.move_cnt = 0;
        mover.work.hokan = 0;
        mover.joint_move_late_reversed(0x400, false);
        assert_eq!(mover.part_rotation(0, [0; 3]), rot_matrix([0; 3]));
        mover.work.hokan = 3;
        mover.joint_move_late_reversed(0x400, false);
        assert_eq!(
            mover.part_rotation(0, [0; 3]),
            [[3886, 0, 1293], [0, 4096, 0], [-1023, 0, 3073]]
        );
        mover.joint_move_late_reversed(0x400, false);
        assert_eq!(
            mover.part_rotation(0, [0; 3]),
            [[2396, 0, 3321], [0, 4096, 0], [-2559, 0, 1537]],
            "row 2 is never made unit again"
        );
        mover.work.jseq2 = None;
        assert_eq!(
            mover.part_rotation(0, [0, 0x200, 0]),
            rot_matrix([0, 0x200, 0]),
            "a `J_seq` body turns by its pose's angles"
        );
        mover.hold_part_turn(0, true);
        let own = mover.part_rotation(0, [0, 0x200, 0]);
        assert_ne!(
            own,
            rot_matrix([0, 0x200, 0]),
            "a held part keeps the turn its pose had"
        );
        let mut local = [crate::anim::Mat4x3 {
            r: [[0; 3]; 3],
            t: [0; 3],
        }];
        mover.work.pose_locals(&mut local);
        assert_eq!(
            local[0].r,
            flip_y(own.map(|row| row.map(i32::from))),
            "and is drawn with it"
        );
        mover.start_jseq2_turned();
        assert_eq!(
            mover.work.jseq2,
            Some(vec![own]),
            "`J_seq2` eases on from the held turn"
        );
        mover.work.jseq2 = None;
        mover.hold_part_turn(0, false);
        assert_eq!(
            mover.part_rotation(0, [0, 0x200, 0]),
            rot_matrix([0, 0x200, 0])
        );
    }

    #[test]
    fn a_character_the_room_places_starts_on_its_clip() {
        let mut work = Work::default();
        // The room's `sce_em_set` said 0x10A, flags 4: routine 0, clip 10.
        spl_start(&mut work, 0x10A, 4);
        assert_eq!(work.routine, [MODE_SCENARIO, 0, 0, 0]);
        assert_eq!(work.move_no, 10);
        assert_eq!(work.sce_flg, 4);
        spl_start(&mut work, 0x207, 0);
        assert_eq!(work.routine[1], 1);
        assert_eq!(work.move_no, 7);
    }

    #[test]
    fn plc_ret_hands_the_player_back() {
        let mut work = Work::default();
        plc_motion(&mut work, 2, 3, 0);
        assert_eq!(work.routine[..2], [MODE_SCENARIO, 2]);
        assert_eq!(work.move_no, 3);
        plc_ret(&mut work);
        assert_eq!(work.routine, [MODE_MOVE, MOVE_IDLE, 0, 0]);
    }

    /// Room 409's scene: `pos_set` and `plc_motion(0, 27, 65)` on one tick.
    /// The foot stays where it was drawn, so the body goes back to it.
    #[test]
    fn a_motion_that_keeps_a_foot_undoes_a_pos_set_before_it() {
        // A zombie's drawn parts are in the other list.
        for (flag, back, zombie) in [
            (1, true, false),
            (2, true, false),
            (3, true, false),
            (1, true, true),
            (0, false, false),
        ] {
            let place = |by: [i32; 2]| {
                let mut setup = Setup::new(0);
                // The two legs, parts 2 to 4 and 5 to 7, under the hips.
                setup.skeleton.relative = vec![[0, 100, 0]; 8];
                for keyframe in &mut setup.keyframes {
                    keyframe.rotations = vec![[0; 3]; 8];
                }
                setup.skeleton.children = [
                    vec![1],
                    vec![2, 5],
                    vec![3],
                    vec![4],
                    vec![],
                    vec![6],
                    vec![7],
                    vec![],
                ]
                .into();
                setup.tick(Input::default(), 200);
                setup.player.pos[0] += by[0];
                setup.player.pos[2] += by[1];
                if zombie {
                    setup.work.drawn_parts = std::mem::take(&mut setup.work.parts);
                }
                plc_motion(&mut setup.work, 0, 3, 0x40 | flag);
                setup.tick(Input::default(), 200);
                setup.player.pos
            };
            let [x, y, z] = place([0, 0]);
            let moved = place([127, 38]);
            let expected = if back {
                [x, y, z]
            } else {
                [x + 127, y, z + 38]
            };
            assert_eq!(moved, expected, "Sce_flg {flag}");
        }
    }

    /// `Foot_set_pl` keeps an aiming player's foot where the last draw left
    /// it, so an enemy's push, which comes before `Player_move`, is undone.
    #[test]
    fn an_aiming_players_foot_undoes_a_push_before_it() {
        for zombie in [false, true] {
            let mut setup = rocket(4);
            setup.tick(aiming(false, false), 200);
            let place = setup.player.pos;
            setup.player.pos[0] += 127;
            setup.player.pos[2] += 38;
            if zombie {
                setup.work.drawn_parts = std::mem::take(&mut setup.work.parts);
            }
            setup.tick(aiming(false, false), 200);
            assert_eq!(setup.work.routine, [MODE_MOVE, MOVE_AIM, 1, 1]);
            assert_eq!(setup.player.pos, place);
        }
    }

    /// A driver's warp moves the parts too, so an aiming player stays where
    /// it put them.
    #[test]
    fn an_aiming_player_stays_where_a_warp_put_them() {
        let mut setup = rocket(4);
        setup.tick(aiming(false, false), 200);
        setup.player.pos[0] += 600;
        let place = setup.player.pos;
        warp_parts(&mut setup.work, place);
        for _ in 0..3 {
            setup.tick(aiming(false, false), 200);
            assert_eq!(setup.work.routine[..2], [MODE_MOVE, MOVE_AIM]);
            assert_eq!(setup.player.pos, place);
        }
    }

    /// The falls of a dying player and of a dying partner plant the foot the
    /// same way.
    #[test]
    fn a_dying_bodys_foot_undoes_a_push_before_it() {
        let falls: [fn(&mut Mover<'_, '_>); 2] = [
            |mover| mover.pl_die(),
            |mover| {
                mover.spl_die();
            },
        ];
        for (index, fall) in falls.into_iter().enumerate() {
            let mut setup = rocket(4);
            setup.tick(aiming(false, false), 200);
            setup.work.routine = [MODE_DEAD, 0, 1, 0];
            setup.work.bank = Bank::Pld;
            setup.work.move_no = FALL_CLIP;
            setup.work.move_cnt = 0;
            setup.work.hokan = 0;
            let place = setup.player.pos;
            setup.player.pos[0] += 127;
            setup.player.pos[2] += 38;
            setup.with_mover(fall);
            assert_eq!(setup.player.pos, place, "fall {index}");
        }
    }

    /// The shove's step is how far the foot is from where the last draw left
    /// it, so what moved the body in between counts in it.
    #[test]
    fn a_shoves_step_counts_what_moved_the_body_before_it() {
        for moved in [0, 60] {
            let mut setup = rocket(4);
            for frame in setup.clips.iter_mut().flat_map(|clip| &mut clip.frames) {
                frame.flags = FRAME_FOOTSTEP_ALT;
            }
            setup.tick(aiming(false, false), 200);
            setup.work.routine = [MODE_MOVE, MOVE_PUSH, 5, 0];
            setup.work.bank = Bank::Pld;
            setup.work.move_no = PUSH_CLIP;
            setup.work.move_cnt = 0;
            setup.work.hokan = 0;
            setup.player.pos[0] += moved;
            setup.with_mover(|mover| mover.pl_mv_push());
            assert_eq!(i32::from(setup.work.spd[0]), moved);
        }
    }

    /// A room's load leaves `Pl_init`'s routines, and its first live
    /// `Player_move` comes after that tick's scripts (`Game_loop`'s order).
    /// Left alone it is `pl_mv_00`'s first tick, a step into the idle's
    /// blend; a scene that starts a motion on the player on that tick (room
    /// 703's walk in, room 607's) has the clip's first frame played by it.
    #[test]
    fn the_first_move_after_a_load_runs_what_the_scripts_set() {
        let mut setup = Setup::new(0);
        setup.work = setup.work.entering_room();
        assert_eq!(
            (setup.work.routine, setup.work.hokan),
            ([MODE_MOVE, MOVE_IDLE, 0, 0], 0)
        );
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.routine, [MODE_MOVE, MOVE_IDLE, 1, 0]);
        assert_eq!(
            (setup.work.move_no, setup.work.move_cnt, setup.work.hokan),
            (IDLE_CLIPS[0], 1, FULL_BLEND - 1)
        );

        let mut setup = Setup::new(0);
        setup.work = setup.work.entering_room();
        plc_motion(&mut setup.work, 0, 3, 0);
        setup.tick(Input::default(), 200);
        assert_eq!(setup.work.routine[..3], [MODE_SCENARIO, 0, 1]);
        assert_eq!((setup.work.move_no, setup.work.move_cnt), (3, 1));
    }

    /// Room 112's weak floor drops the player from the balcony (`nFloor` 3)
    /// under a script's motion: his floor stays the balcony's on the way
    /// down, as `Spl_Scenario` leaves it, until the script sets it (member
    /// 0x11) where he lands.
    #[test]
    fn a_script_sets_the_floor_and_its_motion_leaves_it() {
        let mut setup = Setup::new(0);
        setup.work.floor = 3;
        plc_motion(&mut setup.work, 0, 0, 0);
        setup.player.pos[1] = -1270;
        setup.tick(input(false, false, false), 30);
        assert_eq!(setup.work.floor, 3, "the fall keeps the balcony's floor");
        assert_eq!(member(&setup.work, 0x11), Some(3));
        assert!(set_member(&mut setup.work, 0x11, 0));
        assert_eq!(setup.work.floor, 0);
        plc_ret(&mut setup.work);
        setup.tick(input(false, false, false), 30);
        assert_eq!(setup.work.floor, 0);
    }

    /// `Member_set_branch`'s 0x26 writes `Parts0_pos_y`, a signed word, which
    /// scales the root's height on the pose; `Load_member_branch`'s reads it.
    #[test]
    fn member_0x26_sets_the_scale_of_the_root_s_height() {
        let anim = crate::anim::AnimPlayer::new(0);
        let mut work = Work::default();
        work.set_parts0_y(0x107B);
        assert_eq!(member(&work, 0x26), Some(0x107B));
        assert!(set_member(&mut work, 0x26, 0xF38));
        assert_eq!(member(&work, 0x26), Some(0xF38));
        assert_eq!(
            work.root_height(&anim, -1000),
            ((-1000 * 0xF38) >> 12) as i16
        );
        assert!(set_member(&mut work, 0x26, 0x1000));
        assert_eq!(work.root_height(&anim, -1000), -1000);
        assert!(set_member(&mut work, 0x26, 0x1_8000));
        assert_eq!(work.parts0_y, -0x8000);
    }

    #[test]
    fn plc_stop_toggles_and_restores_the_routine() {
        let mut work = Work::default();
        plc_motion(&mut work, 2, 3, 0);
        let running = work.routine;
        plc_stop(&mut work);
        assert_eq!(work.routine, STOPPED_ROUTINE);
        plc_stop(&mut work);
        assert_eq!(work.routine, running);
    }

    /// `pl_mv_00`: Chris (`Id` 0xB) with his idle's weapons plays clip
    /// 0x11 once he has stood past 300 ticks, then clip 0x12 from its end
    /// (`special_ex_chris`, 300 ticks after his walk); Leon never does.
    #[test]
    fn chris_plays_his_own_idle_after_standing_300_ticks() {
        let stand = |id: u8, kind: u16| {
            let mut setup = Setup::new(0);
            (setup.clips, setup.keyframes) = bank(0x13, 8, 0);
            setup.id = id;
            setup.work.kind = kind;
            setup.tick(Input::default(), 200);
            for _ in 0..300 {
                setup.tick(Input::default(), 200);
            }
            setup
        };
        let mut chris = stand(CHRIS_ID, 0x13);
        assert_eq!(
            (
                chris.work.routine[2],
                chris.work.move_no,
                chris.work.move_cnt
            ),
            (2, 0x11, 0)
        );
        assert_eq!(chris.work.hokan, FULL_BLEND);
        for _ in 0..8 {
            chris.tick(Input::default(), 200);
        }
        assert_eq!((chris.work.routine[2], chris.work.move_no), (3, 0x12));
        let leon = stand(0, 0x13);
        assert_eq!(
            (leon.work.routine[2], leon.work.move_no),
            (1, IDLE_CLIPS[0])
        );
        let other_weapon = stand(CHRIS_ID, 0x11);
        assert_eq!(other_weapon.work.routine[2], 1);
    }

    #[test]
    fn direction_matches_the_engine_axes() {
        assert_eq!(direction_ck(0, 0, 100, 0), 0);
        assert_eq!(direction_ck(0, 0, -100, 0), 0x800);
        assert_eq!(direction_ck(0, 0, 0, 100), 0xC00);
        assert_eq!(direction_ck(0, 0, 0, -100), 0x400);
    }

    #[test]
    fn goto_steps_the_short_way_and_lands_when_close() {
        assert_eq!(goto(0, 0x100, 0x30), 0x30);
        assert_eq!(goto(0x100, 0, 0x30), 0xD0);
        assert_eq!(goto(0xFF0, 0x10, 0x30), 0x10);
    }

    /// A new body's first clip blends from its parts at rest: a dog's init
    /// plays its first frame with `Hokan_flg` 0xF (room 211's two dogs, whose
    /// first blood falls from a pose still easing out of it).
    #[test]
    fn a_new_bodys_first_blend_starts_from_rest() {
        let first = |hokan: u8, jseq2: bool, restarted: bool| {
            let mut setup = Setup::new(0);
            setup.work.parts_restarted = restarted;
            for keyframe in &mut setup.keyframes {
                keyframe.rotations = vec![[0x100; 3]; NECK_JOINT + 1];
            }
            setup.skeleton.relative = vec![[0; 3]; NECK_JOINT + 1];
            setup.skeleton.relative[0] = [0, -1600, 0];
            for keyframe in &mut setup.keyframes {
                keyframe.offset = [0, -1600, 0];
            }
            setup.player.anim.set_applied_pose(None);
            setup.work.hokan = hokan;
            setup.work.jseq2 = jseq2.then(Vec::new);
            setup.with_mover(|mover| {
                mover.joint_move_late_reversed(0x100, false);
                let (clips, keyframes) = mover.tick.banks.get(mover.work.bank);
                let pose = mover.player.anim.pose_keyframe(clips, keyframes).unwrap();
                ((pose.rotations[1], pose.offset), mover.work.jseq2.take())
            })
        };
        // The root starts as far to the side as it stands high.
        assert_eq!(first(0xF, false, false).0, ([0x10; 3], [0, -1600, -1500]));
        // A dead work's, set again, starts on its own z.
        assert_eq!(first(0xF, false, true).0, ([0x10; 3], [0, -1600, 0]));
        assert_eq!(first(0, false, false).0, ([0x100; 3], [0, -1600, 0]));
        let matrix = |hokan| first(hokan, true, false).1.unwrap()[1];
        let rest = rot_matrix([0; 3]);
        assert_eq!(matrix(0xF), jseq2_matrix(rest, [0x100; 3], Some(0xF00)));
        assert_eq!(matrix(0), jseq2_matrix(rest, [0x100; 3], None));
    }

    /// A part turned on a body made in play that has played nothing: it is
    /// posed so, and the first blend starts from there.
    #[test]
    fn a_new_bodys_turned_part_blends_from_its_turn() {
        let mut setup = Setup::new(0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0x100; 3]; NECK_JOINT + 1];
            keyframe.offset = [0, -1600, 0];
        }
        setup.skeleton.relative = vec![[0; 3]; NECK_JOINT + 1];
        setup.skeleton.relative[0] = [0, -1500, 0];
        setup.player.anim.set_applied_pose(None);
        setup.work.spawned = true;
        setup.work.hokan = 0xF;
        let (rest, blended) = setup.with_mover(|mover| {
            mover.set_part_rotation(1, [0x40, 0, 0]);
            mover.set_part_rotation(1, [0x20, 0, 0]);
            let rest = mover.pose().unwrap();
            mover.joint_move_late_reversed(0x100, false);
            (rest, mover.pose().unwrap())
        });
        assert_eq!(rest.offset, [0, -1500, 0]);
        assert_eq!(rest.rotations[1], [0x20, 0, 0]);
        assert_eq!(rest.rotations[2], [0; 3]);
        assert_eq!(blended.rotations[1], [0x2E, 0x10, 0x10]);
    }

    /// `FUN_00455170` puts a zombie's parts at rest over the frame its
    /// `Joint_move` played: the next clip blends from there, and the head
    /// turns no more (room 100's opening sends four of them there).
    #[test]
    fn parts_at_rest_blend_into_the_next_clip_with_the_head_still() {
        let mut setup = Setup::new(0);
        for keyframe in &mut setup.keyframes {
            keyframe.rotations = vec![[0x100; 3]; NECK_JOINT + 1];
        }
        setup.skeleton.relative = vec![[0; 3]; NECK_JOINT + 1];
        setup.work.hokan = 0;
        setup.work.neck.turn = [0x80, 0];
        let ahead = Some([5000, 0, 5000]);
        let (rest, blended, turn) = setup.with_mover(|mover| {
            mover.joint_move_late_reversed(0x100, false);
            mover.rest_parts();
            let (clips, keyframes) = mover.tick.banks.get(mover.work.bank);
            let rest = mover.player.anim.pose_keyframe(clips, keyframes).unwrap();
            mover.rot_neck_em(ahead, Some([0; 3]));
            let turn = mover.work.neck.turn[0];
            mover.work.hokan = 0xF;
            mover.joint_move_late_reversed(0x100, false);
            let blended = mover.player.anim.pose_keyframe(clips, keyframes).unwrap();
            (rest, blended, turn)
        });
        assert!(rest.rotations.iter().all(|turn| *turn == [0; 3]));
        assert_eq!(turn, 0);
        // A sixteenth of the way to the clip's frame.
        assert_eq!(blended.rotations[1], [0x10; 3]);
        setup.work.neck.fixed = false;
        let turned = setup.with_mover(|mover| {
            mover.rot_neck_em(ahead, Some([0; 3]));
            mover.work.neck.turn[0]
        });
        assert_ne!(turned, 0);
    }

    /// `Goto00` (`0x4B23C0`) and `Goto01` take only the error to twelve
    /// bits: the step is added to or taken from the whole word, so a turn
    /// past 0 leaves `Cdir_y` negative and one past 0x1000 above it, and the
    /// next turn goes on from there (#1105).
    #[test]
    fn goto_steps_the_whole_word() {
        assert_eq!(goto(0x10, 0xE00, 0x30), 0xFFE0, "left past 0");
        assert_eq!(goto(0xFFE0, 0xE00, 0x30), 0xFFB0, "and on from there");
        assert_eq!(goto(0xFF0, 0x200, 0x30), 0x1020, "right past 0x1000");
        assert_eq!(goto(0x1020, 0x200, 0x30), 0x1050);
        // Close to the target the word is the target's, whatever it was.
        assert_eq!(goto(0x1020, 0x30, 0x30), 0x30);
        assert_eq!(goto(0xFFE0, 0xFD0, 0x30), 0xFD0);
        // Facing away takes the reversed target to twelve bits and steps
        // the whole word all the same.
        assert_eq!(goto(0x10, 0x600, -0x30), 0xFFE0);
    }
}
