//! Room object models: the embedded RDT TMD/TIM pair table, the runtime
//! object records the SCD `obj`/`eml_*` opcodes drive, and the transform the
//! renderer and the effect attach seam read.
//!
//! The RDT header holds two flat arrays of 8-byte `{TMD*, TIM*}` pairs:
//! pointer slot 2 `object_models` with its count in header byte `0x02`, and
//! slot 3 `item_models` with its count in byte `0x03`. Both TMD and TIM
//! pointers are relative to the RDT start and either half may be null. The
//! parse is tolerant the way [`crate::effects::RoomEffects::parse`] is: a
//! malformed pair is skipped with a warning and never fails the room.
//!
//! Every declared omodel slot owns one [`ObjectRecord`]. The `obj` opcode
//! builds a record (its 28-byte operand block is mapped field for field),
//! `objtbl_b_set` writes its flag byte, `ck_anim` compares its push counter,
//! `eml_rot`/`eml_pos` write its rotation and position, `model_op` accumulates
//! its colour tint, and the renderer composes its world matrix. Every declared
//! item-model slot owns one [`ItemRecord`]: `item_aot_set` builds it, the
//! item-table selectors of `objtbl_b_set`/`eml_rot`/`model_flag_set` write it,
//! and the second render pass composes its world matrix against its absolute,
//! player or omodel parent.
//!
//! This module also owns the three entity/object box tests the room-object
//! pass is built on: [`chk_entity_slide`] (resolve an actor against a record),
//! [`chk_obj_slide`] (shove a record out of another) and
//! [`chk_pl_reach_entity`] (the 470-unit reach box), plus the
//! [`check_climb_object`] scan and its mid-climb verification.

use anyhow::{Context, Result, bail};

use crate::anim::{self, Mat4x3};
use crate::budget;
use crate::model::{Texture8, Tmd};
use crate::render::Lighting;
use crate::scd::ir::Operand;
use crate::state::{RoomId, RoomState};
use crate::tim;
use crate::tmd;

/// Object flag bit `0x01`: active and drawn.
pub const OBJECT_FLAG_ACTIVE: u8 = 0x01;
/// Object flag bit `0x02`: intangible (never collides).
pub const OBJECT_FLAG_INTANGIBLE: u8 = 0x02;
/// Object flag bit `0x04`: the object's own floor probe is skipped.
pub const OBJECT_FLAG_SKIP_FLOOR_PROBE: u8 = 0x04;
/// Object flag bit `0x08`: no collision.
pub const OBJECT_FLAG_NO_COLLISION: u8 = 0x08;
/// Object flag bit `0x10`: the axis of the floor probe's last push. The
/// original runs the probe with the object as `ENTITY`, so the shape handlers'
/// `status_flags` write lands here: set for a Z push, clear for an X push.
pub const OBJECT_FLAG_PUSH_Z: u8 = 0x10;
/// Object flag bit `0x20`: not pushable.
pub const OBJECT_FLAG_NOT_PUSHABLE: u8 = 0x20;
/// Object flag bit `0x40`: climbable.
pub const OBJECT_FLAG_CLIMBABLE: u8 = 0x40;

/// One embedded `{TMD, TIM}` pair, decoded at room load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectAsset {
    /// The pair's index in the declared table; the SCD `obj` slot selects it.
    pub pair_index: usize,
    /// The parsed single-object TMD mesh.
    pub model: Tmd,
    /// The decoded 8bpp texture.
    pub texture: Texture8,
    /// The room-folder stem the pair was loaded from (`room/<id>/object/00`),
    /// which names its HD replacement (`hires/room/<id>/object/00`); `None`
    /// for a pair embedded in an RDT.
    pub hd_name: Option<String>,
    /// The cells of an RE2 water surface turned away from the camera
    /// ([`crate::water2::turn_cells`]), a bit each.
    pub turned_cells: u128,
    /// The cells of it drawn in finer pieces, or as flat quads of the screen
    /// ([`crate::water2::redraw`]).
    pub redrawn_cells: Vec<crate::water2::Redrawn>,
    /// The palettes an RE2 colour change added to the texture
    /// ([`crate::col_chg2::show`]).
    pub colour_rows: Option<crate::col_chg2::MadeRows>,
}

/// Parse a flat `{TMD*, TIM*}` pair table.
///
/// `pointer` is the RDT header slot, `count` its declared pair count. Returns
/// the successfully decoded assets (each keeping its source pair index) and
/// one warning per skipped pair. A zero pointer or count declares no assets.
pub fn parse_assets(data: &[u8], pointer: u32, count: u8) -> (Vec<ObjectAsset>, Vec<String>) {
    let mut assets = Vec::new();
    let mut warnings = Vec::new();
    if pointer == 0 || count == 0 {
        return (assets, warnings);
    }
    // Pair pointers may overlap, so the per-model caps alone do not bound the
    // total; keep a running budget across every decoded pair.
    let mut total_pixels = 0usize;
    let mut total_vertices = 0usize;
    let mut total_normals = 0usize;
    let mut total_prims = 0usize;
    let base = pointer as usize;
    for pair in 0..usize::from(count) {
        let at = base + pair * 8;
        let read = |field: usize| -> Result<u32> {
            let bytes = data
                .get(at + field * 4..at + field * 4 + 4)
                .with_context(|| {
                    format!(
                        "model pair {pair} at 0x{at:x} is out of bounds for the {}-byte RDT",
                        data.len()
                    )
                })?;
            Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
        };
        let (tmd_pointer, tim_pointer) = match (read(0), read(1)) {
            (Ok(tmd), Ok(tim)) => (tmd, tim),
            (Err(error), _) | (_, Err(error)) => {
                warnings.push(format!("model pair {pair}: {error:#}"));
                continue;
            }
        };
        // Either half may be null; a pair with no mesh is declared but
        // unbuilt, not malformed.
        if tmd_pointer == 0 || tim_pointer == 0 {
            continue;
        }
        let parsed = (|| -> Result<ObjectAsset> {
            let model_bytes = data
                .get(tmd_pointer as usize..)
                .with_context(|| format!("TMD pointer 0x{tmd_pointer:x} is out of bounds"))?;
            let magic = u32::from_le_bytes(
                model_bytes
                    .get(..4)
                    .context("TMD is truncated")?
                    .try_into()
                    .unwrap(),
            );
            if magic != 0x41 {
                bail!("bad TMD magic 0x{magic:08X}");
            }
            let model = tmd::parse(model_bytes)?;
            let texture_bytes = data
                .get(tim_pointer as usize..)
                .with_context(|| format!("TIM pointer 0x{tim_pointer:x} is out of bounds"))?;
            let texture = tim::decode_8bpp(texture_bytes)?;
            Ok(ObjectAsset {
                pair_index: pair,
                hd_name: None,
                turned_cells: 0,
                redrawn_cells: Vec::new(),
                colour_rows: None,
                model,
                texture,
            })
        })();
        match parsed {
            Ok(asset) => {
                let totals = (|| -> Result<(usize, usize, usize, usize)> {
                    let pixels = total_pixels
                        .checked_add(asset.texture.indices.len())
                        .context("object texture pixel total overflows")?;
                    let vertices = total_vertices
                        .checked_add(
                            asset
                                .model
                                .objects
                                .iter()
                                .map(|o| o.vertices.len())
                                .sum::<usize>(),
                        )
                        .context("object vertex total overflows")?;
                    let normals = total_normals
                        .checked_add(
                            asset
                                .model
                                .objects
                                .iter()
                                .map(|o| o.normals.len())
                                .sum::<usize>(),
                        )
                        .context("object normal total overflows")?;
                    let prims = total_prims
                        .checked_add(
                            asset
                                .model
                                .objects
                                .iter()
                                .map(|o| o.prims.len())
                                .sum::<usize>(),
                        )
                        .context("object primitive total overflows")?;
                    budget::check_len(pixels, budget::MAX_PIXELS, "object texture pixel total")?;
                    budget::check_len(vertices, budget::MAX_TMD_VERTICES, "object vertex total")?;
                    budget::check_len(normals, budget::MAX_TMD_VERTICES, "object normal total")?;
                    budget::check_len(prims, budget::MAX_TMD_PRIMS, "object primitive total")?;
                    Ok((pixels, vertices, normals, prims))
                })();
                match totals {
                    Ok((pixels, vertices, normals, prims)) => {
                        (total_pixels, total_vertices, total_normals, total_prims) =
                            (pixels, vertices, normals, prims);
                        assets.push(asset);
                    }
                    Err(error) => {
                        warnings.push(format!("model pair {pair}: {error:#}"));
                        break;
                    }
                }
            }
            Err(error) => warnings.push(format!("model pair {pair}: {error:#}")),
        }
    }
    (assets, warnings)
}

/// The event VM's tween sub-ISA scratch on a model record.
///
/// The original's room object and item records ARE `Entity` heads, so the
/// state-2 movement handlers (`scd_event_state2_movement`) mutate the same
/// incremental words on them as on an enemy: the position/rotation step left
/// by `tw_set_rot`/`tw_set_pos`, the packed state/ignore word `tw_rot_add`
/// folds into the roll, and the writable state block `tw_set_field`/
/// `tw_set_sel` address. The port models those bytes here so event scripts can
/// drive furniture (the room 10E cupboard doors, the rolling boulder, item
/// models) with the same opcodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TweenScratch {
    /// The `Add_speedXZ`-style step added to the position by
    /// `tw_pos_add`/`tw_pos_rot_add`, set by `tw_set_pos`.
    pub speed: [i16; 3],
    /// The rotation step added by `tw_rot_add`/`tw_pos_rot_add`, set by
    /// `tw_set_rot`: X (pitch), Z (roll).
    pub move_step: [i16; 3],
    /// The packed `+0x84` word: low byte state, high byte ignore.
    pub state_field: u16,
    /// State-block byte `+0x86` (`action_behavior`).
    pub action_behavior: u8,
    /// State-block byte `+0x87` (`action_state`).
    pub action_state: u8,
    /// State-block word `+0x88` (`health`).
    pub health: i16,
    /// State-block byte `+0x8A` (`hit_state`).
    pub hit_state: u8,
    /// The `+0xC6` word `tw_set_sel` selector 4 writes.
    pub unk_c6: u16,
    /// The `+0xC8` word `tw_set_sel` selector 5 writes.
    pub unk_c8: u16,
    /// The last `tw_set_sel` selector.
    pub selector: u16,
}

/// What `Super_set` (`0x4E59E0`) hangs an object on (the object's `+0x80`):
/// its position and rotation are then offsets on that matrix. `Om_trans`
/// draws it there every frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SuperParent {
    /// Mode 0: the identity, the world.
    #[default]
    World,
    /// Mode 0x40 without a joint (bit 7 of the joint byte clear): the
    /// player's own matrix (`0x989F14`).
    Player,
    /// Mode 0x40 with a joint: the player's joint.
    PlayerJoint(u8),
    /// Mode 0x80 | n without a joint: work `n` (0 the player, 1 the second
    /// player, 2 + n enemy slot n), its matrix (`work + 0x24`).
    Work(u8),
    /// Mode 0x80 | n with a joint: work `n`'s joint.
    WorkJoint(u8, u8),
    /// Mode 0xC0 | n: object n's world matrix.
    Object(u8),
}

impl SuperParent {
    /// Decode `Super_set`'s mode byte and joint byte, and `Obj_model_set`'s
    /// parent selector (a mode byte with no joint): both switch on
    /// `mode & 0xC0` and write the one pointer at `+0x80`.
    pub fn decode(mode: u8, joint: u8) -> Self {
        let joint_index = (joint & 0x80 != 0).then_some(joint & 0x7F);
        match mode & 0xC0 {
            0 => Self::World,
            0x40 => joint_index.map_or(Self::Player, Self::PlayerJoint),
            0x80 => {
                let work = mode & 0x3F;
                joint_index.map_or(Self::Work(work), |j| Self::WorkJoint(work, j))
            }
            _ => Self::Object(mode & 0x3F),
        }
    }

    /// The parent selector [`ObjectRecord::parent`] and [`world_matrix`]
    /// read, for the parents they compose: the world, the player's own
    /// matrix and another object. A joint and a work's matrix aren't
    /// modelled.
    fn selector(self) -> Option<u8> {
        match self {
            Self::World => Some(0xFF),
            Self::Player => Some(0xFE),
            Self::Object(n) => Some(n),
            _ => None,
        }
    }
}

/// RE2's object `Type` (record `+0x08`) that `Om_trans` draws as water
/// (`Mizu_trans`, 0x4C7DE0) rather than with `Om_disp`.
pub const WATER_OBJECT: u8 = 1;

/// A room object `Om_explosion_set` has blown up: `Free[4]`'s count of its
/// draws, and what they have done to its polygons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BlownUp {
    pub count: u8,
    pub burst: crate::zombie2::Burst,
}

impl Default for BlownUp {
    /// `Om_explosion_set` starts it on the wider row (`Free[4]`'s 0x8000).
    fn default() -> Self {
        Self {
            count: 0,
            burst: crate::zombie2::Burst {
                pushes: 0,
                wide: true,
            },
        }
    }
}

impl BlownUp {
    /// `SortGT_lno` (`0x4C51F0`): a draw pushes the polygons apart by the
    /// count's step, and counts. The count can go past the row's end, which
    /// the original reads on from; the alligator takes the only object blown
    /// up away long before (nine draws).
    pub fn draw(&mut self) {
        self.burst.pushes |= 1u32.checked_shl(self.count.into()).unwrap_or(0);
        self.count = self.count.saturating_add(1);
    }
}

/// One runtime object record. The original reuses a 0xA4-byte `Entity` head
/// for these; the port keeps a named struct with only the fields the opcodes
/// and the collision helpers address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectRecord {
    /// Flag byte (record +0): the `OBJECT_FLAG_*` bits.
    pub flag: u8,
    /// Model byte (record +1): the RDT pair slot plus the push-grunt `0x40`
    /// bit; the texture-queue `0x80` bit is dropped.
    pub model: u8,
    /// Entry flags word (record +0x7E, same value as the initial yaw).
    pub entry_flags: u16,
    /// Interaction/zone state byte (record +0x03, `has_enter_switch_zone`):
    /// the mask-4 `update_player_position` pass clears its `0x20` bit on the
    /// object record itself.
    pub zone_flags: u8,
    /// SCA parent selector (record +0x64): `0xFE` player, `0xFF` none,
    /// `< 0x80` another object, else enemy `& 0x7F`.
    pub parent: u8,
    /// Live 32-bit position (record +0x34).
    pub pos: [i32; 3],
    /// Last committed 16-bit position (record +0x6C), written by the push
    /// helpers.
    pub committed: [i16; 3],
    /// Rotation SVECTOR (record +0x72).
    pub rotation: [i16; 3],
    /// The rotation copy the push rollback reads (record +0x78).
    pub rotation_rollback: [i16; 3],
    /// Collision half-extents X/Y/Z (record +0x8A/+0x8C/+0x8E), signed like
    /// the original's shorts.
    pub half_extents: [i16; 3],
    /// The entity-side extent word (record +0x90, the second Y copy).
    pub extent_word: u16,
    /// The entity-side radius word (record +0x92), signed like the original's
    /// short.
    pub radius: i16,
    /// The two floor-probe X/Z endpoints (record +0x94..+0xA0). The original
    /// reads each endpoint as a signed short pair.
    pub probe: [[i16; 2]; 2],
    /// The push-hold counter (record +0x86), compared by `ck_anim`.
    pub push_counter: u16,
    /// Index of the bound asset in [`crate::state::RoomState::object_models`];
    /// `None` when the pair had no mesh.
    pub asset: Option<u8>,
    /// Per-channel tint multipliers accumulated by `model_op` (slice 4).
    pub tint: [i8; 3],
    /// The luminance light scale stored by `model_op` (slice 4).
    pub light_scale: i16,
    /// The TMD background-weight override armed for this build, the original's
    /// `DAT_004d2be0`. `cmd_omodel_set` writes it immediately before binding
    /// the TMD, so it applies to this record's model: the west-wing study
    /// (stage 2F and its return) room 0x0A slot 1 arms `0x30` (the water
    /// tank's surface, 81% opaque instead of the authored half blend).
    pub blend_override: Option<u8>,
    /// RE2's `Be_flg`: bit 4 draws it out of the camera's zone too.
    pub be_flg: u32,
    /// RE2's attribute from `Obj_model_set`: for `Om_trans`, bit 4 draws it
    /// unlit. Bit 1, which blends it, is a [`crate::scd2::host::CutEdit`].
    pub attr: u16,
    /// RE2's `Om_trans`: how far above its position a push box draws.
    pub draw_lift: i32,
    /// RE2's `+0x145`, from `Item_aot_set`: what an item's object does.
    pub item_flags: u8,
    /// RE2's `Atd[0]`, from `Obj_model_set`.
    pub atd2: ObjectAtd,
    /// RE2's `Id` (`+0x08`) from `Obj_model_set`: [`WATER_OBJECT`], or 2 for
    /// the boxes that fall.
    pub id: u8,
    /// RE2's `Atd[0]` `X`, `Y` and `Z`, as `Oma_set_ofs` and the pushes leave
    /// them.
    pub at: [i32; 3],
    /// RE2's `Old_x`, `Old_y` and `Old_z`: the position `Om_trans` copied
    /// when it last drew the object.
    pub old: [i16; 3],
    /// RE2's `Old_x2`, `Old_y2` and `Old_z2`: `at` as `Om_trans` copied it.
    pub old2: [i16; 3],
    /// RE2's `Push_cnt` (`+0x144`): the ticks `Om_move` has seen the player
    /// walk into the object.
    pub push_cnt: u8,
    /// RE2's `nFloor` (`+0x106`), which `Om_move` takes from the height.
    pub floor: u8,
    /// RE2's `At_sce_no` (`+0x0B`, member 9): the area `Sce_at`'s object
    /// pass last found the object in, `0xFF` once the scripts' pass after it
    /// has ended.
    pub at_sce_no: u8,
    /// RE2's `At_obj_no` (`+0x0A`, member 8).
    pub at_obj_no: u8,
    /// RE2's `Routine_0` to `Routine_3` (members 2 to 5).
    pub routine: [u8; 4],
    /// RE2's `Type` (`+0x10E`, member 7), the low byte of `Obj_model_set`'s
    /// sixth word.
    pub kind: u16,
    /// The event VM's tween scratch the movement handlers mutate.
    pub tween: TweenScratch,
    /// RE2's `+0x80`, from `Super_set`: what `pos` and `rotation` are offsets
    /// on.
    pub super_parent: SuperParent,
    /// RE2's world matrix (`+0x54`, its translation `+0x68..+0x70`): the
    /// parent's matrix composed with the object's own, which `Obj_model_set`
    /// writes and `Om_trans` writes again each frame it draws the object.
    /// The draw's, on its parent as the frame drew that; `work_m` is the
    /// scripts'.
    pub world: Mat4x3,
    /// That matrix as the original composes it, with `RotMatrix` and `CompM`:
    /// what an effect or a script's `super_on` finds there until the next
    /// draw, whatever moves the object meanwhile. `Super_reset` takes the
    /// position from it.
    pub(crate) work_m: crate::player2::Matrix,
    /// The turn its own matrix (`+0x24`) was last built at, with [`Self::world`].
    /// The matrix's translation is `Pos` itself, so a script's `pos_set` is in
    /// it at once and a `dir_set` only from the next draw.
    pub(crate) matrix_turn: [i16; 3],
    /// RE2's `Parts.Be_flg` 8, from `Om_explosion_set`: `Om_trans` draws it
    /// flying apart.
    pub(crate) blown_up: Option<BlownUp>,
    /// RE2's `Sca_old_x` and `Sca_old_z` (`+0x118`): `Atd X` and `Z` as the
    /// end of the last `Om_move` left them, which `Sca_hit_box` pushes from.
    pub sca_old: [i16; 2],
}

impl Default for ObjectRecord {
    /// An unbuilt slot: inactive and unattached. `parent` defaults to `0xFF`
    /// (no SCA parent) rather than a raw zero, which would name object slot 0.
    fn default() -> Self {
        Self {
            flag: 0,
            model: 0,
            entry_flags: 0,
            zone_flags: 0,
            parent: 0xFF,
            pos: [0; 3],
            committed: [0; 3],
            rotation: [0; 3],
            rotation_rollback: [0; 3],
            half_extents: [0; 3],
            extent_word: 0,
            radius: 0,
            probe: [[0; 2]; 2],
            push_counter: 0,
            asset: None,
            tint: [0; 3],
            light_scale: 0,
            blend_override: None,
            be_flg: 0,
            attr: 0,
            draw_lift: 0,
            item_flags: 0,
            atd2: ObjectAtd::default(),
            id: 0,
            at: [0; 3],
            old: [0; 3],
            old2: [0; 3],
            push_cnt: 0,
            floor: 0,
            at_sce_no: 0,
            at_obj_no: 0,
            routine: [0; 4],
            kind: 0,
            tween: TweenScratch::default(),
            super_parent: SuperParent::World,
            world: Mat4x3::default(),
            work_m: Default::default(),
            matrix_turn: [0; 3],
            blown_up: None,
            sca_old: [0; 2],
        }
    }
}

