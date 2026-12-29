//! Shared player-model data types.
//!
//! These are plain parsed values: the parsers in [`crate::tmd`], [`crate::emd`]
//! and [`crate::tim`] produce them and the renderer consumes them. No file
//! format details leak into this module.

/// Number of palette entries in one row of a decoded texture; every decoder
/// normalizes its CLUT rows to this stride.
pub const PALETTE_ROW_LEN: usize = 256;

/// One triangle packet from a TMD primitive list.
///
/// Vertex and normal fields are indices into the owning [`TmdObject`]'s
/// `vertices` and `normals`. `uv[i]` is `[u, v]` for vertex `i`. The embedded
/// RDT models use six packet commands; a textured gouraud quad is split into
/// two of these triangles at parse time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmdPrim {
    pub vertices: [u16; 3],
    pub normals: [u16; 3],
    pub uv: [[u8; 2]; 3],
    pub clut: u16,
    pub tsb: u16,
    /// Whether the primitive samples the texture page. An untextured packet
    /// (`0x30000406`) paints [`TmdPrim::flat_color`] instead.
    pub textured: bool,
    /// The packet's semi-transparency command bit (`0x36000609`). The
    /// renderer's fallback is a flat half blend.
    pub blend: bool,
    /// How a blending packet's texels meet the background.
    pub mix: PacketMix,
    /// The packet stores its vertices with an unnegated Y (`0x25010607`). The
    /// render path skips the standard Y conjugation for these vertices; every
    /// other form negates Y like the PSX vertex reader does.
    pub raw_y: bool,
    /// The packet colour of an untextured packet, `None` when textured.
    pub flat_color: Option<[u8; 3]>,
    /// For a primitive split out of a textured gouraud quad, the packet's four
    /// corner vertex indices in ring order; `None` for a real triangle packet,
    /// and for RE 2's halves, which the game keeps as triangles of their own.
    /// The renderer drops the whole quad when any of the four is inside the
    /// near plane, exactly like the original's per-packet clip test.
    pub quad: Option<[u16; 4]>,
    /// Per corner, the reference's degenerate-UV nudge (`PSXObject_Store`):
    /// when two of the packet's first three corners share a u (bit 0) or a
    /// v (bit 1), corner 1's normalised coordinate gains `0.003`, or
    /// `0.0001` when bit 2 is set (the gouraud triangle's store).
    pub uv_nudge: [u8; 3],
}

/// How a blending packet's texels meet the background: Marni's packet blend
/// modes (`TransSort`'s `0xF00000` field).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PacketMix {
    /// By the record's blend weight, a half blend without one (`0x100000`).
    #[default]
    Weighted,
    /// [`PacketMix::Weighted`], then the texels without the STP bit again,
    /// opaque: `Om_disp` (`0x43D5D0`) draws objects 0 and 1 of RE2's rooms
    /// 40B and 216 a second time with a texture whose STP texels are clear,
    /// which `ObjTexture_convert` (`0x43CB10`) makes in those rooms alone. In
    /// RE1 the texture's own texels decide it for every record
    /// ([`Texture8::has_knockout_twin`]).
    KnockOut,
    /// `source + destination`, saturating (`0x200000`): an RE2 door part
    /// with attribute `0x4000`.
    Add,
    /// `source * 0x40 / 255 + destination`, saturating (`0x300000`): an RE2
    /// blending object whose attribute's bits 2 and 3 are 3.
    AddQuarter,
    /// `source * source + destination * source` (`0x700000`, `SRCCOLOR` on
    /// both sides): an RE2 blending object (`Obj_model_set` attribute 2) in
    /// rooms 302 and 30A.
    SourceColour,
}

/// A TMD object: one vertex pool, one normal pool and the primitives using them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TmdObject {
    pub vertices: Vec<[i16; 3]>,
    pub normals: Vec<[i16; 3]>,
    pub prims: Vec<TmdPrim>,
    /// The size it is drawn at.
    pub size: DrawSize,
    /// An RE 2 monitor's screen, drawn as a sprite packet in place of its
    /// polygons.
    pub screen: Option<crate::col_chg2::Screen>,
}

/// The size an RE 2 part's draw gives its matrix (`ScaleMatrix`, `0x4512E0`),
/// 0x1000 for whole. Its light goes by the matrix without it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DrawSize {
    /// The mesh's own.
    #[default]
    Whole,
    /// Along the part's own axes: the camera's matrix on the part's is scaled
    /// (`Be_flg`'s `0x400`).
    Own([i16; 3]),
    /// Along the room's axes, however the part is turned: its matrix is
    /// scaled, and the camera's goes on that (`Be_flg`'s `0x2000`).
    Room([i16; 3]),
}

