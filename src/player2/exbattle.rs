//! The four players on Extreme Battle's character choice (`ExBattle`,
//! `0x4EA320`): Ada, Leon, Claire and Chris in works 0 to 3, each its own
//! `PL<id>CH.PLD` with its weapon's texture pasted in (`Ex_load_pld`,
//! `Ex_load_plw`), its motions (`ExPl_animate`) and a light of its own that
//! comes up on the one the cursor is on (`Ex_set_light`). The choice's
//! script turns the stage ([`ExModel::place`]); the engine plays the rest.

use super::*;
use crate::model::Emd;

/// The works, in the choice's order.
pub const WORKS: usize = 4;
/// Each work's player (`0x53B54A`, 0x14 bytes apart).
pub const IDS: [u8; WORKS] = [0xE, 0, 1, 0xB];
/// The weapon whose texture each work's model takes (`Ex_load_plw`'s
/// `pl0ew0d`, `pl00w02`, `pl01w09` and `pl0bw08`).
const WEAPONS: [u8; WORKS] = [0xD, 2, 9, 8];
/// Each work's place and turn (`0x53B538`): x, z and `Cdir_y`, y 0.
const PLACES: [(i32, i32, u16); WORKS] = [
    (0, -2250, 0),
    (2250, 0, 3584),
    (0, 2250, 3904),
    (-2250, 0, 2048),
];
/// `Ex_set_view`: the eye and the point it looks at, and `SetGeomScreen`.
pub const VIEW: ([i32; 3], [i32; 3]) = ([0x1446, -0x960, 0x30C], [0, -0x7D0, 0x82]);
pub const FOV: i32 = 300;
/// `Set_clear_color(0x40, 0x40, 0x40)` in `Ex_Set_light`.
pub const AMBIENT: u8 = 0x40;
/// `PartsWork_link`'s `Poly_rgb` for every part, `0x808080`.
pub const POLY_RGB: u8 = 0x80;
/// `FUN_004eafc0`: the light stands 0x4B0 along x and 1000 above the
/// work, reaches 8000, and has a gain of 1.
const LIGHT_OFFSET: [i32; 3] = [0x4B0, -1000, 0];
const LIGHT_RANGE: u16 = 8000;
const LIGHT_GAIN: i32 = 1;
/// `ExBattle_mv01` and `ExBattle_mv03`: the colour's step a tick, and the
/// level under which it still comes up.
const LIGHT_STEP: u8 = 0x14;
const LIGHT_TOP: u8 = 0xDD;
/// `Joint_move`'s step in `ExPl_animate`.
const STEP: u16 = 0x200;

/// Claire's part 0x13 (`FUN_004eaae0`), past her ponytail: its place on her
/// right hand, part 0xB.
const CLAIRE_HAND_PART: [i32; 3] = [0x40, 0x3C0, 0];
const RIGHT_HAND: usize = 0xB;

/// A work's model: its PLD with the weapon's texels, and an empty room for
/// the routines' [`Tick`].
pub struct ExAssets {
    pub body: std::sync::Arc<Emd>,
    room: RoomState,
}

impl ExAssets {
    /// `Ex_load_pld` and `Ex_load_plw` for work `slot`, from disc `disc`'s
    /// folder (`fg_status` bit 31) or else the other's.
    pub fn load(pack: &crate::pack::Pack, slot: usize, disc: u8) -> anyhow::Result<Self> {
        let id = IDS[slot];
        let weapon = WEAPONS[slot];
        let read = |path: &dyn Fn(u8) -> String| {
            [disc & 1, !disc & 1]
                .into_iter()
                .find_map(|disc| pack.read(&path(disc)).ok())
                .ok_or_else(|| anyhow::anyhow!("no {}", path(disc & 1)))
        };
        let pld = read(&|disc| format!("player/{id:02x}/model_ch_{disc}.pld"))?;
        let plw = read(&|disc| format!("player/{id:02x}/weapon/{weapon:02x}_{disc}.plw"))?;
        let mut body = crate::emd2::parse_pld(&pld)?;
        let plw = crate::emd2::parse_plw(&plw)?;
        // `Marni_merge_wp_texture`: only the weapon's texels; the model's
        // own mesh holds the weapon.
        body.texture = crate::emd2::weapon_texture(&body.texture, &plw.texture);
        Ok(Self::new(body))
    }