/// RE2's `Atd[0]` from `Obj_model_set`: the box `Oma_ck_oba` holds the player
/// out of, about the object's position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ObjectAtd {
    /// `Ofs_x`, `Ofs_y` and `Ofs_z`.
    pub ofs: [i16; 3],
    pub at_w: u16,
    pub at_h: u16,
    pub at_d: u16,
}

/// A character's side of `Oma_ck_oba`: the player's, the partner's or an
/// enemy's `Atd[0]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharBox {
    /// `Be_flg`: with `0x40` nothing holds it.
    pub be_flg: u32,
    /// `Pos_x`, `Pos_y` and `Pos_z`.
    pub pos: [i32; 3],
    /// `X`, `Y` and `Z`.
    pub at: [i32; 3],
    /// `Old_x2`, `Old_y2` and `Old_z2`: where `at` was at the end of the last
    /// frame.
    pub old2: [i16; 3],
    pub ofs_y: i16,
    pub at_w: u16,
    pub at_h: u16,
}

impl CharBox {
    /// A box `ofs_y` above `pos`, which stood at `old` last frame.
    pub fn standing(pos: [i32; 3], old: [i32; 3], ofs_y: i16, at_w: u16, at_h: u16) -> Self {
        let lift = i32::from(ofs_y);
        Self {
            be_flg: 0,
            pos,
            at: [pos[0], pos[1] + lift, pos[2]],
            old2: [old[0] as i16, (old[1] + lift) as i16, old[2] as i16],
            ofs_y,
            at_w,
            at_h,
        }
    }
}

/// What `Oma_ck_oba`'s third argument asks of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Oma {
    /// Mode 0: move the character out of the object.
    Hold,
    /// Mode 1: move the object out of the character.
    Push,
    /// Mode 2: only whether they touch.
    Touch,
}

/// Whether `delta` is outside `-reach..=reach`, as the original's unsigned
/// compare tests it.
fn outside(delta: i32, reach: i32) -> bool {
    (reach.wrapping_mul(2) as u32) < delta.wrapping_add(reach) as u32
}

/// `Oma_ck_oba`: a character against an RE2 object. Returns whether they
/// touch. [`Oma::Hold`] and [`Oma::Push`] then part them, by height when the
/// boxes were apart in height last frame, else along the axis the character
/// came in on, else along the shallower one.
///
/// The height test is strict: a character standing at the object's own
/// height, with the box only as tall as the character (`At_h` 0), is clear of
/// it.
pub fn oma_ck_oba(chr: &mut CharBox, obj: &mut ObjectRecord, mode: Oma) -> bool {
    if chr.be_flg & 0x40 != 0 || obj.be_flg & 2 != 0 {
        return false;
    }
    let (w, d) = obj.half_size();
    let dx = obj.at[0].wrapping_sub(chr.at[0]);
    let dz = obj.at[2].wrapping_sub(chr.at[2]);
    let reach_x = i32::from(w) + i32::from(chr.at_w);
    let reach_z = i32::from(chr.at_w) + i32::from(d);
    if outside(dx, reach_x) || outside(dz, reach_z) {
        return false;
    }
    let dy = obj.at[1].wrapping_sub(chr.at[1]);
    let height = i32::from(chr.at_h) + i32::from(obj.atd2.at_h);
    let within = |delta: i32| (delta.wrapping_add(height) as u32) < (height * 2) as u32;
    if !within(dy) {
        return false;
    }
    if mode == Oma::Touch {
        return true;
    }
    if !within(i32::from(obj.old2[1]) - i32::from(chr.old2[1])) {
        if mode == Oma::Push {
            let edge = if dy < 0 { -height } else { height };
            let y = chr.at[1] - i32::from(obj.atd2.ofs[1]) + edge;
            obj.pos[1] = y;
            obj.at[1] = y + i32::from(obj.atd2.ofs[1]);
        } else {
            let edge = if dy < 0 { height + 1 } else { -height };
            let y = obj.at[1] - i32::from(chr.ofs_y) + edge;
            chr.pos[1] = y;
            chr.at[1] = y + i32::from(chr.ofs_y);
        }
        return true;
    }
    // Out on the axis the character came in on: `X - Old_x2` says which way
    // it moved.
    for (axis, reach) in [(0, reach_x), (2, reach_z)] {
        let old = i32::from(chr.old2[axis]);
        if !outside(obj.at[axis].wrapping_sub(old), reach) {
            continue;
        }
        let reach = reach + 1;
        let moving_up = chr.at[axis] - old >= 0;
        if mode == Oma::Push {
            let edge = if moving_up { reach } else { -reach };
            let delta = chr.at[axis] - obj.at[axis] + edge;
            obj.at[axis] += delta;
            obj.pos[axis] += delta;
        } else {
            let edge = if moving_up { -reach } else { reach };
            let delta = obj.at[axis] - chr.at[axis] + edge;
            chr.at[axis] += delta;
            chr.pos[axis] += delta;
        }
        return true;
    }
    // Else the shallower axis, by the side the character is on.
    let (axis, reach, delta) =
        if reach_x.wrapping_mul(dz).wrapping_abs() < reach_z.wrapping_mul(dx).wrapping_abs() {
            (0, reach_x + 1, dx)
        } else {
            (2, reach_z + 1, dz)
        };
    if mode == Oma::Push {
        let edge = if delta < 0 { -reach } else { reach };
        let moved = chr.at[axis] - obj.at[axis] + edge;
        obj.at[axis] += moved;
        obj.pos[axis] += moved;
    } else {
        let edge = if delta >= 0 { -reach } else { reach };
        let moved = obj.at[axis] - chr.at[axis] + edge;
        chr.at[axis] += moved;
        chr.pos[axis] += moved;
    }
    true
}

/// `Oma_ck_om`: the pushed object `obj` against another, `other`. Returns
/// whether they touch, and moves `obj` out of `other`: up or down when they
/// were apart in height last frame (`Pos_y` only), else along the shallower
/// axis (`Pos` and `Atd`).
pub fn oma_ck_om(other: &ObjectRecord, obj: &mut ObjectRecord) -> bool {
    if (obj.be_flg | other.be_flg) & 0x40 != 0 || obj.be_flg & other.be_flg & 0x20_0000 != 0 {
        return false;
    }
    let (w1, d1) = other.half_size();
    let (w2, d2) = obj.half_size();
    let dx = obj.at[0].wrapping_sub(other.at[0]);
    let dz = obj.at[2].wrapping_sub(other.at[2]);
    let reach_x = i32::from(w1) + i32::from(w2);
    let reach_z = i32::from(d1) + i32::from(d2);
    if outside(dx, reach_x) || outside(dz, reach_z) {
        return false;
    }
    let dy = obj.at[1].wrapping_sub(other.at[1]);
    let height = i32::from(other.atd2.at_h) + i32::from(obj.atd2.at_h);
    if outside(dy, height) {
        return false;
    }
    let other_ofs = i32::from(other.atd2.ofs[1]);
    let obj_ofs = i32::from(obj.atd2.ofs[1]);
    let old_dy = i32::from(obj.old[1]) - i32::from(other.old[1]) - other_ofs + obj_ofs;
    if outside(old_dy, height) {
        let edge = if dy < 0 { -1 - height } else { height + 1 };
        obj.pos[1] = other.pos[1] - obj_ofs + other_ofs + edge;
        return true;
    }
    let (axis, reach, delta) =
        if reach_x.wrapping_mul(dz).wrapping_abs() < reach_z.wrapping_mul(dx).wrapping_abs() {
            (0, reach_x, dx)
        } else {
            (2, reach_z, dz)
        };
    let edge = if delta < 0 { -1 - reach } else { reach + 1 };
    let before = obj.pos[axis];
    obj.pos[axis] = other.pos[axis] + edge;
    obj.at[axis] += obj.pos[axis] - before;
    true
}

/// `Oma_ck_front`: whether a player at `pos`, heading `angle`, faces the
/// object squarely enough to push it. `at_w` is the player's `At_w`, `w` its
/// `Atd[0].W`.
pub fn oma_ck_front(pos: [i32; 3], angle: u16, at_w: u16, w: u16, obj: &ObjectRecord) -> bool {
    let reach = (u32::from(at_w) * 0x78 / 100 + 0x80) as u16 as i16;
    let (ahead_x, ahead_z) = crate::player2::rotate(angle, i32::from(reach), 0);
    let dx = obj.pos[0].wrapping_sub(pos[0]);
    let dz = obj.pos[2].wrapping_sub(pos[2]);
    let (obj_w, obj_d) = obj.half_size();
    let mut across_x = i32::from(obj_w) - 0x80;
    let mut across_z = i32::from(obj_d) - 0x80;
    if outside(dx, across_x) && outside(dz, across_z) {
        return false;
    }
    let (point_x, point_z) = if dz.wrapping_abs() < dx.wrapping_abs() {
        across_z += i32::from(w);
        (
            i32::from((ahead_x as i16).wrapping_add(pos[0] as i16)) - obj.at[0],
            pos[2] - obj.at[2],
        )
    } else {
        across_x += i32::from(w);
        (
            pos[0] - obj.at[0],
            i32::from((ahead_z as i16).wrapping_add(pos[2] as i16)) - obj.at[2],
        )
    };
    !outside(point_x, across_x) && !outside(point_z, across_z)
}

/// `Sca_ck_hit_om`'s bit for a wall.
pub const SCA_HIT_WALL: u16 = 1;
/// `Sca_ck_hit_om`'s bit for a hole (a record of shape 10).
pub const SCA_HIT_HOLE: u16 = 4;

/// `Sca_ck_hit_om` with no push: the room's records the object's box
/// touches, among those with `0x4000` in their id and none of `exclude`, on
/// the object's floor, in the cell of the box's centre. A box that reaches a
/// record's low edge touches it, one that reaches its high edge doesn't.
pub fn sca_ck_hit_om(obj: &ObjectRecord, sca: &crate::state::Sca, exclude: u16) -> u16 {
    sca_ck_hit_om_push(&mut obj.clone(), sca, exclude)
}

/// `Be_flg`'s bits of an object a character can climb onto and stand on: in
/// play (`0x01`) and climbable (`0x100`).
pub const BE_CLIMBABLE: u32 = 0x101;
/// `Be_flg`: nothing touches the object.
const BE_GHOST: u32 = 2;
/// `Be_flg` of a character: nothing holds or pulls it.
const BE_UNHELD: u32 = 0x40;

/// `Omd_in_check` (`0x4CEEF0`): whether `point` is over the object's box
/// grown by `radius` (its edges in), and with `height`, also inside it in
/// height: below its top and at or above its bottom.
pub fn omd_in_check(point: [i32; 3], obj: &ObjectRecord, radius: i32, height: bool) -> bool {
    let (w, d) = obj.half_size();
    if outside(point[0].wrapping_sub(obj.at[0]), i32::from(w) + radius)
        || outside(point[2].wrapping_sub(obj.at[2]), i32::from(d) + radius)
    {
        return false;
    }
    if height {
        let at_h = i32::from(obj.atd2.at_h);
        let below = at_h - 1;
        if below < 0 || outside_from(point[1].wrapping_sub(obj.at[1]), below, at_h) {
            return false;
        }
    }
    true
}

/// `(reach_low + reach_high) as u32 < (delta + reach_low) as u32`: whether
/// `delta` is outside `-reach_low..=reach_high`.
fn outside_from(delta: i32, reach_low: i32, reach_high: i32) -> bool {
    (reach_high.wrapping_add(reach_low) as u32) < delta.wrapping_add(reach_low) as u32
}

/// The top of an object's box: `Atd.Y - At_h`.
pub fn object_top(obj: &ObjectRecord) -> i32 {
    obj.at[1] - i32::from(obj.atd2.at_h)
}

/// `Sca_ck_hit` (`0x4E2AE0`) with its object pass, the callers that pass
/// `param_4` 0: before the room's records, each object in play (`Be_flg`
/// `0x01`) whose box, grown by `radius`, holds the point in x and z. One
/// whose top is at or below the point gives its top as a ground; one the
/// point is inside of in height gives `y - 1`, and is a ceiling (`blocked`,
/// `DWORD_00695E74`). An object whose bottom is above the point is ignored.
/// The objects' boxes are taken anew from their positions (`Oma_set_ofs`).
pub fn sca_ck_hit(
    sca: Option<&crate::state::Sca>,
    objects: &[ObjectRecord],
    pos: [i32; 3],
    radius: i32,
    mask: u16,
) -> crate::sca::Ground {
    ck_hit(sca, objects, pos, None, radius, mask)
}

/// [`sca_ck_hit`] at object `own`'s own box (`&Atd`, as `Om_move_box`
/// passes it). The object pass's `Oma_set_ofs` on `own` rewrites the point
/// itself, so the objects before it in the table, the `y > 0` test, the
/// area and the records' grown boxes see its box as it was (`at`), and the
/// objects from it on, the shapes and the heights see it on its position.
pub fn sca_ck_hit_own(
    sca: Option<&crate::state::Sca>,
    objects: &[ObjectRecord],
    own: usize,
    radius: i32,
    mask: u16,
) -> crate::sca::Ground {
    ck_hit(sca, objects, objects[own].at, Some(own), radius, mask)
}

fn ck_hit(
    sca: Option<&crate::state::Sca>,
    objects: &[ObjectRecord],
    entry: [i32; 3],
    own: Option<usize>,
    radius: i32,
    mask: u16,
) -> crate::sca::Ground {
    let mut pos = entry;
    let mut ground = crate::sca::Ground {
        blocked: entry[1] > 0,
        ..crate::sca::Ground::default()
    };
    for (index, obj) in objects.iter().enumerate() {
        if obj.be_flg & 1 == 0 {
            continue;
        }
        let mut obj = *obj;
        obj.set_ofs();
        if own == Some(index) {
            pos = obj.at;
        }
        if !omd_in_check(pos, &obj, radius, false) {
            continue;
        }
        let top = object_top(&obj);
        let mut height = top;
        if top < pos[1] {
            if obj.at[1] + i32::from(obj.atd2.at_h) < pos[1] {
                continue;
            }
            ground.blocked = true;
            ground.ceiling = ground.ceiling.min(top);
            height = pos[1] - 1;
        }
        ground.height = ground.height.min(height);
    }
    let Some(sca) = sca else {
        return ground;
    };
    let mut rooms = crate::sca::ground_at_from(sca, entry, pos, radius, mask);
    rooms.blocked |= ground.blocked;
    rooms.ceiling = rooms.ceiling.min(ground.ceiling);
    rooms.height = rooms.height.min(ground.height);
    rooms
}

/// `Oma_front_ck` (`0x4CE3E0`): whether a character at `pos`, heading
/// `angle`, faces the object squarely enough to climb onto it. It is
/// [`oma_ck_front`]'s test with a longer arm, `At_w * 135 / 100 + 128`, and
/// with the other axis not widened by the character's width.
pub fn oma_front_ck(pos: [i32; 3], angle: u16, at_w: u16, obj: &ObjectRecord) -> bool {
    let arm = (u32::from(at_w) * 135 / 100 + 0x80) as u16 as i16;
    let (ahead_x, ahead_z) = crate::player2::rotate(angle, i32::from(arm), 0);
    let dx = obj.pos[0].wrapping_sub(pos[0]);
    let dz = obj.pos[2].wrapping_sub(pos[2]);
    let (obj_w, obj_d) = obj.half_size();
    let across_x = i32::from(obj_w) - 0x80;
    let across_z = i32::from(obj_d) - 0x80;
    if outside(dx, across_x) && outside(dz, across_z) {
        return false;
    }
    let (point_x, point_z) = if dz.wrapping_abs() < dx.wrapping_abs() {
        (
            i32::from((ahead_x as i16).wrapping_add(pos[0] as i16)) - obj.at[0],
            pos[2] - obj.at[2],
        )
    } else {
        (
            pos[0] - obj.at[0],
            i32::from((ahead_z as i16).wrapping_add(pos[2] as i16)) - obj.at[2],
        )
    };
    !outside(point_x, across_x) && !outside(point_z, across_z)
}

/// `Oma_on_check` (`0x4CE510`): the first object a character at `pos`,
/// heading `angle`, on floor `floor`, can climb onto: [`BE_CLIMBABLE`], on
/// the same floor, not the one it already stands on, and faced
/// ([`oma_front_ck`]).
pub fn oma_on_check(
    objects: &[ObjectRecord],
    floor: u8,
    on_object: Option<u8>,
    pos: [i32; 3],
    angle: u16,
    at_w: u16,
) -> Option<u8> {
    objects
        .iter()
        .enumerate()
        .find(|&(index, obj)| {
            obj.be_flg & BE_CLIMBABLE == BE_CLIMBABLE
                && obj.floor == floor
                && on_object != Some(index as u8)
                && oma_front_ck(pos, angle, at_w, obj)
        })
        .map(|(index, _)| index as u8)
}

/// `Oma_get_on_om` (`0x4CED30`): the first object the character stands on,
/// else `current`. It stands on a [`BE_CLIMBABLE`] object, not a ghost,
/// whose top is the character's height, when its box's centre is within the
/// object's half-sizes less half its width (the edges in).
pub fn oma_get_on_om(objects: &[ObjectRecord], chr: &CharBox, current: Option<u8>) -> Option<u8> {
    let half = i32::from(chr.at_w >> 1);
    objects
        .iter()
        .enumerate()
        .find(|&(_, obj)| {
            let (w, d) = obj.half_size();
            obj.be_flg & BE_CLIMBABLE == BE_CLIMBABLE
                && obj.be_flg & BE_GHOST == 0
                && chr.pos[1] == object_top(obj)
                && !outside(obj.at[2].wrapping_sub(chr.at[2]), i32::from(d) - half)
                && !outside(obj.at[0].wrapping_sub(chr.at[0]), i32::from(w) - half)
        })
        .map_or(current, |(index, _)| Some(index as u8))
}

/// `(delta + reach) as u32 < (reach * 2) as u32`: `delta` in
/// `-reach..reach`, the high edge out.
fn inside_low(delta: i32, reach: i32) -> bool {
    (delta.wrapping_add(reach) as u32) < (reach.wrapping_mul(2) as u32)
}

/// `Oma_pull_hosei_x` (`0x4CEC90`): the character's `Pos_x` put `reach` to
/// the side of `edge_x` (an object's `Atd X`) it stands on by `toward`'s sign,
/// its box moved with it, and `pOn_om` taken again.
fn oma_pull_hosei_x(
    objects: &[ObjectRecord],
    chr: &mut CharBox,
    edge_x: i32,
    toward: i32,
    reach: i32,
    current: Option<u8>,
) -> Option<u8> {
    let reach = if toward >= 0 { -reach } else { reach };
    let moved = reach + edge_x - chr.pos[0];
    chr.pos[0] += moved;
    chr.at[0] += moved;
    oma_get_on_om(objects, chr, current)
}

/// `Oma_pull_hosei_z` (`0x4CECE0`), [`oma_pull_hosei_x`] along z.
fn oma_pull_hosei_z(
    objects: &[ObjectRecord],
    chr: &mut CharBox,
    edge_z: i32,
    toward: i32,
    reach: i32,
    current: Option<u8>,
) -> Option<u8> {
    let reach = if toward >= 0 { -reach } else { reach };
    let moved = reach + edge_z - chr.pos[2];
    chr.pos[2] += moved;
    chr.at[2] += moved;
    oma_get_on_om(objects, chr, current)
}