impl DrawSize {
    /// `size` along the room's axes where the part is `squashed`, else its own.
    pub fn new(size: [i16; 3], squashed: bool) -> Self {
        if squashed {
            Self::Room(size)
        } else {
            Self::Own(size)
        }
    }
}

/// `BYTE_00522124`: how many times `ObjTexture_create_handle` halves a
/// triangle, and each of its halves.
const SPLITS: u32 = 3;

impl TmdObject {
    /// `ObjTexture_create_handle` (`0x433400`): the object with every
    /// triangle cut in eight, as RE 2 draws the parts of its doors that ask
    /// for it, and two rooms' objects.
    ///
    /// `0x432F80` cuts a triangle at the middle of its longest edge, and
    /// both halves again, twice. The new corner's position and normal are
    /// the edge's averages in whole units, chopped toward 0 (the work object
    /// holds words, `ModifyVertex` `0x41611B` through `__ftol`), and its
    /// texture coordinates bytes, rounded down, so the picture on a door
    /// creeps by about a texel on the way across it.
    ///
    /// An object that would have more vertices or normals than a primitive
    /// can name stays whole.
    pub fn split_triangles(&self) -> Self {
        let corners = self.prims.len() * ((1 << SPLITS) - 1);
        let limit = usize::from(u16::MAX);
        if self.vertices.len() + corners > limit || self.normals.len() + corners > limit {
            return self.clone();
        }
        let mut split = Self {
            vertices: self.vertices.clone(),
            normals: self.normals.clone(),
            prims: Vec::with_capacity(self.prims.len() << SPLITS),
            size: self.size,
            screen: self.screen,
        };
        for prim in &self.prims {
            split.halve(prim.clone(), SPLITS);
        }
        split
    }

    /// `0x432F80`: `prim` cut `times` times into this object.
    fn halve(&mut self, prim: TmdPrim, times: u32) {
        let positions = prim.vertices.map(|index| {
            let vertex = self.vertices.get(usize::from(index))?;
            Some(vertex.map(i32::from))
        });
        let [Some(a), Some(b), Some(c)] = positions else {
            self.prims.push(prim);
            return;
        };
        if times == 0 {
            self.prims.push(prim);
            return;
        }
        // `0x432F50`. The first two lengths are kept as floats and the last
        // is compared as it was worked out.
        let squared = |from: [i32; 3], to: [i32; 3]| {
            let axes = from.iter().zip(to);
            axes.map(|(&from, to)| f64::from(from - to).powi(2))
                .sum::<f64>()
        };
        let (first, second) = (squared(a, b) as f32, squared(b, c) as f32);
        let third = squared(c, a);
        let (from, to) = if first <= second && third < f64::from(second) {
            (1, 2)
        } else if first > second && third < f64::from(first) {
            (0, 1)
        } else {
            (0, 2)
        };
        let ends = positions.map(Option::unwrap_or_default);
        let halfway = |from: [i32; 3], to: [i32; 3]| -> [i16; 3] {
            std::array::from_fn(|axis| ((from[axis] + to[axis]) / 2) as i16)
        };
        let vertex = self.vertices.len() as u16;
        self.vertices.push(halfway(ends[from], ends[to]));
        let [a, b] = [from, to].map(|end| {
            let normal = self.normals.get(usize::from(prim.normals[end]));
            normal.copied().unwrap_or_default().map(i32::from)
        });
        let normal = self.normals.len() as u16;
        self.normals.push(halfway(a, b));
        let uv = std::array::from_fn(|axis| {
            ((u16::from(prim.uv[from][axis]) + u16::from(prim.uv[to][axis])) / 2) as u8
        });
        // The edge of corners 0 and 2 is its corners 2 and 0 there, and the
        // half that loses the edge's first corner comes first.
        let order = if (from, to) == (0, 2) {
            [to, from]
        } else {
            [from, to]
        };
        for corner in order {
            let mut half = prim.clone();
            half.vertices[corner] = vertex;
            half.normals[corner] = normal;
            half.uv[corner] = uv;
            half.quad = None;
            self.halve(half, times - 1);
        }
    }

