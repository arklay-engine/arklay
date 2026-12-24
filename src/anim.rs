//! Skeleton animation: fixed-point joint matrices and clip playback.
//!
//! The engine poses the player model by composing one 4.12 fixed-point matrix
//! per joint and then transforming each mesh object by its joint's world
//! matrix. [`entity_matrix`] places the whole entity in the room,
//! [`joint_matrices`] composes the skeleton hierarchy from one keyframe, and
//! [`AnimPlayer`] is the 30 Hz clip clock driven by the player state machine.

use std::cell::RefCell;
use std::sync::OnceLock;

use crate::model;

/// 4.12 fixed-point 3x3 rotation plus integer translation.
///
/// Row-major, column-vector convention: applying the matrix to a vector is
/// `out[i] = r[i][0]*v[0] + r[i][1]*v[1] + r[i][2]*v[2]`. 1.0 is 4096; the
/// game's trig tables saturate at 0x3FFF, so a rotation built from them never
/// reads back as exactly 4096.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mat4x3 {
    pub r: [[i32; 3]; 3],
    pub t: [i32; 3],
}

impl Default for Mat4x3 {
    /// The zero matrix the original's `MATRIX` globals start as (the capture
    /// scratch is a zeroed `MATRIX`, not an identity).
    fn default() -> Self {
        Mat4x3 {
            r: [[0; 3]; 3],
            t: [0; 3],
        }
    }
}

/// Entity matrix: rotation from a 12-bit direction angle with translation `pos`.
///
/// The game feeds its rotation builder `(0x1000 - x, y, 0x1000 - z)`; a
/// yaw-only entity has `(x, z) = 0`, so this builds `rotation_matrix(0, angle, 0)`.
/// At yaw `a` the model's +X axis maps to world `(cos a, 0, -sin a)`, the same
/// direction [`crate::player`] uses for movement: angle 0 walks along +X and
/// increasing yaw turns toward -Z.
pub fn entity_matrix(pos: [i32; 3], angle: u16) -> Mat4x3 {
    Mat4x3 {
        r: rotation_matrix(0, i32::from(angle), 0),
        t: pos,
    }
}

/// Scale an entity matrix's rotation columns by `scale` in 4.12 fixed point
/// (the original's `pad_ca` joint world-matrix scale). `0` leaves the matrix
/// alone, matching the original's "no scale" sentinel; otherwise every
/// component is `(value * scale) >> 12` with truncation toward zero and the
/// original's 16-bit store width. The translation is untouched.
pub fn scale_columns(matrix: &mut Mat4x3, scale: u16) {
    if scale == 0 {
        return;
    }
    let scale = i32::from(scale);
    for row in matrix.r.iter_mut() {
        for value in row.iter_mut() {
            let product = *value * scale;
            *value = i32::from(((product + ((product >> 31) & 0xFFF)) >> 12) as i16);
        }
    }
}

/// Entity matrix with the optional joint world-matrix scale applied.
pub fn entity_matrix_scaled(pos: [i32; 3], angle: u16, scale: u16) -> Mat4x3 {
    let mut matrix = entity_matrix(pos, angle);
    scale_columns(&mut matrix, scale);
    matrix
}

/// Entity matrix from the full rotation triple: the original's
/// `EntityComputeJointWorldMatrices` rebuilds the entity's local matrix from
/// the rotation vector at entity `+0x72` (`pitch`, `angle`, `roll`) before
/// composing the joint hierarchy, so a tilted or spinning model composes its
/// joints from the aimed pose, not the flat one.
pub fn entity_matrix_rotated(pos: [i32; 3], pitch: u16, angle: u16, roll: u16) -> Mat4x3 {
    Mat4x3 {
        r: rotation_matrix(i32::from(pitch), i32::from(angle), i32::from(roll)),
        t: pos,
    }
}

/// [`entity_matrix_rotated`] with the optional joint world-matrix scale.
pub fn entity_matrix_rotated_scaled(
    pos: [i32; 3],
    pitch: u16,
    angle: u16,
    roll: u16,
    scale: u16,
) -> Mat4x3 {
    let mut matrix = entity_matrix_rotated(pos, pitch, angle, roll);
    scale_columns(&mut matrix, scale);
    matrix
}

/// Whose fixed point a pose is composed in. Both games hold 4.12 matrices,
/// but the products are rounded apart, a unit or so each, which adds up along
/// a limb.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arithmetic {
    /// Built at 14 bits, each product truncated toward zero
    /// (`rotation_matrix`, `compose`).
    Re1,
    /// `RotMatrix`'s three turns multiplied out and `CompM`, each sum of
    /// three products floored (`crate::player2::rot_matrix` and
    /// `crate::player2::Matrix::comp`).
    Re2,
}

impl Arithmetic {
    /// RE 2's for one of its rooms.
    pub fn of_room(is_re2: bool) -> Self {
        if is_re2 { Self::Re2 } else { Self::Re1 }
    }

    /// The matrix of an `(x, y, z)` turn.
    pub(crate) fn rotation(self, angle: [i16; 3]) -> [[i32; 3]; 3] {
        match self {
            Self::Re1 => rotation_matrix(
                i32::from(angle[0]),
                i32::from(angle[1]),
                i32::from(angle[2]),
            ),
            Self::Re2 => {
                let turn = crate::player2::rot_matrix(angle);
                crate::player2::flip_y(turn.map(|row| row.map(i32::from)))
            }
        }
    }

    /// `b` on `a`.
    pub(crate) fn compose(self, a: &Mat4x3, b: &Mat4x3) -> Mat4x3 {
        use crate::player2::Matrix;
        match self {
            Self::Re1 => compose(a, b),
            Self::Re2 => Matrix::of_drawn(a).comp(&Matrix::of_drawn(b)).drawn(),
        }
    }

    /// The local transform of every joint for `keyframe` (the original's
    /// `JointStruct.transform`): `transform[i]` rotates by
    /// `keyframe.rotations[i]` (or the zero rotation when the keyframe has fewer
    /// entries) and translates by `skeleton.relative[i]`, except the root joint,
    /// whose translation comes from the keyframe (root motion). Joints beyond the
    /// relative list are not produced, so the result length equals
    /// `skeleton.relative.len()`.
    pub fn joint_locals(
        self,
        skeleton: &model::Skeleton,
        keyframe: &model::Keyframe,
    ) -> Vec<Mat4x3> {
        skeleton
            .relative
            .iter()
            .enumerate()
            .map(|(index, relative)| {
                let rotation = keyframe.rotations.get(index).copied().unwrap_or([0, 0, 0]);
                let translation = if index == 0 {
                    keyframe.offset
                } else {
                    *relative
                };
                Mat4x3 {
                    r: if rotation == IDENTITY_ROTATION {
                        IDENTITY_MATRIX
                    } else {
                        self.rotation(rotation)
                    },
                    t: translation.map(i32::from),
                }
            })
            .collect()
    }

    /// [`joint_matrices_frozen`] from each joint's matrix on its parent's
    /// ([`Self::joint_locals`]), for a pose a body's routine has turned after
    /// `Joint_move` (`Em10Dm00`'s lean).
    pub fn joint_worlds(
        self,
        skeleton: &model::Skeleton,
        local: &[Mat4x3],
        entity: &Mat4x3,
        frozen: &[(usize, Mat4x3)],
    ) -> Vec<Mat4x3> {
        let held = |index: usize| {
            frozen
                .iter()
                .find(|(joint, _)| *joint == index)
                .map(|(_, world)| *world)
        };
        let count = local.len();
        let mut parent: Vec<Option<usize>> = vec![None; count];
        for (index, children) in skeleton.children.iter().enumerate().take(count) {
            for &child in children {
                let child = usize::from(child);
                if child < count && child != index && parent[child].is_none() {
                    parent[child] = Some(index);
                }
            }
        }

        let identity = Mat4x3 {
            r: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]],
            t: [0, 0, 0],
        };
        let mut world = vec![identity; count];
        let mut resolved = vec![false; count];
        let mut unresolved: Vec<usize> = (0..count).collect();
        while !unresolved.is_empty() {
            let mut remaining = Vec::new();
            for &index in &unresolved {
                match parent[index] {
                    Some(parent_index) if resolved[parent_index] => {
                        world[index] = held(index)
                            .unwrap_or_else(|| self.compose(&world[parent_index], &local[index]));
                        resolved[index] = true;
                    }
                    Some(_) => remaining.push(index),
                    None => {
                        world[index] = self.compose(entity, &local[index]);
                        resolved[index] = true;
                    }
                }
            }
            if remaining.len() == unresolved.len() {
                for &index in &remaining {
                    world[index] = self.compose(entity, &local[index]);
                    resolved[index] = true;
                }
                break;
            }
            unresolved = remaining;
        }
        world
    }
}

/// [`Arithmetic::joint_locals`] in RE 1's.
pub fn joint_local_transforms(
    skeleton: &model::Skeleton,
    keyframe: &model::Keyframe,
) -> Vec<Mat4x3> {
    Arithmetic::Re1.joint_locals(skeleton, keyframe)
}

/// Sentinel rotation placed in a seeded joint's `Keyframe::rotations` to mean
/// the exact 4.12 identity. The original's `ResetJointTransforms` copies the
/// literal `g_identityMatrixData` (a 4096 diagonal) rather than running
/// `RotMatrix`, which saturates a zero-angle matrix to a 4095 diagonal. A real
/// keyframe rotation is always a 12-bit angle, so `i16::MAX` never occurs
/// naturally.
pub const IDENTITY_ROTATION: [i16; 3] = [i16::MAX, i16::MAX, i16::MAX];

/// The exact 4.12 identity matrix `g_identityMatrixData` holds.
pub const IDENTITY_MATRIX: [[i32; 3]; 3] = [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]];

/// Compose world matrices for every joint, in RE 1's arithmetic:
/// `world[0] = entity * transform[0]`; `world[i] = world[parent] * transform[i]`.
///
/// The parent of each joint is derived from `skeleton.children`; out-of-range
/// child indices and joints with no parent are treated as roots, and a parent
/// cycle falls back to treating the remaining joints as roots. Joints beyond
/// the relative list are not produced, so the result length equals
/// `skeleton.relative.len()`.
pub fn joint_matrices(
    skeleton: &model::Skeleton,
    keyframe: &model::Keyframe,
    entity: &Mat4x3,
) -> Vec<Mat4x3> {
    joint_matrices_frozen(skeleton, keyframe, entity, &[])
}

/// [`joint_matrices`] with some joints held at a fixed world matrix, the free
/// bodies of the Tyrant's rocket death (joint flag bit 3). Their children
/// compose from the held matrix, so a severed arm keeps its hand.
pub fn joint_matrices_frozen(
    skeleton: &model::Skeleton,
    keyframe: &model::Keyframe,
    entity: &Mat4x3,
    frozen: &[(usize, Mat4x3)],
) -> Vec<Mat4x3> {
    joint_matrices_from_locals(
        skeleton,
        &joint_local_transforms(skeleton, keyframe),
        entity,
        frozen,
    )
}