/// `Oma_pull` (`0x4CE580`) on the object `index` the character stands on:
/// `pOn_om` taken again ([`oma_get_on_om`]) and, while that is still the
/// object, a character whose box is past an edge of the object's top (its
/// half-sizes less half the character's width) handed over to another
/// climbable object of the same height next to that edge
/// (`Oma_pull_hosei_x`/`_z`), or, if it was inside on that axis last frame
/// (`old2`), put back on the edge. Returns `pOn_om`.
///
/// The character's box sits on its position (`Ofs_x` and `Ofs_z` 0), and
/// its depth is its width, as the player's is.
pub fn oma_pull(
    objects: &[ObjectRecord],
    chr: &mut CharBox,
    index: usize,
    current: Option<u8>,
) -> Option<u8> {
    let obj = objects[index];
    if chr.be_flg & BE_UNHELD != 0 || obj.be_flg & BE_GHOST != 0 {
        return current;
    }
    let on = oma_get_on_om(objects, chr, current);
    if on != Some(index as u8) {
        return on;
    }
    let chr_half = i32::from(chr.at_w >> 1);
    let (obj_w, obj_d) = obj.half_size();
    let (obj_w, obj_d) = (i32::from(obj_w), i32::from(obj_d));
    let chr_w = i32::from(chr.at_w);
    let (reach_x, reach_z) = (obj_w - chr_half, obj_d - chr_half);
    let [obj_x, _, obj_z] = obj.at;
    let to_x = obj_x.wrapping_sub(chr.at[0]);
    let to_z = obj_z.wrapping_sub(chr.at[2]);
    let (old_x, old_z) = (i32::from(chr.old2[0]), i32::from(chr.old2[2]));
    let out_x = outside(to_x, reach_x);
    let mut now = u8::from(outside(to_z, reach_z)) << 1 | u8::from(out_x);
    let was =
        u8::from(outside(obj_z - old_z, reach_z)) << 1 | u8::from(outside(obj_x - old_x, reach_x));
    let top = object_top(&obj);
    let next_to = |other: usize, next: &ObjectRecord| {
        other != index
            && next.be_flg & BE_CLIMBABLE == BE_CLIMBABLE
            && next.be_flg & BE_GHOST == 0
            && object_top(next) == top
    };
    if out_x {
        for (other, next) in objects.iter().enumerate() {
            if !next_to(other, next) {
                continue;
            }
            let (next_w, next_d) = next.half_size();
            let (next_w, next_d) = (i32::from(next_w), i32::from(next_d));
            let [next_x, _, next_z] = next.at;
            let along = obj_d - chr_w + next_d;
            let next_to_chr = next_z - chr.at[2];
            if !inside_low(next_z - obj_z, along) || outside(next_to_chr, next_d) {
                continue;
            }
            if outside(next_x - obj_x, next_w + 200 + obj_w) || (obj_x - next_x) ^ to_x <= 0 {
                continue;
            }
            let reach_obj = obj_d - chr_half;
            let reach_next = next_d - chr_half;
            let on_obj = inside_low(obj_z - chr.at[2], reach_obj);
            let both = u8::from(on_obj) | u8::from(inside_low(next_to_chr, reach_next)) << 1;
            if both == 3 {
                if outside(next_z - old_z, reach_next) || outside(obj_z - old_z, reach_obj) {
                    return oma_pull_hosei_x(objects, chr, obj_x, to_x, reach_x, on);
                }
                return on;
            }
            if was == 0 && on_obj {
                return oma_pull_hosei_x(objects, chr, obj_x, to_x, reach_x, on);
            }
            now = 2;
            if both == 1 {
                return oma_pull_hosei_z(objects, chr, next_z, next_to_chr, reach_z, on);
            }
            if inside_low(obj_z - old_z, reach_obj) && inside_low(next_z - old_z, reach_next) {
                return oma_pull_hosei_z(objects, chr, obj_z, to_z, reach_z, on);
            }
            if (obj_z - next_z) ^ to_z < 0 {
                oma_pull_hosei_x(objects, chr, obj_x, to_x, reach_x, on);
            }
        }
    }
    if now & 2 != 0 {
        for (other, next) in objects.iter().enumerate() {
            if !next_to(other, next) {
                continue;
            }
            let (next_w, next_d) = next.half_size();
            let (next_w, next_d) = (i32::from(next_w), i32::from(next_d));
            let [next_x, _, next_z] = next.at;
            if !inside_low(next_x - obj_x, obj_w - chr_w + next_w) {
                continue;
            }
            let next_to_chr = next_x - chr.at[0];
            if outside(next_to_chr, next_w)
                || outside(next_z - obj_z, next_d + 200 + obj_d)
                || (obj_z - next_z) ^ to_z <= 0
            {
                continue;
            }
            let reach_obj = obj_w - chr_half;
            let reach_next = next_w - chr_half;
            let on_obj = inside_low(obj_x - chr.at[0], reach_obj);
            let both = u8::from(on_obj) | u8::from(inside_low(next_to_chr, reach_next)) << 1;
            if both == 3 {
                if u8::from(inside_low(next_x - old_x, reach_next)) << 1
                    | u8::from(inside_low(obj_x - old_x, reach_obj))
                    == 3
                {
                    return on;
                }
                return oma_pull_hosei_z(objects, chr, obj_z, to_z, reach_z, on);
            }
            if was == 0 && on_obj {
                return oma_pull_hosei_z(objects, chr, obj_z, to_z, reach_z, on);
            }
            now = 1;
            if both == 1 {
                return oma_pull_hosei_x(objects, chr, next_x, next_to_chr, reach_x, on);
            }
            if inside_low(obj_x - old_x, reach_obj) && inside_low(next_x - old_x, reach_next) {
                return oma_pull_hosei_x(objects, chr, obj_x, to_x, reach_x, on);
            }
            if (obj_x - next_x) ^ to_x < 0 {
                oma_pull_hosei_z(objects, chr, obj_z, to_z, reach_z, on);
            }
        }
    }
    let step = now & !was;
    if step & 1 != 0 {
        let edge = if to_x >= 0 { -reach_x } else { reach_x };
        let moved = obj_x + edge - chr.pos[0];
        chr.pos[0] += moved;
        chr.at[0] += moved;
    }
    if step & 2 != 0 {
        let edge = if to_z >= 0 { -reach_z } else { reach_z };
        let moved = obj_z + edge - chr.pos[2];
        chr.pos[2] += moved;
        chr.at[2] += moved;
    }
    oma_get_on_om(objects, chr, on)
}

/// `Oma_ob_pull2` (`0x4CEDE0`): a character whose box is outside the
/// object's top (its half-sizes less half the character's width) moved
/// toward it, at most `max` on each axis it is outside on.
pub fn oma_ob_pull2(chr: &mut CharBox, obj: &ObjectRecord, max: u32) {
    if chr.be_flg & BE_UNHELD != 0 || obj.be_flg & BE_GHOST != 0 {
        return;
    }
    let half = i32::from(chr.at_w >> 1);
    let (w, d) = obj.half_size();
    let (reach_x, reach_z) = (i32::from(w) - half, i32::from(d) - half);
    let dx = obj.at[0].wrapping_sub(chr.at[0]);
    let dz = obj.at[2].wrapping_sub(chr.at[2]);
    let step = |delta: i32, reach: i32| {
        let amount = (delta.wrapping_abs().wrapping_sub(reach) as u32).min(max) as i32;
        if delta >= 0 { amount } else { -amount }
    };
    if outside(dx, reach_x) {
        let moved = step(dx, reach_x);
        chr.pos[0] += moved;
        chr.at[0] += moved;
    }
    if outside(dz, reach_z) {
        let moved = step(dz, reach_z);
        chr.pos[2] += moved;
        chr.at[2] += moved;
    }
}

/// `Sca_ck_hit_om` (`0x4E07E0`) with a nonzero `exclude`: as
/// [`sca_ck_hit_om`], and each wall record the box touches pushes its box
/// (`Atd X` and `Z`, not its position) out of it (`Sca_hit_box`, from
/// `Sca_old`). The records after a push are still tested from the position.
pub fn sca_ck_hit_om_push(obj: &mut ObjectRecord, sca: &crate::state::Sca, exclude: u16) -> u16 {
    if obj.be_flg & 8 != 0 {
        return 0;
    }
    let (atw_x, atw_z) = obj.atw();
    let centre = [i32::from(atw_x) + obj.pos[0], i32::from(atw_z) + obj.pos[2]];
    let cell = crate::sca::area(sca, centre[0], centre[1]);
    let (w, d) = obj.half_size();
    let (w, d) = (i32::from(w), i32::from(d));
    let mut hit = 0;
    for record in &sca.records {
        if record.kind & cell == 0 {
            continue;
        }
        let in_x = ((centre[0] + w - i32::from(record.x)) as u32)
            < u32::from(record.width) + (w * 2) as u32;
        let in_z = ((centre[1] + d - i32::from(record.z)) as u32)
            < u32::from(record.depth) + (d * 2) as u32;
        if !in_x
            || !in_z
            || record.id & 0x4000 == 0
            || exclude & record.id != 0
            || record.floor & (1u32 << (obj.floor & 31)) == 0
        {
            continue;
        }
        if record.shape() == 10 {
            hit |= SCA_HIT_HOLE;
        } else {
            if exclude != 0 {
                let prev = [i32::from(obj.sca_old[0]), 0, i32::from(obj.sca_old[1])];
                let mut at = obj.at;
                crate::sca::hit_box(record, prev, &mut at, [w, d], d);
                obj.at[0] = at[0];
                obj.at[2] = at[2];
            }
            hit |= SCA_HIT_WALL;
        }
    }
    hit
}

/// `Om_move_box`'s state, which the original keeps in globals
/// (`0x9813EC..0x9813F2`, `0x689B10..0x689B24`): one fall at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BoxFall {
    /// The way the box falls, `x` and `z`, each -1, 0 or 1 (`0x9813F0`).
    pub dir: [i16; 2],
    /// `Cdir_x` and `Cdir_z` as the fall began (`0x9813EC`); nothing reads
    /// them.
    pub cdir: [i16; 2],
    /// The tilt so far, toward `0x400` (`0x689B12`).
    pub tilt: i16,
    /// The tilt's step, and what each tick adds to it (`0x689B1C`, `0x689B18`).
    pub tilt_step: i16,
    pub tilt_accel: i16,
    /// The slide's step, and what each tick adds to it (`0x689B1E`, `0x689B14`).
    pub slide: i16,
    pub slide_accel: i16,
    /// The drop's step from the thirteenth tick (`0x689B10`).
    pub drop: i16,
    /// The box went under the water (`0x689B16`); nothing reads it.
    pub wet: bool,
    /// The ground the thirteenth tick found (`0x689B1A`).
    pub ground: i16,
    /// This tick's turn, `Rot_add_matrix`'s vector (`0x689B20`).
    pub turn: [i16; 3],
}

/// `Om_set_fall_dir` (`0x4CD580`): a box falls away from the player, along z
/// when they are within 900 of each other in x, else along x. A difference of
/// 0 counts as +1.
pub fn om_set_fall_dir(fall: &mut BoxFall, obj: &ObjectRecord, player: [i32; 3]) {
    let dx = (obj.pos[0] as i16).wrapping_sub(player[0] as i16);
    let sign = |v: i16| (v >> 15) | 1;
    fall.dir = if i32::from(dx).abs() < 900 {
        [0, sign((obj.pos[2] as i16).wrapping_sub(player[2] as i16))]
    } else {
        [sign(dx), 0]
    };
    fall.cdir = [obj.rotation[0], obj.rotation[2]];
}

/// `nFloor` of a height, as `Om_move` takes it: `Pos_y / -1800`, toward 0.
pub fn floor_of_height(y: i32) -> u8 {
    let high = ((i64::from(y) * 0x6E5D_4C3B) >> 32) as i32 - y;
    ((high >> 10) - (high >> 31)) as u8
}

impl ObjectRecord {
    /// Write the one parent pointer (`+0x80`) that `Obj_model_set` and
    /// `Super_set` both set, and the selector the draw composes by.
    pub fn set_super_parent(&mut self, parent: SuperParent) {
        self.super_parent = parent;
        self.parent = parent.selector().unwrap_or(0xFF);
    }

    /// Whether the object hangs on a joint or a character's matrix: `pos` is
    /// then an offset on that matrix, not a place in the room. RE 2's draw
    /// takes the matrix `Om_trans` composed on it ([`Self::world`]).
    pub fn hangs_on_a_character(&self) -> bool {
        self.super_parent.selector().is_none()
    }

    /// Whether the active/drawn flag is set.
    pub fn active(&self) -> bool {
        self.flag & OBJECT_FLAG_ACTIVE != 0
    }

    /// RE 2: sets the active flag from `Be_flg`, which the draw reads: bit 0
    /// on and `Om_trans`' not-drawn bit 19 off. Every other flag bit goes,
    /// as `Member_set` leaves it.
    pub fn sync_active_from_be_flg(&mut self) {
        self.flag = if self.be_flg & 1 != 0 && self.be_flg & 0x8_0000 == 0 {
            OBJECT_FLAG_ACTIVE
        } else {
            0
        };
    }

    /// RE2's `Atd[0]` `Atw_x` and `Atw_z`: the box's offset, its x and z
    /// swapped when the object is turned a quarter (`Cdir_y & 0x400`).
    pub fn atw(&self) -> (i16, i16) {
        let ofs = self.atd2.ofs;
        if self.rotation[1] & 0x400 == 0 {
            (ofs[0], ofs[2])
        } else {
            (ofs[2], ofs[0])
        }
    }

    /// RE2's `Atd[0]` `W` and `D`, the box's half-sizes, swapped as
    /// [`Self::atw`] is.
    pub fn half_size(&self) -> (u16, u16) {
        let atd = self.atd2;
        if self.rotation[1] & 0x400 == 0 {
            (atd.at_w, atd.at_d)
        } else {
            (atd.at_d, atd.at_w)
        }
    }

    /// `Oma_set_ofs`: the box on the object's position.
    pub fn set_ofs(&mut self) {
        let (atw_x, atw_z) = self.atw();
        self.at = [
            self.pos[0] + i32::from(atw_x),
            self.pos[1] + i32::from(self.atd2.ofs[1]),
            self.pos[2] + i32::from(atw_z),
        ];
    }

    /// `Om_trans`' copies, when it draws the object: `Old` from the position,
    /// `Old2` from the box.
    pub fn om_trans_old(&mut self) {
        self.old = self.pos.map(|v| v as i16);
        self.old2 = self.at.map(|v| v as i16);
    }
    /// The per-channel RGB multiplier the renderer applies to this object's
    /// shaded triangles.
    ///
    /// The record stores signed deltas accumulated by `model_op` variant 0 and
    /// the luminance light scale; the original keeps these as float multipliers
    /// on the model object, this port folds both into one 0..=255 channel
    /// multiplier (8/unit). The default (no tint, no scale) is white.
    pub fn shade(&self) -> [u8; 3] {
        self.tint.map(|delta| {
            let value = 255 + 8 * (i32::from(self.light_scale) + i32::from(delta));
            value.clamp(0, 255) as u8
        })
    }
}

/// One record per declared omodel slot plus the `obj` build counter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ObjectTable {
    /// The declared omodel records; `obj` slots past the end are ignored.
    pub records: Vec<ObjectRecord>,
    /// `g_omodelCount`: how many `obj` calls have built a record.
    pub built: u8,
    /// The pair the last `obj` bound, the original's `DAT_00bca0d4`
    /// last-model cache that gates the palette fix-ups.
    pub last_asset: Option<u8>,
    /// `Om_move_box`'s state, which the original keeps in globals.
    pub box_fall: BoxFall,
    /// What each slot carries into the next room: RE2's `Set_room` and
    /// `Sce_model_init` clear only `Be_flg` and `Free0`, so `Old`, `Old2`,
    /// `Push_cnt`, `At_obj_no` and `At_sce_no` stay in the slot. Kept by slot, so a smaller
    /// room in between doesn't lose them.
    carried: Vec<Carried>,
    /// RE2: the slots below the RDT's object count whose model table entry
    /// has no MD1 (offset 0). `Obj_model_set` leaves them out of play. Set at
    /// each room's entry ([`ObjectTable::set_no_model`]); a reset keeps it,
    /// so the init's second pass after a setup script sees it too.
    pub no_model: u32,
    /// RE2: the object count (`rdt + 2`) of the room whose entry last ran
    /// [`ObjectTable::set_no_model`]. The original's traced object count is
    /// its RDT pointer's, which a door's `Set_room` swaps in only on the load,
    /// 90 ticks after the placement, so the hold still shows the room before.
    pub rdt_count: u8,
    /// RE2: the object whose texture each slot of the room draws with
    /// (`+0x1c`): slots in a row with the one TIM share the first's
    /// (`ObjTexture_chain`, `0x43D540`). Set with `no_model`.
    pub texture_owners: Vec<u8>,
}

/// An object slot's fields that outlast a room load.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Carried {
    old: [i16; 3],
    old2: [i16; 3],
    /// `Pos`, `Cdir` and `nFloor`: `Obj_model_set` writes them for a slot the
    /// room builds, and the slots it doesn't build keep the last room's.
    pos: [i32; 3],
    rotation: [i16; 3],
    floor: u8,
    push_cnt: u8,
    at_sce_no: u8,
    at_obj_no: u8,
    /// `Sca_old` (`+0x118`): `Obj_model_set` doesn't write it.
    sca_old: [i16; 2],
}

impl ObjectTable {
    /// An empty table for `slot_count` declared omodel slots.
    pub fn new(slot_count: usize) -> Self {
        Self {
            records: vec![ObjectRecord::default(); slot_count],
            built: 0,
            last_asset: None,
            box_fall: BoxFall::default(),
            carried: Vec::new(),
            no_model: 0,
            rdt_count: 0,
            texture_owners: Vec::new(),
        }
    }

    /// Room entry: drop every record and the build counter, then size the
    /// table to the new room's declared slot count. Each slot keeps what the
    /// original's object work keeps across the load (`Carried`).
    pub fn reset(&mut self, slot_count: usize) {
        self.reset_from(slot_count, true);
    }

    /// A rerun of the room's load (an authored edit before the first tick):
    /// the slots go back to what the last load found, not what its first pass
    /// left, as the original's one pass finds them.
    pub fn reset_for_rerun(&mut self, slot_count: usize) {
        self.reset_from(slot_count, false);
    }

    fn reset_from(&mut self, slot_count: usize, snapshot: bool) {
        if snapshot {
            self.carried.resize(
                self.carried.len().max(self.records.len()),
                Carried::default(),
            );
            for (carried, record) in self.carried.iter_mut().zip(&self.records) {
                *carried = Carried {
                    old: record.old,
                    old2: record.old2,
                    pos: record.pos,
                    rotation: record.rotation,
                    floor: record.floor,
                    push_cnt: record.push_cnt,
                    at_sce_no: record.at_sce_no,
                    at_obj_no: record.at_obj_no,
                    sca_old: record.sca_old,
                };
            }
        }
        self.records.clear();
        self.records.resize(slot_count, ObjectRecord::default());
        for (record, carried) in self.records.iter_mut().zip(&self.carried) {
            record.old = carried.old;
            record.old2 = carried.old2;
            record.pos = carried.pos;
            record.rotation = carried.rotation;
            record.floor = carried.floor;
            record.push_cnt = carried.push_cnt;
            record.at_sce_no = carried.at_sce_no;
            record.at_obj_no = carried.at_obj_no;
            record.sca_old = carried.sca_old;
        }
        self.built = 0;
        self.last_asset = None;
    }

    /// RE2: note which of the room's object slots have no model, those below
    /// its object count (`rdt + 2`) with no MD1 in the model table, and whose
    /// texture each slot has.
    pub fn set_no_model(&mut self, room: &crate::state::RoomState) {
        self.rdt_count = room.re2_object_count;
        self.no_model = (0..u32::from(room.re2_object_count.min(32)))
            .filter(|slot| {
                !room
                    .object_models
                    .iter()
                    .any(|asset| asset.pair_index == *slot as usize)
            })
            .fold(0, |mask, slot| mask | 1 << slot);
        // `Sce_model_init` compares the TIMs' places in the RDT. The room's
        // models have a texture each here, so the texels say it.
        let mut last: Option<(&ObjectAsset, u8)> = None;
        self.texture_owners = (0..room.re2_object_count)
            .map(|slot| {
                let mut models = room.object_models.iter();
                let Some(asset) = models.find(|asset| asset.pair_index == usize::from(slot)) else {
                    // It is as if its TIM were another: the next starts anew.
                    last = None;
                    return slot;
                };
                let owner = last
                    .filter(|(owner, _)| owner.texture == asset.texture)
                    .map_or(slot, |(_, owner)| owner);
                last = Some((asset, owner));
                owner
            })
            .collect();
    }

    /// One record by slot.
    pub fn record(&self, index: usize) -> Option<&ObjectRecord> {
        self.records.get(index)
    }

    /// One record by slot, mutably.
    pub fn record_mut(&mut self, index: usize) -> Option<&mut ObjectRecord> {
        self.records.get_mut(index)
    }