    /// `Texture_Move`: the part's textured primitives go to page `page` of
    /// `texture`, counted from 0 at its left, 128 texels wide, each with
    /// that page's palette row (row `page`, as an RE 2 enemy's texture has
    /// one row a page: a zombie's other clothes). A page past the texture's
    /// width (or past 15, the last a primitive can name), or one whose row
    /// the texture hasn't, moves nothing and is the error.
    pub fn texture_move(&mut self, page: u8, texture: &Texture8) -> Result<(), String> {
        let rows = texture.palettes.len() / PALETTE_ROW_LEN;
        if page > 0xF || (u32::from(page) + 1) * 128 > texture.width {
            return Err(format!(
                "page {page} is past the {} x {} texture's",
                texture.width, texture.height
            ));
        }
        if usize::from(page) >= rows {
            return Err(format!(
                "page {page}'s palette row isn't among the texture's {rows}"
            ));
        }
        // A palette row is the CLUT word's y, counted from 480.
        let row = (480 + u16::from(page)) << 6;
        for prim in self.prims.iter_mut().filter(|prim| prim.textured) {
            prim.tsb = (prim.tsb & !0xF) | u16::from(page);
            prim.clut = (prim.clut & !(0x01FF << 6)) | row;
        }
        Ok(())
    }
}

/// What `Texture_Move_GTx` has moved some of a part's polygons to: texels
/// `by` across and down from the model's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureShift {
    pub part: u8,
    /// The part's triangles and quads, each by its place among its kind.
    pub triangles: Vec<u8>,
    pub quads: Vec<u8>,
    pub by: [u8; 2],
}

impl TextureShift {
    /// The shift on its part's `object`, whose first `triangles` primitives
    /// are its triangles and the rest its quads' halves. One the part hasn't
    /// is left out, and a coordinate wraps in its byte.
    pub fn apply(&self, object: &mut TmdObject, triangles: usize) {
        let halves = self.quads.iter().flat_map(|&quad| {
            let first = triangles + usize::from(quad) * 2;
            [first, first + 1]
        });
        let own = self.triangles.iter().map(|&index| usize::from(index));
        for index in own.filter(|&index| index < triangles).chain(halves) {
            let Some(prim) = object.prims.get_mut(index) else {
                continue;
            };
            for corner in &mut prim.uv {
                for (at, by) in corner.iter_mut().zip(self.by) {
                    *at = at.wrapping_add(by);
                }
            }
        }
    }
}

/// A parsed TMD mesh, usually one animated body part per object.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tmd {
    pub objects: Vec<TmdObject>,
}

/// An 8bpp indexed texture with its palettes expanded to RGBA8.
///
/// `indices` is row-major, `width * height` bytes. `palettes` is row-major too:
/// `height`-independent CLUT rows of 256 entries each (`h` rows in file order).
/// `stp` mirrors `palettes` entry for entry: it carries the PSX CLUT word's
/// semi-transparency bit, which a textured packet blends on a per-texel basis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texture8 {
    pub width: u32,
    pub height: u32,
    pub indices: Vec<u8>,
    pub palettes: Vec<[u8; 4]>,
    /// One STP flag per palette entry; empty when the decoder had no CLUT.
    pub stp: Vec<bool>,
}

impl Texture8 {
    /// Look up one palette entry; out-of-range lookups are black.
    #[inline]
    pub fn palette(&self, row: usize, index: u8) -> [u8; 4] {
        self.palettes
            .get(row * PALETTE_ROW_LEN + index as usize)
            .copied()
            .unwrap_or([0, 0, 0, 0])
    }

    /// Whether one palette entry carries the STP bit; out-of-range is false.
    #[inline]
    pub fn palette_stp(&self, row: usize, index: u8) -> bool {
        self.stp
            .get(row * PALETTE_ROW_LEN + index as usize)
            .copied()
            .unwrap_or(false)
    }

    /// Whether the reference builds an STP knock-out twin for this page under
    /// palette `row`: some texels are STP and the opaque (non-STP, non-zero)
    /// texels outnumber them.
    pub fn has_knockout_twin(&self, row: usize) -> bool {
        let (mut stp, mut opaque) = (0usize, 0usize);
        for &index in &self.indices {
            if self.palette_stp(row, index) {
                stp += 1;
            } else if index != 0 {
                opaque += 1;
            }
        }
        stp > 0 && opaque > stp
    }

    /// Whether any entry of palette `row` carries the STP bit.
    pub fn row_has_stp(&self, row: usize) -> bool {
        let start = row * PALETTE_ROW_LEN;
        let end = (start + PALETTE_ROW_LEN).min(self.stp.len());
        start < end && self.stp[start..end].iter().any(|&flag| flag)
    }
}

/// The joint hierarchy: relative joint positions and the child lists.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Skeleton {
    pub relative: Vec<[i16; 3]>,
    pub children: Vec<Vec<u8>>,
}