/// [`Arithmetic::joint_worlds`] in RE 1's.
pub fn joint_matrices_from_locals(
    skeleton: &model::Skeleton,
    local: &[Mat4x3],
    entity: &Mat4x3,
    frozen: &[(usize, Mat4x3)],
) -> Vec<Mat4x3> {
    Arithmetic::Re1.joint_worlds(skeleton, local, entity, frozen)
}

/// How far each joint is from a root of the skeleton: 0 for one no other
/// joint lists as its child.
pub fn joint_depths(skeleton: &model::Skeleton) -> Vec<u8> {
    let count = skeleton.children.len();
    let mut is_child = vec![false; count];
    for (parent, children) in skeleton.children.iter().enumerate() {
        for &child in children {
            if usize::from(child) != parent && usize::from(child) < count {
                is_child[usize::from(child)] = true;
            }
        }
    }
    let mut depths = vec![0u8; count];
    let mut seen = vec![false; count];
    let mut pending: Vec<usize> = (0..count).filter(|&joint| !is_child[joint]).collect();
    for &root in &pending {
        seen[root] = true;
    }
    while let Some(parent) = pending.pop() {
        for &child in &skeleton.children[parent] {
            let child = usize::from(child);
            if child < count && !seen[child] {
                seen[child] = true;
                depths[child] = depths[parent].saturating_add(1);
                pending.push(child);
            }
        }
    }
    depths
}

/// Move joint `part` of an RE 2 body to `matrix`, off its parent, taking the
/// joints under it along, each composed from its `local` (the draw's locals,
/// as the body's work has them). Returns a bit for each joint it moved.
pub fn detach_joint(
    skeleton: &model::Skeleton,
    local: &[Mat4x3],
    world: &mut [Mat4x3],
    part: usize,
    matrix: Mat4x3,
) -> u32 {
    let Some(joint) = world.get_mut(part) else {
        return 0;
    };
    *joint = matrix;
    let mut moved = 1u32 << part.min(31);
    let mut pending = vec![part];
    while let Some(parent) = pending.pop() {
        for &child in skeleton.children.get(parent).map_or(&[][..], Vec::as_slice) {
            let child = usize::from(child);
            if child != parent && child < world.len() && child < local.len() {
                world[child] = Arithmetic::Re2.compose(&world[parent], &local[child]);
                moved |= 1u32 << child.min(31);
                pending.push(child);
            }
        }
    }
    moved
}

/// Angular step of the game's trig tables: `2*pi / 4096`.
const ANGLE_STEP: f64 = 0.0015339807880859375;

/// Build one 14-bit trig table, truncating the `f64` product toward zero and
/// saturating an exact `+/-1.0` so it never wraps to the signed minimum.
fn trig_table(function: fn(f64) -> f64) -> [i32; 4096] {
    let mut table = [0i32; 4096];
    for (index, entry) in table.iter_mut().enumerate() {
        let angle = (index as f64) * ANGLE_STEP;
        *entry = ((function(angle) * 16384.0) as i32).clamp(-0x3FFF, 0x3FFF);
    }
    table
}

/// The game's sine table: 4096 entries at 14-bit amplitude.
///
/// The game keeps sine and cosine as two independently built tables, so this
/// does too: `sin(angle + 0x400)` and `cos(angle)` can differ by one entry
/// after truncation, and the joint chain would amplify that into a visible
/// mismatch.
fn sin_table() -> &'static [i32; 4096] {
    static TABLE: OnceLock<[i32; 4096]> = OnceLock::new();
    TABLE.get_or_init(|| trig_table(f64::sin))
}

/// The game's cosine table, built exactly like the sine table.
fn cos_table() -> &'static [i32; 4096] {
    static TABLE: OnceLock<[i32; 4096]> = OnceLock::new();
    TABLE.get_or_init(|| trig_table(f64::cos))
}

/// 14-bit sine of a 12-bit angle (angles wrap modulo 0x1000).
pub(crate) fn sin14(angle: i32) -> i32 {
    sin_table()[(angle & 0x0FFF) as usize]
}

/// 14-bit cosine of a 12-bit angle.
pub(crate) fn cos14(angle: i32) -> i32 {
    cos_table()[(angle & 0x0FFF) as usize]
}

/// `(a * b) >> 14` for two 14-bit values, truncated toward zero.
fn mul14(a: i32, b: i32) -> i32 {
    let product = a * b;
    (product + ((product >> 31) & 0x3FFF)) >> 14
}

/// `(a * b) >> 12` for a 4.12 element, truncated toward zero. The product is
/// formed at 64 bits so large translations cannot wrap.
fn mul12(a: i32, b: i32) -> i64 {
    let product = i64::from(a) * i64::from(b);
    (product + ((product >> 63) & 0xFFF)) >> 12
}

/// The nine 14-bit rotation components from Euler angles `(sx, sy, sz)`, in
/// row-major order. Each table product is floored back to 14 bits before the
/// next is formed; the negative products are corrected toward zero first.
fn rotation_components(sx: i32, sy: i32, sz: i32) -> [i32; 9] {
    let (sin_x, cos_x) = (sin14(sx), cos14(sx));
    let (sin_y, cos_y) = (sin14(sy), cos14(sy));
    let (sin_z, cos_z) = (sin14(sz), cos14(sz));

    [
        mul14(cos_z, cos_y),
        -mul14(cos_y, sin_z),
        sin_y,
        mul14(mul14(sin_x, sin_y), cos_z) + mul14(cos_x, sin_z),
        mul14(cos_x, cos_z) - mul14(mul14(sin_x, sin_z), sin_y),
        -mul14(sin_x, cos_y),
        mul14(sin_x, sin_z) - mul14(mul14(cos_x, sin_y), cos_z),
        mul14(mul14(sin_z, sin_y), cos_x) + mul14(sin_x, cos_z),
        mul14(cos_x, cos_y),
    ]
}

/// 4.12 rotation matrix from an `(x, y, z)` 12-bit Euler triple.
///
/// Reproduces the game's rotation builder used for entity yaw and every
/// keyframe joint: the angles handed to the component math are
/// `(0x1000 - x, y, 0x1000 - z)` and the nine 14-bit components are scaled to
/// 4.12 with a truncating `>> 2`. The result is row-major; at `(0, 0, 0)` it is
/// the near-identity `diag(4095, 4095, 4095)` because the cosine table
/// saturates. The door animation's `ORDER_ROT` path uses the same builder.
pub(crate) fn rotation_matrix(x: i32, y: i32, z: i32) -> [[i32; 3]; 3] {
    let components = rotation_components(0x1000 - x, y, 0x1000 - z);
    let mut matrix = [[0i32; 3]; 3];
    for (slot, component) in components.iter().enumerate() {
        matrix[slot / 3][slot % 3] = (*component + ((*component >> 31) & 3)) >> 2;
    }
    matrix
}

/// The look-at tracking joint's local rotation, `RotMatrixYXZ(0, yaw, pitch)`
/// (0x00409ed0): the yaw turns about Y and the pitch about Z, the angles
/// handed to the component math are `(0x1000 - x, y, 0x1000 - z)`, and the
/// nine 14-bit components are scaled to 4.12 with a truncating `>> 2`. The
/// original composes it onto the joint's world matrix.
pub fn look_at_matrix(yaw: i16, pitch: i16) -> Mat4x3 {
    let components = rotation_components_yxz(0x1000, i32::from(yaw), 0x1000 - i32::from(pitch));
    let mut r = [[0i32; 3]; 3];
    for (slot, component) in components.iter().enumerate() {
        r[slot / 3][slot % 3] = (*component + ((*component >> 31) & 3)) >> 2;
    }
    Mat4x3 { r, t: [0; 3] }
}

/// `GteRotationMatrixYXZ` (0x00440b70): the nine 14-bit Y-X-Z components,
/// built from sum and difference angles exactly like the original, each
/// halving a truncating `/ 2` and each product a `>> 14` corrected toward
/// zero.
fn rotation_components_yxz(x: i32, y: i32, z: i32) -> [i32; 9] {
    let shift = |temp: i32| (temp + ((temp >> 31) & 0x3FFF)) >> 14;
    let (x_minus_y, x_plus_y, z_plus_y, y_minus_z) = (x - y, x + y, z + y, y - z);
    [
        shift((cos14(x_minus_y) - cos14(x_plus_y)) / 2 * sin14(z))
            + (cos14(y_minus_z) + cos14(z_plus_y)) / 2,
        shift((cos14(x_minus_y) - cos14(x_plus_y)) / 2 * cos14(z))
            + (sin14(y_minus_z) - sin14(z_plus_y)) / 2,
        (sin14(x_plus_y) - sin14(x_minus_y)) / 2,
        (sin14(z + x) - sin14(x - z)) / 2,
        (cos14(x - z) + cos14(z + x)) / 2,
        -sin14(x),
        shift((sin14(x_plus_y) + sin14(x_minus_y)) / 2 * sin14(z))
            - (sin14(z_plus_y) + sin14(y_minus_z)) / 2,
        shift((sin14(x_plus_y) + sin14(x_minus_y)) / 2 * cos14(z))
            + (cos14(y_minus_z) - cos14(z_plus_y)) / 2,
        (cos14(x_minus_y) + cos14(x_plus_y)) / 2,
    ]
}

/// `MulMatrix0` (0x00409fb0): `a * b` over 4.12 matrices. The original widens
/// both to 14-bit amplitude, truncates each product by `>> 14`, sums the three,
/// and truncates the sum by `>> 2`, all toward zero.
pub(crate) fn mul_matrix0(a: &[[i32; 3]; 3], b: &[[i32; 3]; 3]) -> [[i32; 3]; 3] {
    std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            let mut sum = 0i32;
            for k in 0..3 {
                let product = (i64::from(a[i][k]) * 4 * i64::from(b[k][j]) * 4) as i32;
                sum = sum.wrapping_add((product + ((product >> 31) & 0x3FFF)) >> 14);
            }
            (sum + ((sum >> 31) & 3)) >> 2
        })
    })
}

/// `a * b` for two [`Mat4x3`] values: rotation matrix product ([`mul_matrix0`])
/// and the game's conjugated translation, each translation product truncated
/// toward zero.
///
/// The game composes the translation with the PS1 Y-sign convention:
/// `t = D * (a.r * (D * b.t)) + a.t` where `D = diag(1, -1, 1)`. Only the
/// Y-sign conjugation around the rotation differs from a plain product, and it
/// matters for every pitched or rolled joint: with a plain product the child
/// translations come out mirrored, which visibly throws limbs to the wrong
/// side. The door animation's hierarchical order matrices compose with the
/// same operation.
pub(crate) fn compose(a: &Mat4x3, b: &Mat4x3) -> Mat4x3 {
    let r = mul_matrix0(&a.r, &b.r);

    let source = [b.t[0], b.t[1].wrapping_neg(), b.t[2]];
    let mut t = [0i32; 3];
    for (row, value) in a.r.iter().zip(t.iter_mut()) {
        let mut sum = 0i64;
        for (element, &input) in row.iter().zip(&source) {
            sum += mul12(*element, input);
        }
        *value = sum as i32;
    }
    t[1] = t[1].wrapping_neg();
    for (value, parent) in t.iter_mut().zip(a.t) {
        *value = value.wrapping_add(parent);
    }

    Mat4x3 { r, t }
}