    /// `obj` (0x1F): build the slot named by the model byte's low six bits.
    ///
    /// The 28-byte operand record maps field for field: `+1` the model byte
    /// (bit `0x40` is kept for the push grunt, bit `0x80` queued the original's
    /// texture processing), `+2` the flag byte, `+3` the SCA parent, `+4..+9`
    /// the s16 X/Y/Z position (written to both the 32-bit live position and the
    /// 16-bit committed copy), `+10` the entry-flags word (also the record's
    /// initial yaw), `+12..+19` the two floor-probe X/Z endpoints, `+20` the
    /// entity-side radius word and `+22..+27` the half extents and their second
    /// Y copy.
    ///
    /// # Documented no-ops
    ///
    /// The original's stage-5 texture-bank overrides, the `0x40000000`/`0x40000040` SCA scale word and the
    /// `0x80` texture-queue request have no analogue in the per-model texture
    /// design and are not ported (the model byte keeps both flag bits so the
    /// push grunt still reads `0x40`). The room/slot positional overrides are
    /// transcribed by `apply_position_overrides`.
    ///
    /// Returns whether a record was written; a slot past the declared table
    /// is ignored (the original would run off the loaded record block).
    pub fn build(&mut self, operands: &[Operand], id: RoomId) -> bool {
        let slot = usize::from(operand_u8(operands, 0) & 0x3F);
        let Some(_) = self.records.get(slot) else {
            return false;
        };

        let entry = operand_u16(operands, 6);
        let mut pos = [
            i32::from(operand_i16(operands, 3)),
            i32::from(operand_i16(operands, 4)),
            i32::from(operand_i16(operands, 5)),
        ];
        // Room/slot positional overrides. The original transcribes these as
        // stage/room special cases around the generic load.
        apply_position_overrides(&mut pos, slot, id);

        // `cmd_omodel_set` arms `DAT_004d2be0 = 0x30` just before binding the
        // TMD in the west-wing study (stage 2F and its return) slot 1: the
        // water tank's surface, drawn 81% opaque instead of the authored half
        // blend. It is consumed by the bind and reset to -1 right after.
        let blend_override = (id.stage % 5 == 2 && id.room == 0x0A && slot == 1).then_some(0x30);

        let record = &mut self.records[slot];
        *record = ObjectRecord {
            flag: operand_u8(operands, 1),
            model: operand_u8(operands, 0) & 0x7F,
            entry_flags: entry,
            zone_flags: 0,
            parent: operand_u8(operands, 2),
            pos,
            committed: [pos[0] as i16, pos[1] as i16, pos[2] as i16],
            rotation: [0, entry as i16, 0],
            rotation_rollback: [0, entry as i16, 0],
            half_extents: [
                operand_word(operands, 19) as i16,
                operand_word(operands, 17) as i16,
                operand_word(operands, 21) as i16,
            ],
            extent_word: operand_word(operands, 17),
            radius: operand_word(operands, 15) as i16,
            probe: [
                [
                    operand_word(operands, 7) as i16,
                    operand_word(operands, 9) as i16,
                ],
                [
                    operand_word(operands, 11) as i16,
                    operand_word(operands, 13) as i16,
                ],
            ],
            push_counter: 0,
            asset: Some(slot as u8),
            tint: [0; 3],
            light_scale: 0,
            blend_override,
            be_flg: 0,
            attr: 0,
            draw_lift: 0,
            item_flags: 0,
            atd2: ObjectAtd::default(),
            id: 0,
            at: [0; 3],
            old: [0; 3],
            old2: [0; 3],
            push_cnt: 0,
            floor: 0,
            at_sce_no: 0,
            at_obj_no: 0,
            routine: [0; 4],
            kind: 0,
            tween: TweenScratch::default(),
            super_parent: SuperParent::World,
            world: Mat4x3::default(),
            work_m: Default::default(),
            matrix_turn: [0; 3],
            blown_up: None,
            sca_old: [0; 2],
        };
        self.built = self.built.wrapping_add(1);
        self.last_asset = Some(slot as u8);
        true
    }

    /// The palette fix-up `cmd_omodel_set` applies before binding slot
    /// `slot`, if any.
    ///
    /// The original rewrites the pair's CLUT in the loaded RDT, and only when
    /// it is the room's first `obj` or the model differs from the last bound
    /// one, so call this before [`Self::build`] updates that cache.
    pub fn palette_fixup(&self, operands: &[Operand], id: RoomId) -> Option<PaletteFixup> {
        let slot = operand_u8(operands, 0) & 0x3F;
        if slot != 0 || (self.built != 0 && self.last_asset == Some(slot)) {
            return None;
        }
        if id.stage == 1 && !id.mansion2 && id.room == 0x0C {
            Some(PaletteFixup::Greenhouse)
        } else if id.stage == 2 && id.room == 0x0B {
            Some(PaletteFixup::FrontLesson)
        } else {
            None
        }
    }

    /// `objtbl_b_set` (0x35): write byte 0 of an omodel or item model.
    ///
    /// The water-tank-entry special case forces object 5 to zero regardless
    /// of the table selector. Item-model writes are a typed no-op this
    /// milestone.
    pub fn set_flag(&mut self, operands: &[Operand], id: RoomId) -> bool {
        let table = operand_u8(operands, 0);
        let index = operand_u8(operands, 1);
        let value = operand_u8(operands, 2);
        if id.stage == 4 && id.room == 0x0D && index & 0x3F == 5 {
            if let Some(record) = self.records.get_mut(usize::from(index)) {
                record.flag = 0;
            }
            return true;
        }
        if table == 0
            && let Some(record) = self.records.get_mut(usize::from(index))
        {
            record.flag = value;
            return true;
        }
        false
    }

    /// `ck_anim` (0x36): compare an object's push counter.
    ///
    /// Mode 0 `==`, 1 `>`, 2 `>=`, 3 `<`, 4 `<=`, 5 `!=`; any other mode (and
    /// a missing record) reports false.
    pub fn compare_counter(&self, operands: &[Operand]) -> bool {
        let index = usize::from(operand_u8(operands, 0));
        let mode = operand_u8(operands, 1);
        let value = u16::from(operand_u8(operands, 2));
        let Some(record) = self.records.get(index) else {
            return false;
        };
        let field = record.push_counter;
        match mode {
            0 => field == value,
            1 => field > value,
            2 => field >= value,
            3 => field < value,
            4 => field <= value,
            5 => field != value,
            _ => false,
        }
    }

    /// `eml_rot` (0x3B): write rotation X/Z when the selected record is
    /// active. Selectors below `0x8000` name the item-model table and are a
    /// typed no-op this milestone.
    pub fn rotate(&mut self, operands: &[Operand]) -> bool {
        let selector = (u16::from(operand_u8(operands, 0)) << 8) | 0x3B;
        if selector < 0x8000 {
            return false;
        }
        let index = usize::from(operand_u8(operands, 0) & 0x7F);
        let Some(record) = self.records.get_mut(index) else {
            return false;
        };
        if record.flag == 0 {
            return false;
        }
        record.rotation[0] = operand_i16(operands, 1);
        record.rotation[2] = operand_i16(operands, 2);
        true
    }

    /// `eml_pos` (0x47): set rotation X/Y/Z and position (both the 16- and
    /// 32-bit copies). The object index is the high byte of the first operand
    /// word; the low byte is the opcode itself.
    pub fn transform(&mut self, operands: &[Operand]) -> bool {
        let index = usize::from(operand_u8(operands, 0));
        let Some(record) = self.records.get_mut(index) else {
            return false;
        };
        let rotation = [
            operand_i16(operands, 1),
            operand_i16(operands, 2),
            operand_i16(operands, 3),
        ];
        let pos = [
            i32::from(operand_i16(operands, 4)),
            i32::from(operand_i16(operands, 5)),
            i32::from(operand_i16(operands, 6)),
        ];
        record.rotation = rotation;
        record.pos = pos;
        record.committed = [pos[0] as i16, pos[1] as i16, pos[2] as i16];
        true
    }
}

/// Item flag bit `0x01`: drawn. `model_flag_set` writes the whole byte.
pub const ITEM_FLAG_ACTIVE: u8 = 0x01;

/// One runtime item record, the pick-up models `item_aot_set` builds into
/// `g_item_model_table`.
///
/// The original reuses the same 0xA4-byte entity head as the object records;
/// the port keeps only the fields the build, the item-table selectors and the
/// render/attach passes address. The two `0x40` words at record `+0xC`/`+0xF`
/// are the alternate-rotation seed the slot byte's bit `0x80` toggles; nothing
/// else in the port consumes them, so they are kept as one raw word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemRecord {
    /// Flag byte (record +0): bit 0 = drawn, written wholesale by
    /// `model_flag_set`.
    pub flag: u8,
    /// Model byte (record +1): the build-order counter, the original's
    /// texture-bank tag. This is **not** the pair index.
    pub model: u8,
    /// SCA parent selector (record +0x64): `0xFF` absolute, `0xFE` the player,
    /// anything else an omodel index (there is no `0x80` split).
    pub parent: u8,
    /// Live 32-bit position (record +0x34).
    pub pos: [i32; 3],
    /// The 16-bit position copy (record +0x6C), written at build. Unlike the
    /// object records, no item logic reads it back — the original's item
    /// records never enter the push/commit path — so it is kept only as the
    /// parity field and the build-time assertion the tests check.
    pub committed: [i16; 3],
    /// Rotation SVECTOR (record +0x72): Y is seeded from the `anim` operand,
    /// X/Z are zeroed at build and written by `eml_rot`.
    pub rotation: [i16; 3],
    /// The bound pair's index in [`crate::state::RoomState::item_models`].
    pub asset: Option<u8>,
    /// Effect-pool slot of the pick-up sparkle (record +0x86), `0` when none.
    pub sparkle: u8,
    /// The `0x40`-word alternate-rotation seed at record `+0xC`/`+0xF`:
    /// `0x4000_0000`, or `0x4000_0040` when the slot byte's bit `0x80` is set.
    pub alt_rotation: u32,
    /// The event VM's tween scratch the movement handlers mutate.
    pub tween: TweenScratch,
}

impl Default for ItemRecord {
    /// An unbuilt slot: inactive and absolute.
    fn default() -> Self {
        Self {
            flag: 0,
            model: 0,
            parent: 0xFF,
            pos: [0; 3],
            committed: [0; 3],
            rotation: [0; 3],
            asset: None,
            sparkle: 0,
            alt_rotation: 0,
            tween: TweenScratch::default(),
        }
    }
}

impl ItemRecord {
    /// Whether the drawn flag is set.
    pub fn active(&self) -> bool {
        self.flag & ITEM_FLAG_ACTIVE != 0
    }
}

/// One record per declared item-model slot plus the build counter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemTable {
    /// The declared item records; `item_aot_set` model bytes past the end are
    /// ignored.
    pub records: Vec<ItemRecord>,
    /// `g_ItemModelCount`: how many `item_aot_set` calls have built a record.
    pub built: u8,
    /// Pair index of the last built record, the original's `DAT_00bca0d0`
    /// texture-bank cache tag. The map items' palette darkening uses it.
    pub last_asset: Option<u8>,
}

impl ItemTable {
    /// An empty table for `slot_count` declared item-model slots.
    pub fn new(slot_count: usize) -> Self {
        Self {
            records: vec![ItemRecord::default(); slot_count],
            built: 0,
            last_asset: None,
        }
    }

    /// Room entry: drop every record and both counters, then size the table to
    /// the new room's declared slot count.
    pub fn reset(&mut self, slot_count: usize) {
        self.records.clear();
        self.records.resize(slot_count, ItemRecord::default());
        self.built = 0;
        self.last_asset = None;
    }

    /// One record by slot.
    pub fn record(&self, index: usize) -> Option<&ItemRecord> {
        self.records.get(index)
    }

    /// One record by slot, mutably.
    pub fn record_mut(&mut self, index: usize) -> Option<&mut ItemRecord> {
        self.records.get_mut(index)
    }

    /// `item_aot_set` (0x18): build the pair named by operand 7.
    ///
    /// The record's flag byte is 1 while `visible` and 0 otherwise; the record
    /// is still built (and counts) when hidden, exactly like the original, so
    /// the build-order byte keeps naming the declaration order. A model index
    /// past the declared table is ignored and does not count.
    pub fn build(&mut self, operands: &[Operand], visible: bool, id: RoomId) -> bool {
        let model = operand_u8(operands, 7);
        if self.records.get(usize::from(model)).is_none() {
            return false;
        }
        self.records[usize::from(model)] = build_item(operands, visible, self.built, id);
        self.built = self.built.wrapping_add(1);
        self.last_asset = Some(model);
        true
    }

    /// `objtbl_b_set` (0x35): the item table (selector 1) writes byte 0
    /// wholesale. Other selectors are the omodel table's (or unknown) and are
    /// refused.
    pub fn set_flag(&mut self, operands: &[Operand]) -> bool {
        if operand_u8(operands, 0) != 1 {
            return false;
        }
        let Some(record) = self.records.get_mut(usize::from(operand_u8(operands, 1))) else {
            return false;
        };
        record.flag = operand_u8(operands, 2);
        true
    }

    /// `eml_rot` (0x3B): selectors below `0x8000` name the item table and write
    /// the record's rotation X/Z. The gate is the whole flag byte (`record +0`
    /// nonzero), not the drawn bit: an item whose byte is any nonzero value
    /// rotates.
    pub fn rotate(&mut self, operands: &[Operand]) -> bool {
        let selector = (u16::from(operand_u8(operands, 0)) << 8) | 0x3B;
        if selector >= 0x8000 {
            return false;
        }
        let Some(record) = self.records.get_mut(usize::from(operand_u8(operands, 0))) else {
            return false;
        };
        if record.flag == 0 {
            return false;
        }
        record.rotation[0] = operand_i16(operands, 1);
        record.rotation[2] = operand_i16(operands, 2);
        true
    }
}

/// Map one `item_aot_set` operand block onto an [`ItemRecord`].
///
/// `built` is the table's build counter before the increment, stored as the
/// record's model byte. `visible` selects the drawn bit. The stage-7 trophy
/// room's second built item drops 0x96 from its Z, and the slot byte's bit
/// `0x80` selects the alternate-rotation seed.
pub fn build_item(operands: &[Operand], visible: bool, built: u8, id: RoomId) -> ItemRecord {
    let mut pos = [
        i32::from(operand_i16(operands, 9)),
        i32::from(operand_i16(operands, 10)),
        i32::from(operand_i16(operands, 11)),
    ];
    // The trophy room's second declaration sits 0x96 units lower.
    if id.stage == 2 && id.mansion2 && id.room == 0x15 && built & 0x3F == 1 {
        pos[2] -= 0x96;
    }
    ItemRecord {
        flag: u8::from(visible),
        model: built,
        parent: operand_u8(operands, 8),
        pos,
        committed: [pos[0] as i16, pos[1] as i16, pos[2] as i16],
        rotation: [0, operand_i16(operands, 12), 0],
        asset: Some(operand_u8(operands, 7)),
        sparkle: 0,
        alt_rotation: if operand_u8(operands, 0) & 0x80 != 0 {
            0x4000_0040
        } else {
            0x4000_0000
        },
        tween: TweenScratch::default(),
    }
}

/// The two map items' palette darkening: each 5-bit channel drops by 9 and
/// values below 10 clamp to 0, bit 15 kept; every one of the pair's 256
/// entries is rewritten.
///
/// The port's TIM decode expands the 5551 word to RGBA8 (and drops the STP
/// bit, a documented no-op), so the 5-bit channel is recovered by rounding the
/// expanded byte back, then re-expanded the same way the decoder does.
pub fn darken_map_palette(texture: &mut Texture8) {
    let darken = |channel: u8| -> u8 {
        let value = (u32::from(channel) * 31 + 127) / 255;
        let value = if value < 10 { 0 } else { value - 9 };
        (value * 255 / 31) as u8
    };
    for palette in &mut texture.palettes {
        palette[0] = darken(palette[0]);
        palette[1] = darken(palette[1]);
        palette[2] = darken(palette[2]);
    }
}

/// A room-specific CLUT rewrite from `cmd_omodel_set`'s slot-0 bind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteFixup {
    /// The greenhouse (stage 1 room 0C): red +3, green and blue +2, each
    /// clamped to 31, bit 15 kept.
    Greenhouse,
    /// The front lesson room (2F and its return, room 0B): entry 0 is zeroed
    /// and every pure-white entry (bit 15 ignored) becomes `0x4E73`, a 19/31
    /// grey with no STP bit.
    FrontLesson,
}

/// Apply a [`PaletteFixup`] to the pair's first 256 CLUT entries, recovering
/// each 5-bit channel from the decoded byte as [`darken_map_palette`] does.
pub fn apply_palette_fixup(texture: &mut Texture8, fixup: PaletteFixup) {
    let to5 = |channel: u8| (u32::from(channel) * 31 + 127) / 255;
    let to8 = |value: u32| (value * 255 / 31) as u8;
    let count = texture.palettes.len().min(256);
    for index in 0..count {
        let palette = &mut texture.palettes[index];
        match fixup {
            PaletteFixup::Greenhouse => {
                for (channel, add) in palette.iter_mut().zip([3, 2, 2]) {
                    *channel = to8((to5(*channel) + add).min(31));
                }
            }
            PaletteFixup::FrontLesson => {
                let white = palette[..3].iter().all(|&channel| to5(channel) == 31);
                let grey = if index == 0 {
                    Some(0)
                } else if white {
                    Some(19)
                } else {
                    None
                };
                if let Some(value) = grey {
                    palette[..3].fill(to8(value));
                    if let Some(stp) = texture.stp.get_mut(index) {
                        *stp = false;
                    }
                }
            }
        }
    }
}

/// The `obj` stage/room positional special cases.
fn apply_position_overrides(pos: &mut [i32; 3], slot: usize, id: RoomId) {
    // Front lesson room (stages 2F and their return): slot 0 shifts Z by
    // +10, slot 1 by -0x28.
    if id.stage == 2 && id.room == 0x0B {
        match slot {
            0 => pos[2] += 10,
            1 => pos[2] -= 0x28,
            _ => {}
        }
    }
    // Guardhouse save room slot 0.
    if id.stage == 4 && id.room == 0x03 && slot == 0 {
        pos[0] += 0x1E;
        pos[1] -= 10;
        pos[2] += 0x82;
    }
    // Security room slot 0.
    if id.stage == 4 && id.room == 0x0F && slot == 0 {
        pos[1] -= 0x15E;
    }
    // Dining room slot 1, Jill's RDT variant on the first visit.
    if id.stage == 1 && !id.mansion2 && id.room == 0x05 && id.player_flag == 1 && slot == 1 {
        pos[1] = -5;
    }
}

/// The twinkle `Sce_kirakira_set` gives RE2's item object: the row of type 5,
/// and where on the object's own matrix it sits.
pub fn twinkle(object: &ObjectRecord) -> Option<(u8, [i16; 3])> {
    if object.item_flags & 0x80 == 0 {
        return None;
    }
    let size = ((object.item_flags & 0x60) >> 5).max(1);
    let matrix = crate::player2::rot_matrix(object.matrix_turn);
    let at = |axis: usize| (object.pos[axis] + ((i32::from(matrix[axis][1]) * -90) >> 12)) as i16;
    Some((size * 8 + 7, [at(0), at(1), at(2)]))
}

/// The object's 4.12 rotation matrix.
pub fn rotation(object: &ObjectRecord) -> [[i32; 3]; 3] {
    anim::rotation_matrix(
        i32::from(object.rotation[0]),
        i32::from(object.rotation[1]),
        i32::from(object.rotation[2]),
    )
}

/// Compose the object's world matrix: its SVECTOR rotation and its live
/// 32-bit position.
///
/// `lighting` is accepted for the per-object shading the object render path
/// will consume (slice 4); the matrix itself is lighting-independent.
pub fn rebuild(object: &ObjectRecord, lighting: &Lighting) -> Mat4x3 {
    let _ = lighting;
    Mat4x3 {
        r: rotation(object),
        t: object.pos,
    }
}

/// The composed world matrix of object `index`, walking its SCA parent chain.
///
/// The original composes the chain root-down (`world = parent.world * local`)
/// before inverting the camera, so a child rides its parent's rotation and
/// translation. Parent selectors: `0xFE` the player, `0xFF` none, `0x00..=0x7F`
/// another object record and `0x80..=0xFD` an enemy slot (no enemy is ever
/// built in this port, so that link contributes its parent's local matrix, the
/// same fallback as a missing owner). The walk caps at 0x14 links exactly like
/// the original, so a malformed cycle terminates.
pub fn world_matrix(
    table: &ObjectTable,
    index: usize,
    player_pos: [i32; 3],
    player_angle: u16,
) -> Mat4x3 {
    let mut chain: Vec<usize> = Vec::new();
    let mut next = Some(index);
    let mut root_parent = 0xFFu8;
    while let Some(slot) = next {
        if chain.len() >= 0x14 {
            break;
        }
        let Some(record) = table.records.get(slot) else {
            break;
        };
        chain.push(slot);
        root_parent = record.parent;
        next = match record.parent {
            0x00..=0x7F => Some(usize::from(record.parent)),
            _ => None,
        };
    }

    let mut world = match root_parent {
        0xFE => Some(crate::anim::entity_matrix(player_pos, player_angle)),
        _ => None,
    };
    for &slot in chain.iter().rev() {
        let record = &table.records[slot];
        let local = Mat4x3 {
            r: rotation(record),
            t: record.pos,
        };
        world = Some(match world {
            Some(parent) => crate::anim::compose(&parent, &local),
            None => local,
        });
    }
    world.unwrap_or(Mat4x3 {
        r: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]],
        t: [0, 0, 0],
    })
}

/// The item's 4.12 rotation matrix from its SVECTOR.
pub fn item_rotation(item: &ItemRecord) -> [[i32; 3]; 3] {
    anim::rotation_matrix(
        i32::from(item.rotation[0]),
        i32::from(item.rotation[1]),
        i32::from(item.rotation[2]),
    )
}