/// One animation keyframe: a root translation, the root-motion vertex and a
/// rotation per joint.
///
/// The on-disk frame header is six `i16`s before the rotations: the first three
/// are the root joint's translation (the original's `Joint_move` writes them
/// into `joint->transform.t[0..2]`), the next three are the root-motion vertex
/// (`entity_extract_anim_vertex` reads bytes +6/+8/+10). They are separate
/// values: an attack whose joint translation is `(0, -1031, 0)` can carry a
/// vertex of `(-1031, 0, 0)`, and using one for the other puts the entity a
/// thousand units off.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Keyframe {
    pub offset: [i16; 3],
    pub vertex: [i16; 3],
    pub rotations: Vec<[i16; 3]>,
}

/// One entry in an animation clip: which keyframe to show and for how long.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClipFrame {
    pub keyframe: u16,
    pub timing: u16,
    /// An RE2 frame's word without its index (`pNow_seq`): its event marks.
    pub flags: u32,
}

/// An animation clip: an ordered list of keyframe/timing pairs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Clip {
    pub frames: Vec<ClipFrame>,
}

/// A complete EMD player/enemy model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emd {
    pub skeleton: Skeleton,
    pub keyframes: Vec<Keyframe>,
    pub clips: Vec<Clip>,
    /// The EMD directory's first chunk: the second EDD clip bank the original
    /// loads into the player's damage scratch pair (`emdScratchPtr1/2`). On
    /// enemy models it carries the player's hit/bite/grab reaction clips; the
    /// player models ship no second bank and parse an empty list.
    pub damage_clips: Vec<Clip>,
    /// The keyframes the [`Emd::damage_clips`] frames index: the original's
    /// `emdScratchPtr1` points at the EMD file base, whose own EMR-style header
    /// describes a keyframe table that ends where the damage clip table
    /// begins. This is NOT the model's main [`Emd::keyframes`] table: the
    /// damage clips' frame indices only resolve against this one.
    pub damage_keyframes: Vec<Keyframe>,
    /// An RE2 EMD's further animation banks (directory chunks 3/4 and 5/6),
    /// in file order; RE1 models have none. Their keyframes pose
    /// [`Emd::skeleton`].
    pub banks: Vec<AnimBank>,
    pub mesh: Tmd,
    pub texture: Texture8,
    /// An RE2 EMD's vertex animations (`pSa_dat`), from its first chunk.
    pub morphs: Vec<PartMorph>,
    /// How many of each part's primitives are the triangles of an RE2 EMD's
    /// MD1: the rest are the halves of its quads, two by two.
    pub triangles: Vec<u16>,
    /// How RE 2 lays a character's texture out for Direct3D; `None` for a
    /// model of any other kind.
    pub marni: Option<MarniLayout>,
}

/// How RE 2's `Pl_load_texture` (`0x443F70`) lays a character's texture
/// out under `Graphicsprdata` 2, the player's, an enemy's and the
/// gallery's: each 128-column strip is baked through its own palette, so a
/// texel's colour is its strip's whatever its packet's CLUT. A TIM wider
/// than 256 is cut into surfaces as [`crate::render`]'s sampler models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MarniLayout {
    /// The palette each strip is baked through.
    pub strips: [u8; 4],
    /// The enemy's id, whose parts `Marni_mapping_tmd` may split; `None` for
    /// a player.
    pub id: Option<u8>,
}

impl MarniLayout {
    /// A player's: strip `k` through palette `k`.
    pub const CHARACTER: Self = Self {
        strips: [0, 1, 2, 3],
        id: None,
    };

    /// An enemy's: id 0x36 blits its first strip, then starts the strips'
    /// loop at column 128 on the same palette.
    pub fn enemy(id: u8) -> Self {
        Self {
            strips: if id == 0x36 {
                [0, 0, 1, 2]
            } else {
                [0, 1, 2, 3]
            },
            id: Some(id),
        }
    }
}