    pub fn new(body: Emd) -> Self {
        Self {
            body: std::sync::Arc::new(body),
            room: RoomState::default(),
        }
    }
}

/// A work's light (`0x694220`, 0x10 bytes a work): `ExBattle_mv00` to
/// `mv03`'s state and the colour it has reached.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExLight {
    pub state: u8,
    pub level: u8,
}

/// One of the four works.
#[derive(Debug, Clone)]
pub struct ExModel {
    pub work: Work,
    pub body: PlayerState,
    /// `Routine_0`: the work's number.
    pub slot: usize,
    pub light: ExLight,
    /// Part 0's world `Workm.t` as the last sort left it, which the next
    /// `Ex_set_light` lights from: it runs before the sort.
    drawn_root: Option<[i32; 3]>,
}

impl ExModel {
    /// `FUN_004ea990` and `FUN_004eafc0`: work `slot` in its place, its
    /// routines and motion at 0, its light off.
    pub fn new(slot: usize) -> Self {
        let room = RoomState::default();
        let mut body = player::spawn(crate::state::RoomId::parse("1000").unwrap(), &room);
        let (x, z, cdir) = PLACES[slot];
        body.pos = [x, 0, z];
        body.angle = cdir;
        let work = Work {
            routine: [slot as u8, 0, 0, 0],
            move_no: 0,
            move_cnt: 0,
            hokan: 0,
            bank: Bank::Pld,
            ..Work::default()
        };
        Self {
            work,
            body,
            slot,
            light: ExLight::default(),
            drawn_root: None,
        }
    }

    pub fn id(&self) -> u8 {
        IDS[self.slot]
    }

    /// `FUN_004eba10`'s place and turn for the work, as the choice's script
    /// runs them.
    pub fn place(&mut self, x: i32, z: i32, cdir: u16) {
        self.body.pos = [x, 0, z];
        self.body.angle = cdir;
    }

    /// `ExBattle_03`'s first tick, on the chosen work: Ada's second motion
    /// played to its end and held there, another's third.
    pub fn confirm(&mut self) {
        if self.slot == 0 {
            self.work.move_no = 1;
            self.work.routine[2] = 1;
        } else {
            self.work.move_no = 2;
            self.work.routine[2] = 3;
        }
        self.work.move_cnt = 0;
        self.work.hokan = 0;
    }