/// The composed world matrix of item `index`, without the shading context the
/// render pass carries.
///
/// Parent selectors (no `0x80` split): `0xFF` absolute, its own rotation and
/// position; `0xFE` the player, the entity matrix composed with the item's
/// local matrix; anything else an omodel index. The omodel's frame is the full
/// SCA chain ([`world_matrix`]), so an item rides its parent's parent the same
/// way the object render pass does. A missing parent record contributes the
/// identity chain, leaving the item's local matrix.
pub fn item_world_transform(
    items: &ItemTable,
    objects: &ObjectTable,
    index: usize,
    player_pos: [i32; 3],
    player_angle: u16,
) -> Mat4x3 {
    let Some(item) = items.record(index) else {
        return Mat4x3 {
            r: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]],
            t: [0, 0, 0],
        };
    };
    let local = Mat4x3 {
        r: item_rotation(item),
        t: item.pos,
    };
    match item.parent {
        0xFF => local,
        0xFE => anim::compose(&anim::entity_matrix(player_pos, player_angle), &local),
        parent => {
            let parent = world_matrix(objects, usize::from(parent), player_pos, player_angle);
            anim::compose(&parent, &local)
        }
    }
}

/// The composed world matrix of item `index` for the render pass, which keeps
/// the lighting context for symmetry with the object pass.
pub fn item_world_matrix(
    items: &ItemTable,
    objects: &ObjectTable,
    lighting: &Lighting,
    index: usize,
    player_pos: [i32; 3],
    player_angle: u16,
) -> Mat4x3 {
    let _ = lighting;
    item_world_transform(items, objects, index, player_pos, player_angle)
}

/// The sparkle billboard's depth (the effect id) selected by an
/// `item_aot_set` flags word: bits `0x0F00` pick the animation row.
pub fn sparkle_effect_id(flags: u16) -> u8 {
    match flags & 0x0F00 {
        0x000 => 0x03,
        0x100 => 0x0B,
        0x200 => 0x13,
        0x300 => 0x1B,
        0x400 => 0x04,
        0x500 => 0x0C,
        0x700 => 0x1C,
        _ => 0x14,
    }
}

/// The sparkle's vertical bias from an `item_aot_set` flags word: the raw
/// masked byte `0x00F0` counts units of `-2` (the shipped data uses the byte
/// values `0x10`/`0x20`, so the bias is -32/-64).
pub fn sparkle_bias(flags: u16) -> i32 {
    -2 * i32::from(flags & 0x00F0)
}

/// Player SCA height for the 422-unit body radius (Chris, 0x05FA).
pub const CHRIS_HEIGHT: i16 = 0x05FA;
/// Player SCA height for the 372-unit body radius (Jill, 0x0546).
pub const JILL_HEIGHT: i16 = 0x0546;
/// The object reach box of `ChkPlReachEntity`: 470 units in front of the
/// player along the current facing.
pub const OBJECT_REACH_DISTANCE: i32 = 470;

/// The player SCA height matching a collision radius. The two shipped player
/// records pair radius 422 with height 1530 and radius 372 with height 1350.
pub fn player_height(radius: i32) -> i16 {
    if radius == crate::player::CHRIS_RADIUS {
        CHRIS_HEIGHT
    } else {
        JILL_HEIGHT
    }
}

/// The entity-side collision description `ChkEntitySlide` reads.
///
/// The original reaches through the SCA info (+4) for the radius (short 5) and
/// height (short 4) and through the rotated part list (+8) for the part
/// offsets. The player's single part carries `[0, -height, 0]`, exactly the
/// shipped record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntityCollision {
    /// Entity flag byte; bit `0x08` disables the entity's collision.
    pub flag: u8,
    /// SCA radius, the horizontal half-extent contribution.
    pub radius: i16,
    /// SCA height, the vertical half-extent contribution.
    pub height: i16,
    /// World-space part offsets.
    pub offsets: [i32; 3],
    /// Entity-local X/Z offsets from the SCA record's own words
    /// (`entSize[1]`/`entSize[3]`). The move-object mode anchors the pushed
    /// object here, unrotated, exactly like the original.
    pub local_offset: [i16; 2],
}

impl EntityCollision {
    /// The player's collision record at `radius`.
    pub fn player(radius: i32) -> Self {
        let height = player_height(radius);
        Self {
            flag: 0,
            radius: radius as i16,
            height,
            offsets: [0, -i32::from(height), 0],
            local_offset: [0, 0],
        }
    }
}

/// `ChkEntitySlide` (0x00474330): resolve `ent_pos` against one object along
/// the shallower penetration axis.
///
/// `move_object` selects the mode: `false` pushes the entity out of the object
/// (the response that makes furniture solid), `true` moves the object out of
/// the entity and reports how many axes were moved. The object records have a
/// single collision part, so the original's part walk is one iteration.
pub fn chk_entity_slide(
    ent_pos: &mut [i32; 3],
    ent: EntityCollision,
    obj: &mut ObjectRecord,
    move_object: bool,
) -> u8 {
    if ent.flag & 0x08 != 0 {
        return 0;
    }
    if obj.flag & OBJECT_FLAG_INTANGIBLE != 0 {
        return 0;
    }

    let mut moved = 0u8;
    let obj_x = obj.pos[0];
    let obj_y = obj.pos[1];
    let obj_z = obj.pos[2];

    let dx = (obj_x - ent.offsets[0]) - ent_pos[0];
    let dy = (obj_y - ent.offsets[1]) - ent_pos[1];
    let dz = (obj_z - ent.offsets[2]) - ent_pos[2];

    let ext_x = i32::from(obj.half_extents[0]) + i32::from(ent.radius);
    let ext_y = i32::from(obj.half_extents[1]) + i32::from(ent.height);
    let ext_z = i32::from(obj.half_extents[2]) + i32::from(ent.radius);

    // The unsigned-wrap containment test accepts both sides of the box.
    if (dx.wrapping_add(ext_x) as u32) <= (ext_x.wrapping_mul(2)) as u32
        && (dy.wrapping_add(ext_y) as u32) <= (ext_y.wrapping_mul(2)) as u32
        && (dz.wrapping_add(ext_z) as u32) <= (ext_z.wrapping_mul(2)) as u32
    {
        // Escape along whichever axis has the shallower penetration.
        let cross_x = ext_x.wrapping_mul(dz);
        let cross_z = ext_z.wrapping_mul(dx);
        if cross_x.unsigned_abs() < cross_z.unsigned_abs() {
            let push = if move_object {
                if dx < 0 { -ext_x } else { ext_x }
            } else if dx >= 0 {
                -ext_x
            } else {
                ext_x
            };
            if move_object {
                moved += 1;
                // The object parks at the entity's local SCA part offset, not
                // its origin (`entSize[1] + entPos` in the original).
                obj.pos[0] = ent_pos[0] + i32::from(ent.local_offset[0]) + push;
            } else {
                ent_pos[0] = obj_x + push;
            }
        } else {
            let push = if move_object {
                if dz < 0 { -ext_z } else { ext_z }
            } else if dz >= 0 {
                -ext_z
            } else {
                ext_z
            };
            if move_object {
                moved += 1;
                obj.pos[2] = ent_pos[2] + i32::from(ent.local_offset[1]) + push;
            } else {
                ent_pos[2] = obj_z + push;
            }
        }
    }

    moved
}

/// `ChkObjSlide` (0x00474500): shove `other` out of `mover` along the shallower
/// axis, X/Z only. Both records' `0x08` no-collision bits veto. The pushed
/// object parks one unit clear of the touching distance.
pub fn chk_obj_slide(mover: &ObjectRecord, other: &mut ObjectRecord) -> bool {
    if (other.flag | mover.flag) & OBJECT_FLAG_NO_COLLISION != 0 {
        return false;
    }

    let dx = other.pos[0] - mover.pos[0];
    let dz = other.pos[2] - mover.pos[2];
    let ext_x = i32::from(other.half_extents[0]) + i32::from(mover.half_extents[0]);
    let ext_z = i32::from(other.half_extents[2]) + i32::from(mover.half_extents[2]);

    if (dx.wrapping_add(ext_x) as u32) > (ext_x.wrapping_mul(2)) as u32 {
        return false;
    }
    if (dz.wrapping_add(ext_z) as u32) > (ext_z.wrapping_mul(2)) as u32 {
        return false;
    }

    if ext_x.wrapping_mul(dz).unsigned_abs() < ext_z.wrapping_mul(dx).unsigned_abs() {
        let place = if dx < 0 { -1 - ext_x } else { ext_x + 1 };
        other.pos[0] = mover.pos[0] + place;
    } else {
        let place = if dz < 0 { -1 - ext_z } else { ext_z + 1 };
        other.pos[2] = mover.pos[2] + place;
    }
    true
}

/// 16-bit truncating absolute value, the original's `(ushort)` arithmetic.
fn abs16(value: i32) -> u16 {
    let sign = value >> 31;
    ((value ^ sign) - sign) as u16
}

/// `ChkPlReachEntity` (0x00474A20): is `obj` inside the 470-unit reach box in
/// front of the player?
///
/// Returns the (possibly side-zeroed) probe point when it is, `None` otherwise.
/// The two 16-bit comparisons are transcribed exactly: they are unsigned tests
/// of `extent*2` against a signed probe offset, which wrap for probes far to
/// the left. The returned point has the axis nearer the object zeroed, the
/// original's side scratch.
pub fn chk_pl_reach_entity(
    player_pos: [i32; 3],
    angle: u16,
    obj: &ObjectRecord,
) -> Option<[i32; 2]> {
    let (dx, dz) = crate::player::move_player_xz(angle, OBJECT_REACH_DISTANCE, 0);
    let mut probe = [
        dx + i32::from(player_pos[0] as i16),
        dz + i32::from(player_pos[2] as i16),
    ];
    let ext_x = i32::from(obj.half_extents[0]);
    let ext_z = i32::from(obj.half_extents[2]);

    if (ext_x.wrapping_mul(2) as u32) < (ext_x - obj.pos[0] + probe[0]) as u32 {
        return None;
    }
    if (ext_z.wrapping_mul(2) as u32) < (probe[1] - obj.pos[2] + ext_z) as u32 {
        return None;
    }
    if probe[1].abs() < probe[0].abs() {
        probe[1] = 0;
    } else {
        probe[0] = 0;
    }
    Some(probe)
}

/// The `check_climb_object` scan result: the slot of the first climbable record
/// accepted from the last built one down, and the side `attackDirection` the
/// facing picks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClimbCandidate {
    /// Object slot the candidate occupies.
    pub slot: usize,
    /// `-1` or `1`, from the facing's half-turn bit.
    pub attack_direction: i8,
}

/// The side `attackDirection` the player's facing picks for a climb
/// (`check_climb_object`'s shared tail): `-1` or `1` from the half-turn bit.
pub fn climb_side(player_angle: u16) -> i8 {
    if (player_angle.wrapping_add(0x200) & 0x800) == 0 {
        -1
    } else {
        1
    }
}

/// `check_climb_object` (0x00474930) when msf bit 7 is clear: walk the built
/// records from the last down to the first, keeping the first with flag `0x40`
/// that the reach box accepts and whose yaw is within 299/4096 of the player's
/// facing on either wrap side.
pub fn check_climb_object(
    objects: &ObjectTable,
    player_pos: [i32; 3],
    player_angle: u16,
) -> Option<ClimbCandidate> {
    let built = usize::from(objects.built).min(objects.records.len());
    for slot in (0..built).rev() {
        let record = &objects.records[slot];
        if record.flag & OBJECT_FLAG_CLIMBABLE == 0 {
            continue;
        }
        if chk_pl_reach_entity(player_pos, player_angle, record).is_none() {
            continue;
        }
        let angle_diff =
            i32::from((player_angle.wrapping_add(0x800)) & 0x0FFF) - i32::from(record.rotation[1]);
        let diff = abs16(angle_diff);
        if 299 < diff && diff < 0xED5 {
            continue;
        }
        return Some(ClimbCandidate {
            slot,
            attack_direction: climb_side(player_angle),
        });
    }
    None
}

/// The `check_climb_object` verification branch: with msf bit 7 raised, does
/// the player still face the latched record? `true` settles the climb onto the
/// return side (clear the bit, raise `zoneFlags` `0x10`); `false` cancels.
pub fn verify_climb_object(record: &ObjectRecord, player_angle: u16) -> bool {
    let angle_diff = i32::from(player_angle as i16) - i32::from(record.rotation[1]);
    let diff = abs16(angle_diff);
    !(299 < diff && diff < 0xED5)
}

/// One queued `inst_cfg` (0x30) collision-boundary rewrite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollisionEdit {
    /// Quadrant list (`0..4`).
    pub list: u8,
    /// Record index within the list.
    pub index: u8,
    /// The flag nibble patch; zero leaves the record's flags alone.
    pub flags: u8,
    /// The four box words in opcode order: `z`, `w`, `x`, `y`.
    pub zone: [u16; 4],
}

impl CollisionEdit {
    /// Apply the rewrite to the room's collision table.
    pub fn apply(&self, room: &mut RoomState) -> bool {
        let Some(quadrant) = room.collision.quadrants.get_mut(usize::from(self.list)) else {
            return false;
        };
        let Some(record) = quadrant.get_mut(usize::from(self.index)) else {
            return false;
        };
        record.x_min = self.zone[0];
        record.z_min = self.zone[1];
        record.x_max = self.zone[2];
        record.z_max = self.zone[3];
        if self.flags != 0 {
            record.flags = (record.flags & 0xF0FF) | ((u16::from(self.flags) & 0x000F) << 8);
        }
        true
    }
}

/// Build a collision edit from the `inst_cfg` operand bytes.
///
/// Operands: `+1` list, `+2` record index, `+3` flag nibble, then four `u16`
/// box words `z`, `w`, `x`, `y`.
pub fn collision_edit(operands: &[Operand]) -> CollisionEdit {
    CollisionEdit {
        list: operand_u8(operands, 0),
        index: operand_u8(operands, 1),
        flags: operand_u8(operands, 2),
        zone: [
            operand_u16(operands, 3),
            operand_u16(operands, 4),
            operand_u16(operands, 5),
            operand_u16(operands, 6),
        ],
    }
}

/// One queued `cam_set` (0x40) camera rewrite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CameraEdit {
    /// Index into the room's cameras.
    pub index: u8,
    /// The camera's position, look-at point and field of view.
    pub fields: [i16; 7],
}

impl CameraEdit {
    /// Apply the rewrite to the room's camera table.
    ///
    /// The original (`cmd_light_param_set`, misnamed for what it does) indexes
    /// from `&g_RdtPointer[1].lights - 4`, which is `cameras[index].cam_from_x`,
    /// so it stores the seven values over the RDT camera's `from`, `to` and
    /// `fov`. The roll and the mask table stay. Room 303's death replay is its
    /// only user: its first two rewrites are ROOM3110.RDT's own cameras.
    pub fn apply(&self, room: &mut RoomState) -> bool {
        let Some(cut) = room.cuts.get_mut(usize::from(self.index)) else {
            return false;
        };
        let [px, py, pz, lx, ly, lz, fov] = self.fields.map(i32::from);
        cut.pos = [px, py, pz];
        cut.look_at = [lx, ly, lz];
        cut.fov = fov;
        true
    }
}

/// Build a camera edit from the `cam_set` operand bytes.
///
/// Operands: `+1` camera index, then seven `s16` fields.
pub fn camera_edit(operands: &[Operand]) -> CameraEdit {
    CameraEdit {
        index: operand_u8(operands, 0),
        fields: [
            operand_i16(operands, 1),
            operand_i16(operands, 2),
            operand_i16(operands, 3),
            operand_i16(operands, 4),
            operand_i16(operands, 5),
            operand_i16(operands, 6),
            operand_i16(operands, 7),
        ],
    }
}

/// The XZ distance test behind `ck_counter` (0x3C): `sqrt(dx^2 + dz^2)` is
/// within `max_dist`.
pub fn within_distance(player: [i32; 3], target: [i32; 3], max_dist: u16) -> bool {
    let dx = i64::from(player[0]) - i64::from(target[0]);
    let dz = i64::from(player[2]) - i64::from(target[2]);
    let distance = ((dx * dx + dz * dz) as f64).sqrt() as u32;
    distance <= u32::from(max_dist)
}

fn operand_u8(operands: &[Operand], index: usize) -> u8 {
    operands.get(index).map_or(0, |operand| operand.value as u8)
}

fn operand_i16(operands: &[Operand], index: usize) -> i16 {
    operands
        .get(index)
        .map_or(0, |operand| operand.value as i16)
}

fn operand_u16(operands: &[Operand], index: usize) -> u16 {
    operands
        .get(index)
        .map_or(0, |operand| operand.value as u16)
}