impl Emd {
    /// The bytes the decoded model holds: its skeleton, animations, mesh,
    /// morphs and its texture's indices and palettes. A file's parts can
    /// share their vertices and primitives, each part decoding its own, so
    /// this can be far more than the file.
    pub fn decoded_bytes(&self) -> usize {
        use std::mem::size_of;
        const VECTOR: usize = size_of::<[i16; 3]>();
        let keyframes = |list: &[Keyframe]| -> usize {
            list.iter()
                .map(|keyframe| size_of::<Keyframe>() + keyframe.rotations.len() * VECTOR)
                .sum()
        };
        let clips = |list: &[Clip]| -> usize {
            list.iter()
                .map(|clip| size_of::<Clip>() + clip.frames.len() * size_of::<ClipFrame>())
                .sum()
        };
        let shapes = |list: &[Vec<[i16; 3]>]| -> usize {
            list.iter()
                .map(|shape| size_of::<Vec<[i16; 3]>>() + shape.len() * VECTOR)
                .sum()
        };
        let skeleton = self.skeleton.relative.len() * VECTOR
            + self
                .skeleton
                .children
                .iter()
                .map(|children| size_of::<Vec<u8>>() + children.len())
                .sum::<usize>();
        let mesh: usize = self
            .mesh
            .objects
            .iter()
            .map(|object| {
                size_of::<TmdObject>()
                    + (object.vertices.len() + object.normals.len()) * VECTOR
                    + object.prims.len() * size_of::<TmdPrim>()
            })
            .sum();
        let banks: usize = self
            .banks
            .iter()
            .map(|bank| keyframes(&bank.keyframes) + clips(&bank.clips))
            .sum();
        let morphs: usize = self
            .morphs
            .iter()
            .map(|morph| {
                size_of::<PartMorph>()
                    + morph.base.len() * VECTOR
                    + shapes(&morph.targets)
                    + shapes(&morph.joint_targets)
                    + shapes(&morph.all_targets)
                    + (morph.joints.len() + morph.all_joints.len()) * size_of::<(u8, [i16; 3])>()
                    + morph.weights.len() * size_of::<i16>()
            })
            .sum();
        let texture = self.texture.indices.len()
            + self.texture.palettes.len() * size_of::<[u8; 4]>()
            + self.texture.stp.len();
        skeleton
            + mesh
            + banks
            + morphs
            + self.triangles.len() * size_of::<u16>()
            + texture
            + keyframes(&self.keyframes)
            + keyframes(&self.damage_keyframes)
            + clips(&self.clips)
            + clips(&self.damage_clips)
    }
}

/// The shapes a part of the mesh can blend between (`Sa_parts_allmv`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PartMorph {
    pub part: u8,
    /// The part's vertices at rest, in the part's order.
    pub base: Vec<[i16; 3]>,
    /// Each target's vertices, in the same order.
    pub targets: Vec<Vec<[i16; 3]>>,
    /// The part's children and where they sit under it at rest: the first
    /// of the chunk's tables of joint positions.
    pub joints: Vec<(u8, [i16; 3])>,
    /// Where each target puts those children, from the table the high half
    /// of its weight's word names, in the order of [`PartMorph::joints`].
    pub joint_targets: Vec<Vec<[i16; 3]>>,
    /// `FUN_004e0070`'s version of [`PartMorph::joints`] and
    /// [`PartMorph::joint_targets`]: every part but the root, not the
    /// children of this part alone.
    pub all_joints: Vec<(u8, [i16; 3])>,
    pub all_targets: Vec<Vec<[i16; 3]>>,
    /// Each target's weight as the model's data holds it (the low half of
    /// the word `Sa_parts_allmv` reads), which a body that doesn't move it
    /// is drawn with.
    pub weights: Vec<i16>,
}

/// Win32 `MulDiv(value, factor, 0x1000)`: rounded to the nearest, halves away
/// from zero.
pub(crate) fn mul_div_4096(value: i32, factor: i32) -> i32 {
    let product = i64::from(value) * i64::from(factor);
    let half = if product < 0 { -2048 } else { 2048 };
    ((product + half) / 4096) as i32
}

impl PartMorph {
    /// The part's vertices blended through each target in turn by its
    /// weight, where 0x1000 is all of it (`LoadAverageShort12`).
    pub fn shape(&self, weights: &[i16]) -> Vec<[i16; 3]> {
        let mut shape = self.base.clone();
        for (target, &weight) in self.targets.iter().zip(weights) {
            if weight == 0 {
                continue;
            }
            for (vertex, to) in shape.iter_mut().zip(target) {
                *vertex = std::array::from_fn(|axis| {
                    let keep = 0xFFF - i32::from(weight);
                    let kept = mul_div_4096(i32::from(vertex[axis]), keep) as i16;
                    let moved = mul_div_4096(i32::from(to[axis]), i32::from(weight)) as i16;
                    kept.wrapping_add(moved)
                });
            }
        }
        shape
    }

    /// `Sa_parts_allmv`'s children: each at its place at rest, blended
    /// through each target's place by its weight (`LoadAverage12`, where the
    /// rest keeps 0xfff).
    pub fn joint_offsets(&self, weights: &[i16]) -> Vec<(u8, [i16; 3])> {
        Self::blend(&self.joints, &self.joint_targets, weights, false)
    }

    /// `FUN_004e0070`: every part's place blended the same way, but through
    /// a target of no weight too, which rounds a place past 0x800 down by one.
    pub fn all_joint_offsets(&self, weights: &[i16]) -> Vec<(u8, [i16; 3])> {
        Self::blend(&self.all_joints, &self.all_targets, weights, true)
    }