/// One write to the joint structs that has not been materialized yet.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PoseStep {
    /// A consuming tick: the keyframe it blended toward and the weights it
    /// applied.
    Keyframe {
        keyframe: usize,
        blend: u16,
        step: u16,
        /// [`AnimPlayer::held`] when the tick ran: these joints keep the
        /// rotation the pose had.
        held: u32,
    },
    /// A behaviour adding to joint rotations on top of the posed joints
    /// (the hound's neck turn), as `(joint, delta)` pairs.
    Rotate(Vec<(usize, [i16; 3])>),
    /// A behaviour writing the root height the next blend starts from
    /// (part 0's `Old_y`, `+0x3a`).
    OldHeight(i16),
    /// Another clip's rotations written over some joints of the posed ones,
    /// `kept` of 0x1000 of what they had staying (`J_seq_hokan`).
    Over {
        rotations: Vec<(usize, [i16; 3])>,
        kept: u16,
    },
}

/// Clip playback state. One `update` is one 30 Hz tick.
///
/// `frame` is the index of the next frame the game applies and
/// `display_frame` is the frame currently shown. They agree on a tick that
/// consumes a frame; while a frame is held by its timing the display stays on
/// the frame applied last and `frame` has already moved past it, matching the
/// game's order (compute speed from the pending frame, apply it, advance).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimPlayer {
    pub clip: usize,
    pub frame: usize,
    pub display_frame: usize,
    pub timing: u16,
    /// Reverse playback: the display frame indexes the clip backwards. The
    /// frame counter still walks forward and wraps at the same place, matching
    /// the game's reverse `Joint_move`, which reads frame `count - 1 - frame`.
    pub reverse: bool,
    /// Remaining clip-blend steps; 0 applies the keyframe directly.
    pub blend_counter: u16,
    /// The step the blend weights are derived from (0x400 for the player
    /// clips). `0x1000 / blend_step - 1` is the counter a switch arms.
    pub blend_step: u16,
    /// Blend as RE2's `J_seq` does: see [`blend_keyframes_re2`].
    pub re2_blend: bool,
    /// The keyframe displayed before the latest consuming tick. The blend
    /// source is `AnimPlayer::applied`; this is kept for diagnostics and the
    /// within-clip tests that inspect the pending frame transition.
    pub previous_keyframe: usize,
    /// The blend counter the latest consuming tick applied (before the
    /// decrement), or 0 when that tick snapped.
    pub blend_used: u16,
    /// Joints `Joint_move` leaves alone (joint flag bit 0x10), one bit each:
    /// a consuming tick keeps their rotation instead of blending it toward
    /// the frame.
    pub held: u32,
    /// The pose actually shown after the last materialized consuming tick. A
    /// clip switch leaves it alone, so the next consuming tick eases from the
    /// pose on screen instead of from the new clip's frame table. The original
    /// accumulates this into the joint structs on every tick.
    applied: RefCell<Option<model::Keyframe>>,
    /// Consuming ticks whose blended pose has not been folded into `applied`
    /// yet, oldest first. A direct (counter 0) step replaces the list because
    /// it does not depend on the previous pose.
    pending_pose: RefCell<Vec<PoseStep>>,
    /// The height scale (`+0x1de`) a body with one plays at, or 0x1000.
    /// `J_seq` scales each frame's root height by it before it blends, and
    /// keeps the scaled result (`+0x38`) as the next blend's source.
    pub y_scale: i32,
    /// That scaled root height, as `J_seq` left it; `None` when no scale but
    /// 0x1000 is in it: [`Self::scaled_root_y`].
    scaled_y: std::cell::Cell<Option<i16>>,
    /// The `y_scale` of the last `J_seq` step in the pose on screen.
    posed_scale: std::cell::Cell<Option<i32>>,
}

impl AnimPlayer {
    /// Start clip `clip` on its first frame with no hold left, forwards.
    pub fn new(clip: usize) -> Self {
        Self {
            clip,
            frame: 0,
            display_frame: 0,
            timing: 0,
            reverse: false,
            blend_counter: 0,
            blend_step: 0x400,
            re2_blend: false,
            previous_keyframe: 0,
            blend_used: 0,
            held: 0,
            applied: RefCell::new(None),
            pending_pose: RefCell::new(Vec::new()),
            y_scale: 0x1000,
            scaled_y: std::cell::Cell::new(None),
            posed_scale: std::cell::Cell::new(None),
        }
    }

    /// Switch clips and restart playback from frame 0. The direction is left
    /// alone; callers that need reverse set it explicitly. The switch arms the
    /// clip blend over `0x1000 / blend_step - 1` steps, so the pose already on
    /// screen eases into the new clip's first keyframe. The stored pose is
    /// left alone: it is the blend's source.
    pub fn set_clip(&mut self, clip: usize) {
        self.clip = clip;
        self.frame = 0;
        self.display_frame = 0;
        self.timing = 0;
        self.blend_counter = self.full_blend_counter();
    }

    /// Forget the queued keyframes when the caller is about to play another
    /// keyframe table: they name entries of the old one. Rotations already
    /// added to the joints stay.
    pub fn forget_pending_keyframes(&mut self) {
        self.pending_pose
            .get_mut()
            .retain(|step| !matches!(step, PoseStep::Keyframe { .. }));
    }

    /// Write the root height the next step's blend starts from, scaled as the
    /// body is (part 0's `Old_y`).
    pub fn set_old_height(&mut self, y: i16) {
        self.pending_pose.get_mut().push(PoseStep::OldHeight(y));
    }

    /// Pose some joints by `rotations`, another clip's, over what this tick's
    /// consume wrote and `kept` of 0x1000 of it staying: RE 2's
    /// `J_seq_hokan`, whose joints the next blend starts from too.
    pub fn pose_over(&mut self, rotations: Vec<(usize, [i16; 3])>, kept: u16) {
        self.pending_pose
            .get_mut()
            .push(PoseStep::Over { rotations, kept });
    }

    /// Add `deltas` to the rotations of the posed joints, on top of whatever
    /// this tick's consume wrote (the original adds straight into the joint
    /// structs, so a held tick keeps accumulating and the next blend eases
    /// out of the turned pose).
    pub fn rotate_joints(&mut self, deltas: Vec<(usize, [i16; 3])>) {
        self.pending_pose.get_mut().push(PoseStep::Rotate(deltas));
    }

    /// The blend counter a clip change arms for the configured step.
    pub fn full_blend_counter(&self) -> u16 {
        0x1000u16
            .checked_div(self.blend_step)
            .unwrap_or(0)
            .saturating_sub(1)
    }

    /// The clip frame whose data is applied for logical frame `index`, or
    /// `None` when the clip or index is out of range.
    fn data_frame(&self, clip: &model::Clip, index: usize) -> Option<model::ClipFrame> {
        if self.reverse {
            clip.frames
                .get(clip.frames.len().checked_sub(1 + index)?)
                .copied()
        } else {
            clip.frames.get(index).copied()
        }
    }

    /// Keyframe of the displayed clip frame, or 0 when the clip or frame is
    /// out of range.
    pub fn keyframe_index(&self, clips: &[model::Clip]) -> usize {
        clips
            .get(self.clip)
            .and_then(|clip| self.data_frame(clip, self.display_frame))
            .map_or(0, |frame| usize::from(frame.keyframe))
    }

    /// Advance one tick and report whether the clip just completed.
    ///
    /// If `timing > 1` it is decremented and the frame is held. Otherwise the
    /// frame is consumed: it becomes the displayed frame, its timing is
    /// reloaded and the frame index advances; passing the last frame wraps to
    /// 0 and returns true. A frame whose timing is 1 therefore advances every
    /// tick. An out-of-range clip or an empty frame list resets the player and
    /// returns false. With [`AnimPlayer::reverse`] the displayed frame's data
    /// (keyframe and timing) comes from the end of the clip while the counter
    /// still runs forwards.
    pub fn update(&mut self, clips: &[model::Clip]) -> bool {
        if self.timing > 1 {
            self.timing -= 1;
            return false;
        }

        let Some(clip) = clips.get(self.clip) else {
            self.frame = 0;
            self.display_frame = 0;
            self.timing = 0;
            return false;
        };
        if clip.frames.is_empty() {
            self.frame = 0;
            self.display_frame = 0;
            self.timing = 0;
            return false;
        }

        let index = if self.frame < clip.frames.len() {
            self.frame
        } else {
            0
        };
        // The blend uses the counter this consume applies, then decrements it,
        // exactly like `Joint_move`'s blending branch. The source pose is the
        // keyframe on screen before this consume.
        self.previous_keyframe = self
            .data_frame(clip, self.display_frame)
            .map_or(0, |frame| usize::from(frame.keyframe));
        self.blend_used = self.blend_counter;
        if self.blend_counter > 0 {
            self.blend_counter -= 1;
        }
        self.display_frame = index;
        let data = if self.reverse {
            clip.frames[clip.frames.len() - 1 - index]
        } else {
            clip.frames[index]
        };
        // Queue the pose this consume blends toward. The pose itself is
        // materialized by [`AnimPlayer::pose_keyframe`], which is the first
        // place with the keyframe table in hand; the queue replays every
        // consuming tick since the last read, so skipping renders cannot skip
        // blend steps.
        let keyframe = usize::from(data.keyframe);
        let mut pending = self.pending_pose.borrow_mut();
        // A direct step replaces every joint, unless some keep what they had.
        if self.blend_used == 0 && self.held == 0 {
            pending.clear();
        }
        pending.push(PoseStep::Keyframe {
            keyframe,
            blend: self.blend_used,
            step: self.blend_step,
            held: self.held,
        });
        drop(pending);
        self.timing = data.timing;
        self.frame = index + 1;
        if self.frame >= clip.frames.len() {
            self.frame = 0;
            return true;
        }
        false
    }