/// Read a `u16` from two consecutive single-byte operands.
fn operand_word(operands: &[Operand], index: usize) -> u16 {
    u16::from(operand_u8(operands, index)) | (u16::from(operand_u8(operands, index + 1)) << 8)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn an_items_twinkle_sits_above_its_turned_object() {
        // Room 10B's item, as the original placed its twinkle.
        let mut object = ObjectRecord {
            pos: [-18521, -2000, -25948],
            matrix_turn: [1216, 0, -3264],
            item_flags: 0xC0,
            ..ObjectRecord::default()
        };
        assert_eq!(twinkle(&object), Some((23, [-18435, -1993, -25973])));
        // Room 206's item, which `main_00` moves with `pos_set` and turns with
        // `dir_set` after `Obj_model_set`: its new place, at the turn its
        // matrix was built at.
        object.pos = [-22100, -2400, -26855];
        object.matrix_turn = [3072, 0, 0];
        object.rotation = [0; 3];
        assert_eq!(twinkle(&object), Some((23, [-22100, -2400, -26765])));
        // Room 610's vaccine cart as it's laid in the machine: out of play, so
        // turned by its script and not on the matrix.
        object.pos = [-13456, -1750, -18950];
        object.matrix_turn = [0; 3];
        object.rotation = [-576, 0, 0];
        object.item_flags = 0xA0;
        assert_eq!(twinkle(&object), Some((15, [-13456, -1840, -18950])));
        let plain = ObjectRecord::default();
        assert_eq!(twinkle(&plain), None);
    }

    fn leon_at(pos: [i32; 3], old: [i32; 3]) -> CharBox {
        CharBox::standing(pos, old, -0x5FA, 450, 0x5FA)
    }

    /// `obj` with its box placed and drawn once, as `Om_move` and `Om_trans`
    /// leave it.
    fn placed(mut obj: ObjectRecord) -> ObjectRecord {
        obj.set_ofs();
        obj.om_trans_old();
        obj
    }

    #[test]
    fn an_object_with_no_height_holds_no_one_standing_at_its_own() {
        // Room 605's duct, where Leon drops in: `Oma_ck_oba`'s strict height
        // test leaves him where the floor's SCA put him.
        let mut duct = placed(ObjectRecord {
            flag: OBJECT_FLAG_ACTIVE,
            pos: [-25030, -2360, -23196],
            be_flg: 1,
            ..ObjectRecord::default()
        });
        let mut leon = leon_at([-24990, -2360, -23316], [-24500, -2360, -24000]);
        assert!(!oma_ck_oba(&mut leon, &mut duct, Oma::Hold));
        assert_eq!(leon.pos, [-24990, -2360, -23316]);
    }

    #[test]
    fn a_player_walking_into_an_object_stops_at_the_side_they_came_from() {
        let crate_ = placed(ObjectRecord {
            flag: OBJECT_FLAG_ACTIVE,
            pos: [1000, 0, 0],
            be_flg: 1,
            atd2: ObjectAtd {
                ofs: [0, -1000, 0],
                at_w: 500,
                at_h: 1000,
                at_d: 500,
            },
            ..ObjectRecord::default()
        });
        // From the west: out on x, to the box's edge plus one.
        let mut leon = leon_at([200, 0, 100], [0, 0, 100]);
        assert!(oma_ck_oba(&mut leon, &mut crate_.clone(), Oma::Hold));
        assert_eq!(leon.pos, [1000 - 951, 0, 100]);
        assert_eq!(leon.at, [1000 - 951, -0x5FA, 100]);
        // Turned a quarter, its width and depth swap.
        let turned = placed(ObjectRecord {
            rotation: [0, 0x400, 0],
            atd2: ObjectAtd {
                at_w: 100,
                at_d: 500,
                ..crate_.atd2
            },
            ..crate_
        });
        let mut leon = leon_at([200, 0, 100], [0, 0, 100]);
        assert!(oma_ck_oba(&mut leon, &mut turned.clone(), Oma::Hold));
        assert_eq!(leon.pos, [1000 - 951, 0, 100]);
        // Flagged 2, it holds no one.
        let mut ghost = ObjectRecord {
            be_flg: 3,
            ..crate_
        };
        let mut leon = leon_at([200, 0, 100], [0, 0, 100]);
        assert!(!oma_ck_oba(&mut leon, &mut ghost, Oma::Hold));
    }

    /// Room 10C's statue 1, on the hall's floor 2.
    fn statue_10c() -> ObjectRecord {
        placed(ObjectRecord {
            flag: OBJECT_FLAG_ACTIVE,
            pos: [-22900, -3600, -13000],
            be_flg: 0x85,
            atd2: ObjectAtd {
                ofs: [0, -900, 0],
                at_w: 432,
                at_h: 900,
                at_d: 432,
            },
            ..ObjectRecord::default()
        })
    }

    /// Room 203's box (`Id` 2, `Be_flg` 0x181), turned a quarter, at `z`:
    /// its box is 600 by 675 about `(x, z + 50)`, its top at -1800.
    pub(crate) fn box_203(z: i32) -> ObjectRecord {
        placed(ObjectRecord {
            flag: OBJECT_FLAG_ACTIVE,
            pos: [-18673, 0, z],
            rotation: [0, -1024, 0],
            be_flg: 0x181,
            id: 2,
            atd2: ObjectAtd {
                ofs: [50, -900, 0],
                at_w: 675,
                at_h: 900,
                at_d: 600,
            },
            ..ObjectRecord::default()
        })
    }

    /// Where `box_203.txt`'s push leaves the box: its box's centre at z
    /// -25186.
    pub(crate) const BOX_Z: i32 = -25236;
    pub(crate) const BOX_AT_Z: i32 = BOX_Z + 50;

    #[test]
    fn omd_in_check_takes_both_edges_and_the_box_in_height() {
        let obj = box_203(BOX_Z);
        assert_eq!(obj.at, [-18673, -900, BOX_AT_Z]);
        assert!(omd_in_check(
            [-18673 + 600, 0, BOX_AT_Z + 675],
            &obj,
            0,
            false
        ));
        assert!(!omd_in_check([-18673 + 601, 0, BOX_AT_Z], &obj, 0, false));
        assert!(omd_in_check([-18673 + 601, 0, BOX_AT_Z], &obj, 1, false));
        // In height: below the top, down to the bottom.
        assert!(!omd_in_check([-18673, -1800, BOX_AT_Z], &obj, 0, true));
        assert!(omd_in_check([-18673, -1799, BOX_AT_Z], &obj, 0, true));
        assert!(omd_in_check([-18673, 0, BOX_AT_Z], &obj, 0, true));
        assert!(!omd_in_check([-18673, 1, BOX_AT_Z], &obj, 0, true));
    }

    #[test]
    fn the_ground_takes_an_objects_top() {
        let objects = [box_203(BOX_Z)];
        let over = sca_ck_hit(None, &objects, [-18673, -1800, BOX_AT_Z], 0, 0xFF);
        assert_eq!((over.height, over.blocked), (-1800, false));
        // Grown by the reach, both edges in.
        let edge = [-18673 + 600 + 450, -1800, BOX_AT_Z];
        assert_eq!(sca_ck_hit(None, &objects, edge, 450, 0xFF).height, -1800);
        let past = [-18673 + 601 + 450, -1800, BOX_AT_Z];
        assert_eq!(sca_ck_hit(None, &objects, past, 450, 0xFF).height, 0);
        // A point inside the box is under a ceiling, its ground just above it.
        let inside = sca_ck_hit(None, &objects, [-18673, -1000, BOX_AT_Z], 0, 0xFF);
        assert_eq!(
            (inside.height, inside.blocked, inside.ceiling),
            (-1001, true, -1800)
        );
        // With no objects, the records' own answer.
        assert_eq!(
            sca_ck_hit(None, &[], [-18673, -1800, BOX_AT_Z], 0, 0xFF).height,
            0
        );
        // An object out of play is no ground.
        let mut gone = objects;
        gone[0].be_flg &= !1;
        assert_eq!(
            sca_ck_hit(None, &gone, [-18673, -1800, BOX_AT_Z], 0, 0xFF).height,
            0
        );
    }

    #[test]
    fn oma_front_ck_reaches_735_and_up_to_38_degrees_off_square() {
        let obj = box_203(BOX_Z);
        // `box_203`'s climb: 1126 from the box's centre, facing -z.
        let pos = [-18700, 0, BOX_AT_Z + 1126];
        assert!(oma_front_ck(pos, 1024, 450, &obj));
        assert!(oma_front_ck(pos, 1024 + 0x180, 450, &obj), "34 degrees");
        assert!(!oma_front_ck(pos, 1024 + 0x1C0, 450, &obj), "39 degrees");
        assert!(!oma_front_ck(pos, 3072, 450, &obj), "facing away");
        // The arm reaches 547 short of the far side: 735 + 547 = 1282.
        assert!(oma_front_ck([-18700, 0, BOX_AT_Z + 1282], 1024, 450, &obj));
        assert!(!oma_front_ck([-18700, 0, BOX_AT_Z + 1283], 1024, 450, &obj));
        // Across, the player's own position stays within 472 of the centre.
        assert!(oma_front_ck(
            [-18673 + 472, 0, BOX_AT_Z + 1126],
            1024,
            450,
            &obj
        ));
        assert!(!oma_front_ck(
            [-18673 + 473, 0, BOX_AT_Z + 1126],
            1024,
            450,
            &obj
        ));
    }

    #[test]
    fn oma_on_check_wants_a_climbable_object_on_the_players_floor() {
        let pos = [-18700, 0, BOX_AT_Z + 1126];
        let objects = [statue_10c(), box_203(BOX_Z)];
        assert_eq!(oma_on_check(&objects, 0, None, pos, 1024, 450), Some(1));
        assert_eq!(oma_on_check(&objects, 1, None, pos, 1024, 450), None);
        assert_eq!(oma_on_check(&objects, 0, Some(1), pos, 1024, 450), None);
        // 10C's statues and 216's van (`Be_flg` 0x81) can't be climbed.
        let mut van = box_203(BOX_Z);
        van.be_flg = 0x81;
        assert_eq!(oma_on_check(&[van], 0, None, pos, 1024, 450), None);
    }

    #[test]
    fn oma_get_on_om_wants_the_top_and_the_box_within_its_inner_edges() {
        let objects = [box_203(BOX_Z)];
        let on = |pos: [i32; 3]| oma_get_on_om(&objects, &leon_at(pos, pos), Some(7));
        assert_eq!(on([-18673, -1800, BOX_AT_Z]), Some(0));
        assert_eq!(on([-18673 + 375, -1800, BOX_AT_Z - 450]), Some(0));
        assert_eq!(
            on([-18673 + 376, -1800, BOX_AT_Z]),
            Some(7),
            "else the current"
        );
        assert_eq!(on([-18673, -1800, BOX_AT_Z - 451]), Some(7));
        assert_eq!(on([-18673, -1799, BOX_AT_Z]), Some(7), "not at the top");
        let mut statue = box_203(BOX_Z);
        statue.be_flg = 0x85;
        assert_eq!(
            oma_get_on_om(&[statue], &leon_at([-18673, -1800, BOX_AT_Z], [0; 3]), None),
            None
        );
    }

    #[test]
    fn oma_pull_puts_a_player_who_steps_off_back_on_the_edge() {
        let objects = [box_203(BOX_Z)];
        // `box_203`: walking -z on the top, Leon stops at -25636.
        let edge = BOX_AT_Z - 450;
        let mut leon = leon_at([-18700, -1800, edge - 4], [-18700, -1800, edge + 76]);
        assert_eq!(oma_pull(&objects, &mut leon, 0, Some(0)), Some(0));
        assert_eq!(leon.pos, [-18700, -1800, edge]);
        assert_eq!(leon.at[2], edge, "the box moves with the body");
        // Outside last frame too: the climb's approach isn't pulled.
        let mut leon = leon_at([-18700, -1800, edge - 4], [-18700, -1800, edge - 2]);
        oma_pull(&objects, &mut leon, 0, Some(0));
        assert_eq!(leon.pos[2], edge - 4);
        // A box of the same height far off, behind him, or off to the side
        // takes no part: the step is pulled back.
        let next = box_203(BOX_Z - 1350);
        for next in [
            box_203(BOX_Z - 3000),
            box_203(BOX_Z + 1350),
            ObjectRecord {
                at: [next.at[0] + 2000, next.at[1], next.at[2]],
                ..next
            },
        ] {
            let mut leon = leon_at([-18700, -1800, edge - 4], [-18700, -1800, edge + 76]);
            assert_eq!(
                oma_pull(&[objects[0], next], &mut leon, 0, Some(0)),
                Some(0)
            );
            assert_eq!(leon.pos, [-18700, -1800, edge]);
        }
    }

    /// Two of room 306's boxes (900 square, tops at -5400) side by side
    /// along x, 1800 apart: a bridge.
    fn bridge() -> [ObjectRecord; 2] {
        [crate_306(-20617, -26081), crate_306(-22417, -26081)]
    }

    /// One of room 306's boxes, at `x`, `z`.
    fn crate_306(x: i32, z: i32) -> ObjectRecord {
        placed(ObjectRecord {
            flag: OBJECT_FLAG_ACTIVE,
            pos: [x, -3600, z],
            be_flg: 0x181,
            id: 2,
            atd2: ObjectAtd {
                ofs: [0, -900, 0],
                at_w: 900,
                at_h: 900,
                at_d: 900,
            },
            ..ObjectRecord::default()
        })
    }

    #[test]
    fn oma_pull_hands_the_player_over_to_the_next_box() {
        let objects = bridge();
        // Walking -x across the gap from box 0's top onto box 1's: box 0's
        // inner edge is at -20617 - 675.
        let edge = -20617 - 675;
        let mut leon = leon_at([edge - 10, -5400, -26081], [edge + 30, -5400, -26081]);
        let on = oma_pull(&objects, &mut leon, 0, Some(0));
        // Past box 0's edge onto the seam with box 1, both tops under the
        // player: not pulled back, still on box 0.
        assert_eq!(leon.pos, [edge - 10, -5400, -26081]);
        assert_eq!(on, Some(0));
        // With no box next to it, the same step is pulled back.
        let mut leon = leon_at([edge - 10, -5400, -26081], [edge + 30, -5400, -26081]);
        assert_eq!(oma_pull(&objects[..1], &mut leon, 0, Some(0)), Some(0));
        assert_eq!(leon.pos, [edge, -5400, -26081]);
        // Off the bridge's side (z) at the seam: `Oma_pull_hosei_z` puts the
        // player back on box 0's side edge, and x stays past its end.
        let side = -26081 + 675;
        let mut leon = leon_at([edge - 10, -5400, side + 10], [edge + 30, -5400, side - 30]);
        oma_pull(&objects, &mut leon, 0, Some(0));
        assert_eq!(leon.pos, [edge - 10, -5400, side]);
        // Far enough that box 1 takes the player: its own top.
        let mut leon = leon_at([-22417 + 600, -5400, -26081], [-22417 + 640, -5400, -26081]);
        assert_eq!(oma_pull(&objects, &mut leon, 0, Some(0)), Some(1));
    }

    /// `Om_move_box`'s ground at its own `Atd`: an object before it in the
    /// table sees last tick's box, one after it the box `Oma_set_ofs` placed.
    #[test]
    fn sca_ck_hit_own_moves_the_point_at_the_object_itself() {
        let mut fallen = crate_306(-20617, -26081);
        // Last tick's box, 10000 off in x.
        fallen.at[0] = -10617;
        // A pillar 2000 high (top -7600) around the old box.
        let mut pillar = crate_306(-10617, -26081);
        pillar.atd2.ofs[1] = -2000;
        pillar.atd2.at_h = 2000;
        let pillar = placed(pillar);
        let before = sca_ck_hit_own(None, &[pillar, fallen], 1, 450, 0x4000);
        assert_eq!(before.ceiling, -7600, "the pillar holds the old point");
        assert_eq!(before.height, -4501);
        let after = sca_ck_hit_own(None, &[fallen, pillar], 0, 450, 0x4000);
        assert_eq!(after.ceiling, -5400, "only the box itself");
        assert_eq!(after.height, -4501);
    }

    /// `Oma_pull`'s second loop: room 306's boxes as a bridge along z.
    #[test]
    fn oma_pull_hands_the_player_over_along_z() {
        let objects = [crate_306(-20617, -26081), crate_306(-20617, -27881)];
        // Walking -z past box 0's inner edge onto the seam, both tops under
        // the player: not pulled back.
        let edge = -26081 - 675;
        let mut leon = leon_at([-20617, -5400, edge - 10], [-20617, -5400, edge + 30]);
        assert_eq!(oma_pull(&objects, &mut leon, 0, Some(0)), Some(0));
        assert_eq!(leon.pos, [-20617, -5400, edge - 10]);
        // Alone, box 0 pulls the same step back.
        let mut leon = leon_at([-20617, -5400, edge - 10], [-20617, -5400, edge + 30]);
        assert_eq!(oma_pull(&objects[..1], &mut leon, 0, Some(0)), Some(0));
        assert_eq!(leon.pos, [-20617, -5400, edge]);
        // Far enough that box 1 takes the player.
        let mut leon = leon_at([-20617, -5400, -27881 + 600], [-20617, -5400, -27881 + 640]);
        assert_eq!(oma_pull(&objects, &mut leon, 0, Some(0)), Some(1));
    }

    /// `bVar10 == 1`: the player is within box 0's top across the seam but
    /// not box 1's, and was already past the edge last frame. The first loop
    /// puts z `reach_z` inside box 1's edge (`Oma_pull_hosei_z` from its
    /// `Atd Z`), the second x inside box 1's (`_x`).
    #[test]
    fn oma_pull_puts_a_player_off_the_next_boxs_side_back_on_it() {
        // Along x, box 1 400 further +z: 499 -z of box 0's centre is 899
        // from box 1's, inside its box but not its top.
        let objects = [crate_306(-20617, -26081), crate_306(-22417, -25681)];
        let edge = -20617 - 675;
        let mut leon = leon_at([edge - 10, -5400, -26580], [edge - 5, -5400, -26580]);
        assert_eq!(oma_pull(&objects, &mut leon, 0, Some(0)), Some(0));
        assert_eq!(leon.pos, [edge - 10, -5400, -25681 - 675]);
        assert_eq!(leon.at[2], -25681 - 675, "the box moves with the body");
        // Along z, box 1 400 further +x.
        let objects = [crate_306(-20617, -26081), crate_306(-20217, -27881)];
        let edge = -26081 - 675;
        let mut leon = leon_at([-21116, -5400, edge - 10], [-21116, -5400, edge - 5]);
        assert_eq!(oma_pull(&objects, &mut leon, 0, Some(0)), Some(0));
        assert_eq!(leon.pos, [-20217 - 675, -5400, edge - 10]);
    }

    #[test]
    fn oma_ob_pull2_draws_the_player_in_by_at_most_the_step() {
        let obj = box_203(BOX_Z);
        // `box_203`'s climb, at rest 1126 from the centre: 4 a frame.
        let mut leon = leon_at([-18700, 0, BOX_AT_Z + 1126], [0; 3]);
        oma_ob_pull2(&mut leon, &obj, 4);
        assert_eq!(leon.pos, [-18700, 0, BOX_AT_Z + 1122]);
        oma_ob_pull2(&mut leon, &obj, 1000);
        assert_eq!(leon.pos, [-18700, 0, BOX_AT_Z + 450], "to the inner edge");
        oma_ob_pull2(&mut leon, &obj, 1000);
        assert_eq!(leon.pos, [-18700, 0, BOX_AT_Z + 450], "inside: no pull");
        let mut leon = leon_at([-18673 - 1000, 0, BOX_AT_Z], [0; 3]);
        oma_ob_pull2(&mut leon, &obj, 0x30);
        assert_eq!(leon.pos[0], -18673 - 1000 + 0x30);
    }

    #[test]
    fn an_object_on_an_upper_floor_holds_the_player_out_not_on_top() {
        // The `p10c4` probe: Leon walks east into statue 1 on floor 2. With the
        // object's `Old_y2` taken as 0 he was put on top of it, at y -5400.
        let mut statue = statue_10c();
        let rest = -22900 - 432 - 450 - 1;
        let mut leon = leon_at([rest + 40, -3600, -13000], [rest, -3600, -13000]);
        assert!(oma_ck_oba(&mut leon, &mut statue, Oma::Hold));
        assert_eq!(leon.pos, [rest, -3600, -13000]);
        assert_eq!(
            statue.pos,
            [-22900, -3600, -13000],
            "mode 0 moves only the player"
        );
    }

    #[test]
    fn a_push_moves_the_object_by_the_players_step_into_it() {
        // Leon on the +z face, one step of 40 into the box, walking -z.
        let mut statue = statue_10c();
        let rest = -13000 + 432 + 450 + 1;
        let mut leon = leon_at([-22905, -3600, rest - 40], [-22905, -3600, rest]);
        assert!(oma_ck_oba(&mut leon, &mut statue.clone(), Oma::Touch));
        assert_eq!(leon.pos[2], rest - 40, "mode 2 moves nothing");
        assert!(oma_ck_oba(&mut leon, &mut statue, Oma::Push));
        assert_eq!(statue.pos, [-22900, -3600, -13040]);
        assert_eq!(statue.at, [-22900, -4500, -13040]);
        assert_eq!(leon.pos[2], rest - 40);
        // At rest one unit outside, it touches nothing.
        let mut leon = leon_at([-22905, -3600, rest], [-22905, -3600, rest]);
        assert!(!oma_ck_oba(&mut leon, &mut statue_10c(), Oma::Touch));
    }

    #[test]
    fn oma_ck_front_needs_the_player_nearly_square() {
        let statue = statue_10c();
        let rest = -13000 + 432 + 450 + 1;
        // Square on the +z face, facing -z (1024).
        assert!(oma_ck_front([-22905, -3600, rest], 1024, 450, 450, &statue));
        // 45 degrees off.
        assert!(!oma_ck_front(
            [-22905, -3600, rest],
            1024 + 512,
            450,
            450,
            &statue
        ));
        // Facing away.
        assert!(!oma_ck_front(
            [-22905, -3600, rest],
            3072,
            450,
            450,
            &statue
        ));
        // At a corner: outside both W - 128 and D - 128 of its centre.
        assert!(!oma_ck_front(
            [-22900 + 400, -3600, -13000 + 400],
            1024,
            450,
            450,
            &statue
        ));
    }

    #[test]
    fn oma_ck_om_moves_the_pushed_object_out_of_the_other() {
        let other = statue_10c();
        let mut pushed = placed(ObjectRecord {
            pos: [-22900, -3600, -13000 + 800],
            ..statue_10c()
        });
        assert!(oma_ck_om(&other, &mut pushed));
        assert_eq!(pushed.pos, [-22900, -3600, -13000 + 865]);
        assert_eq!(pushed.at[2], -13000 + 865);
        let mut apart = placed(ObjectRecord {
            pos: [-22900, -3600, -13000 + 865],
            ..statue_10c()
        });
        assert!(!oma_ck_om(&other, &mut apart));
    }

    fn wall(x: i16, z: i16, width: u16, depth: u16, shape: u16) -> crate::state::ScaRect {
        crate::state::ScaRect {
            x,
            z,
            width,
            depth,
            id: 0xFC80 | shape,
            kind: 0xF,
            floor: 0x1F,
        }
    }

    #[test]
    fn sca_ck_hit_om_counts_a_records_low_edge_not_its_high_edge() {
        let mut sca = crate::state::Sca::default();
        // The east wall of 10C's hall, x -16560 up.
        sca.records.push(wall(-16560, -19340, 5700, 7340, 0));
        let mut statue = statue_10c();
        statue.floor = 2;
        statue.pos[0] = -16992;
        assert_eq!(
            sca_ck_hit_om(&statue, &sca, 0),
            SCA_HIT_WALL,
            "touching x -16560"
        );
        statue.pos[0] = -16993;
        assert_eq!(sca_ck_hit_om(&statue, &sca, 0), 0);
        // Its high edge, x -10860: the box reaching it doesn't count.
        statue.pos[0] = -10860 + 432;
        assert_eq!(sca_ck_hit_om(&statue, &sca, 0), 0);
        statue.pos[0] = -10860 + 431;
        assert_eq!(sca_ck_hit_om(&statue, &sca, 0), SCA_HIT_WALL);
        // Another floor, an excluded id, `Be_flg & 8`, a hole.
        statue.floor = 5;
        assert_eq!(sca_ck_hit_om(&statue, &sca, 0), 0);
        statue.floor = 2;
        assert_eq!(sca_ck_hit_om(&statue, &sca, 0x80), 0);
        assert_eq!(
            sca_ck_hit_om(
                &ObjectRecord {
                    be_flg: 0x8D,
                    ..statue
                },
                &sca,
                0
            ),
            0
        );
        sca.records[0].id |= 10;
        assert_eq!(sca_ck_hit_om(&statue, &sca, 0), SCA_HIT_HOLE);
    }

    #[test]
    fn om_move_takes_the_floor_from_the_height() {
        assert_eq!(floor_of_height(0), 0);
        assert_eq!(floor_of_height(-1799), 0);
        assert_eq!(floor_of_height(-1800), 1);
        assert_eq!(floor_of_height(-3600), 2);
        assert_eq!(floor_of_height(-5400), 3);
        assert_eq!(floor_of_height(100), 0);
    }

    fn operands(values: &[i64]) -> Vec<Operand> {
        values
            .iter()
            .map(|&value| Operand {
                value,
                target: None,
            })
            .collect()
    }

    /// The 23 decoded operand bytes of one `obj` record.
    fn obj_operands(model: u8, flag: u8, parent: u8) -> Vec<Operand> {
        let mut values = vec![
            i64::from(model),
            i64::from(flag),
            i64::from(parent),
            100,    // X
            -200,   // Y
            300,    // Z
            0x1234, // entry flags
        ];
        values.extend([0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
        values.extend([0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00]);
        operands(&values)
    }

    fn table(slots: usize) -> ObjectTable {
        ObjectTable::new(slots)
    }

    #[test]
    fn no_model_marks_the_slots_below_the_count_with_no_model() {
        let asset = |pair_index| ObjectAsset {
            pair_index,
            hd_name: None,
            turned_cells: 0,
            redrawn_cells: Vec::new(),
            colour_rows: None,
            model: crate::model::Tmd::default(),
            texture: crate::model::Texture8 {
                width: 0,
                height: 0,
                indices: Vec::new(),
                palettes: Vec::new(),
                stp: Vec::new(),
            },
        };
        // Room 206's table: seven slots, with models in 0, 1, 5 and 6.
        let room = crate::state::RoomState {
            re2_object_count: 7,
            object_models: [0, 1, 5, 6].into_iter().map(asset).collect(),
            ..crate::state::RoomState::default()
        };
        let mut objects = table(32);
        objects.set_no_model(&room);
        assert_eq!(objects.no_model, 0b1_1100);
        objects.reset(32);
        assert_eq!(objects.no_model, 0b1_1100, "the init's second pass");
        objects.set_no_model(&crate::state::RoomState::default());
        assert_eq!(objects.no_model, 0);
    }

    /// Slots in a row with the same texture have the first's. A slot with no
    /// model or another texture ends the row.
    #[test]
    fn slots_in_a_row_with_one_texture_have_the_firsts() {
        let asset = |(pair_index, texel)| ObjectAsset {
            pair_index,
            hd_name: None,
            turned_cells: 0,
            redrawn_cells: Vec::new(),
            colour_rows: None,
            model: crate::model::Tmd::default(),
            texture: crate::model::Texture8 {
                width: 1,
                height: 1,
                indices: vec![texel],
                palettes: Vec::new(),
                stp: Vec::new(),
            },
        };
        let models = [(0, 1), (1, 1), (3, 1), (4, 2), (5, 1), (6, 1)];
        let room = crate::state::RoomState {
            re2_object_count: 7,
            object_models: models.into_iter().map(asset).collect(),
            ..crate::state::RoomState::default()
        };
        let mut objects = table(32);
        objects.set_no_model(&room);
        assert_eq!(objects.texture_owners, [0, 0, 2, 3, 4, 5, 5]);
    }

    #[test]
    fn object_table_records_one_row_per_declared_slot_and_clears() {
        let mut objects = table(3);
        assert_eq!(objects.records.len(), 3);
        assert_eq!(objects.built, 0);

        let id = RoomId {
            stage: 1,
            room: 0,
            player_flag: 0,
            mansion2: false,
        };
        assert!(objects.build(&obj_operands(1, OBJECT_FLAG_ACTIVE, 0xFF), id));
        assert_eq!(objects.built, 1);

        objects.reset(5);
        assert_eq!(objects.records.len(), 5);
        assert_eq!(objects.built, 0);
        // What the room built is gone; only the slots' leftovers stay.
        assert!(
            objects
                .records
                .iter()
                .all(|record| record.flag == 0 && record.be_flg == 0 && record.model == 0)
        );
    }

    #[test]
    fn a_room_load_keeps_each_slots_old_boxes_count_and_area() {
        let mut objects = table(3);
        let record = &mut objects.records[1];
        record.pos = [5, 6, 7];
        record.be_flg = 0x85;
        record.old = [1, 2, 3];
        record.old2 = [4, 5, 6];
        record.push_cnt = 7;
        record.at_sce_no = 2;
        record.sca_old = [8, 9];
        record.rotation = [0, 1024, 0];
        record.floor = 2;
        // Through a room with one slot, into one with three.
        objects.reset(1);
        objects.reset(3);
        let record = objects.records[1];
        assert_eq!(record.old, [1, 2, 3]);
        assert_eq!(record.old2, [4, 5, 6]);
        assert_eq!(record.push_cnt, 7);
        assert_eq!(record.at_sce_no, 2);
        assert_eq!(record.sca_old, [8, 9]);
        // `Obj_model_set` writes the place of a slot the room builds, and
        // the original's trace shows the last room's in one it doesn't.
        assert_eq!(record.pos, [5, 6, 7]);
        assert_eq!(record.rotation, [0, 1024, 0]);
        assert_eq!(record.floor, 2);
        assert_eq!(record.be_flg, 0, "the rest starts again");
        assert_eq!(objects.records[0], ObjectRecord::default());
        assert_eq!(table(3).records[1], ObjectRecord::default(), "a new game");
    }

    #[test]
    fn obj_maps_every_operand_field() {
        let id = RoomId {
            stage: 1,
            room: 0,
            player_flag: 0,
            mansion2: false,
        };
        let mut objects = table(2);
        // Slot 1, push-grunt bit 0x40 set, texture bit 0x80 set.
        let model = 0x80 | 0x40 | 1;
        assert!(objects.build(&obj_operands(model, 0x05, 0xFE), id));

        let record = objects.record(1).unwrap();
        assert_eq!(record.model, 0x40 | 1);
        assert_eq!(record.flag, 0x05);
        assert_eq!(record.parent, 0xFE);
        assert_eq!(record.pos, [100, -200, 300]);
        assert_eq!(record.committed, [100, -200, 300]);
        assert_eq!(record.entry_flags, 0x1234);
        assert_eq!(record.rotation, [0, 0x1234, 0]);
        assert_eq!(record.rotation_rollback, [0, 0x1234, 0]);
        assert_eq!(
            record.probe,
            [
                [0x2211u16 as i16, 0x4433u16 as i16],
                [0x6655u16 as i16, 0x8877u16 as i16]
            ]
        );
        assert_eq!(record.radius, 0xAA99u16 as i16);
        assert_eq!(
            record.half_extents,
            [0xEEDDu16 as i16, 0xCCBBu16 as i16, 0x00FF]
        );
        assert_eq!(record.extent_word, 0xCCBB);
        assert_eq!(record.asset, Some(1));
        assert_eq!(record.push_counter, 0);
        assert_eq!(record.tint, [0; 3]);
        assert_eq!(record.light_scale, 0);
        assert_eq!(record.blend_override, None);
        assert_eq!(objects.record(0).unwrap(), &ObjectRecord::default());
    }

    #[test]
    fn obj_arms_the_water_tank_blend_override() {
        // Stage 2F room 0x0A slot 1 is the water tank's surface:
        // `cmd_omodel_set` arms `DAT_004d2be0 = 0x30` just before binding the
        // TMD, and the return stage (7, the same room) does the same. Every
        // other build carries no override.
        let override_for = |stage: u8, room: u8, slot: u8| {
            let id = RoomId {
                stage,
                room,
                player_flag: 0,
                mansion2: false,
            };
            let mut objects = table(3);
            assert!(objects.build(&obj_operands(slot, 1, 0xFF), id));
            objects.record(usize::from(slot)).unwrap().blend_override
        };
        assert_eq!(override_for(2, 0x0A, 1), Some(0x30));
        assert_eq!(override_for(7, 0x0A, 1), Some(0x30));
        assert_eq!(override_for(2, 0x0A, 0), None);
        assert_eq!(override_for(2, 0x0A, 2), None);
        assert_eq!(override_for(2, 0x0B, 1), None);
        assert_eq!(override_for(1, 0x0A, 1), None);
    }

    #[test]
    fn obj_ignores_out_of_range_slots_without_counting() {
        let id = RoomId {
            stage: 1,
            room: 0,
            player_flag: 0,
            mansion2: false,
        };
        let mut objects = table(2);
        assert!(!objects.build(&obj_operands(0x3F, 1, 0), id));
        assert_eq!(objects.built, 0);
        assert!(objects.build(&obj_operands(1, 1, 0), id));
        assert_eq!(objects.built, 1);
    }

    #[test]
    fn obj_position_overrides_match_the_room_slots() {
        let build = |stage: u8, room: u8, player_flag: u8, slot: u8| {
            // The original's numbering: stage 7 is the second visit's 2F.
            let id = RoomId::from_original(
                (u16::from(stage) << 12) | (u16::from(room) << 4) | u16::from(player_flag),
            )
            .unwrap();
            let mut objects = table(2);
            let mut values = vec![i64::from(slot), 1, 0xFF, 100, -200, 300, 0];
            values.extend([0; 16]);
            assert!(objects.build(&operands(&values), id));
            objects.record(usize::from(slot)).unwrap().pos
        };

        assert_eq!(build(4, 0x03, 0, 0), [100 + 0x1E, -210, 300 + 0x82]);
        assert_eq!(build(4, 0x03, 0, 1), [100, -200, 300]);
        assert_eq!(build(4, 0x0F, 0, 0), [100, -200 - 0x15E, 300]);
        assert_eq!(build(1, 0x05, 1, 1), [100, -5, 300]);
        assert_eq!(build(1, 0x05, 0, 1), [100, -200, 300]);
        assert_eq!(build(2, 0x0B, 0, 0), [100, -200, 310]);
        assert_eq!(build(2, 0x0B, 0, 1), [100, -200, 300 - 0x28]);
        assert_eq!(build(7, 0x0B, 0, 0), [100, -200, 310]);
    }

    #[test]
    fn objtbl_b_set_writes_the_flag_byte_and_special_cases_the_water_tank() {
        let id = RoomId {
            stage: 1,
            room: 0,
            player_flag: 0,
            mansion2: false,
        };
        let mut objects = table(6);
        objects.record_mut(0).unwrap().flag = 0x01;
        assert!(objects.set_flag(&operands(&[0, 0, 0x80]), id));
        assert_eq!(objects.record(0).unwrap().flag, 0x80);
        // Item table (1) is a typed no-op.
        assert!(!objects.set_flag(&operands(&[1, 0, 0x40]), id));
        assert_eq!(objects.record(0).unwrap().flag, 0x80);
        // An unknown table is a no-op too.
        assert!(!objects.set_flag(&operands(&[2, 0, 0]), id));

        let water_tank = RoomId {
            stage: 4,
            room: 0x0D,
            player_flag: 0,
            mansion2: false,
        };
        assert!(objects.set_flag(&operands(&[0, 5, 0x40]), water_tank));
        assert_eq!(objects.record(5).unwrap().flag, 0);
        // The same write outside the water tank applies the value.
        assert!(objects.set_flag(&operands(&[0, 5, 0x40]), id));
        assert_eq!(objects.record(5).unwrap().flag, 0x40);
    }

    #[test]
    fn ck_anim_compares_every_mode() {
        let mut objects = table(1);
        objects.record_mut(0).unwrap().push_counter = 10;
        let check = |mode: i64, value: i64| objects.compare_counter(&operands(&[0, mode, value]));

        assert!(check(0, 10));
        assert!(!check(0, 11));
        assert!(check(1, 9));
        assert!(!check(1, 10));
        assert!(check(2, 10));
        assert!(!check(2, 11));
        assert!(check(3, 11));
        assert!(!check(3, 10));
        assert!(check(4, 10));
        assert!(!check(4, 9));
        assert!(check(5, 9));
        assert!(!check(5, 10));
        assert!(!check(6, 10));
        assert!(!objects.compare_counter(&operands(&[1, 0, 10])));
    }

    #[test]
    fn eml_rot_writes_only_an_active_record() {
        let mut objects = table(2);
        objects.record_mut(1).unwrap().flag = 1;
        objects.record_mut(1).unwrap().rotation = [1, 2, 3];

        assert!(objects.rotate(&operands(&[0x80 | 1, 0x1111, 0x2222])));
        assert_eq!(objects.record(1).unwrap().rotation, [0x1111, 2, 0x2222]);

        // An inactive record keeps its rotation.
        assert!(!objects.rotate(&operands(&[0x80, 0x3333, 0x4444])));
        assert_eq!(objects.record(0).unwrap().rotation, [0, 0, 0]);

        // A selector below 0x8000 names the item table; a typed no-op.
        assert!(!objects.rotate(&operands(&[1, 0x5555, 0x6666])));
        assert_eq!(objects.record(1).unwrap().rotation, [0x1111, 2, 0x2222]);
    }

    #[test]
    fn eml_pos_reads_the_index_from_the_first_operand_byte() {
        let mut objects = table(2);
        objects.record_mut(1).unwrap().flag = 0;
        assert!(objects.transform(&operands(&[1, 0x10, -0x20, 0x30, -100, 200, -300])));
        let record = objects.record(1).unwrap();
        assert_eq!(record.rotation, [0x10, -0x20, 0x30]);
        assert_eq!(record.pos, [-100, 200, -300]);
        assert_eq!(record.committed, [-100, 200, -300]);
        // The rotation is written even on an inactive record.
        assert_eq!(objects.record(1).unwrap().flag, 0);
    }

    #[test]
    fn rebuild_composes_rotation_and_position() {
        let mut objects = table(1);
        objects.record_mut(0).unwrap().pos = [10, 20, 30];
        objects.record_mut(0).unwrap().rotation = [0, 0, 0];
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [crate::state::Light::default(); 3],
        };
        let matrix = rebuild(objects.record(0).unwrap(), &lighting);
        assert_eq!(matrix.t, [10, 20, 30]);
        // The trig tables saturate, so a zero triple is near-identity.
        assert_eq!(matrix.r[0][0], 4095);
        assert_eq!(matrix.r[1][1], 4095);
        assert_eq!(matrix.r[2][2], 4095);
    }

    #[test]
    fn world_matrix_composes_the_sca_parent_chain() {
        let mut objects = table(2);
        // Slot 0 faces +90 degrees (0x400), so its +X axis points at -Z.
        objects.record_mut(0).unwrap().pos = [100, 0, 0];
        objects.record_mut(0).unwrap().rotation = [0, 0x400, 0];
        objects.record_mut(1).unwrap().pos = [50, 0, 0];
        objects.record_mut(1).unwrap().parent = 0x00;

        let world = world_matrix(&objects, 1, [0, 0, 0], 0);
        // The saturated trig tables give 49.98 -> 49, not exactly 50.
        assert_eq!(world.t, [100, 0, -49]);
        // The child inherits the parent's rotation (the 4.12 product truncates
        // the saturated identity 4095 to 4094).
        assert_eq!(world.r, [[0, 0, 4094], [0, 4094, 0], [-4094, 0, 0]]);

        // A player parent resolves against the player's entity transform.
        objects.record_mut(1).unwrap().parent = 0xFE;
        objects.record_mut(1).unwrap().pos = [10, 0, 0];
        let world = world_matrix(&objects, 1, [1000, 0, 2000], 0);
        assert_eq!(world.t, [1009, 0, 2000]);

        // No parent and a missing record both fall back to the local matrix.
        objects.record_mut(1).unwrap().parent = 0xFF;
        objects.record_mut(1).unwrap().pos = [7, 8, 9];
        assert_eq!(world_matrix(&objects, 1, [0, 0, 0], 0).t, [7, 8, 9]);
        assert_eq!(world_matrix(&objects, 9, [0, 0, 0], 0).t, [0, 0, 0]);
    }

    #[test]
    fn collision_edit_rewrites_the_box_and_flag_nibble() {
        let mut room = RoomState::default();
        room.collision.quadrants[0].push(crate::state::CollisionRect {
            x_max: 1,
            z_max: 2,
            x_min: 3,
            z_min: 4,
            kind: 5,
            flags: 0xF123,
        });
        let edit = collision_edit(&operands(&[0, 0, 0x05, 0x11, 0x22, 0x33, 0x44]));
        assert_eq!(
            edit,
            CollisionEdit {
                list: 0,
                index: 0,
                flags: 0x05,
                zone: [0x11, 0x22, 0x33, 0x44],
            }
        );
        assert!(edit.apply(&mut room));
        let record = &room.collision.quadrants[0][0];
        assert_eq!(record.x_min, 0x11);
        assert_eq!(record.z_min, 0x22);
        assert_eq!(record.x_max, 0x33);
        assert_eq!(record.z_max, 0x44);
        assert_eq!(record.flags, 0xF523);

        // A zero flag byte leaves the flags alone.
        let edit = collision_edit(&operands(&[0, 0, 0, 1, 2, 3, 4]));
        assert!(edit.apply(&mut room));
        assert_eq!(room.collision.quadrants[0][0].flags, 0xF523);

        // Out-of-range targets are refused.
        let edit = collision_edit(&operands(&[0, 9, 0, 0, 0, 0, 0]));
        assert!(!edit.apply(&mut room));
        let edit = collision_edit(&operands(&[4, 0, 0, 0, 0, 0, 0]));
        assert!(!edit.apply(&mut room));
    }

    #[test]
    fn camera_edit_rewrites_the_selected_camera() {
        let mut room = RoomState {
            cuts: vec![Default::default(), Default::default()],
            ..RoomState::default()
        };
        room.cuts[1].roll = 9;
        let edit = camera_edit(&operands(&[1, 100, -200, 300, 400, -500, 600, 289]));
        assert_eq!(
            edit,
            CameraEdit {
                index: 1,
                fields: [100, -200, 300, 400, -500, 600, 289],
            }
        );
        assert!(edit.apply(&mut room));
        let cut = &room.cuts[1];
        assert_eq!(cut.pos, [100, -200, 300]);
        assert_eq!(cut.look_at, [400, -500, 600]);
        assert_eq!(cut.fov, 289);
        assert_eq!(cut.roll, 9);
        assert_eq!(room.cuts[0].fov, 0);
        // The lights are not what this writes.
        assert_eq!(room.lights[1], crate::state::Light::default());

        assert!(!camera_edit(&operands(&[4, 0, 0, 0, 0, 0, 0, 0])).apply(&mut room));
    }

    fn collision_record(pos: [i32; 3], extents: [i16; 3]) -> ObjectRecord {
        ObjectRecord {
            flag: OBJECT_FLAG_ACTIVE,
            pos,
            half_extents: extents,
            ..ObjectRecord::default()
        }
    }

    #[test]
    fn chk_entity_slide_pushes_the_entity_out_on_the_shallow_axis() {
        // Object centre 100 to the right, X extents sum 200 and Z sum 300: the
        // overlap is shallower on X, so the entity exits on X to the left.
        let mut obj = collision_record([500, 0, 0], [100, 100, 150]);
        let ent = EntityCollision {
            flag: 0,
            radius: 100,
            height: 500,
            offsets: [0, -500, 0],
            local_offset: [0, 0],
        };
        let mut pos = [400, 0, 0];
        assert_eq!(chk_entity_slide(&mut pos, ent, &mut obj, false), 0);
        // The entity exits to objX - extX = 300.
        assert_eq!(pos, [300, 0, 0]);
        assert_eq!(obj.pos, [500, 0, 0], "mode 0 never moves the object");

        let mut pos = [400, 0, 0];
        assert_eq!(chk_entity_slide(&mut pos, ent, &mut obj, true), 1);
        // entX + extX = 400 + 200 = 600.
        assert_eq!(obj.pos, [600, 0, 0]);
        assert_eq!(pos, [400, 0, 0], "mode 1 leaves the entity alone");
    }

    #[test]
    fn chk_entity_slide_mode_one_anchors_at_the_local_part_offset() {
        // A character whose SCA record centres its volume away from the entity
        // origin (the sprawled corpses carry 0x258 / -0xC8): move-object mode
        // parks the object at entity position + local offset + push.
        let mut obj = collision_record([500, 0, 0], [100, 100, 150]);
        let ent = EntityCollision {
            flag: 0,
            radius: 100,
            height: 500,
            offsets: [0, -500, 0],
            local_offset: [40, -70],
        };
        let mut pos = [400, 0, 0];
        assert_eq!(chk_entity_slide(&mut pos, ent, &mut obj, true), 1);
        // entX + localX + extX = 400 + 40 + 200 = 640.
        assert_eq!(obj.pos, [640, 0, 0]);

        let mut obj = collision_record([0, 0, 140], [200, 100, 100]);
        let ent = EntityCollision {
            flag: 0,
            radius: 100,
            height: 100,
            offsets: [0, -100, 0],
            local_offset: [40, -70],
        };
        let mut pos = [0, 0, 0];
        assert_eq!(chk_entity_slide(&mut pos, ent, &mut obj, true), 1);
        // entZ + localZ + extZ = 0 - 70 + 200 = 130.
        assert_eq!(obj.pos, [0, 0, 130]);
    }

    #[test]
    fn chk_entity_slide_resolves_along_z_when_z_is_shallower() {
        // dx = 300, dz = 10; extX = 200, extZ = 150. |extX*dz| = 2000 <
        // |extZ*dx| = 45000, so the shallower axis is X again. Swap to make Z
        // shallow: dx = 10, dz = 140 with extX = 300, extZ = 150.
        let mut obj = collision_record([10, 0, 140], [200, 100, 100]);
        let ent = EntityCollision {
            flag: 0,
            radius: 100,
            height: 100,
            offsets: [0, -100, 0],
            local_offset: [0, 0],
        };
        let mut pos = [0, 0, 0];
        // |extX*dz| = 300*140 = 42000, |extZ*dx| = 200*10 = 2000 -> Z axis.
        assert_eq!(chk_entity_slide(&mut pos, ent, &mut obj, false), 0);
        // objZ - extZ = 140 - 200 = -60.
        assert_eq!(pos, [0, 0, -60]);
    }

    #[test]
    fn chk_entity_slide_honours_the_flag_bits_and_y_extent() {
        let mut obj = collision_record([100, 0, 0], [100, 100, 100]);
        let mut pos = [100, 0, 0];
        let mut ent = EntityCollision {
            flag: 0x08,
            radius: 50,
            height: 1234,
            offsets: [0, -1234, 0],
            local_offset: [0, 0],
        };
        assert_eq!(chk_entity_slide(&mut pos, ent, &mut obj, false), 0);
        assert_eq!(pos, [100, 0, 0], "a collision-disabled entity never moves");

        ent.flag = 0;
        obj.flag |= OBJECT_FLAG_INTANGIBLE;
        assert_eq!(chk_entity_slide(&mut pos, ent, &mut obj, false), 0);
        obj.flag &= !OBJECT_FLAG_INTANGIBLE;

        // The entity's Y offset lifts the tested centre by its height: with
        // the object 2000 above the entity the boxes miss, without the offset
        // they overlap.
        obj.pos = [100, 1200, 0];
        pos = [0, 0, 0];
        assert_eq!(chk_entity_slide(&mut pos, ent, &mut obj, false), 0);
        assert_eq!(pos, [0, 0, 0], "the height offset lifts the test clear");
        ent.offsets = [0, 0, 0];
        assert_eq!(chk_entity_slide(&mut pos, ent, &mut obj, false), 0);
        assert_ne!(pos, [0, 0, 0], "without the offset the boxes overlap");
    }

    #[test]
    fn chk_obj_slide_parks_the_other_object_one_unit_clear() {
        let mover = collision_record([0, 0, 0], [100, 100, 100]);
        let mut other = collision_record([150, 0, 0], [100, 100, 100]);
        // extX = 200; dx = 150 inside; |extX*dz| = 0 < |extZ*dx| = 30000 -> X.
        assert!(chk_obj_slide(&mover, &mut other));
        assert_eq!(other.pos[0], 201, "dx >= 0 parks at extX + 1");

        let mover = collision_record([0, 0, 0], [100, 100, 100]);
        let mut other = collision_record([-150, 0, 0], [100, 100, 100]);
        assert!(chk_obj_slide(&mover, &mut other));
        assert_eq!(other.pos[0], -201, "dx < 0 parks at -1 - extX");

        // Z axis when X is not penetrating.
        let mover = collision_record([0, 0, 0], [100, 100, 100]);
        let mut other = collision_record([0, 0, 150], [100, 100, 100]);
        assert!(chk_obj_slide(&mover, &mut other));
        assert_eq!(other.pos[2], 201);

        // The 0x08 bit on either record vetoes.
        let mut mover = collision_record([0, 0, 0], [100, 100, 100]);
        mover.flag |= OBJECT_FLAG_NO_COLLISION;
        let mut other = collision_record([0, 0, 0], [100, 100, 100]);
        assert!(!chk_obj_slide(&mover, &mut other));
        assert_eq!(other.pos, [0, 0, 0]);

        // Outside the box: no shove.
        let mover = collision_record([0, 0, 0], [10, 10, 10]);
        let mut other = collision_record([1000, 0, 0], [10, 10, 10]);
        assert!(!chk_obj_slide(&mover, &mut other));
    }

    #[test]
    fn chk_pl_reach_entity_uses_the_470_unit_box_and_side_scratch() {
        let obj = collision_record([400, 0, 0], [100, 100, 100]);
        let probe = chk_pl_reach_entity([0, 0, 0], 0, &obj).unwrap();
        // The probe is (470, 0) and the larger axis zeroes: z stays 0.
        assert_eq!(probe, [469, 0]);

        // Behind the player the first test wraps out.
        let behind = collision_record([-600, 0, 0], [100, 100, 100]);
        assert!(chk_pl_reach_entity([0, 0, 0], 0, &behind).is_none());

        // Farther than the reach plus the extent.
        let far = collision_record([700, 0, 0], [100, 100, 100]);
        assert!(chk_pl_reach_entity([0, 0, 0], 0, &far).is_none());

        // Straight behind the player (0x400 faces -Z): X is zeroed. The GTE
        // scale truncates the 470 toward zero to 469.
        let north = collision_record([0, 0, -400], [50, 100, 100]);
        let probe = chk_pl_reach_entity([0, 0, 0], 0x400, &north).unwrap();
        assert_eq!(probe, [0, -469]);

        // A diagonal probe keeps only its dominant axis (X here).
        let diagonal = collision_record([400, 0, -100], [100, 100, 100]);
        let probe = chk_pl_reach_entity([0, 0, 0], 0x100, &diagonal).unwrap();
        assert_eq!(probe[1], 0);
        assert!(probe[0] > 400, "x probe {probe:?}");
    }

    #[test]
    fn check_climb_object_scans_backwards_and_checks_the_yaw_window() {
        let mut objects = ObjectTable::new(3);
        // Slot 1 is climbable; slot 2 is not active.
        objects.records[1] = collision_record([400, 0, 0], [100, 100, 100]);
        objects.records[1].flag |= OBJECT_FLAG_CLIMBABLE;
        objects.records[1].rotation[1] = 0x800;
        objects.records[0] = collision_record([400, 0, 0], [100, 100, 100]);
        objects.records[0].flag |= OBJECT_FLAG_CLIMBABLE;
        objects.records[0].rotation[1] = 0x800;
        objects.built = 2;

        let candidate = check_climb_object(&objects, [0, 0, 0], 0).unwrap();
        assert_eq!(candidate.slot, 1, "the scan keeps the last built record");
        assert_eq!(candidate.attack_direction, -1, "angle + 0x200 bit clear");

        // Within the +299 window the last record still wins.
        objects.records[1].rotation[1] = 0x800 + 299;
        assert_eq!(check_climb_object(&objects, [0, 0, 0], 0).unwrap().slot, 1);
        objects.records[1].rotation[1] = 0x800 + 300;
        assert_eq!(
            check_climb_object(&objects, [0, 0, 0], 0).unwrap().slot,
            0,
            "300/4096 is outside the window"
        );

        // The far wrap side: exactly 0xED5 is accepted.
        objects.records[1].rotation[1] = (0x800 + 0xED5) as i16;
        assert!(check_climb_object(&objects, [0, 0, 0], 0).is_some());
        objects.records[1].rotation[1] = (0x800 + 0xED5 - 1) as i16;
        assert_eq!(
            check_climb_object(&objects, [0, 0, 0], 0).unwrap().slot,
            0,
            "0xED4 is inside the window"
        );

        // A non-climbable nearer record is skipped.
        objects.records[1].flag &= !OBJECT_FLAG_CLIMBABLE;
        assert_eq!(check_climb_object(&objects, [0, 0, 0], 0).unwrap().slot, 0);

        // Attack direction flips with the facing's half-turn bit. The scan
        // compares the facing turned by 0x800 with the object's yaw, so a
        // player at 0x800 matches yaw 0.
        objects.records[0].pos = [-400, 0, 0];
        objects.records[0].rotation[1] = 0;
        let candidate = check_climb_object(&objects, [0, 0, 0], 0x800).unwrap();
        assert_eq!(candidate.attack_direction, 1);
    }

    #[test]
    fn verify_climb_object_cancels_on_drift() {
        let mut record = collision_record([400, 0, 0], [100, 100, 100]);
        record.rotation[1] = 0x100;
        assert!(verify_climb_object(&record, 0x100));
        assert!(verify_climb_object(&record, 0x100 + 0xED5));
        assert!(!verify_climb_object(&record, 0x100 + 300));
        assert!(!verify_climb_object(&record, 0x100u16.wrapping_sub(300)));
    }

    #[test]
    fn object_shade_defaults_to_white_and_applies_deltas() {
        let mut record = collision_record([0, 0, 0], [1, 1, 1]);
        assert_eq!(record.shade(), [255, 255, 255]);
        record.tint = [-1, -1, -1];
        assert_eq!(record.shade(), [247, 247, 247]);
        record.light_scale = -4;
        assert_eq!(record.shade(), [215, 215, 215]);
        record.tint = [-128, 0, 127];
        assert_eq!(record.shade(), [0, 223, 255]);
    }

    #[test]
    fn within_distance_uses_xz_only() {
        assert!(within_distance([0, 0, 0], [3, 1000, 4], 5));
        assert!(!within_distance([0, 0, 0], [3, 0, 4], 4));
        assert!(within_distance([-3, 0, -4], [0, 0, 0], 5));
    }

    /// The 16 decoded `item_aot_set` operands for slot 0, model 0.
    fn item_operands(item: u8, model: u8, parent: u8, x: i64, y: i64, z: i64) -> Vec<Operand> {
        operands(&[
            0,
            0,
            0,
            100,
            100,
            i64::from(item),
            1,
            i64::from(model),
            i64::from(parent),
            x,
            y,
            z,
            0x0E42,
            0x16,
            0x81,
            0,
        ])
    }

    fn room(stage: u8, room: u8) -> RoomId {
        // The original's numbering: stages 6 and 7 are the second mansion visit.
        RoomId::from_original((u16::from(stage) << 12) | (u16::from(room) << 4)).unwrap()
    }

    #[test]
    fn item_table_builds_counts_and_clears() {
        let mut items = ItemTable::new(2);
        assert!(items.build(
            &item_operands(0x33, 0, 0xFF, 100, -200, 300),
            true,
            room(1, 0)
        ));
        assert!(items.build(&item_operands(0x05, 1, 0x00, 7, 8, 9), false, room(1, 0)));
        assert_eq!(items.built, 2);

        let first = items.record(0).unwrap();
        assert_eq!(first.flag, 1);
        assert_eq!(first.model, 0);
        assert_eq!(first.parent, 0xFF);
        assert_eq!(first.pos, [100, -200, 300]);
        assert_eq!(first.committed, [100, -200, 300]);
        assert_eq!(first.rotation, [0, 0x0E42, 0]);
        assert_eq!(first.asset, Some(0));
        assert_eq!(first.sparkle, 0);
        assert_eq!(first.alt_rotation, 0x4000_0000);
        assert!(first.active());

        // A hidden declaration is still built and still counts.
        let second = items.record(1).unwrap();
        assert_eq!(second.flag, 0);
        assert_eq!(second.model, 1);
        assert_eq!(second.pos, [7, 8, 9]);
        assert!(!second.active());

        // Out-of-range model bytes are ignored and do not count.
        assert!(!items.build(&item_operands(0x33, 9, 0xFF, 0, 0, 0), true, room(1, 0)));
        assert_eq!(items.built, 2);

        items.reset(3);
        assert_eq!(items.records.len(), 3);
        assert_eq!(items.built, 0);
        assert_eq!(items.last_asset, None);
        assert!(
            items
                .records
                .iter()
                .all(|record| *record == ItemRecord::default())
        );
    }

    #[test]
    fn build_item_transcribes_the_quirks() {
        // The slot byte's 0x80 bit selects the alternate-rotation seed.
        let alternate = build_item(
            &operands(&[0x80, 0, 0, 0, 0, 0x33, 1, 0, 0xFF, 1, 2, 3, 0x100, 0, 0, 0]),
            true,
            0,
            room(1, 0),
        );
        assert_eq!(alternate.alt_rotation, 0x4000_0040);
        assert_eq!(alternate.rotation, [0, 0x100, 0]);
        assert_eq!(alternate.pos, [1, 2, 3]);

        // Room 215's second built item drops 0x96 from Z on the second visit.
        let trophy = build_item(
            &item_operands(0x33, 0, 0xFF, 1, 2, 0x200),
            true,
            1,
            room(7, 0x15),
        );
        assert_eq!(trophy.pos[2], 0x200 - 0x96);
        assert_eq!(trophy.committed[2], (0x200 - 0x96) as i16);
        // The first and third built items keep their Z.
        let first = build_item(
            &item_operands(0x33, 0, 0xFF, 1, 2, 0x200),
            true,
            0,
            room(7, 0x15),
        );
        assert_eq!(first.pos[2], 0x200);
        let third = build_item(
            &item_operands(0x33, 0, 0xFF, 1, 2, 0x200),
            true,
            2,
            room(7, 0x15),
        );
        assert_eq!(third.pos[2], 0x200);
        // The same built count in another room is untouched.
        let elsewhere = build_item(
            &item_operands(0x33, 0, 0xFF, 1, 2, 0x200),
            true,
            1,
            room(7, 0x14),
        );
        assert_eq!(elsewhere.pos[2], 0x200);
    }

    #[test]
    fn item_set_flag_and_rotate_route_through_the_table() {
        let mut items = ItemTable::new(2);
        items.record_mut(1).unwrap().flag = 1;
        items.record_mut(1).unwrap().rotation = [1, 2, 3];

        // The item table is selector 1; the value is byte 0 wholesale.
        assert!(items.set_flag(&operands(&[1, 1, 0x0F])));
        assert_eq!(items.record(1).unwrap().flag, 0x0F);
        assert!(!items.set_flag(&operands(&[0, 1, 0x40])));
        assert!(!items.set_flag(&operands(&[1, 9, 0x00])));

        // eml_rot writes X/Z whenever the whole flag byte is nonzero.
        assert!(items.rotate(&operands(&[1, 0x1111, 0x2222])));
        assert_eq!(items.record(1).unwrap().rotation, [0x1111, 2, 0x2222]);
        // A nonzero byte with the drawn bit clear still rotates: the gate is
        // the byte, not bit 0.
        items.record_mut(1).unwrap().flag = 0x40;
        assert!(items.rotate(&operands(&[1, 0x3333, 0x4444])));
        assert_eq!(items.record(1).unwrap().rotation, [0x3333, 2, 0x4444]);
        items.record_mut(1).unwrap().flag = 0;
        assert!(!items.rotate(&operands(&[1, 0x5555, 0x6666])));
        assert_eq!(items.record(1).unwrap().rotation, [0x3333, 2, 0x4444]);
        // A selector at or above 0x8000 names the omodel table.
        assert!(!items.rotate(&operands(&[0x80, 0x5555, 0x6666])));
    }

    #[test]
    fn darken_map_palette_drops_nine_per_five_bit_channel() {
        // 255 expands from 5-bit 31 (31*255/31); darkened to 22 -> 180.
        // 82 expands from 10; darkened to 1 -> 8. 74 expands from 9 and
        // clamps to 0. The alpha (the port's STP stand-in) is untouched.
        let mut texture = Texture8 {
            width: 1,
            height: 1,
            indices: vec![0],
            palettes: vec![[255, 82, 74, 255], [0, 0, 0, 128]],
            stp: Vec::new(),
        };
        darken_map_palette(&mut texture);
        assert_eq!(texture.palettes[0], [180, 8, 0, 255]);
        assert_eq!(texture.palettes[1], [0, 0, 0, 128]);
    }

    #[test]
    fn palette_fixups_grey_the_front_lesson_whites_and_lift_the_greenhouse() {
        let texture = || Texture8 {
            width: 1,
            height: 1,
            indices: vec![0],
            palettes: vec![[8, 8, 8, 255], [255, 255, 255, 255], [255, 8, 0, 255]],
            stp: vec![true, true, true],
        };
        // Entry 0 zeroes, white becomes 0x4E73 (19/31 -> 156) without its
        // STP bit, anything else is left alone.
        let mut lesson = texture();
        apply_palette_fixup(&mut lesson, PaletteFixup::FrontLesson);
        assert_eq!(lesson.palettes[0], [0, 0, 0, 255]);
        assert_eq!(lesson.palettes[1], [156, 156, 156, 255]);
        assert_eq!(lesson.palettes[2], [255, 8, 0, 255]);
        assert_eq!(lesson.stp, vec![false, false, true]);
        // Red +3, green/blue +2, clamped to 31; STP kept.
        let mut greenhouse = texture();
        apply_palette_fixup(&mut greenhouse, PaletteFixup::Greenhouse);
        assert_eq!(greenhouse.palettes[0], [32, 24, 24, 255]);
        assert_eq!(greenhouse.palettes[2], [255, 24, 16, 255]);
        assert_eq!(greenhouse.stp, vec![true, true, true]);

        // Only the first slot-0 bind in the two rooms asks for one.
        let lesson_id = RoomId::from_original(0x70B0).unwrap();
        let mut objects = table(2);
        let slot0 = obj_operands(0x80, OBJECT_FLAG_ACTIVE, 0xFF);
        assert_eq!(
            objects.palette_fixup(&obj_operands(1, 1, 0xFF), lesson_id),
            None
        );
        assert_eq!(
            objects.palette_fixup(&slot0, lesson_id),
            Some(PaletteFixup::FrontLesson)
        );
        assert!(objects.build(&slot0, lesson_id));
        assert_eq!(objects.palette_fixup(&slot0, lesson_id), None);
        let fresh = table(1);
        assert_eq!(
            fresh.palette_fixup(&slot0, RoomId::parse("10C").unwrap()),
            Some(PaletteFixup::Greenhouse)
        );
        assert_eq!(
            fresh.palette_fixup(&slot0, RoomId::parse("10B").unwrap()),
            None
        );
    }

    #[test]
    fn item_world_matrix_composes_each_parent_kind() {
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [crate::state::Light::default(); 3],
        };
        let mut items = ItemTable::new(1);
        let item = items.record_mut(0).unwrap();
        *item = build_item(
            &item_operands(0x33, 0, 0xFF, 100, -200, 300),
            true,
            0,
            room(1, 0),
        );

        // Absolute: rotation + local position.
        let world = item_world_matrix(&items, &ObjectTable::new(0), &lighting, 0, [0, 0, 0], 0);
        assert_eq!(world.t, [100, -200, 300]);

        // Player-parented: the entity matrix composed with the local.
        items.record_mut(0).unwrap().parent = 0xFE;
        let world = item_world_matrix(
            &items,
            &ObjectTable::new(0),
            &lighting,
            0,
            [1000, 0, 2000],
            0,
        );
        assert_eq!(world.t, [1099, -199, 2299]);

        // Omodel-parented: the parent's composed world frame with the local.
        let mut objects = ObjectTable::new(1);
        objects.record_mut(0).unwrap().pos = [500, 0, 600];
        objects.record_mut(0).unwrap().rotation = [0, 0x400, 0];
        items.record_mut(0).unwrap().parent = 0x00;
        items.record_mut(0).unwrap().pos = [50, 0, 0];
        let world = item_world_matrix(&items, &objects, &lighting, 0, [0, 0, 0], 0);
        assert_eq!(world.t, [500, 0, 600 - 49]);

        // The parent chain is walked: omodel 1 rides omodel 0, and the item
        // must inherit both translations instead of only its immediate
        // parent's local position.
        let mut objects = ObjectTable::new(2);
        objects.record_mut(0).unwrap().pos = [500, 0, 600];
        objects.record_mut(1).unwrap().parent = 0x00;
        objects.record_mut(1).unwrap().pos = [100, 0, 0];
        items.record_mut(0).unwrap().parent = 0x01;
        items.record_mut(0).unwrap().pos = [50, 0, 0];
        let world = item_world_matrix(&items, &objects, &lighting, 0, [0, 0, 0], 0);
        // The near-identity 4.12 rotation truncates each 100/50 hop by one.
        assert_eq!(world.t, [648, 0, 600]);

        // A missing parent falls back to the local matrix.
        items.record_mut(0).unwrap().parent = 0x09;
        let world = item_world_matrix(&items, &objects, &lighting, 0, [0, 0, 0], 0);
        assert_eq!(world.t, [50, 0, 0]);
    }

    #[test]
    fn sparkle_effect_ids_cover_every_nibble() {
        for (flags, effect) in [
            (0x0000u16, 0x03u8),
            (0x0100, 0x0B),
            (0x0200, 0x13),
            (0x0300, 0x1B),
            (0x0400, 0x04),
            (0x0500, 0x0C),
            (0x0600, 0x14),
            (0x0700, 0x1C),
            (0x0800, 0x14),
            (0x0F00, 0x14),
        ] {
            assert_eq!(
                sparkle_effect_id(flags | 0x8000),
                effect,
                "flags {flags:#06x}"
            );
        }
        // The low flag bits and the parent do not affect the effect id.
        assert_eq!(sparkle_effect_id(0x8711), 0x1C);
    }

    #[test]
    fn sparkle_bias_is_minus_two_per_masked_byte_unit() {
        assert_eq!(sparkle_bias(0x8700), 0);
        assert_eq!(sparkle_bias(0x8710), -32);
        assert_eq!(sparkle_bias(0x8720), -64);
        assert_eq!(sparkle_bias(0x87F0), -480);
        assert_eq!(sparkle_bias(0x800F), 0, "the low nibble is not the bias");
    }
}