    fn blend(
        rest: &[(u8, [i16; 3])],
        targets: &[Vec<[i16; 3]>],
        weights: &[i16],
        weightless: bool,
    ) -> Vec<(u8, [i16; 3])> {
        let mut joints: Vec<(u8, [i32; 3])> = rest
            .iter()
            .map(|&(child, at)| (child, at.map(i32::from)))
            .collect();
        for (target, &weight) in targets.iter().zip(weights) {
            if weight == 0 && !weightless {
                continue;
            }
            let weight = i32::from(weight);
            for ((_, at), to) in joints.iter_mut().zip(target) {
                // `LoadAverage12`: `MulDiv` of each term by 0x1000, which rounds
                // to the nearest.
                *at = std::array::from_fn(|axis| {
                    mul_div_4096(at[axis], 0xFFF - weight)
                        + mul_div_4096(i32::from(to[axis]), weight)
                });
            }
        }
        joints
            .into_iter()
            .map(|(child, at)| (child, at.map(|axis| axis as i16)))
            .collect()
    }
}

/// One animation bank: a keyframe table and the clips that index it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AnimBank {
    pub keyframes: Vec<Keyframe>,
    pub clips: Vec<Clip>,
}

/// The RDT-embedded player animation pair (pointer slots 9 and 10): an EMR
/// armature/keyframe header plus an EDD clip table. The clips are the
/// room-specific push, vault and ladder motions the original drives with
/// `Joint_move` through `jointMoveData2`/`jointMoveData3`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoomAnim {
    pub skeleton: Skeleton,
    pub keyframes: Vec<Keyframe>,
    pub clips: Vec<Clip>,
}

/// An RE2 weapon PLW: the clips the character plays holding the weapon
/// (posing the PLD's skeleton), the hand-and-weapon mesh whose first part
/// stands in for the character's right hand, and the weapon's texels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plw {
    pub keyframes: Vec<Keyframe>,
    pub clips: Vec<Clip>,
    pub mesh: Tmd,
    pub texture: Texture8,
}