    /// The pose to display for the frames applied since the last read.
    ///
    /// Every consuming tick queued its target keyframe and blend weights; they
    /// are folded from the pose on screen at the time, one `blend_keyframes`
    /// step each, exactly like the original writing the interpolated
    /// rotations into the joint structs. The result becomes the new source
    /// pose, so a flip between clips eases out of the pose on screen and the
    /// steps accumulate over a batch of unrendered ticks. A held tick queues
    /// nothing and the stored pose is returned. Reading twice in a row is
    /// idempotent: the queue is drained by the first read.
    pub fn pose_keyframe(
        &self,
        clips: &[model::Clip],
        keyframes: &[model::Keyframe],
    ) -> Option<model::Keyframe> {
        let current = keyframes.get(self.keyframe_index(clips))?;
        let steps = std::mem::take(&mut *self.pending_pose.borrow_mut());
        if steps.is_empty() {
            return Some(
                self.applied
                    .borrow()
                    .clone()
                    .unwrap_or_else(|| current.clone()),
            );
        }
        let mut pose = self.applied.borrow().clone();
        for step in steps {
            let (keyframe, blend, step, held) = match step {
                PoseStep::Keyframe {
                    keyframe,
                    blend,
                    step,
                    held,
                } => (keyframe, blend, step, held),
                PoseStep::Rotate(deltas) => {
                    let posed = pose.get_or_insert_with(|| current.clone());
                    for (joint, delta) in deltas {
                        if let Some(rotation) = posed.rotations.get_mut(joint) {
                            for (axis, delta) in rotation.iter_mut().zip(delta) {
                                *axis = axis.wrapping_add(delta);
                            }
                        }
                    }
                    continue;
                }
                PoseStep::OldHeight(y) => {
                    pose.get_or_insert_with(|| current.clone()).offset[1] = y;
                    if self.y_scale != 0x1000 {
                        self.scaled_y.set(Some(y));
                    }
                    continue;
                }
                PoseStep::Over { rotations, kept } => {
                    let posed = pose.get_or_insert_with(|| current.clone());
                    for (joint, target) in rotations {
                        if let Some(rotation) = posed.rotations.get_mut(joint) {
                            *rotation = match i32::from(kept) {
                                0 => target,
                                kept => blend_rotation_re2(*rotation, target, kept),
                            };
                        }
                    }
                    continue;
                }
            };
            let Some(target) = keyframes.get(keyframe) else {
                continue;
            };
            self.fold_scaled_y(pose.as_ref(), target, blend, step);
            let source = pose.take();
            let mut next = match &source {
                Some(source) if blend != 0 && step != 0 => {
                    if self.re2_blend {
                        blend_keyframes_re2(source, target, blend, step)
                    } else {
                        blend_keyframes(source, target, blend, step)
                    }
                }
                // A direct step needs no source; a blend with no pose on
                // screen (a fresh spawn) starts from the target instead of
                // truncating it against itself.
                _ => target.clone(),
            };
            if let Some(source) = &source {
                for (joint, rotation) in next.rotations.iter_mut().enumerate().take(32) {
                    if held & (1 << joint) != 0
                        && let Some(kept) = source.rotations.get(joint)
                    {
                        *rotation = *kept;
                    }
                }
            }
            pose = Some(next);
        }
        *self.applied.borrow_mut() = pose.clone();
        Some(pose.unwrap_or_else(|| current.clone()))
    }

    /// The pose on screen (the blend source the custom Plant 42 clock folds
    /// from), or `None` before the first materialized tick.
    pub(crate) fn applied_pose(&self) -> Option<model::Keyframe> {
        self.applied.borrow().clone()
    }

    /// Whether any clip has posed the body yet.
    pub(crate) fn posed(&self) -> bool {
        self.applied.borrow().is_some()
    }

    /// Whether no frame has been played on the body yet.
    pub(crate) fn unplayed(&self) -> bool {
        !self.posed() && self.pending_pose.borrow().is_empty()
    }

    /// Store the pose on screen for the custom clock. The standard clock's
    /// pending blend queue names keyframes of a clip it is not playing here,
    /// so it is cleared with the store.
    pub(crate) fn set_applied_pose(&self, pose: Option<model::Keyframe>) {
        self.pending_pose.borrow_mut().clear();
        // The original keeps `+0x38` through a pose set from outside
        // `J_seq`, so a blend after one would start from that; this
        // falls back to the new pose's height, scaled. No body the custom
        // clock (`enemy::custom_anim`) drives has a height scale. RE 2's
        // bodies that have one (some zombies and scene characters, G1 in its
        // scene and G4 as it dies) are set a pose only at rest:
        // `Mover::rest_parts` runs over a clip that played with no blend,
        // whose height the two agree on, and `Mover::rest_new_parts` only
        // before a first clip that blends, which none of theirs does.
        self.scaled_y.set(None);
        self.posed_scale.set(None);
        *self.applied.borrow_mut() = pose;
    }

    /// The root's height as `J_seq` left it, on a pose whose unscaled height
    /// is `height`: each frame's height scaled (`* +0x1de >> 12`), then
    /// blended with the last scaled height. A scale set since then (`scale`)
    /// waits for the next step; only a body no `J_seq` has posed takes it.
    pub fn scaled_root_y(&self, height: i16, scale: i32) -> i16 {
        self.scaled_y
            .get()
            .unwrap_or_else(|| scale_y(height, self.posed_scale.get().unwrap_or(scale)))
    }

    /// One step of [`Self::scaled_root_y`]: `J_seq`'s `LoadAverage12` of the
    /// scaled new height and the last, by the same weights as the angles. The
    /// last is as its own scale left it, whatever the scale is now.
    fn fold_scaled_y(
        &self,
        source: Option<&model::Keyframe>,
        target: &model::Keyframe,
        blend: u16,
        step: u16,
    ) {
        if !self.re2_blend {
            self.scaled_y.set(None);
            self.posed_scale.set(None);
            return;
        }
        let source = source.filter(|_| blend != 0 && step != 0);
        let last_scale = self.posed_scale.replace(Some(self.y_scale));
        let last_scale = last_scale.unwrap_or(self.y_scale);
        let unscaled = source.is_none() || (self.scaled_y.get().is_none() && last_scale == 0x1000);
        if self.y_scale == 0x1000 && unscaled {
            self.scaled_y.set(None);
            return;
        }
        let new = scale_y(target.offset[1], self.y_scale);
        let folded = match source {
            Some(source) => {
                let last = self
                    .scaled_y
                    .get()
                    .unwrap_or_else(|| scale_y(source.offset[1], last_scale));
                let kept = i32::from(blend) * i32::from(step);
                mix_re2(i32::from(last), i32::from(new), kept)
            }
            None => new,
        };
        self.scaled_y.set(Some(folded));
    }
}

/// A root's height at the scale `+0x1de`.
fn scale_y(height: i16, scale: i32) -> i16 {
    ((i32::from(height) * scale) >> 12) as i16
}

/// Interpolate `current` towards `target` with the original's fixed-point
/// weights: `out = (current * blend + target * inverse) * step >> 12` per
/// component, where `inverse = 0x1000 / step - blend`, with the last step's
/// angle wrap fix so a rotation takes the short way around. The root X and Z
/// translations come straight from the target; root Y is interpolated like a
/// rotation.
pub fn blend_keyframes(
    current: &model::Keyframe,
    target: &model::Keyframe,
    blend: u16,
    step: u16,
) -> model::Keyframe {
    let step = i32::from(step);
    let blend = i32::from(blend);
    let inverse = (0x1000 / step.max(1)) - blend;
    let count = current.rotations.len().max(target.rotations.len());
    let rotations: Vec<[i16; 3]> = (0..count)
        .map(|joint| {
            let rotation: [i16; 3] = std::array::from_fn(|axis| {
                // A seeded joint carries [`IDENTITY_ROTATION`] so the world
                // composition emits the exact 4096 matrix; as a blend source it
                // stands for the zero-angle rotation the original's joints hold.
                let cur = match current.rotations.get(joint) {
                    Some(r) if *r == IDENTITY_ROTATION => 0,
                    Some(r) => i32::from(r[axis]),
                    None => 0,
                };
                let tgt = i32::from(
                    target
                        .rotations
                        .get(joint)
                        .map_or(0, |rotation| rotation[axis]),
                );
                let cur = if inverse == 1 {
                    fix_wrap(cur, tgt)
                } else {
                    cur
                };
                (trunc_div_12(tgt * inverse * step) + trunc_div_12(cur * blend * step)) as i16
            });
            rotation
        })
        .collect();
    let root_y = {
        let cur = i32::from(current.offset[1]);
        let tgt = i32::from(target.offset[1]);
        trunc_div_12(tgt * inverse * step) + trunc_div_12(cur * blend * step)
    };
    model::Keyframe {
        offset: [target.offset[0], root_y as i16, target.offset[2]],
        // The original never blends the root-motion vertex: the extract reads
        // the raw frame. Carry the target's so a blended pose round-trips.
        vertex: target.vertex,
        rotations,
    }
}

/// `J_seq`'s blend: a weight of `blend * step` of `current`, with the rest of
/// `target`, through `MulDiv`'s rounding. Unlike RE1 it wraps the angles on
/// every step, from a `current` masked to a turn, and it blends the whole root
/// translation.
pub fn blend_keyframes_re2(
    current: &model::Keyframe,
    target: &model::Keyframe,
    blend: u16,
    step: u16,
) -> model::Keyframe {
    let kept = i32::from(blend) * i32::from(step);
    let mix = |cur: i32, tgt: i32| mix_re2(cur, tgt, kept);
    let count = current.rotations.len().max(target.rotations.len());
    let rotations = (0..count)
        .map(|joint| {
            let of = |pose: &model::Keyframe| pose.rotations.get(joint).copied();
            blend_rotation_re2(
                of(current).unwrap_or_default(),
                of(target).unwrap_or_default(),
                kept,
            )
        })
        .collect();
    model::Keyframe {
        offset: std::array::from_fn(|axis| {
            mix(
                i32::from(current.offset[axis]),
                i32::from(target.offset[axis]),
            )
        }),
        vertex: target.vertex,
        rotations,
    }
}

/// `LoadAverage12` of one word: `kept` of 0x1000 of the old one. The weights
/// are shorts, so a blend no clip starts with (a work's memory can hold one)
/// wraps them.
fn mix_re2(current: i32, target: i32, kept: i32) -> i16 {
    let [kept, rest] = [kept, 0x1000 - kept].map(|weight| i32::from(weight as i16));
    (mul_div_12(current, kept) + mul_div_12(target, rest)) as i16
}

/// One joint's angles eased toward `target`'s the short way round, as `J_seq`
/// and `J_seq_hokan` do it.
fn blend_rotation_re2(current: [i16; 3], target: [i16; 3], kept: i32) -> [i16; 3] {
    std::array::from_fn(|axis| {
        let cur = i32::from(current[axis]) & 0x0FFF;
        let mut tgt = i32::from(target[axis]);
        let diff = (tgt - cur + 0x800) as u32;
        if diff > 0x1000 {
            tgt += if diff & 0x8000 == 0 { -0x1000 } else { 0x1000 };
        }
        mix_re2(cur, tgt, kept)
    })
}

/// `MulDiv(value, weight, 0x1000)`, which rounds halves away from zero.
fn mul_div_12(value: i32, weight: i32) -> i32 {
    let product = value * weight;
    if product < 0 {
        -((-product + 0x800) >> 12)
    } else {
        (product + 0x800) >> 12
    }
}

/// The original's last-blend-step angle adjustment: shift `current` by one
/// full turn when the target lies more than half a turn away in the lerp's
/// direction.
pub(crate) fn fix_wrap(current: i32, target: i32) -> i32 {
    let diff = (target - current + 0x800) as u16;
    if diff > 0x1000 {
        if diff & 0x8000 == 0 {
            current.wrapping_add(0x1000)
        } else {
            current.wrapping_sub(0x1000)
        }
    } else {
        current
    }
}