    /// Run `f` on the work's [`Mover`] over `assets`' banks.
    fn with<R>(&mut self, assets: &ExAssets, f: impl FnOnce(&mut Mover<'_, '_>) -> R) -> R {
        let empty: (&[Clip], &[Keyframe]) = (&[], &[]);
        let bank = (
            assets.body.clips.as_slice(),
            assets.body.keyframes.as_slice(),
        );
        let tick = Tick {
            room: &assets.room,
            skeleton: &assets.body.skeleton,
            morphs: &assets.body.morphs,
            banks: Banks {
                pld: bank,
                weapon: empty,
                room: empty,
                held: empty,
            },
            input: Input::default(),
            options: Options::default(),
            id: self.id(),
            life: 200,
            poisoned: false,
            stopped: false,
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
        let mut mover = Mover::new(&mut self.work, &mut self.body, &tick);
        f(&mut mover)
    }

    /// `ExPl_animate` on the work: Leon, Claire and Chris play their first
    /// motion from its start, then loop their second; a confirm's motion
    /// plays to its end (`Routine_2` 3) and stops there (4). Ada loops the
    /// motion she has until the confirm's (`Routine_2` 1) ends (2). Without
    /// a model the work's motion bytes stand still.
    pub fn animate(&mut self, assets: Option<&ExAssets>) {
        let ada = self.id() == 0xE;
        let r2 = self.work.routine[2];
        if !ada && r2 == 0 {
            self.work.move_no = 0;
            self.work.move_cnt = 0;
            self.work.hokan = 0;
            self.work.routine[2] = 1;
        }
        let Some(assets) = assets else {
            return;
        };
        self.work.bank = Bank::Pld;
        let r2 = self.work.routine[2];
        match (ada, r2) {
            (false, 1) => {
                if self.with(assets, |mover| mover.joint_move_late(STEP)) {
                    self.work.move_no = 1;
                    self.work.move_cnt = 0;
                    self.work.hokan = 0;
                    self.work.routine[2] = 2;
                }
            }
            (false, 2) | (true, 0) => {
                self.with(assets, |mover| mover.joint_move_late(STEP));
            }
            // The confirm's motion, to its end.
            (false, 3) | (true, 1) if self.with(assets, |mover| mover.joint_move_late(STEP)) => {
                self.work.routine[2] = if ada { 2 } else { 4 };
            }
            _ => {}
        }
    }

    /// `Ex_set_light`'s `ExBattle_mv00` to `mv03`: the light comes up by
    /// 0x14 a tick on the work the cursor is on (`cursor`) and goes down on
    /// the others.
    pub fn light_step(&mut self, cursor: usize) {
        let on = self.slot == cursor;
        let light = &mut self.light;
        match light.state {
            0 => {
                if on {
                    light.state = 1;
                }
            }
            1 => {
                if !on {
                    light.state = 3;
                } else if light.level < LIGHT_TOP {
                    light.level = light.level.wrapping_add(LIGHT_STEP);
                } else {
                    light.state = 2;
                }
            }
            2 => {
                if !on {
                    light.state = 3;
                }
            }
            _ => {
                if on {
                    light.state = 1;
                } else if light.level == 0 {
                    light.state = 0;
                } else {
                    light.level = light.level.wrapping_sub(LIGHT_STEP);
                }
            }
        }
    }

    /// The parts' world matrices `ExPl_sort` draws by, Claire's hair swung
    /// first, and part 0's place kept for the next
    /// tick's light.
    pub fn sort(&mut self, assets: &ExAssets) -> Vec<crate::anim::Mat4x3> {
        let mut joints: Vec<crate::anim::Mat4x3> = self
            .with(assets, |mover| mover.posed_parts())
            .into_iter()
            .map(|part| part.map_or_else(crate::anim::Mat4x3::default, |part| part.drawn()))
            .collect();
        // `Ex_pl_after`'s `Op_PartsSort05`.
        if self.id() == 1
            && let Some(&hand) = joints.get(RIGHT_HAND)
        {
            self.with(assets, |mover| {
                mover.swing_hair(Some(crate::hair2::Hair::Ponytail));
            });
            joints.extend(self.work.hair.worlds());
            let local = crate::anim::Mat4x3 {
                r: crate::anim::IDENTITY_MATRIX,
                t: CLAIRE_HAND_PART,
            };
            joints.push(crate::anim::Arithmetic::Re2.compose(&hand, &local));
        }
        // Ada's part 15 hangs from part 0 with `Be_flg` 0 (`FUN_004eac60`):
        // it isn't drawn, and the parts past the skeleton have no matrix.
        joints.truncate(assets.body.mesh.objects.len());
        if let Some(root) = joints.first() {
            self.drawn_root = Some(root.t);
        }
        joints
    }

    /// The root the light is taken at: part 0 as the last sort left it, or
    /// the origin before the first.
    pub fn light_root(&self) -> [i32; 3] {
        self.drawn_root.unwrap_or([0; 3])
    }

    /// `Ex_Set_light` and `Ex_calc_light` at `root`: one point light at
    /// `LIGHT_OFFSET` from the work, its colour the light's level for each
    /// channel, by how far it is across x and z (each `>> 4`) of its range,
    /// and the direction from it to `root`.
    pub fn lighting(&self, root: [i32; 3]) -> crate::render::EntityLight {
        let pos = self.body.pos;
        let light = [0, 1, 2].map(|axis| i32::from((pos[axis] + LIGHT_OFFSET[axis]) as i16));
        let offset = [0, 1, 2].map(|axis| (root[axis] - light[axis]) >> 4);
        let range = i32::from(LIGHT_RANGE >> 4);
        let distance = square_root0(
            offset[2]
                .wrapping_mul(offset[2])
                .wrapping_add(offset[0].wrapping_mul(offset[0])),
        );
        let reach = range.wrapping_sub(distance).max(0);
        let level = (i32::from(self.light.level) * reach / range) as u8;
        let length = offset
            .iter()
            .map(|v| f64::from(*v).powi(2))
            .sum::<f64>()
            .sqrt()
            .max(1.0);
        let gain = f64::from(LIGHT_GAIN);
        let source = crate::render::EntityLightSource {
            dir: [
                (f64::from(offset[0]) / length * 4096.0 * gain) as i32,
                (-f64::from(offset[1]) / length * 4096.0 * gain) as i32,
                (f64::from(offset[2]) / length * 4096.0 * gain) as i32,
            ],
            color: [level; 3],
        };
        let dark = crate::render::EntityLightSource {
            dir: [0; 3],
            color: [0; 3],
        };
        crate::render::EntityLight {
            ambient: [f64::from(AMBIENT); 3],
            sources: [source, dark, dark],
            full: 0xFF,
        }
    }

    /// The trace's `exbm` for the work: `Routine_2`, then `Move_no`,
    /// `Move_cnt`, `Hokan_flg` and `Mplay_flg` in hex.
    pub fn trace(&self) -> String {
        format!(
            "{},{:02x}{:02x}{:02x}00",
            self.work.routine[2], self.work.move_no, self.work.move_cnt, self.work.hokan
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_works_start_in_their_places_with_their_lights_off() {
        let ada = ExModel::new(0);
        assert_eq!((ada.body.pos, ada.body.angle), ([0, 0, -2250], 0));
        let chris = ExModel::new(3);
        assert_eq!(
            (chris.body.pos, chris.body.angle, chris.id()),
            ([-2250, 0, 0], 2048, 0xB)
        );
        assert_eq!(chris.light, ExLight::default());
        assert_eq!(chris.trace(), "0,00000000");
    }

    /// `ExBattle_mv00` to `mv03`: up by 0x14 to 0xF0 (the last step from
    /// 0xDC), held, then down by 0x14 to 0 once the cursor leaves.
    #[test]
    fn the_light_comes_up_on_the_cursor_and_goes_down_off_it() {
        let mut leon = ExModel::new(1);
        leon.light_step(1);
        assert_eq!(leon.light, ExLight { state: 1, level: 0 });
        for _ in 0..12 {
            leon.light_step(1);
        }
        assert_eq!(leon.light.level, 0xF0);
        leon.light_step(1);
        assert_eq!(
            leon.light,
            ExLight {
                state: 2,
                level: 0xF0
            }
        );
        leon.light_step(2);
        assert_eq!(leon.light.state, 3);
        for _ in 0..12 {
            leon.light_step(2);
        }
        assert_eq!(leon.light, ExLight { state: 3, level: 0 });
        leon.light_step(2);
        assert_eq!(leon.light.state, 0);
    }

    /// Without a model, `ExPl_animate` still starts the first motion of
    /// every work but Ada's.
    #[test]
    fn the_first_pass_starts_the_first_motion_but_adas() {
        let mut ada = ExModel::new(0);
        let mut claire = ExModel::new(2);
        ada.animate(None);
        claire.animate(None);
        assert_eq!(ada.work.routine[2], 0);
        assert_eq!(claire.work.routine[2], 1);
        claire.confirm();
        assert_eq!(claire.trace(), "3,02000000");
        ada.confirm();
        assert_eq!(ada.trace(), "1,01000000");
    }

    /// `Ex_Set_light`: a light of level 0xF0 with the root 0x4B0 below it
    /// along x lights at (500 - 74) / 500 of its level (`SquareRoot0` of
    /// 75 squared is 74), from straight along x but for its height.
    #[test]
    fn the_light_fades_with_distance_across_the_floor() {
        let mut leon = ExModel::new(1);
        leon.light.level = 0xF0;
        let light = leon.lighting([2250, -1000, 0]);
        let source = light.sources[0];
        assert_eq!(source.color, [(0xF0 * 426 / 500) as u8; 3]);
        // Where the exact root and `SquareRoot0`'s part: 140 along x reads
        // as 139, so 0xFF lights at 361 / 500, not 360.
        leon.light.level = 0xFF;
        let light = leon.lighting([2250 + 0x4B0 - 140 * 16, -1000, 0]);
        assert_eq!(light.sources[0].color, [(0xFF * 361 / 500) as u8; 3]);
        assert_eq!(source.dir[1], 0);
        assert!(source.dir[0] < -4000);
        assert_eq!(light.ambient, [64.0; 3]);
    }

    /// A model of `bones` parts, all on part 0, and `parts` meshes, with
    /// three two-frame clips, each frame its own keyframe.
    fn assets(bones: usize, parts: usize) -> ExAssets {
        use crate::model::{ClipFrame, Skeleton, Texture8, Tmd, TmdObject};
        let frame = |keyframe| ClipFrame {
            keyframe,
            timing: 0,
            flags: 0,
        };
        ExAssets::new(Emd {
            skeleton: Skeleton {
                relative: vec![[0; 3]; bones],
                children: std::iter::once((1..bones as u8).collect())
                    .chain((1..bones).map(|_| Vec::new()))
                    .collect(),
            },
            keyframes: (0..6)
                .map(|k| Keyframe {
                    rotations: vec![[k * 0x100, 0, 0]],
                    ..Keyframe::default()
                })
                .collect(),
            clips: (0..3)
                .map(|clip| Clip {
                    frames: vec![frame(clip * 2), frame(clip * 2 + 1)],
                })
                .collect(),
            damage_clips: Vec::new(),
            damage_keyframes: Vec::new(),
            banks: Vec::new(),
            mesh: Tmd {
                objects: vec![TmdObject::default(); parts],
            },
            texture: Texture8 {
                width: 0,
                height: 0,
                indices: Vec::new(),
                palettes: Vec::new(),
                stp: Vec::new(),
            },
            morphs: Vec::new(),
            triangles: Vec::new(),
            marni: None,
        })
    }

    /// `ExPl_animate` for Leon: `Routine_2` 0 falls through to 1 on the
    /// same pass, clip 0's end starts clip 1 under 2, which loops, and the
    /// confirm's clip 2 ends in 4, where nothing more plays.
    #[test]
    fn leons_motions_run_the_intro_the_loop_and_the_confirm() {
        let assets = assets(1, 1);
        let mut leon = ExModel::new(1);
        leon.animate(Some(&assets));
        assert_eq!(leon.trace(), "1,00010000");
        leon.animate(Some(&assets));
        assert_eq!(leon.work.routine[2], 2);
        assert_eq!((leon.work.move_no, leon.work.move_cnt), (1, 0));
        let mut seen = Vec::new();
        for _ in 0..4 {
            leon.animate(Some(&assets));
            seen.push(leon.work.move_cnt);
        }
        assert_eq!(leon.work.routine[2], 2, "clip 1 loops under 2");
        assert_eq!(leon.work.move_no, 1);
        assert_eq!(seen, [1, 0, 1, 0]);
        leon.confirm();
        leon.animate(Some(&assets));
        assert_eq!(leon.trace(), "3,02010000");
        leon.animate(Some(&assets));
        assert_eq!(leon.work.routine[2], 4);
        let held = leon.trace();
        leon.animate(Some(&assets));
        assert_eq!(leon.trace(), held, "4 plays nothing");
    }

    /// Ada: `Routine_2` 0 loops her clip 0, and the confirm's clip 1 ends
    /// in 2, where nothing more plays.
    #[test]
    fn adas_motions_loop_until_the_confirm_ends() {
        let assets = assets(1, 1);
        let mut ada = ExModel::new(0);
        let mut seen = Vec::new();
        for _ in 0..4 {
            ada.animate(Some(&assets));
            seen.push((ada.work.routine[2], ada.work.move_no, ada.work.move_cnt));
        }
        assert_eq!(seen, [(0, 0, 1), (0, 0, 0), (0, 0, 1), (0, 0, 0)]);
        ada.confirm();
        ada.animate(Some(&assets));
        assert_eq!(ada.trace(), "1,01010000");
        ada.animate(Some(&assets));
        assert_eq!(ada.work.routine[2], 2);
        let held = ada.trace();
        ada.animate(Some(&assets));
        assert_eq!(ada.trace(), held);
    }

    /// `ExPl_sort`'s parts: Claire's five past the skeleton follow it
    /// (15 to 19), and a model with fewer meshes than parts is cut to them
    /// (Ada's part 15, which isn't drawn). On a body that leans, each part
    /// is where RE 2's product puts it, to the unit.
    #[test]
    fn the_sort_adds_claires_parts_and_cuts_to_the_mesh() {
        let mut claire = ExModel::new(2);
        let mut wide = assets(15, 20);
        let body = std::sync::Arc::get_mut(&mut wide.body).unwrap();
        body.skeleton.relative[8] = [30, -1000, 0];
        body.skeleton.relative[11] = [300, -500, 100];
        for keyframe in &mut body.keyframes {
            keyframe.rotations = vec![[0; 3]; 15];
            keyframe.rotations[0] = [0x180, 0, 0x90];
        }
        claire.animate(Some(&wide));
        let joints = claire.sort(&wide);
        assert_eq!(joints.len(), 20);
        assert_eq!(claire.light_root(), joints[0].t);
        // The chain hangs from the head (part 8) and the last part from the
        // right hand (part 11), each at its place on its parent.
        let hangs = |part: usize, parent: usize, t: [i32; 3]| {
            let r = crate::anim::IDENTITY_MATRIX;
            let local = crate::anim::Mat4x3 { r, t };
            let on = crate::anim::Arithmetic::Re2.compose(&joints[parent], &local);
            assert_eq!(joints[part].t, on.t, "{part}");
            // RE 1's product puts it elsewhere.
            let re1 = crate::anim::compose(&joints[parent], &local);
            assert_ne!(joints[part].t, re1.t, "{part}");
        };
        hangs(8, 0, [30, -1000, 0]);
        hangs(11, 0, [300, -500, 100]);
        // The hair's swing places its part in sixteenths of a unit.
        let head = crate::anim::Mat4x3 {
            r: crate::anim::IDENTITY_MATRIX,
            t: [-40, -368, 0],
        };
        let on = crate::anim::Arithmetic::Re2.compose(&joints[8], &head).t;
        let off = (0..3).map(|axis| (joints[15].t[axis] - on[axis]).abs());
        assert!(off.max() <= Some(1), "{:?} {on:?}", joints[15].t);
        hangs(19, 11, [0x40, 0x3C0, 0]);
        let lean = joints[0].r[1][2].abs().min(joints[0].r[1][0].abs());
        assert!(lean > 100, "it leans: {:?}", joints[0].r);
        let mut leon = ExModel::new(1);
        let narrow = assets(15, 14);
        leon.animate(Some(&narrow));
        assert_eq!(leon.sort(&narrow).len(), 14);
    }
}