/// A no-weapon EMW animation + mesh file. The EMW carries its own armature and
/// keyframes; its locomotion clips drive the same 15-joint skeleton as the EMD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emw {
    pub skeleton: Skeleton,
    pub keyframes: Vec<Keyframe>,
    pub clips: Vec<Clip>,
    pub mesh: Tmd,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prim(tsb: u16, clut: u16, textured: bool) -> TmdPrim {
        TmdPrim {
            vertices: [0; 3],
            normals: [0; 3],
            uv: [[0; 2]; 3],
            clut,
            tsb,
            textured,
            blend: false,
            mix: PacketMix::Weighted,
            raw_y: false,
            flat_color: None,
            quad: None,
            uv_nudge: [0; 3],
        }
    }

    /// Two halves of a panel 8 wide and 3 high, its texture 100 and 51
    /// texels.
    fn panel() -> TmdObject {
        let corners = [[0i16, 0, 0], [8, 0, 0], [0, 3, 0], [8, 3, 0]];
        let half = |vertices: [u16; 3]| TmdPrim {
            vertices,
            normals: vertices,
            uv: vertices.map(|at| [(at as u8 & 1) * 100, (at as u8 >> 1) * 51]),
            ..prim(0, 0, true)
        };
        TmdObject {
            vertices: corners.to_vec(),
            normals: corners.map(|[x, _, _]| [x * 100, 0, 4096]).to_vec(),
            prims: vec![half([0, 1, 2]), half([1, 3, 2])],
            size: DrawSize::Whole,
            screen: None,
        }
    }

    /// The first cut is the diagonal's, and the half that keeps its end
    /// comes first; the next ones are the longer of what is left. Each new
    /// corner is in whole units, and each texture coordinate rounds down at
    /// every cut.
    #[test]
    fn a_split_triangle_is_eight_and_its_texels_round_down_at_each_cut() {
        let whole = panel();
        let split = whole.split_triangles();
        assert_eq!(split.prims.len(), 16);
        assert_eq!(split.vertices.len(), 4 + 14);
        assert_eq!(split.normals.len(), 4 + 14);
        assert_eq!(split.vertices[..4], whole.vertices);
        // The diagonal's middle, then the first half's longest edge's.
        assert_eq!(split.vertices[4], [4, 1, 0]);
        assert_eq!(split.normals[4], [400, 0, 4096]);
        let corner = |vertex: u16| {
            let at = |prim: &TmdPrim| prim.vertices.iter().position(|&at| at == vertex);
            let prim = split.prims.iter().find(|prim| at(prim).is_some()).unwrap();
            prim.uv[at(prim).unwrap()]
        };
        assert_eq!(corner(4), [50, 25]);
        // Its first half is the corners 0 and 2 and that middle, whose edge
        // from 2 is the longer (20 to 17).
        assert_eq!(split.vertices[5], [2, 2, 0]);
        assert_eq!(corner(5), [25, 38]);
    }

    /// A triangle's corners, their texels 0, 100 and 200 across, and the
    /// first two halves of it.
    fn first_cut(corners: [[i16; 3]; 3]) -> ([i16; 3], [[[i16; 3]; 3]; 2]) {
        let mut object = TmdObject {
            vertices: corners.to_vec(),
            normals: vec![[0, 0, 4096]],
            prims: Vec::new(),
            ..TmdObject::default()
        };
        let prim = TmdPrim {
            vertices: [0, 1, 2],
            uv: [[0, 0], [100, 0], [200, 0]],
            ..prim(0, 0, true)
        };
        object.halve(prim, 1);
        let halves = [0, 1].map(|half| {
            let prim: &TmdPrim = &object.prims[half];
            prim.vertices.map(|at| object.vertices[usize::from(at)])
        });
        (object.vertices[3], halves)
    }

    /// Which edge is cut, ties included, and which half comes first: the one
    /// that loses the edge's first corner (the edge of 0 and 2 starts at 2).
    #[test]
    fn a_triangle_is_cut_at_its_longest_edge() {
        // Edge 0 to 1.
        let [a, b, c] = [[0, 0, 0], [100, 0, 0], [50, 10, 0]];
        let m = [50, 0, 0];
        assert_eq!(first_cut([a, b, c]), (m, [[m, b, c], [a, m, c]]));
        // Edge 1 to 2.
        let [a, b, c] = [[50, 10, 0], [0, 0, 0], [100, 0, 0]];
        assert_eq!(first_cut([a, b, c]), (m, [[a, m, c], [a, b, m]]));
        // Edge 0 to 2.
        let [a, b, c] = [[0, 0, 0], [50, 10, 0], [100, 0, 0]];
        assert_eq!(first_cut([a, b, c]), (m, [[a, b, m], [m, b, c]]));
        // The first two as long as each other, the last shorter: 1 to 2.
        let [a, b, c] = [[-10, 0, 0], [0, 100, 0], [10, 0, 0]];
        assert_eq!(first_cut([a, b, c]).0, [5, 50, 0]);
        // The last as long as the second, or as the first: 0 to 2.
        let [a, b, c] = [[-10, 0, 0], [10, 0, 0], [0, 100, 0]];
        assert_eq!(first_cut([a, b, c]).0, [-5, 50, 0]);
        let [a, b, c] = [[0, 100, 0], [-10, 0, 0], [10, 0, 0]];
        assert_eq!(first_cut([a, b, c]).0, [5, 50, 0]);
    }

    /// A corner between units is chopped toward 0, on either side of it.
    #[test]
    fn a_new_corner_is_chopped_toward_zero() {
        // `DOOR00.DO2`'s front, 6602 by 3599.
        let front = [[143, 2, -3599], [143, -6600, 0], [143, 2, 0]];
        assert_eq!(first_cut(front).0, [143, -3299, -1799]);
        let back = [[-143, -2, 3599], [-143, 6600, 0], [-143, -2, 0]];
        assert_eq!(first_cut(back).0, [-143, 3299, 1799]);
    }

    /// The first two lengths are compared as floats: 4096 squared and one more
    /// is 4096 squared, so the first edge is no longer than the second.
    #[test]
    fn long_edges_are_compared_as_floats() {
        let corners = [[0, 0, 0], [4096, 1, 0], [0, 1, 0]];
        assert_eq!(first_cut(corners).0, [2048, 1, 0]);
    }

    /// The new corner's normal is the edge's average, chopped toward 0, and
    /// goes to the corner each half has new.
    #[test]
    fn a_new_corners_normal_is_its_edges_average() {
        let mut object = TmdObject {
            vertices: vec![[0, 0, 0], [50, 10, 0], [100, 0, 0]],
            normals: vec![[-5, 0, 4096], [9, 9, 9], [0, 3, 4095]],
            prims: Vec::new(),
            ..TmdObject::default()
        };
        let prim = TmdPrim {
            vertices: [0, 1, 2],
            normals: [0, 1, 2],
            ..prim(0, 0, true)
        };
        object.halve(prim, 1);
        assert_eq!(object.normals[3..], [[-2, 1, 4095]]);
        let halves: Vec<_> = object.prims.iter().map(|prim| prim.normals).collect();
        assert_eq!(halves, [[0, 1, 3], [3, 1, 2]]);
    }

    #[test]
    fn a_triangle_without_its_corners_is_kept_whole() {
        let mut object = panel();
        object.prims[0].vertices[2] = 9;
        let split = object.split_triangles();
        assert_eq!(split.prims.len(), 1 + 8);
        assert_eq!(split.prims[0], object.prims[0]);
    }

    /// `Texture_Move_GTx`: the numbers are within the triangles and within the
    /// quads, whose two halves move together, the others stay, a coordinate
    /// wraps in its byte, and one the part hasn't moves nothing.
    #[test]
    fn a_texture_shift_moves_its_own_triangles_and_quads() {
        let mut object = TmdObject {
            prims: vec![prim(0, 0, true); 2 + 2 * 2],
            ..Default::default()
        };
        object.prims[1].uv = [[250, 3], [0, 0], [10, 20]];
        let shift = TextureShift {
            part: 0,
            triangles: vec![1, 2, 9],
            quads: vec![1, 9],
            by: [8, 0xFC],
        };
        shift.apply(&mut object, 2);
        let uv: Vec<_> = object.prims.iter().map(|prim| prim.uv).collect();
        let (still, moved) = ([[0; 2]; 3], [[8, 0xFC]; 3]);
        let own = [[2, 0xFF], [8, 0xFC], [18, 16]];
        assert_eq!(uv, [still, own, still, still, moved, moved]);
    }

    /// A zombie's part on page 1 (palette row 0x1E1) moved to page 3 takes
    /// row 0x1E3, and one on page 0 moved to page 2 takes row 0x1E2, as
    /// `Em10_Init` passes `Texture_Move` the page and its row; an
    /// untextured primitive keeps its words.
    /// A texture `pages` pages wide with a palette row a page.
    fn texture(pages: u32) -> Texture8 {
        Texture8 {
            width: pages * 128,
            height: 256,
            indices: Vec::new(),
            palettes: vec![[0; 4]; pages as usize * PALETTE_ROW_LEN],
            stp: Vec::new(),
        }
    }

    /// A page the texture hasn't, or whose palette row it hasn't, moves
    /// nothing: a two-page replacement for a four-page zombie, a page past
    /// 15 (which a primitive's four bits would wrap to 0), and a wide
    /// texture short of rows.
    #[test]
    fn texture_move_refuses_a_page_the_texture_hasnt() {
        let before = vec![prim(0x81, 0x7840, true)];
        let mut object = TmdObject {
            prims: before.clone(),
            ..TmdObject::default()
        };
        assert!(
            object
                .texture_move(3, &texture(2))
                .unwrap_err()
                .contains("page 3")
        );
        assert!(object.texture_move(16, &texture(32)).is_err());
        let short = Texture8 {
            palettes: vec![[0; 4]; 2 * PALETTE_ROW_LEN],
            ..texture(4)
        };
        assert!(
            object
                .texture_move(3, &short)
                .unwrap_err()
                .contains("palette row")
        );
        assert_eq!(object.prims, before);
        assert!(object.texture_move(1, &texture(2)).is_ok());
    }

    /// The row is the destination page's, whatever row the primitive had: a
    /// mod's primitive on page 1 with row 0 goes to page 2 with row 2, and
    /// page 3 of a texture with three rows is refused.
    #[test]
    fn texture_move_writes_the_destination_pages_row() {
        let mut object = TmdObject {
            prims: vec![prim(0x81, 0x7800 | 0x5, true)],
            ..TmdObject::default()
        };
        let three_rows = Texture8 {
            palettes: vec![[0; 4]; 3 * PALETTE_ROW_LEN],
            ..texture(4)
        };
        assert!(object.texture_move(3, &three_rows).is_err());
        object.texture_move(2, &three_rows).unwrap();
        assert_eq!(
            (object.prims[0].tsb, object.prims[0].clut),
            (0x82, 0x7880 | 0x5)
        );
    }

    #[test]
    fn texture_move_takes_the_page_and_its_palette_row() {
        let mut object = TmdObject {
            prims: vec![
                prim(0x81, 0x7840, true),
                prim(0x80, 0x7800, true),
                prim(0x81, 0x7840, false),
            ],
            ..TmdObject::default()
        };
        object.texture_move(3, &texture(4)).unwrap();
        assert_eq!((object.prims[0].tsb, object.prims[0].clut), (0x83, 0x78C0));
        assert_eq!((object.prims[1].tsb, object.prims[1].clut), (0x83, 0x78C0));
        assert_eq!((object.prims[2].tsb, object.prims[2].clut), (0x81, 0x7840));
        object.texture_move(2, &texture(4)).unwrap();
        assert_eq!((object.prims[0].tsb, object.prims[0].clut), (0x82, 0x7880));
    }
}