/// `(value) >> 12` with the original's truncation-toward-zero correction.
fn trunc_div_12(value: i32) -> i32 {
    (value + ((value >> 31) & 0xFFF)) >> 12
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Clip, ClipFrame, Keyframe, Skeleton};

    /// A part taken off its parent takes the parts under it along, each
    /// composed from the locals it is given (the draw's, with a place the
    /// body's work put a part at), and nothing else moves.
    #[test]
    fn a_detached_part_takes_its_children_along_from_the_given_locals() {
        let skeleton = Skeleton {
            relative: vec![[0, -100, 0]; 4],
            children: vec![vec![1, 3], vec![2], vec![], vec![]],
        };
        let at = |t: [i32; 3]| Mat4x3 {
            r: IDENTITY_MATRIX,
            t,
        };
        let mut local: Vec<Mat4x3> = (0..4).map(|_| at([0, -100, 0])).collect();
        local[2] = at([5, 94, 6]);
        let mut world: Vec<Mat4x3> = (0..4).map(|_| at([0; 3])).collect();
        let moved = detach_joint(&skeleton, &local, &mut world, 1, at([1000, 2000, 3000]));
        assert_eq!(moved, 0b110);
        assert_eq!(world[1], at([1000, 2000, 3000]));
        assert_eq!(world[2], at([1005, 2094, 3006]));
        assert_eq!(world[0], at([0; 3]));
        assert_eq!(world[3], at([0; 3]));
        assert_eq!(
            detach_joint(&skeleton, &local, &mut world, 9, at([1, 2, 3])),
            0
        );
    }

    /// A joint's depth is its distance from a joint that is no one's child;
    /// a joint listed under itself isn't its own child.
    #[test]
    fn joint_depths_count_from_the_roots() {
        let skeleton = Skeleton {
            relative: vec![[0; 3]; 5],
            children: vec![vec![1, 3], vec![2], vec![2], vec![], vec![]],
        };
        assert_eq!(joint_depths(&skeleton), [0, 1, 2, 1, 0]);
    }

    #[test]
    fn re2_blends_the_whole_root_and_wraps_every_step() {
        let keyframe = |offset, angle| Keyframe {
            offset,
            vertex: [0; 3],
            rotations: vec![[angle, 0, 0]],
        };
        // A weight of 0xE00 of the current pose.
        let pose = blend_keyframes_re2(
            &keyframe([800, 0, -800], 0xFF0),
            &keyframe([0, 0, 0], 0x10),
            7,
            0x200,
        );
        assert_eq!(pose.offset, [700, 0, -700]);
        // 0xFF0 goes up through a whole turn to 0x1010, not down.
        assert_eq!(pose.rotations[0][0], 0xFF0 + 4);
    }

    /// `J_seq` scales a frame's root height by the body's `+0x1de` before it
    /// blends (`LoadAverage12` with the last scaled height, `+0x38`), not
    /// after: on a zombie of 0xE66 that's a unit higher than scaling the
    /// blend, as zombie 3's head blood in `esp_gatling_equip_118` was.
    #[test]
    fn a_scaled_root_blends_its_scaled_heights() {
        let keyframe = |y| Keyframe {
            offset: [0, y, 0],
            vertex: [0; 3],
            rotations: vec![[0; 3]],
        };
        let mut anim = AnimPlayer::new(0);
        anim.re2_blend = true;
        anim.y_scale = 0xE66;
        anim.fold_scaled_y(None, &keyframe(-1681), 0, 0);
        assert_eq!(anim.scaled_root_y(-1681, 0xE66), -1513);
        anim.fold_scaled_y(Some(&keyframe(-1681)), &keyframe(-1700), 31, 0x80);
        assert_eq!(anim.scaled_root_y(-1682, 0xE66), -1514);
        let unscaled = blend_keyframes_re2(&keyframe(-1681), &keyframe(-1700), 31, 0x80);
        assert_eq!(
            (i32::from(unscaled.offset[1]) * 0xE66) >> 12,
            -1513,
            "scaled after"
        );
    }

    /// `LoadAverageShort12` (0x451660) sign-extends its weights: a `Hokan_flg`
    /// of 0xAE at 0x100 a step is -0x5200 of the old angle and 0x6200 of the
    /// clip's.
    #[test]
    fn re2_blend_weights_are_shorts() {
        let pose = |angle| Keyframe {
            offset: [0; 3],
            vertex: [0; 3],
            rotations: vec![[angle, 0, 0]],
        };
        let kept = |blend, step| blend_keyframes_re2(&pose(0), &pose(100), blend, step);
        assert_eq!(kept(0xAE, 0x100).rotations[0][0], 613);
        assert_eq!(kept(0x1F, 0x80).rotations[0][0], 3);
    }

    /// `J_seq` alone reads `+0x1de`: a scale a routine sets after its
    /// `Joint_move` shows from the next step, and a blend across the change
    /// starts from the height the last scale left. The dying G4 sinks by its
    /// scale, then gets 0x1000 back as it starts a clip with a blend.
    #[test]
    fn a_new_scale_waits_for_the_next_step_and_blends_from_the_last() {
        let keyframe = |y| Keyframe {
            offset: [0, y, 0],
            vertex: [0; 3],
            rotations: vec![[0; 3]],
        };
        let mut anim = AnimPlayer::new(0);
        assert_eq!(anim.scaled_root_y(-1000, 0x800), -500, "not posed yet");
        anim.re2_blend = true;
        anim.fold_scaled_y(None, &keyframe(-1000), 0, 0);
        assert_eq!(anim.scaled_root_y(-1000, 0x800), -1000);
        anim.y_scale = 0x800;
        anim.fold_scaled_y(Some(&keyframe(-1000)), &keyframe(-1000), 4, 0x200);
        assert_eq!(anim.scaled_root_y(-1000, 0x800), -750);
        anim.fold_scaled_y(None, &keyframe(-1000), 0, 0);
        assert_eq!(anim.scaled_root_y(-1000, 0x1000), -500);
        anim.y_scale = 0x1000;
        anim.fold_scaled_y(Some(&keyframe(-1000)), &keyframe(-1000), 4, 0x200);
        assert_eq!(anim.scaled_root_y(-1000, 0x1000), -750);
        anim.fold_scaled_y(None, &keyframe(-1000), 0, 0);
        assert_eq!(anim.scaled_root_y(-1000, 0x1000), -1000);
    }

    /// `Em10Dm02` writes part 0's `Old_y` (-200) before the crawl's clip, so
    /// `J_seq` blends up from there and not from the last pose, on a body with
    /// a height scale too.
    #[test]
    fn a_written_old_height_is_what_the_next_blend_starts_from() {
        let keyframe = |y| Keyframe {
            offset: [0, y, 0],
            vertex: [0; 3],
            rotations: vec![[0; 3]],
        };
        let keyframes = [keyframe(-2000), keyframe(-1000)];
        for scale in [0x1000, 0x800] {
            let mut anim = AnimPlayer::new(0);
            anim.re2_blend = true;
            anim.y_scale = scale;
            let height = |anim: &AnimPlayer| {
                let pose = anim
                    .pose_keyframe(&[timing_clip(&[1])], &keyframes)
                    .unwrap();
                anim.scaled_root_y(pose.offset[1], scale)
            };
            let step = |anim: &mut AnimPlayer, keyframe, blend| {
                anim.pending_pose.get_mut().push(PoseStep::Keyframe {
                    keyframe,
                    blend,
                    step: 0x100,
                    held: 0,
                });
            };
            step(&mut anim, 0, 0);
            assert_eq!(i32::from(height(&anim)), (-2000 * scale) >> 12);
            anim.set_old_height(-200);
            step(&mut anim, 1, 0xF);
            let new = (-1000 * scale) >> 12;
            let blended = (-200 * 0xF00 + new * 0x100) >> 12;
            assert!(
                (i32::from(height(&anim)) - blended).abs() <= 1,
                "{scale:#x}"
            );
        }
    }

    /// `J_seq_hokan` (`0x4C21C0`) writes a few joints' angles over the clip's,
    /// eased the short way round, and the clip's next blend starts from them.
    #[test]
    fn another_clips_joints_are_posed_over_this_ones() {
        let keyframes = [[100, 0, 0], [500, 0, 0]].map(|turn| Keyframe {
            offset: [0; 3],
            vertex: [0; 3],
            rotations: vec![turn; 3],
        });
        let mut anim = AnimPlayer::new(0);
        anim.re2_blend = true;
        let turns = |anim: &AnimPlayer| {
            let pose = anim.pose_keyframe(&[timing_clip(&[1])], &keyframes);
            pose.unwrap()
                .rotations
                .iter()
                .map(|r| r[0])
                .collect::<Vec<_>>()
        };
        let step = |anim: &mut AnimPlayer, keyframe, blend| {
            anim.pending_pose.get_mut().push(PoseStep::Keyframe {
                keyframe,
                blend,
                step: 0x100,
                held: 0,
            });
        };
        step(&mut anim, 0, 0);
        anim.pose_over(vec![(1, [900, 0, 0])], 0x200);
        // Both halves round up: 12.5 and 787.5.
        assert_eq!(turns(&anim), [100, 13 + 788, 100]);
        anim.pose_over(vec![(1, [900, 0, 0]), (2, [0xF00, 0, 0])], 0);
        assert_eq!(turns(&anim), [100, 900, 0xF00]);
        step(&mut anim, 1, 8);
        assert_eq!(turns(&anim)[..2], [300, 700]);
        // From 0xF00 to 0x100 is up through 0, not down.
        anim.pose_over(vec![(2, [0xF00, 0, 0])], 0);
        anim.pose_over(vec![(2, [0x100, 0, 0])], 0x800);
        assert_eq!(turns(&anim)[2], 0x1000);
    }

    #[test]
    fn mul_div_rounds_halves_away_from_zero() {
        assert_eq!(mul_div_12(1, 0x800), 1);
        assert_eq!(mul_div_12(-1, 0x800), -1);
        assert_eq!(mul_div_12(1, 0x7FF), 0);
    }

    fn axis_x(matrix: &Mat4x3) -> [i32; 3] {
        [matrix.r[0][0], matrix.r[1][0], matrix.r[2][0]]
    }

    fn axis_z(matrix: &Mat4x3) -> [i32; 3] {
        [matrix.r[0][2], matrix.r[1][2], matrix.r[2][2]]
    }

    fn timing_clip(timings: &[u16]) -> Clip {
        Clip {
            frames: timings
                .iter()
                .enumerate()
                .map(|(index, &timing)| ClipFrame {
                    keyframe: index as u16,
                    timing,
                    flags: 0,
                })
                .collect(),
        }
    }

    #[test]
    fn entity_matrix_quadrant_angles_match_the_rendering_convention() {
        let cases = [
            (0x000u16, [[4095, 0, 0], [0, 4095, 0], [0, 0, 4095]]),
            (0x400, [[0, 0, 4095], [0, 4095, 0], [-4095, 0, 0]]),
            (0x800, [[-4095, 0, 0], [0, 4095, 0], [0, 0, -4095]]),
            (0xC00, [[0, 0, -4095], [0, 4095, 0], [4095, 0, 0]]),
        ];

        for (angle, expected) in cases {
            let matrix = entity_matrix([0; 3], angle);
            assert_eq!(matrix.r, expected, "angle 0x{angle:03X}");
        }
    }

    #[test]
    fn entity_matrix_maps_the_model_axes_as_documented() {
        let yaw_0 = entity_matrix([0; 3], 0x000);
        assert_eq!(axis_x(&yaw_0), [4095, 0, 0]);
        assert_eq!(axis_z(&yaw_0), [0, 0, 4095]);

        let yaw_90 = entity_matrix([0; 3], 0x400);
        assert_eq!(axis_x(&yaw_90), [0, 0, -4095]);
        assert_eq!(axis_z(&yaw_90), [4095, 0, 0]);

        let yaw_180 = entity_matrix([0; 3], 0x800);
        assert_eq!(axis_x(&yaw_180), [-4095, 0, 0]);
        assert_eq!(axis_z(&yaw_180), [0, 0, -4095]);

        let yaw_270 = entity_matrix([0; 3], 0xC00);
        assert_eq!(axis_x(&yaw_270), [0, 0, 4095]);
        assert_eq!(axis_z(&yaw_270), [-4095, 0, 0]);
    }

    #[test]
    fn entity_x_axis_agrees_with_the_player_movement_convention() {
        // Mirrors the table and shifts of src/player.rs `rotate_speed`: `speed`
        // is applied along `(cos, -sin)` in XZ.
        fn movement(angle: u16) -> (i32, i32) {
            let radians = f64::from(angle & 0x0FFF) * ANGLE_STEP;
            let cos = ((radians.cos() * 16384.0) as i32).clamp(-0x3FFF, 0x3FFF);
            let sin = ((radians.sin() * 16384.0) as i32).clamp(-0x3FFF, 0x3FFF);
            (cos >> 2, (-sin) >> 2)
        }

        for angle in [0x000u16, 0x200, 0x400, 0x600, 0x800, 0xA00, 0xC00, 0xE00] {
            let matrix = entity_matrix([0; 3], angle);
            let x = matrix.r[0][0];
            let z = matrix.r[2][0];
            let (movement_x, movement_z) = movement(angle);

            assert_eq!(x.signum(), movement_x.signum(), "x sign at 0x{angle:03X}");
            assert_eq!(z.signum(), movement_z.signum(), "z sign at 0x{angle:03X}");
            assert!((x - movement_x).abs() <= 2, "x magnitude at 0x{angle:03X}");
            assert!((z - movement_z).abs() <= 2, "z magnitude at 0x{angle:03X}");
        }
    }

    #[test]
    fn entity_matrix_copies_translation_and_wraps_angles() {
        let matrix = entity_matrix([123, -456, 789], 0x321);
        assert_eq!(matrix.t, [123, -456, 789]);
        assert_eq!(
            entity_matrix([123, -456, 789], 0x400),
            entity_matrix([123, -456, 789], 0x1400),
            "angles wrap modulo 0x1000"
        );
    }

    #[test]
    fn joint_scale_scales_the_rotation_columns_only() {
        let zero = entity_matrix([123, -456, 789], 0x200);
        let mut identity = zero;
        scale_columns(&mut identity, 0);
        assert_eq!(identity, zero, "scale 0 is the no-scale sentinel");
        scale_columns(&mut identity, 0x1000);
        assert_eq!(identity, zero, "0x1000 is exactly one");

        let mut shrunk = zero;
        scale_columns(&mut shrunk, 0x9C4);
        for (before, after) in zero.r.iter().flatten().zip(shrunk.r.iter().flatten()) {
            let product = before * 0x9C4;
            assert_eq!(
                *after,
                (product + ((product >> 31) & 0xFFF)) >> 12,
                "truncating 4.12 product"
            );
        }
        assert_eq!(shrunk.t, zero.t, "the translation is untouched");
    }

    #[test]
    fn joint_scale_truncates_like_the_original_sixteen_bit_store() {
        // A full-scale u16 far past 1.0 overflows the 16-bit matrix cell the
        // same way the original's `short` store does.
        let mut matrix = Mat4x3 {
            r: [[4095, 0, 0], [0, 4095, 0], [0, 0, 4095]],
            t: [0; 3],
        };
        scale_columns(&mut matrix, 0xFFFF);
        assert_eq!(matrix.r[0][0], -17, "65519 wraps into the short cell");

        let mut negative = Mat4x3 {
            r: [[-4095, 0, 0], [0, 0, 0], [0, 0, 0]],
            t: [0; 3],
        };
        scale_columns(&mut negative, 0x1000);
        assert_eq!(negative.r[0][0], -4095, "negative 4.12 identity");
    }

    #[test]
    fn joint_chain_composes_parent_and_child_translations() {
        let skeleton = Skeleton {
            relative: vec![[10, 0, 0], [20, 0, 0]],
            children: vec![vec![1], vec![]],
        };
        let keyframe = Keyframe {
            vertex: [0, 0, 0],
            offset: [10, 0, 0],
            rotations: vec![[0, 0, 0]; 2],
        };
        let entity = entity_matrix([100, 0, 0], 0);

        let world = joint_matrices(&skeleton, &keyframe, &entity);

        assert_eq!(world.len(), 2);
        assert_eq!(world[0].t, [109, 0, 0]);
        assert_eq!(world[1].t, [128, 0, 0]);
        // Every composition multiplies the saturated 4095 diagonal down one
        // more sample; the entity's own 4095 diagonal does the same to joint 0.
        assert_eq!(world[0].r, [[4094, 0, 0], [0, 4094, 0], [0, 0, 4094]]);
        assert_eq!(world[1].r, [[4093, 0, 0], [0, 4093, 0], [0, 0, 4093]]);
    }

    #[test]
    fn joint_matrices_tolerate_bad_children_and_missing_parents() {
        let skeleton = Skeleton {
            relative: vec![[100, 0, 0], [200, 0, 0], [300, 0, 0]],
            // 9 and 255 are out of range; 1 is a real child of 0, while joint 2
            // appears in no child list and becomes a second root.
            children: vec![vec![9, 1], vec![255], vec![]],
        };
        let keyframe = Keyframe {
            vertex: [0, 0, 0],
            offset: [100, 0, 0],
            rotations: Vec::new(),
        };
        let entity = entity_matrix([0; 3], 0);

        let world = joint_matrices(&skeleton, &keyframe, &entity);

        assert_eq!(world.len(), 3);
        assert_eq!(world[0].t, [99, 0, 0]);
        assert_eq!(world[1].t, [298, 0, 0]);
        assert_eq!(world[2].t, [299, 0, 0]);
    }

    #[test]
    fn joint_matrices_survive_a_parent_cycle() {
        let skeleton = Skeleton {
            relative: vec![[1, 0, 0], [2, 0, 0]],
            children: vec![vec![1], vec![0]],
        };
        let keyframe = Keyframe::default();
        let entity = entity_matrix([0; 3], 0);

        let world = joint_matrices(&skeleton, &keyframe, &entity);

        assert_eq!(world.len(), 2);
    }

    /// G4's body and one arm as the original held them on one tick: each
    /// part's `Workm` is its `M` on its parent's, every sum floored. RE 1's
    /// arithmetic draws the arm in towards the body instead.
    #[test]
    fn re2s_arithmetic_composes_a_limb_as_the_original_does() {
        use crate::player2::Matrix;
        let body = Matrix {
            m: [[-1126, 34, 3937], [50, 4094, -28], [-3938, 44, -1125]],
            t: [-14255, -1907, -16397],
        };
        let arm = [
            (
                Matrix {
                    m: [[4050, -487, 370], [611, 3311, -2334], [-23, 2362, 3346]],
                    t: [165, 411, 750],
                },
                Matrix {
                    m: [
                        [-1131, 2431, 3095],
                        [660, 3287, -2352],
                        [-3881, -145, -1300],
                    ],
                    t: [-13577, -1500, -16758],
                },
            ),
            (
                Matrix {
                    m: [[1719, 3468, 1338], [-3718, 1605, 615], [-5, -1473, 3821]],
                    t: [36, 637, 0],
                },
                Matrix {
                    m: [
                        [-2686, -1119, 2882],
                        [-2704, 2692, -1485],
                        [-1496, -2876, -2503],
                    ],
                    t: [-13209, -984, -16815],
                },
            ),
            (
                Matrix {
                    m: [[3084, 399, -2666], [-1474, 3641, -1160], [2256, 1831, 2886]],
                    t: [0, 1090, 0],
                },
                Matrix {
                    m: [[-33, 31, 4095], [-3823, 1465, -49], [-1471, -3822, 24]],
                    t: [-13507, -268, -17581],
                },
            ),
            (
                Matrix {
                    m: [[3961, -1044, 0], [1044, 3961, 0], [0, 0, 4096]],
                    t: [0, 650, 0],
                },
                Matrix {
                    m: [[-25, 38, 4095], [-3324, 2391, -49], [-2397, -3322, 24]],
                    t: [-13503, -36, -18188],
                },
            ),
        ];
        let mut parent = body.drawn();
        let mut other = parent;
        for (part, (local, world)) in arm.iter().enumerate() {
            parent = Arithmetic::Re2.compose(&parent, &local.drawn());
            assert_eq!(parent, world.drawn(), "part {part}");
            other = Arithmetic::Re1.compose(&other, &local.drawn());
        }
        assert_ne!(other, parent);
        // A whole pose goes the same way, and RE 1's stays its own.
        let skeleton = Skeleton {
            relative: vec![[0, -100, 0], [200, 30, -40], [10, 300, 5]],
            children: vec![vec![1], vec![2], vec![]],
        };
        let keyframe = Keyframe {
            offset: [7, -1500, 9],
            rotations: vec![
                [0x123, 0x456, 0x789],
                [0xF10, 0x321, 0x65],
                [0x40, 0xE00, 0x250],
            ],
            ..Keyframe::default()
        };
        let entity = body.drawn();
        let local = Arithmetic::Re2.joint_locals(&skeleton, &keyframe);
        let world = Arithmetic::Re2.joint_worlds(&skeleton, &local, &entity, &[]);
        let mut expected = body;
        for (part, world) in world.iter().enumerate() {
            let t = if part == 0 {
                keyframe.offset
            } else {
                skeleton.relative[part]
            };
            expected = expected.comp(&Matrix {
                m: crate::player2::rot_matrix(keyframe.rotations[part]),
                t: t.map(i32::from),
            });
            assert_eq!(*world, expected.drawn(), "part {part}");
        }
        assert_ne!(world, joint_matrices(&skeleton, &keyframe, &entity));
    }

    #[test]
    fn empty_skeletons_produce_no_matrices() {
        let world = joint_matrices(
            &Skeleton::default(),
            &Keyframe::default(),
            &Mat4x3 {
                r: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]],
                t: [0, 0, 0],
            },
        );
        assert!(world.is_empty());
    }

    #[test]
    fn anim_timing_above_one_holds_the_frame() {
        let clips = vec![timing_clip(&[3, 1])];
        let mut player = AnimPlayer::new(0);

        // First tick consumes frame 0 and reloads its timing.
        assert!(!player.update(&clips));
        assert_eq!((player.frame, player.timing), (1, 3));

        // timing > 1 holds the frame and counts down.
        assert!(!player.update(&clips));
        assert_eq!((player.frame, player.timing), (1, 2));
        assert!(!player.update(&clips));
        assert_eq!((player.frame, player.timing), (1, 1));

        // timing == 1 releases frame 1, which is the last frame: wrap.
        assert!(player.update(&clips));
        assert_eq!((player.frame, player.timing), (0, 1));
    }

    #[test]
    fn displayed_frame_holds_for_the_frame_timing() {
        // Frame 0 has timing 3, frame 1 timing 1: the game shows frame 0 on
        // the first three ticks and frame 1 on the fourth, then wraps.
        let clips = vec![timing_clip(&[3, 1])];
        let mut player = AnimPlayer::new(0);

        assert!(!player.update(&clips));
        assert_eq!(
            (player.display_frame, player.frame, player.timing),
            (0, 1, 3)
        );
        assert!(!player.update(&clips));
        assert_eq!((player.display_frame, player.timing), (0, 2));
        assert!(!player.update(&clips));
        assert_eq!((player.display_frame, player.timing), (0, 1));
        assert!(player.update(&clips));
        assert_eq!((player.display_frame, player.frame), (1, 0));
    }

    #[test]
    fn anim_timing_one_advances_every_tick_and_wraps() {
        let clips = vec![timing_clip(&[1, 1, 1])];
        let mut player = AnimPlayer::new(0);

        assert!(!player.update(&clips));
        assert_eq!(player.frame, 1);
        assert!(!player.update(&clips));
        assert_eq!(player.frame, 2);
        assert!(player.update(&clips));
        assert_eq!(player.frame, 0);
        assert!(!player.update(&clips));
        assert_eq!(player.frame, 1);
    }

    #[test]
    fn set_clip_resets_frame_and_timing() {
        let clips = vec![timing_clip(&[1, 1]), timing_clip(&[1, 1, 1])];
        let mut player = AnimPlayer::new(0);

        player.update(&clips);
        assert_ne!(player.frame, 0);

        player.set_clip(1);

        assert_eq!((player.clip, player.frame, player.timing), (1, 0, 0));
    }

    #[test]
    fn blend_keyframes_interpolates_each_step_and_the_root_y() {
        let current = Keyframe {
            vertex: [0, 0, 0],
            offset: [10, 100, 20],
            rotations: vec![[0, 0, 0]],
        };
        let target = Keyframe {
            vertex: [0, 0, 0],
            offset: [50, 200, 60],
            rotations: vec![[0x400, 0, 0]],
        };
        // Step 0x400: counter 3 weights the target 1/4, counter 2 half,
        // counter 1 three quarters.
        let pose = blend_keyframes(&current, &target, 3, 0x400);
        assert_eq!(pose.rotations[0][0], 0x100);
        assert_eq!(pose.offset, [50, 125, 60]);
        let pose = blend_keyframes(&current, &target, 2, 0x400);
        assert_eq!(pose.rotations[0][0], 0x200);
        assert_eq!(pose.offset[1], 150);
        let pose = blend_keyframes(&current, &target, 1, 0x400);
        assert_eq!(pose.rotations[0][0], 0x300);
        assert_eq!(pose.offset[1], 175);
        // The root X and Z translations snap to the target.
        assert_eq!(pose.offset[0], 50);
        assert_eq!(pose.offset[2], 60);
    }

    #[test]
    fn blend_keyframes_fixes_the_last_step_angle_wrap() {
        // The wrap fix applies when the target weight is one step (counter 3
        // at step 0x400): from 0xF00 towards 0x100 the short way is +0x200, so
        // the current angle shifts by a full turn and the weighted sum lands
        // on 0xF80 instead of 0x480.
        let current = Keyframe {
            vertex: [0, 0, 0],
            offset: [0; 3],
            rotations: vec![[0x0F00, 0, 0]],
        };
        let target = Keyframe {
            vertex: [0, 0, 0],
            offset: [0; 3],
            rotations: vec![[0x0100, 0, 0]],
        };
        let pose = blend_keyframes(&current, &target, 3, 0x400);
        assert_eq!(pose.rotations[0][0] & 0x0FFF, 0x0F80);
        assert_eq!(pose.rotations[0][0], -0x80);
        // Without the shift the same weights would give 0xB80.
        assert_eq!(
            (trunc_div_12(0x100 * 0x400) + trunc_div_12(0xF00 * 3 * 0x400)) as i16,
            0xB80
        );
    }

    #[test]
    fn a_clip_change_eases_the_pose_over_the_blend_counter() {
        let clips = vec![timing_clip(&[1, 1, 1, 1, 1])];
        let keyframes: Vec<Keyframe> = (0..5)
            .map(|index| Keyframe {
                vertex: [0, 0, 0],
                offset: [0, 0, 0],
                rotations: vec![[(index as i16) * 0x100, 0, 0]],
            })
            .collect();
        let mut player = AnimPlayer::new(0);
        player.set_clip(0);
        assert_eq!(player.full_blend_counter(), 3, "step 0x400 arms counter 3");

        // Frame 0 is the blend's own source: the pose stays on it.
        player.update(&clips);
        assert_eq!(
            player.pose_keyframe(&clips, &keyframes).unwrap().rotations[0],
            [0, 0, 0]
        );
        // Frame 1 with counter 2: halfway between keyframe 0 and 0x100.
        player.update(&clips);
        assert_eq!(
            player.pose_keyframe(&clips, &keyframes).unwrap().rotations[0],
            [0x80, 0, 0]
        );
        // Frame 2 with counter 1 accumulates on the previous pose:
        // 0.75 * 0x200 + 0.25 * 0x80 = 0x1A0.
        player.update(&clips);
        assert_eq!(
            player.pose_keyframe(&clips, &keyframes).unwrap().rotations[0],
            [0x1A0, 0, 0]
        );
        // Frame 3 with counter 0 snaps to the keyframe.
        player.update(&clips);
        assert_eq!(
            player.pose_keyframe(&clips, &keyframes).unwrap().rotations[0],
            [0x300, 0, 0]
        );
    }

    #[test]
    fn the_seeded_identity_rotation_is_the_exact_identity_matrix() {
        // `ResetJointTransforms` copies the literal 4096 identity, while
        // `RotMatrix` on a zero angle saturates to 4095. The sentinel keeps the
        // two apart without disturbing the blend, which reads it as zero.
        let skeleton = Skeleton {
            relative: vec![[0, 100, 0], [0, 50, 0]],
            children: vec![vec![1], vec![]],
        };
        let keyframe = Keyframe {
            offset: [0, 0, 0],
            vertex: [0, 0, 0],
            rotations: vec![IDENTITY_ROTATION, IDENTITY_ROTATION],
        };
        let locals = joint_local_transforms(&skeleton, &keyframe);
        assert_eq!(locals[0].r, IDENTITY_MATRIX);
        assert_eq!(locals[1].r, IDENTITY_MATRIX);

        // The same pose blended as a source is treated as a zero rotation, not
        // the 0x7FFF sentinel (blend = 0x1000/step pins the current pose).
        let target = Keyframe {
            offset: [0, 0, 0],
            vertex: [0, 0, 0],
            rotations: vec![[0x100, 0, 0], [0, 0, 0]],
        };
        let blended = blend_keyframes(&keyframe, &target, 8, 0x200);
        assert_eq!(blended.rotations[0], [0, 0, 0]);
    }

    #[test]
    fn a_clip_that_ends_on_the_switch_tick_still_poses_its_last_frame() {
        // Joint_move writes the joints as it runs, so the next clip's blend
        // starts from the frame the finished clip applied that same tick.
        let clips = vec![
            Clip {
                frames: vec![
                    ClipFrame {
                        keyframe: 0,
                        timing: 1,
                        flags: 0,
                    },
                    ClipFrame {
                        keyframe: 1,
                        timing: 1,
                        flags: 0,
                    },
                ],
            },
            Clip {
                frames: vec![
                    ClipFrame {
                        keyframe: 2,
                        timing: 1,
                        flags: 0,
                    };
                    4
                ],
            },
        ];
        let keyframe = |angle| Keyframe {
            vertex: [0, 0, 0],
            offset: [0, 0, 0],
            rotations: vec![[angle, 0, 0]],
        };
        let keyframes = vec![keyframe(0), keyframe(0x400), keyframe(0)];

        let mut player = AnimPlayer::new(0);
        player.update(&clips);
        player.pose_keyframe(&clips, &keyframes);
        assert!(player.update(&clips), "the clip ends on this tick");
        player.set_clip(1);
        let pose = player.pose_keyframe(&clips, &keyframes).unwrap();
        assert_eq!(pose.rotations[0], [0x400, 0, 0]);

        // Another bank's table can't resolve the queued entry.
        player.update(&clips);
        player.forget_pending_keyframes();
        let held = player.pose_keyframe(&clips, &keyframes).unwrap();
        assert_eq!(held.rotations[0], [0x400, 0, 0]);
    }

    /// `Joint_move` skips a joint flagged 0x10: a blended and a direct tick
    /// both leave its rotation as it was while the others follow the clip,
    /// and the root keeps its translation from the frame.
    #[test]
    fn held_joints_keep_their_rotation_through_blends_and_snaps() {
        let clips = vec![Clip {
            frames: vec![
                ClipFrame {
                    keyframe: 0,
                    timing: 1,
                    flags: 0,
                };
                4
            ],
        }];
        let keyframes = vec![Keyframe {
            vertex: [0; 3],
            offset: [0, -900, 0],
            rotations: vec![[0x400, 0, 0], [0x400, 0, 0]],
        }];
        let mut player = AnimPlayer::new(0);
        player.set_applied_pose(Some(Keyframe {
            vertex: [0; 3],
            offset: [0, 0, 0],
            rotations: vec![[0, 0, -0x200], [0, 0, 0]],
        }));
        player.held = 1;

        player.blend_counter = 3;
        player.update(&clips);
        let pose = player.pose_keyframe(&clips, &keyframes).unwrap();
        assert_eq!(pose.rotations[0], [0, 0, -0x200], "the held joint");
        assert_eq!(pose.rotations[1], [0x100, 0, 0], "a quarter of the way");
        assert_eq!(pose.offset[1], -225, "the root still blends");

        // A direct tick keeps the held joint too, so it can't drop the pose
        // it would fold onto.
        player.blend_counter = 0;
        player.update(&clips);
        let pose = player.pose_keyframe(&clips, &keyframes).unwrap();
        assert_eq!(pose.rotations[0], [0, 0, -0x200]);
        assert_eq!(pose.rotations[1], [0x400, 0, 0]);
        assert_eq!(pose.offset[1], -900);

        player.held = 0;
        player.update(&clips);
        let pose = player.pose_keyframe(&clips, &keyframes).unwrap();
        assert_eq!(pose.rotations[0], [0x400, 0, 0], "released");
    }

    #[test]
    fn a_cross_clip_switch_blends_from_the_pose_on_screen() {
        // Clip A plays a pose distinct from clip B's first frame. The two clip
        // sets stand in for different model files: the blend must use the
        // keyframe data actually on screen, not an index into the new clip's
        // table. B has an extra joint, exercising the differing joint counts.
        let clips_a = vec![timing_clip(&[1])];
        let clips_b = vec![Clip {
            frames: vec![
                ClipFrame {
                    keyframe: 0,
                    timing: 1,
                    flags: 0,
                };
                4
            ],
        }];
        let keyframes_a = vec![Keyframe {
            vertex: [0, 0, 0],
            offset: [0, 200, 0],
            rotations: vec![[0x300, 0, 0]],
        }];
        let keyframes_b = vec![Keyframe {
            vertex: [0, 0, 0],
            offset: [0, 0, 0],
            rotations: vec![[0, 0, 0], [0x100, 0, 0]],
        }];

        let mut player = AnimPlayer::new(0);
        // Play A to its pose and show it once, so it is the pose on screen.
        player.update(&clips_a);
        let a_pose = player.pose_keyframe(&clips_a, &keyframes_a).unwrap();
        assert_eq!(a_pose.rotations[0], [0x300, 0, 0]);

        // Switching clips leaves the on-screen pose alone. The first consuming
        // tick eases 3/4 of it towards B frame 0 (counter 3, inverse 1); A has
        // no second joint, so that one comes from B alone.
        player.set_clip(0);
        player.update(&clips_b);
        let pose = player.pose_keyframe(&clips_b, &keyframes_b).unwrap();
        assert_eq!(pose.rotations[0], [0x240, 0, 0]);
        assert_eq!(pose.rotations[1], [0x40, 0, 0]);
        assert_eq!(pose.offset[1], 150);

        // Counter 2 accumulates halfway from the previous pose.
        player.update(&clips_b);
        let pose = player.pose_keyframe(&clips_b, &keyframes_b).unwrap();
        assert_eq!(pose.rotations[0], [0x120, 0, 0]);
        assert_eq!(pose.rotations[1], [0xA0, 0, 0]);
        assert_eq!(pose.offset[1], 75);

        // Counter 1: another quarter of the way in.
        player.update(&clips_b);
        let pose = player.pose_keyframe(&clips_b, &keyframes_b).unwrap();
        assert_eq!(pose.rotations[0], [0x48, 0, 0]);
        assert_eq!(pose.rotations[1], [0xE8, 0, 0]);
        assert_eq!(pose.offset[1], 18);

        // Counter 0 snaps to B's frame keyframe exactly.
        player.update(&clips_b);
        let pose = player.pose_keyframe(&clips_b, &keyframes_b).unwrap();
        assert_eq!(pose.rotations[0], [0, 0, 0]);
        assert_eq!(pose.rotations[1], [0x100, 0, 0]);
        assert_eq!(pose.offset[1], 0);
    }

    #[test]
    fn pose_reads_are_idempotent_within_a_tick() {
        let clips = vec![timing_clip(&[1, 1])];
        let keyframes = vec![
            Keyframe::default(),
            Keyframe {
                vertex: [0, 0, 0],
                offset: [0, 100, 0],
                rotations: vec![[0x200, 0, 0]],
            },
        ];
        let mut player = AnimPlayer::new(0);
        player.set_clip(0);
        player.update(&clips);
        let first = player.pose_keyframe(&clips, &keyframes).unwrap();
        let second = player.pose_keyframe(&clips, &keyframes).unwrap();
        assert_eq!(first, second, "a second read must not blend again");
    }

    #[test]
    fn joint_rotations_add_on_the_posed_joints_until_a_direct_step() {
        let clips = vec![timing_clip(&[1])];
        let keyframes = vec![Keyframe {
            vertex: [0, 0, 0],
            offset: [0, 0, 0],
            rotations: vec![[0x10, 0, 0], [0, 0x20, 0]],
        }];
        let mut player = AnimPlayer::new(0);
        player.update(&clips);
        player.rotate_joints(vec![(1, [0, 5, 0])]);
        let pose = player.pose_keyframe(&clips, &keyframes).unwrap();
        assert_eq!(pose.rotations, [[0x10, 0, 0], [0, 0x25, 0]]);

        // Without a consume in between the turns accumulate on the joints.
        player.rotate_joints(vec![(1, [0, 5, 0]), (9, [1, 1, 1])]);
        let pose = player.pose_keyframe(&clips, &keyframes).unwrap();
        assert_eq!(pose.rotations[1], [0, 0x2A, 0]);

        // A direct consume rewrites the joints from the keyframe.
        player.update(&clips);
        let pose = player.pose_keyframe(&clips, &keyframes).unwrap();
        assert_eq!(pose.rotations[1], [0, 0x20, 0]);
    }

    #[test]
    fn keyframe_index_follows_the_frame_and_is_zero_out_of_range() {
        let clips = vec![Clip {
            frames: vec![
                ClipFrame {
                    keyframe: 7,
                    timing: 1,
                    flags: 0,
                },
                ClipFrame {
                    keyframe: 9,
                    timing: 1,
                    flags: 0,
                },
            ],
        }];
        let mut player = AnimPlayer::new(0);

        assert_eq!(player.keyframe_index(&clips), 7);
        player.display_frame = 1;
        assert_eq!(player.keyframe_index(&clips), 9);
        player.display_frame = 5;
        assert_eq!(player.keyframe_index(&clips), 0);
        player.display_frame = 0;
        player.clip = 3;
        assert_eq!(player.keyframe_index(&clips), 0);
    }

    #[test]
    fn update_out_of_range_clip_or_empty_frames_is_safe() {
        let mut player = AnimPlayer::new(9);
        assert!(!player.update(&[]));
        assert_eq!((player.clip, player.frame, player.timing), (9, 0, 0));

        let clips = vec![Clip::default(), timing_clip(&[])];
        player.set_clip(1);
        assert!(!player.update(&clips));
        assert_eq!((player.frame, player.timing), (0, 0));

        player.frame = 99;
        player.timing = 0;
        assert!(!player.update(&clips));
        assert_eq!(player.frame, 0);
    }

    #[test]
    fn compose_translation_uses_the_y_sign_conjugation() {
        // A pitched parent: RotMatrix(0x200, 0, 0) is
        // [[4095, 0, 0], [0, 2896, 2896], [0, -2896, 2896]].
        let parent = Mat4x3 {
            r: [[4095, 0, 0], [0, 2896, 2896], [0, -2896, 2896]],
            t: [0, 0, 0],
        };
        let child = Mat4x3 {
            r: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]],
            t: [100, 200, 300],
        };

        let world = compose(&parent, &child);

        // The child translation is Y-negated, rotated by the parent, and the
        // result's Y negated again before the parent translation is added.
        assert_eq!(world.t, [99, -71, 353]);
        assert_eq!(world.r, parent.r);
    }

    #[test]
    fn compose_keeps_yaw_only_translations_unchanged() {
        // A yaw parent commutes with the Y-sign conjugation, so the plain and
        // conjugated products agree exactly.
        let parent = Mat4x3 {
            r: [[0, 0, 4095], [0, 4095, 0], [-4095, 0, 0]],
            t: [7, 8, 9],
        };
        let child = Mat4x3 {
            r: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]],
            t: [100, 200, 300],
        };

        let world = compose(&parent, &child);

        assert_eq!(world.t, [306, 207, -90]);
    }

    /// FNV-1a hash over every joint matrix the real player model produces.
    fn joint_matrix_hash(skeleton: &Skeleton, keyframes: &[Keyframe]) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for keyframe in keyframes {
            for angle in [0u16, 0x123, 0x800, 0xC00] {
                let entity = entity_matrix([0, 0, 0], angle);
                for matrix in joint_matrices(skeleton, keyframe, &entity) {
                    for row in &matrix.r {
                        for &value in row {
                            for byte in value.to_le_bytes() {
                                hash ^= u64::from(byte);
                                hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
                            }
                        }
                    }
                    for value in matrix.t {
                        for byte in value.to_le_bytes() {
                            hash ^= u64::from(byte);
                            hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
                        }
                    }
                }
            }
        }
        hash
    }

    #[test]
    #[ignore = "requires a real RE1 installation via ARKLAY_RE1_ROOT"]
    fn real_keyframes_match_the_original_joint_matrices() {
        let Ok(root) = std::env::var("ARKLAY_RE1_ROOT") else {
            return;
        };
        let data = std::fs::read(format!("{root}/JPN/ENEMY/CHAR11.EMD")).unwrap();
        let emd = crate::emd::parse(&data).unwrap();

        // Full matrices of keyframe 0 at yaw 0, as the original computes them.
        let expected: [([[i32; 3]; 3], [i32; 3]); 15] = [
            (
                [[4093, -118, 0], [118, 4093, 0], [0, 0, 4094]],
                [0, -1707, 0],
            ),
            (
                [[4042, 652, 0], [-652, 4042, 0], [0, 0, 4093]],
                [-36, -2324, 0],
            ),
            ([[4092, 82, 0], [-82, 4092, 0], [0, 0, 4093]], [0, -1707, 0]),
            (
                [[4088, 199, -2], [-199, 4087, -99], [-1, 99, 4091]],
                [-25, -1509, 165],
            ),
            (
                [[4091, 36, 16], [-37, 4083, 252], [-9, -251, 4083]],
                [-64, -909, 141],
            ),
            (
                [[4031, 36, -692], [-40, 4089, -24], [695, 31, 4029]],
                [-91, -104, 188],
            ),
            (
                [[4088, 199, -1], [-199, 4087, -55], [0, 55, 4092]],
                [-25, -1509, -135],
            ),
            (
                [[4091, 80, -8], [-80, 4084, -234], [5, 234, 4085]],
                [-74, -909, -144],
            ),
            (
                [[4058, 79, 517], [-87, 4089, 63], [-514, -73, 4057]],
                [-99, -104, -192],
            ),
            (
                [[4073, 396, -54], [-399, 4044, -488], [5, 492, 4063]],
                [-51, -2281, 275],
            ),
            (
                [[3914, -1177, -161], [1171, 3917, -170], [200, 119, 4084]],
                [-98, -1858, 288],
            ),
            (
                [[3895, -1164, 440], [1186, 3910, -170], [-376, 290, 4062]],
                [24, -1489, 330],
            ),
            (
                [[4088, 215, 26], [-217, 4045, 588], [3, -588, 4051]],
                [-52, -2270, -265],
            ),
            (
                [[3992, -880, 165], [879, 3995, 43], [-173, -4, 4088]],
                [-72, -1867, -274],
            ),
            (
                [[3979, -878, -343], [883, 3993, 45], [322, -114, 4076]],
                [15, -1520, -318],
            ),
        ];
        let world = joint_matrices(&emd.skeleton, &emd.keyframes[0], &entity_matrix([0; 3], 0));
        assert_eq!(world.len(), expected.len());
        for (index, (matrix, (r, t))) in world.iter().zip(expected).enumerate() {
            assert_eq!(matrix.r, r, "joint {index} rotation");
            assert_eq!(matrix.t, t, "joint {index} translation");
        }

        // And a golden hash over every keyframe at four yaws.
        assert_eq!(
            joint_matrix_hash(&emd.skeleton, &emd.keyframes),
            10_834_008_723_141_415_800
        );
    }
}
