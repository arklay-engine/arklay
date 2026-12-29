//! RE2's room objects in play: `Om_move` (`0x4CCD70`), which pushes the
//! pushable ones and holds the characters out of them, and `Om_trans`' copies
//! of where each was drawn.
//!
//! The `Id` 2 boxes (rooms 203, 216, 306, 603 and F03) fall when one stands
//! over a hole record (`Om_set_fall_dir`, `Om_move_box`).

use super::GameState;
use crate::anim::{Arithmetic, Mat4x3};
use crate::character2::{player_height, player_width};
use crate::objects::{
    CharBox, ObjectRecord, Oma, SCA_HIT_HOLE, SCA_HIT_WALL, SuperParent, floor_of_height,
    om_set_fall_dir, oma_ck_front, oma_ck_oba, oma_ck_om, oma_pull, sca_ck_hit_om,
    sca_ck_hit_om_push, sca_ck_hit_own,
};
use crate::player::PlayerState;
use crate::render::Camera;
use crate::state::RoomState;

/// `Be_flg`: the object is in play.
const BE_ACTIVE: u32 = 1;
/// `Be_flg`: nothing touches the object.
const BE_GHOST: u32 = 2;
/// `Be_flg`: the player can push the object.
const BE_PUSHABLE: u32 = 0x80;
/// `Be_flg`: the player pushes the object out of the way (mode 1) instead.
const BE_SHOVED: u32 = 0x200;
/// `Be_flg`: `Om_trans` doesn't draw the object.
const BE_HIDDEN: u32 = 0x8_0000;
/// `Id` of the boxes that fall (`Om_move_box`).
const ID_BOX: u8 = 2;
/// `GsIdMatrix`.
const IDENTITY: Mat4x3 = Mat4x3 {
    r: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]],
    t: [0, 0, 0],
};
/// `Routine_1`s that keep `Push_cnt`: the walk and the push.
const ROUTINE_WALK: u8 = 1;
const ROUTINE_PUSH: u8 = 10;
/// `Push_cnt` from which `Om_move` tries a step, the count that only tries
/// it, and the one that keeps it.
const PUSH_TRY: u8 = 6;
const PUSH_STEP: u8 = 7;

/// `Sca_ck_hit_om`'s mask for the fall's test: the records with `0x100` in
/// their id don't count.
const FALL_EXCLUDE: u16 = 0x100;
/// `Om_move_box`'s `Routine_0`: at rest, starting, falling, and the two
/// ticks of the bounce.
const FALL_REST: u8 = 0;
const FALL_START: u8 = 1;
const FALL_SLIDE: u8 = 2;
const FALL_BOUNCE_UP: u8 = 3;
const FALL_BOUNCE_DOWN: u8 = 4;
/// The tick of the fall that finds the ground.
const FALL_LOOK: u8 = 13;

/// The character slot of `Super_set`'s work number: 1 is `splayer_work`, and
/// the enemies' follow.
fn super_slot(work: u8) -> usize {
    match work {
        1 => crate::scd2::host::SPLAYER_SLOT,
        n => usize::from(n.wrapping_sub(2)),
    }
}

/// The `Id` of a box that falls (`Om_move`'s kind 2).
const FALLING_BOX: u8 = 2;

/// A water surface as [`GameState::re2_water_cells`] has it.
pub(crate) struct WaterCells {
    /// The object model pair it draws.
    pub asset: usize,
    /// Its object `Type`.
    pub kind: u16,
    /// The cells left out, a bit each, but the `flat` and `divided` ones.
    pub hidden: u128,
    /// The cells drawn as flat quads of the screen instead, each with whether
    /// its last corner is under its third.
    pub flat: Vec<(usize, bool)>,
    /// Where the surface is.
    pub world: crate::anim::Mat4x3,
    /// The cells drawn in finer pieces instead.
    pub divided: Vec<usize>,
}

impl GameState {
    /// Each water surface on show as `Mizu_trans` (`0x4C7DE0`) draws it in
    /// `room` at the script's cut: the cells `in_view` or the room leaves
    /// out, and those with a body in them that `Mizu_div_ck` (`0x4C81A0`)
    /// draws in finer pieces while any of `left` are left: the player's, the
    /// partner's, a falling box's and the enemies', in that order. One that
    /// doesn't show ([`Self::re2_water_shows`]) has none, and takes none of
    /// the pieces.
    pub(crate) fn re2_water_cells(
        &self,
        room: (u8, u8),
        cut: usize,
        left: u8,
        in_view: &dyn Fn([i32; 3]) -> bool,
        shows: &dyn Fn(&ObjectRecord) -> bool,
    ) -> Vec<WaterCells> {
        use crate::scd2::host::SPLAYER_SLOT;
        let characters = &self.re2.characters.0;
        let body = |slot: usize| {
            let character = characters.get(slot)?.as_deref()?;
            (character.be_flg & 1 != 0).then_some(character.body.pos)
        };
        let boxes = (self.objects.records.iter())
            .filter(|record| record.id == FALLING_BOX && record.be_flg & 1 != 0)
            .map(|record| record.pos);
        let bodies: Vec<[i32; 3]> = (self.entities.first().map(|player| player.pos).into_iter())
            .chain(body(SPLAYER_SLOT))
            .chain(boxes)
            .chain((0..SPLAYER_SLOT).filter_map(body))
            .collect();
        let mut left = usize::from(left);
        (self.objects.records.iter())
            .filter(|record| record.id == crate::objects::WATER_OBJECT && record.active())
            .filter(|record| shows(record))
            .filter_map(|record| {
                let (kind, pos, turn) = (record.kind, record.pos, record.rotation[1]);
                let hidden = crate::water2::hidden_cells(kind, pos, turn, room, cut, in_view);
                let flat = crate::water2::flat_cells(room, cut).iter().copied();
                let flat: Vec<_> = flat.filter(|&(cell, _)| hidden & 1 << cell == 0).collect();
                let mut divided = Vec::new();
                for &body in &bodies {
                    let cell = crate::water2::cell_of(kind, pos, turn, body);
                    if let Some(cell) = cell
                        && left > 0
                        && hidden & 1 << cell == 0
                        && !flat.iter().any(|&(flat, _)| flat == cell)
                        && !divided.contains(&cell)
                    {
                        divided.push(cell);
                        left -= 1;
                    }
                }
                Some(WaterCells {
                    asset: usize::from(record.asset?),
                    kind,
                    hidden,
                    flat,
                    world: record.world,
                    divided,
                })
            })
            .collect()
    }

    /// The camera of what looks at the room for itself, in place of the cut's.
    pub(crate) fn re2_own_camera(&self) -> Option<Camera> {
        // Extreme Battle's door: `FUN_004CBCA0`'s `Set_view` and
        // `SetGeomScreen`.
        if let Some(view) = &self.re2_ex_door_view {
            let (eye, target, screen) = view.camera;
            return Some(Camera::from_re2_view(eye, target, screen));
        }
        // ARRANGE MODE's game over: `Spiral_move`'s `Set_view` and
        // `SetGeomScreen(0xD0)`.
        let (eye, target) = self.re2_die_camera?;
        Some(Camera::from_re2_view(eye, target, 0xD0))
    }

    /// Whether the water of `record` shows at all in `room` through the cut
    /// `view`, or the camera in place of it ([`crate::water2::surface_shows`]).
    pub(crate) fn re2_water_shows(
        &self,
        room: &RoomState,
        view: usize,
        record: &ObjectRecord,
    ) -> bool {
        let model = record.asset.and_then(|pair| {
            let mut models = room.object_models.iter();
            models.find(|model| model.pair_index == usize::from(pair))
        });
        let (Some(model), Some(cut)) = (model, room.cuts.get(view)) else {
            return true;
        };
        let camera = (self.re2_own_camera()).unwrap_or_else(|| Camera::from_re2_cut(cut));
        let turned = model.turned_cells;
        model.model.objects.first().is_some_and(|object| {
            crate::water2::surface_shows(object, record.kind, turned, &camera, &record.world)
        })
    }

    /// `Om_trans`' water in the tick's draw pass, for what it counts: the
    /// cells it draws in pieces, of the `mizu_div_set` many between two
    /// passes of the scripts (`Mizu_div_ctr`).
    pub(crate) fn draw_re2_water(&mut self, room: &crate::state::RoomState) {
        let water = &mut self.re2.water_div;
        water.left = water.max.saturating_sub(water.drawn);
        let left = water.left;
        if left == 0 {
            return;
        }
        let view = (self.re2.view_cut).unwrap_or(usize::from(self.re2.shown_cut));
        let origin = room.origin();
        let cells = self.re2_water_cells(
            (origin.re2_stage(), origin.room),
            usize::from(self.re2.scd_var_cut()),
            left,
            &|at| room.in_view_of_cut(view, at[0], at[2]).unwrap_or(false),
            &|record| self.re2_water_shows(room, view, record),
        );
        let drawn: usize = cells.iter().map(|surface| surface.divided.len()).sum();
        self.re2.water_div.drawn += drawn as u8;
    }

    /// `Om_move`, after the player's move and before `Sce_at`: each object's
    /// box and floor, the characters held out of it, the push, and then the
    /// player held out of every object.
    ///
    /// The push needs the player to touch exactly one object, on its floor
    /// and nearly square on (`Oma_ck_front`), with `Be_flg` `0x80`. Each such
    /// tick counts (`Push_cnt`, kept only while the player walks or pushes).
    /// From the sixth the object takes the player's step into it, unless the
    /// step meets a wall record, a character or another object: on the sixth
    /// `fg_status`'s `0x2000` comes up and the step is undone, from the
    /// seventh it stays. A refused step puts the count back to 0.
    ///
    /// The object the player stands on (`pOn_om`) is never counted or
    /// pushed: `Oma_pull` keeps the player on its top instead.
    ///
    /// A box (`Id` 2) at rest over a hole record of its floor starts to fall
    /// (`Om_set_fall_dir`), and the same test pushes its box out of any wall
    /// it touches; [`Self::om_move_box`] moves a falling one first in its
    /// turn. Returns the box whose fall started.
    pub fn om_move(&mut self, room: &RoomState, player: &mut PlayerState) -> Option<usize> {
        if self.re2.objects_stopped() {
            return None;
        }
        self.re2.set_pushing(false);
        // `Tex_ctr`: the colour changes step before the objects move.
        let origin = self.origin();
        for change in &mut self.re2.colour_changes {
            let palettes = &self.re2.colour_palettes;
            let palettes = palettes.get(usize::from(change.object)).copied();
            change.tick((origin.re2_stage(), origin.room), palettes.unwrap_or(0));
        }
        let keeps_count = matches!(self.re2.player.routine[1], ROUTINE_WALK | ROUTINE_PUSH);
        let width = player_width(self.re2.pl_id);
        let height = player_height(self.re2.pl_id);
        let mut pl = CharBox::standing(player.pos, player.pos, -(height as i16), width, height);
        if let Some(old) = self.re2.player.old_box {
            pl.old2 = old.map(|v| v as i16);
        }
        pl.be_flg = self.re2.player.be_flg;

        let mut touched = 0;
        let mut candidate = None;
        let mut fell = None;
        for index in 0..self.objects.records.len() {
            if self.objects.records[index].be_flg & BE_ACTIVE == 0 {
                continue;
            }
            if self.objects.records[index].id == ID_BOX {
                self.om_move_box(room, index);
            }
            let mut record = self.objects.records[index];
            record.set_ofs();
            record.floor = floor_of_height(record.pos[1]);
            if !keeps_count {
                record.push_cnt = 0;
            }
            self.characters_oma(&mut record, Oma::Hold);
            if record.be_flg & BE_SHOVED != 0 {
                oma_ck_oba(&mut pl, &mut record, Oma::Push);
            } else if self.re2.player.on_object == Some(index as u8) {
                self.objects.records[index] = record;
                self.re2.player.on_object = oma_pull(
                    &self.objects.records,
                    &mut pl,
                    index,
                    self.re2.player.on_object,
                );
            } else if oma_ck_oba(&mut pl, &mut record, Oma::Touch) {
                touched += 1;
                if self.re2.player.floor == record.floor
                    && oma_ck_front(pl.pos, player.angle, width, width, &record)
                {
                    candidate = Some(index);
                }
            }
            // The fall's test, which also pushes the box out of any wall it
            // touches.
            if record.id == ID_BOX
                && record.routine[0] == FALL_REST
                && room.sca.as_ref().is_some_and(|sca| {
                    sca_ck_hit_om_push(&mut record, sca, FALL_EXCLUDE) & SCA_HIT_HOLE != 0
                })
            {
                om_set_fall_dir(&mut self.objects.box_fall, &record, pl.pos);
                record.routine[0] = FALL_START;
                fell = fell.or(Some(index));
            }
            self.objects.records[index] = record;
        }

        if let Some(index) = candidate.filter(|_| touched == 1) {
            let record = self.objects.records[index];
            if record.be_flg & BE_GHOST == 0 && record.be_flg & BE_PUSHABLE != 0 {
                let record = self.om_push(room, &mut pl, record, index);
                self.objects.records[index] = record;
            }
        }

        for record in self.objects.records.iter_mut() {
            if record.be_flg & BE_ACTIVE != 0 {
                oma_ck_oba(&mut pl, record, Oma::Hold);
            }
            record.sca_old = [record.at[0] as i16, record.at[2] as i16];
        }
        if self.re2.player.on_object.is_none() {
            self.re2.player.leave_object();
        }
        player.pos = pl.pos;
        self.entities[0].pos = player.pos;
        // The head's `+0x5C` is made after `Om_move`, from the body the objects
        // held out, as after `Sca_ck_em`'s pushes.
        crate::player2::follow_pushes(&mut self.re2.player, player.pos);
        fell
    }

    /// `Om_move_box` (`0x4CD290`): a falling box (`Routine_0` 1 to 4). It
    /// slides along the fall's way 13 a tick, 13 faster each tick, and tips
    /// toward it to a quarter turn; for 12 ticks it sinks a third of the
    /// slide, then drops 0, 160, 320, ... a tick. On the thirteenth tick it
    /// finds its ground (`Sca_ck_hit` at its own box, which it finds itself
    /// in: see `oracle/re2-deviations.md`), lands on it once below,
    /// and bounces 30 up and down. `Rot_add_matrix` turns it each tick.
    pub fn om_move_box(&mut self, room: &RoomState, index: usize) {
        let mut fall = self.objects.box_fall;
        let mut obj = self.objects.records[index];
        let [dir_x, dir_z] = fall.dir.map(i32::from);
        match obj.routine[0] {
            FALL_START | FALL_SLIDE => {
                if obj.routine[0] == FALL_START {
                    fall.tilt = 0;
                    fall.slide_accel = 13;
                    fall.slide = 13;
                    fall.tilt_step = 0;
                    fall.tilt_accel = 8;
                    fall.turn[1] = 0;
                    fall.drop = 0;
                    fall.wet = false;
                    obj.routine[0] = FALL_SLIDE;
                    obj.routine[1] = 0;
                }
                obj.pos[0] += dir_x * i32::from(fall.slide);
                obj.pos[2] += dir_z * i32::from(fall.slide);
                if fall.tilt < 0x400 {
                    fall.tilt = fall.tilt.wrapping_add(fall.tilt_step);
                    if fall.tilt > 0x400 {
                        fall.tilt_step = fall.tilt_step.wrapping_add(0x400 - fall.tilt);
                    }
                    fall.turn[0] = fall.dir[1].wrapping_mul(fall.tilt_step).wrapping_neg();
                    fall.turn[2] = fall.dir[0].wrapping_mul(fall.tilt_step);
                } else {
                    fall.turn[0] = 0;
                    fall.turn[2] = 0;
                }
                fall.tilt_step = fall.tilt_step.wrapping_add(fall.tilt_accel);
                fall.slide = fall.slide.wrapping_add(fall.slide_accel);
                obj.routine[1] = obj.routine[1].wrapping_add(1);
                if obj.routine[1] < FALL_LOOK {
                    obj.pos[1] += i32::from(fall.slide) / 3;
                } else {
                    fall.slide_accel = 0;
                    obj.pos[1] += i32::from(fall.drop);
                    fall.drop = fall.drop.wrapping_add(0xA0);
                    if obj.routine[1] == FALL_LOOK {
                        // The point is the box's own `Atd`, last tick's
                        // until `Sca_ck_hit`'s object pass places this box
                        // too (`Oma_set_ofs`).
                        self.objects.records[index] = obj;
                        let ground = sca_ck_hit_own(
                            room.sca.as_ref(),
                            &self.objects.records,
                            index,
                            450,
                            0x4000,
                        );
                        obj.set_ofs();
                        fall.ground = ground.height as i16;
                        obj.old[0] = obj.pos[0] as i16;
                        obj.old[2] = obj.pos[2] as i16;
                        obj.floor = floor_of_height(i32::from(fall.ground));
                    }
                    if i32::from(fall.ground) < obj.pos[1] {
                        obj.pos[1] = i32::from(fall.ground);
                        obj.routine[0] = FALL_BOUNCE_UP;
                    }
                }
            }
            FALL_BOUNCE_UP | FALL_BOUNCE_DOWN => {
                let up = obj.routine[0] == FALL_BOUNCE_UP;
                let lift = if up { -30 } else { 30 };
                obj.pos[1] += lift;
                obj.pos[0] += dir_x * 20;
                obj.pos[2] += dir_z * 20;
                fall.turn[0] = fall.dir[1].wrapping_mul(lift as i16);
                fall.turn[2] = fall.dir[0].wrapping_mul(-lift as i16);
                obj.routine[0] = if up { FALL_BOUNCE_DOWN } else { FALL_REST };
            }
            _ => return,
        }
        // `Om_trans` builds the object's matrix from `Cdir` every frame, so
        // the turn starts from it.
        let (_, cdir) = rot_add_matrix(&crate::player2::rot_matrix(obj.rotation), fall.turn);
        obj.rotation = cdir;
        self.objects.box_fall = fall;
        self.objects.records[index] = obj;
    }

    /// `Om_move`'s count and step for the one object the player walks into.
    fn om_push(
        &mut self,
        room: &RoomState,
        pl: &mut CharBox,
        mut record: ObjectRecord,
        index: usize,
    ) -> ObjectRecord {
        let saved = [record.pos[0], record.pos[2]];
        record.push_cnt = record.push_cnt.wrapping_add(1);
        if record.push_cnt >= PUSH_TRY {
            oma_ck_oba(pl, &mut record, Oma::Push);
            let walls = room
                .sca
                .as_ref()
                .map_or(0, |sca| sca_ck_hit_om(&record, sca, 0));
            if walls & SCA_HIT_WALL == 0 {
                // Both move the pushed object as they test it.
                let mut blocked = self.characters_oma(&mut record, Oma::Push);
                for (other, object) in self.objects.records.iter().enumerate() {
                    if other != index
                        && object.be_flg & BE_ACTIVE != 0
                        && oma_ck_om(object, &mut record)
                    {
                        blocked += 1;
                    }
                }
                if blocked == 0 {
                    self.re2.set_pushing(true);
                    if record.push_cnt != PUSH_TRY {
                        record.push_cnt = PUSH_STEP;
                        return record;
                    }
                } else {
                    record.push_cnt = 0;
                }
            } else {
                record.push_cnt = 0;
            }
        }
        // Only x and z go back: a height `Oma_ck_om` gave stays.
        record.pos[0] = i32::from(saved[0] as i16);
        record.pos[2] = i32::from(saved[1] as i16);
        record.set_ofs();
        record
    }

    /// `Oma_ck_oba` for the characters in the enemy slots and the partner
    /// against `record`: how many touched it.
    fn characters_oma(&mut self, record: &mut ObjectRecord, mode: Oma) -> u32 {
        let mut touched = 0;
        for character in self.re2.characters.0.iter_mut().flatten() {
            if character.be_flg & BE_ACTIVE == 0 {
                continue;
            }
            let atd = crate::character2::body_atd(character);
            // Where the draw left its box, else where it is.
            let old = character.work.old_box.unwrap_or(atd.at);
            let mut chr = CharBox {
                be_flg: character.be_flg,
                pos: character.body.pos,
                at: atd.at,
                old2: old.map(|v| v as i16),
                ofs_y: atd.ofs_y,
                at_w: atd.at_w,
                at_h: atd.at_h,
            };
            if oma_ck_oba(&mut chr, record, mode) {
                touched += 1;
            }
            // `Joint_trans2` draws the parts after this, where the push left
            // the body.
            let by: [i32; 3] = std::array::from_fn(|axis| chr.pos[axis] - character.body.pos[axis]);
            character.body.pos = chr.pos;
            if let Some(zombie) = character.zombie.as_mut() {
                zombie.atd.at = chr.at;
                if by != [0; 3] {
                    zombie.move_parts(by, character.work.hidden_parts);
                }
            } else {
                crate::player2::move_parts(&mut character.work, chr.pos, character.body.angle);
            }
        }
        touched
    }

    /// `Om_trans` as it draws, object by object in slot order: the world
    /// matrix (`+0x54`, composed with the parent's), then the copies `Old`
    /// and `Old2`. An `Id` 2 box's world y is lifted 900 after the compose.
    /// An object's parent of a later slot gives last frame's matrix, as in
    /// the original. `player` is the player's position and angle, which their
    /// parts' `Workm` move to first: `Joint_trans2` drew them there.
    ///
    /// `Game_loop` runs it while `Can_draw` is 0. While a script's
    /// `sce_line_main` has it up, `WinMain` runs it after the frame's draw
    /// (and clears it), and not at all on a frame it skips.
    pub fn om_trans_old(&mut self, player: ([i32; 3], u16)) {
        crate::player2::move_parts(&mut self.re2.player, player.0, player.1);
        // Room 409's cut 12 turns slot 4 to -40 about z each frame it draws
        // (`Get_room_id(1) == 0xC0409`, with `scd_var_cut` at `0x5033DC`).
        let room_409_cut_12 = self.is_re2_room
            && self.origin().re2_room_code() == 0x409
            && self.re2.scd_var_cut() == 12;
        for index in 0..self.objects.records.len() {
            let record = self.objects.records[index];
            if record.be_flg & BE_ACTIVE != 0 && record.be_flg & BE_HIDDEN == 0 {
                if room_409_cut_12 && index == 4 {
                    self.objects.records[index].rotation[2] = -40;
                }
                self.compose_object_world(index, player);
                let record = &mut self.objects.records[index];
                if record.id == ID_BOX {
                    record.world.t[1] -= 900;
                    record.work_m.t[1] -= 900;
                }
                record.om_trans_old();
            }
        }
    }

    /// `Om_trans`' `SortGT_lno`: each object blown up that is drawn, in the
    /// view of the cut on screen or with `Be_flg`'s `0x10`, takes its next
    /// step apart. It counts the draws, and would put the object out of play
    /// at a count of 0x1E; `Om_explosion_set`'s 0x8000 in the same word has
    /// it never get there. While a script's `sce_line_main` has `Can_draw` up
    /// it waits for `WinMain`'s draw, as [`Self::om_trans_old`] does.
    pub fn om_trans_blown_up(&mut self, room: &crate::state::RoomState) {
        if self.re2.can_draw != 0 {
            return;
        }
        let cut = self.re2.drawn_cut();
        for record in &mut self.objects.records {
            let [x, _, z] = record.world.t;
            if record.be_flg & BE_ACTIVE != 0
                && record.be_flg & BE_HIDDEN == 0
                && (record.be_flg & 0x10 != 0 || room.in_view_of_cut(cut, x, z).unwrap_or(true))
                && let Some(blown) = &mut record.blown_up
            {
                blown.draw();
            }
        }
    }

    /// `CompM(+0x80, local, +0x54)`, as `Obj_model_set` and `Om_trans` do
    /// it: object `index`'s world matrix from its parent's and its own
    /// rotation and position.
    pub fn compose_object_world(&mut self, index: usize, player: ([i32; 3], u16)) {
        let Some(record) = self.objects.records.get(index).copied() else {
            return;
        };
        let parent = self.super_matrix(record.super_parent, player);
        let local = crate::anim::Mat4x3 {
            r: Arithmetic::Re2.rotation(record.rotation),
            t: record.pos,
        };
        let parent_pc = self.super_matrix_pc(record.super_parent, player);
        let record = &mut self.objects.records[index];
        record.world = Arithmetic::Re2.compose(&parent, &local);
        record.work_m = parent_pc.comp(&crate::player2::Matrix {
            m: crate::player2::rot_matrix(record.rotation),
            t: record.pos,
        });
        record.matrix_turn = record.rotation;
    }

    /// [`Self::super_matrix`] as the original composed it: a body's own matrix
    /// is `RotMatrix` of its turn at its place, a part's its `Workm` as
    /// `Joint_trans2` last left it, an object's its `Work_m`. A part with no
    /// `Workm` yet has the draw's.
    pub(crate) fn super_matrix_pc(
        &self,
        parent: SuperParent,
        player: ([i32; 3], u16),
    ) -> crate::player2::Matrix {
        use crate::player2::{Matrix, flip_y, rot_matrix};
        let part =
            |parts: &[Option<Matrix>], joint: u8| parts.get(usize::from(joint)).copied().flatten();
        let known = match parent {
            SuperParent::World => Some(Matrix {
                m: rot_matrix([0; 3]),
                t: [0; 3],
            }),
            SuperParent::Player | SuperParent::Work(_) => {
                self.super_body(parent, player).map(|(t, angle)| Matrix {
                    m: rot_matrix([0, angle as i16, 0]),
                    t,
                })
            }
            SuperParent::PlayerJoint(joint) | SuperParent::WorkJoint(0, joint) => {
                part(&self.re2.player.parts, joint)
            }
            SuperParent::WorkJoint(work, joint) => {
                let slot = self.re2.characters.0.get(super_slot(work));
                slot.and_then(|character| character.as_deref())
                    .and_then(|character| match &character.zombie {
                        Some(zombie) => part(&zombie.drawn, joint),
                        None => part(&character.work.parts, joint),
                    })
            }
            SuperParent::Object(n) => {
                let record = self.objects.records.get(usize::from(n));
                record.map(|record| record.work_m)
            }
        };
        known.unwrap_or_else(|| {
            // The port's composed matrices hold the original's with y flipped
            // (`D R D`).
            let drawn = self.super_matrix(parent, player);
            Matrix {
                m: flip_y(drawn.r).map(|row| row.map(|v| v as i16)),
                t: drawn.t,
            }
        })
    }

    /// The place and yaw of the body whose own matrix `parent` is: the player
    /// (as `player` gives it) or a character in play. `None` for any other.
    pub(crate) fn super_body(
        &self,
        parent: SuperParent,
        player: ([i32; 3], u16),
    ) -> Option<([i32; 3], u16)> {
        match parent {
            SuperParent::Player | SuperParent::Work(0) => Some(player),
            SuperParent::Work(work) => {
                let slot = super_slot(work);
                let character = self.re2.characters.0.get(slot)?.as_deref()?;
                Some((character.body.pos, character.body.angle))
            }
            _ => None,
        }
    }

    /// The matrix an object's `+0x80` points at (`Super_set`, `Super_on`):
    /// the identity, the player's own matrix or a joint of its pose, the
    /// second player's or an enemy's own matrix or a joint of its pose
    /// ([`crate::scd2::host::Re2State::character_joints`]), or another
    /// object's world matrix. A joint is the one the frame composed for the
    /// draw: `Game_loop` runs `Joint_trans2` for every character before
    /// `Om_trans`.
    pub(crate) fn super_matrix(
        &self,
        parent: SuperParent,
        (pos, angle): ([i32; 3], u16),
    ) -> Mat4x3 {
        let body = |pos, angle: u16| Mat4x3 {
            r: Arithmetic::Re2.rotation([0, angle as i16, 0]),
            t: pos,
        };
        let player = body(pos, angle);
        let player_joint = |joint: u8| {
            self.joint_worlds[0]
                .get(usize::from(joint))
                .copied()
                .unwrap_or(player)
        };
        let character = |work: u8| {
            self.super_body(SuperParent::Work(work), (pos, angle))
                .map_or(IDENTITY, |(pos, angle)| body(pos, angle))
        };
        match parent {
            SuperParent::World => IDENTITY,
            SuperParent::Player | SuperParent::Work(0) => player,
            SuperParent::PlayerJoint(joint) | SuperParent::WorkJoint(0, joint) => {
                player_joint(joint)
            }
            SuperParent::Work(work) => character(work),
            SuperParent::WorkJoint(work, joint) => self
                .re2
                .character_joints
                .get(super_slot(work))
                .and_then(|joints| joints.get(usize::from(joint)))
                .copied()
                .unwrap_or_else(|| character(work)),
            SuperParent::Object(n) => self
                .objects
                .records
                .get(usize::from(n))
                .map_or(IDENTITY, |record| record.world),
        }
    }

    /// `Die_move_wait`, as the white-out ends: none of the room's `rdt + 2`
    /// objects is drawn from then on (`Be_flg`'s `0x80000`), whether in play or
    /// not, except slot 1 when the killer is id `0x23` and the slot hangs on a
    /// matrix (`pSuper` isn't `GsIdMatrix`).
    pub fn re2_die_hide_objects(&mut self, killer: Option<u8>) {
        const KILLER_KEEPS_SLOT_1: u8 = 0x23;
        let count = usize::from(self.objects.rdt_count);
        for record in self.objects.records.iter_mut().take(count) {
            record.be_flg |= BE_HIDDEN;
        }
        if killer == Some(KILLER_KEEPS_SLOT_1)
            && let Some(record) = self.objects.records.get_mut(1)
            && record.super_parent != SuperParent::World
        {
            record.be_flg &= !BE_HIDDEN;
        }
        for record in self.objects.records.iter_mut().take(count) {
            record.sync_active_from_be_flg();
        }
    }

    /// The trace's `om` field: for each of the room's `count` objects,
    /// `n:Be_flg,x,y,z,Cdir_y,Push_cnt,At_sce_no,nFloor`, joined with `;`.
    pub fn re2_objects_trace(&self, count: usize) -> String {
        let rows: Vec<String> = (0..count)
            .map(|index| {
                let record = self.objects.records.get(index).copied().unwrap_or_default();
                format!(
                    "{index}:{:x},{},{},{},{},{},{},{}",
                    record.be_flg,
                    record.pos[0],
                    record.pos[1],
                    record.pos[2],
                    record.rotation[1] as u16,
                    record.push_cnt,
                    record.at_sce_no,
                    record.floor,
                )
            })
            .collect();
        if rows.is_empty() {
            "om=-".to_string()
        } else {
            format!("om={}", rows.join(";"))
        }
    }
}

/// `Rot_add_matrix` (`0x503210`): `matrix` turned by `turn` (`RotMatrix`,
/// `MulMatrix2`), its first two rows made unit vectors (`NormalMatrix_0`),
/// and `Cdir` taken back from it with `ratan2` and `SquareRoot12`, all on
/// the x87 as the PC original has them.
pub(crate) fn rot_add_matrix(matrix: &[[i16; 3]; 3], turn: [i16; 3]) -> ([[i16; 3]; 3], [i16; 3]) {
    let turned = crate::player2::mul_matrix(&crate::player2::rot_matrix(turn), matrix);
    let m = crate::player2::normal_matrix(&turned, 1);
    let column: [i32; 3] = [m[0][2], m[1][2], m[2][2]].map(i32::from);
    // The divisor is a plain `/ 4096` of a sum that can't be negative; the
    // original divides by zero where the guard gives 0.
    let length = (column[0] * column[0] + column[1] * column[1] + column[2] * column[2]) >> 12;
    let sine = if length == 0 {
        0
    } else {
        (column[0] << 12) / length
    };
    let vx = ratan2(-column[1], column[2]) as i16;
    let vy = ratan2(sine, square_root12(0x1000 - ((sine * sine) >> 12))) as i16;
    let undo = crate::player2::rot_matrix([vx, vy, 0]);
    let first = [m[0][0], m[1][0], m[2][0]].map(i32::from);
    // `TransposeMatrix` then `ApplyMatrix` on the first column.
    let apply = |row: usize| {
        (0..3)
            .map(|k| i32::from(undo[k][row]) * first[k])
            .sum::<i32>()
            >> 12
    };
    let vz = ratan2(apply(1), apply(0)) as i16;
    (m, [vx, vy, vz])
}

/// `ratan2` (`0x450910`): `fpatan`, times 2048 and the executable's
/// `1 / 3.14`, truncated (`__ftol`).
pub(crate) fn ratan2(y: i32, x: i32) -> i32 {
    const ONE_OVER_PI: f64 = 0.318_471_337_579_617_8;
    (f64::from(y).atan2(f64::from(x)) * 2048.0 * ONE_OVER_PI) as i32
}

/// `SquareRoot12` (`0x4508D0`): `sqrt(v / 4096) * 4096`, truncated. A
/// negative `v` gives `__ftol`'s integer indefinite.
fn square_root12(value: i32) -> i32 {
    let root = (f64::from(value) * (1.0 / 4096.0)).sqrt() * 4096.0;
    if root.is_nan() { i32::MIN } else { root as i32 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objects::{ObjectAtd, ObjectTable};
    use crate::state::{Sca, ScaRect};

    const REST: i32 = -13000 + 432 + 450 + 1;
    const STEP: i32 = 40;

    fn statue(z: i32) -> ObjectRecord {
        let mut record = ObjectRecord {
            flag: crate::objects::OBJECT_FLAG_ACTIVE,
            pos: [-22900, -3600, z],
            be_flg: 0x85,
            atd2: ObjectAtd {
                ofs: [0, -900, 0],
                at_w: 432,
                at_h: 900,
                at_d: 432,
            },
            ..ObjectRecord::default()
        };
        record.set_ofs();
        record.om_trans_old();
        record
    }

    /// Room 10C's hall: Leon on floor 2 at statue 1's +z face, facing -z.
    fn hall(objects: &[ObjectRecord]) -> (GameState, RoomState, PlayerState) {
        let mut game = GameState {
            is_re2_room: true,
            objects: ObjectTable::new(objects.len()),
            ..GameState::default()
        };
        game.objects.records.copy_from_slice(objects);
        game.re2.player.floor = 2;
        game.re2.player.routine = [1, ROUTINE_WALK, 1, 0];
        let room = RoomState {
            sca: Some(Sca::default()),
            ..RoomState::default()
        };
        let mut player = crate::player::spawn(crate::state::RoomId::default(), &room);
        player.pos = [-22905, -3600, REST];
        player.angle = 1024;
        crate::character2::keep_old_boxes(&mut game, player.pos);
        (game, room, player)
    }

    /// A tick of walking into the object: a step of [`STEP`] toward -z, then
    /// `Om_move`, then `Om_trans`.
    fn walk(game: &mut GameState, room: &RoomState, player: &mut PlayerState) {
        player.pos[2] -= STEP;
        game.om_move(room, player);
        game.om_trans_old((player.pos, player.angle));
        crate::character2::keep_old_boxes(game, player.pos);
    }

    #[test]
    fn the_head_is_held_out_with_the_body() {
        let (mut game, room, mut player) = hall(&[statue(-13000)]);
        // The move placed the head on the body's step into the statue.
        player.pos[2] -= STEP;
        game.re2.player.neck.position = Some([-22905, -5900, REST - STEP - 30]);
        game.re2.player.neck.body = Some(player.pos);
        game.om_move(&room, &mut player);
        assert_eq!(player.pos[2], REST, "held out");
        assert_eq!(
            game.re2.player.neck.position,
            Some([-22905, -5900, REST - 30]),
            "the head is on the held-out body"
        );
    }

    #[test]
    fn a_push_moves_the_object_on_the_seventh_count() {
        let (mut game, room, mut player) = hall(&[statue(-13000)]);
        for count in 1..=5 {
            walk(&mut game, &room, &mut player);
            let record = game.objects.records[0];
            assert_eq!(record.push_cnt, count);
            assert!(!game.re2.pushing(), "no 0x2000 on count {count}");
            assert_eq!(record.pos[2], -13000);
            assert_eq!(player.pos, [-22905, -3600, REST], "held out");
        }
        walk(&mut game, &room, &mut player);
        assert_eq!(game.objects.records[0].push_cnt, 6);
        assert!(game.re2.pushing());
        assert_eq!(
            game.objects.records[0].pos[2], -13000,
            "the sixth step is undone"
        );
        assert_eq!(player.pos[2], REST);
        game.re2.player.routine = [1, ROUTINE_PUSH, 5, 0];
        walk(&mut game, &room, &mut player);
        let record = game.objects.records[0];
        assert_eq!(record.push_cnt, 7);
        assert!(game.re2.pushing());
        assert_eq!(record.pos[2], -13000 - STEP, "the player's step into it");
        assert_eq!(record.at[2], -13000 - STEP);
        assert_eq!(player.pos[2], REST - STEP, "the player keeps the step");
        walk(&mut game, &room, &mut player);
        assert_eq!(game.objects.records[0].push_cnt, 7);
        assert_eq!(game.objects.records[0].pos[2], -13000 - 2 * STEP);
    }

    #[test]
    fn a_push_into_a_wall_is_refused_and_resets_the_count() {
        // A wall record whose high z edge is one step and a unit beyond the
        // box's -z face: the step there touches it.
        let face = -13000 - 432;
        let wall = |z_far: i32| ScaRect {
            x: -24000,
            z: (z_far - 1000) as i16,
            width: 3000,
            depth: 1000,
            id: 0xFC80,
            kind: 0xF,
            floor: 0x1F,
        };
        for (z_far, refused) in [(face - STEP + 1, true), (face - STEP, false)] {
            let (mut game, mut room, mut player) = hall(&[statue(-13000)]);
            room.sca.as_mut().unwrap().records.push(wall(z_far));
            for _ in 0..5 {
                walk(&mut game, &room, &mut player);
            }
            walk(&mut game, &room, &mut player);
            let record = game.objects.records[0];
            assert_eq!(game.re2.pushing(), !refused, "wall's far edge at {z_far}");
            assert_eq!(record.push_cnt, if refused { 0 } else { 6 });
            assert_eq!(record.pos[2], -13000, "put back");
        }
    }

    #[test]
    fn only_walking_and_pushing_keep_the_count() {
        for routine in [0, 2, 3, 4, 1, 10] {
            let mut object = statue(-13000);
            object.push_cnt = 3;
            let (mut game, room, mut player) = hall(&[object]);
            player.pos[2] += 1000;
            game.re2.player.routine[1] = routine;
            game.om_move(&room, &mut player);
            let kept = matches!(routine, 1 | 10);
            assert_eq!(game.objects.records[0].push_cnt, if kept { 3 } else { 0 });
        }
    }

    #[test]
    fn two_touched_objects_push_neither() {
        let mut beside = statue(-13000);
        beside.pos[0] += 432 * 2 + 400;
        beside.set_ofs();
        beside.om_trans_old();
        let (mut game, room, mut player) = hall(&[statue(-13000), beside]);
        player.pos[0] = -22900 + 432 + 200;
        for _ in 0..8 {
            walk(&mut game, &room, &mut player);
        }
        assert!(!game.re2.pushing());
        assert_eq!(game.objects.records[0].push_cnt, 0);
        assert_eq!(game.objects.records[0].pos[2], -13000);
        assert_eq!(game.objects.records[1].pos[2], -13000);
    }

    #[test]
    fn an_object_without_0x80_is_never_pushed() {
        let mut fixed = statue(-13000);
        fixed.be_flg &= !BE_PUSHABLE;
        let (mut game, room, mut player) = hall(&[fixed]);
        for _ in 0..8 {
            walk(&mut game, &room, &mut player);
        }
        assert!(!game.re2.pushing());
        assert_eq!(game.objects.records[0].pos[2], -13000);
        assert_eq!(player.pos[2], REST);
    }

    #[test]
    fn a_push_into_another_object_is_refused() {
        // Another statue one step and a unit beyond the pushed one's -z face.
        let other = statue(-13000 - 864 - STEP + 1);
        let (mut game, room, mut player) = hall(&[statue(-13000), other]);
        for _ in 0..6 {
            walk(&mut game, &room, &mut player);
        }
        assert!(!game.re2.pushing());
        assert_eq!(game.objects.records[0].push_cnt, 0);
        assert_eq!(game.objects.records[0].pos[2], -13000, "x and z put back");
        assert_eq!(game.objects.records[1].pos[2], -13000 - 864 - STEP + 1);
    }

    #[test]
    fn om_lists_each_room_object() {
        let mut game = GameState {
            objects: ObjectTable::new(2),
            ..GameState::default()
        };
        game.objects.records[1] = statue(-13000);
        game.objects.records[1].floor = 2;
        game.objects.records[1].push_cnt = 7;
        assert_eq!(
            game.re2_objects_trace(3),
            "om=0:0,0,0,0,0,0,0,0;1:85,-22900,-3600,-13000,0,7,0,2;2:0,0,0,0,0,0,0,0"
        );
        assert_eq!(game.re2_objects_trace(0), "om=-");
    }

    #[test]
    fn death_hides_each_room_object() {
        let mut game = GameState {
            objects: ObjectTable::new(4),
            ..GameState::default()
        };
        game.objects.rdt_count = 3;
        game.objects.records[0] = statue(-13000);
        game.objects.records[0].be_flg = 0xB;
        game.objects.records[1].set_super_parent(SuperParent::Player);
        game.re2_die_hide_objects(Some(0x22));
        let flags: Vec<u32> = game.objects.records.iter().map(|r| r.be_flg).collect();
        assert_eq!(flags, [0x8000B, 0x80000, 0x80000, 0]);
        assert!(!game.objects.records[0].active());
        assert_eq!(
            game.re2_objects_trace(3),
            "om=0:8000b,-22900,-3600,-13000,0,0,0,0;1:80000,0,0,0,0,0,0,0;2:80000,0,0,0,0,0,0,0"
        );

        // Killer `0x23` keeps slot 1 when it hangs on a matrix, and only then.
        for (parent, kept) in [(SuperParent::Player, true), (SuperParent::World, false)] {
            game.objects.records[1].be_flg = 1;
            game.objects.records[1].set_super_parent(parent);
            game.re2_die_hide_objects(Some(0x23));
            assert_eq!(
                game.objects.records[1].be_flg,
                if kept { 1 } else { 0x80001 }
            );
            assert_eq!(game.objects.records[1].active(), kept);
            assert_eq!(game.objects.records[2].be_flg, 0x80000);
        }
    }

    /// A body in slot 0 whose `Atd[0]` box sits `box_ofs` from its position,
    /// as a licker's or an ivy's does.
    fn offset_body(at: [i32; 3], box_ofs: [i32; 3]) -> crate::scd2::host::Character {
        let mut body = crate::player::spawn(crate::state::RoomId::default(), &RoomState::default());
        body.pos = [at[0] - box_ofs[0], at[1] + 1000, at[2] - box_ofs[2]];
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.atd = crate::zombie2::Atd {
            ofs_x: 672,
            ofs_y: -1000,
            at_w: 300,
            at_h: 1000,
            w: 300,
            at,
        };
        crate::scd2::host::Character {
            id: 0x22,
            model: 0x22,
            em_set: (0, 0, crate::scd2::host::NO_ENEMY_FLAG),
            arms: crate::scd2::host::Arms::default(),
            be_flg: 1,
            work: crate::player2::Work::default(),
            body,
            kind: 0,
            kage: None,
            l_spl: 0,
            dir_spl: 0,
            start: (0, 0),
            sound_type: 0,
            distance: 0,
            area: crate::scd2::host::NO_AREA,
            with_room: false,
            held_bank: None,
            partner: None,
            zombie: Some(zombie),
        }
    }

    #[test]
    fn a_body_is_parted_by_where_its_box_was_drawn() {
        // The box came in from -z, 100 units this tick; the body's position
        // is 672 units +z of the box, inside the statue's reach.
        let (mut game, room, mut player) = hall(&[statue(-13000)]);
        player.pos[0] += 3000;
        let ofs = [0, 0, -672];
        let mut body = offset_body([-22900 + 720, -4600, -13800], ofs);
        game.re2.characters.0 = vec![Some(Box::new(body.clone()))];
        crate::character2::keep_old_boxes(&mut game, player.pos);
        body = *game.re2.characters.0[0].take().unwrap();
        body.zombie.as_mut().unwrap().atd.at[2] += 100;
        body.body.pos[2] += 100;
        game.re2.characters.0[0] = Some(Box::new(body));

        assert_eq!(game.om_move(&room, &mut player), None);
        let body = game.re2.characters.0[0].as_ref().unwrap();
        // Out along z, the way the box came in, and not along x, as the
        // body's own last position would have it.
        assert_eq!(
            body.zombie.as_ref().unwrap().atd.at,
            [-22900 + 720, -4600, -13000 - 432 - 300 - 1]
        );
        assert_eq!(body.body.pos[2], -13000 - 432 - 300 - 1 + 672);
    }

    /// `Om_move` steps the colour changes (`Tex_ctr`), each with the
    /// palettes its object's texture has, and a stop of the objects holds
    /// them.
    #[test]
    fn a_stop_of_the_objects_holds_the_colour_changes() {
        use crate::scd2::host::{OBJECTS_STOP_BIT, STOP_BANK};
        let (mut game, room, mut player) = hall(&[statue(-13000)]);
        game.id = crate::state::RoomId::parse("3020").unwrap();
        game.re2.colour_changes = vec![crate::col_chg2::ColourChange::new(0, 0x82, 1, 4)];
        game.re2.colour_palettes = vec![4];
        let mut tick = |game: &mut GameState| {
            game.om_move(&room, &mut player);
            let change = game.re2.colour_changes[0];
            let palette = match change.shown((3, 2)) {
                Some(crate::col_chg2::Shown::Palette { palette, .. }) => palette,
                other => panic!("{other:?}"),
            };
            (change.count, palette)
        };
        assert_eq!([tick(&mut game), tick(&mut game)], [(1, 0), (2, 1)]);
        game.re2.set_flag(STOP_BANK, OBJECTS_STOP_BIT, 1);
        assert_eq!(tick(&mut game), (2, 1));
        game.re2.set_flag(STOP_BANK, OBJECTS_STOP_BIT, 0);
        assert_eq!(tick(&mut game), (3, 2));
        game.re2.colour_palettes = vec![0];
        assert_eq!(tick(&mut game), (0, 0), "none was made");
    }

    #[test]
    fn a_pushed_characters_parts_go_with_the_body() {
        // An object hung on a part composes after `Om_move`'s pushes.
        let (mut game, room, mut player) = hall(&[statue(-13000)]);
        player.pos[0] += 3000;
        let mut body = offset_body([-22900, -4600, -13800], [0; 3]);
        body.zombie = None;
        body.body.radius = 450;
        // It came in from -z, and goes out that way.
        let mut old = crate::character2::body_atd(&body).at;
        old[2] -= 100;
        body.work.old_box = Some(old);
        body.work.parts = vec![Some(crate::player2::Matrix {
            m: crate::player2::rot_matrix([0; 3]),
            t: [-22920, -5000, -13790],
        })];
        body.work.parts_at = Some(body.body.pos);
        game.re2.characters.0 = vec![Some(Box::new(body))];
        assert_eq!(game.om_move(&room, &mut player), None);
        let body = game.re2.characters.0[0].as_ref().unwrap();
        assert_eq!(body.body.pos, [-22900, -3600, -13000 - 432 - 450 - 1]);
        assert_eq!(body.work.parts[0].unwrap().t, [-22920, -5000, -13790 - 83]);
    }

    #[test]
    fn om_trans_keeps_the_matrix_the_original_composes() {
        // An object on the player's part 11, drawn where the pushes left the
        // player since the pose, and an `Id` 2 box, lifted 900.
        let mut lifted = hung(SuperParent::World, [100, -200, 300]);
        lifted.id = ID_BOX;
        let mut game = objects(&[hung(SuperParent::PlayerJoint(11), [20, 270, -10]), lifted]);
        game.re2.player.parts = vec![None; 15];
        game.re2.player.parts[11] = Some(crate::player2::Matrix {
            m: crate::player2::rot_matrix([0; 3]),
            t: [1000, -2000, 3000],
        });
        game.re2.player.parts_at = Some([900, 0, 2900]);
        game.om_trans_old(([907, 0, 2895], 0));
        assert_eq!(game.objects.records[0].work_m.t, [1027, -1730, 2985]);
        assert_eq!(game.objects.records[1].work_m.t, [100, -1100, 300]);
        // The turn its own matrix has is the last draw's.
        game.objects.records[1].rotation = [0, 0x400, 0];
        assert_eq!(game.objects.records[1].matrix_turn, [0; 3]);
        game.om_trans_old(([907, 0, 2895], 0));
        assert_eq!(game.objects.records[1].matrix_turn, [0, 0x400, 0]);
    }

    /// `Om_trans` steps an object blown up only where it draws it: in play,
    /// not hidden, and in the view of the cut on screen or with `Be_flg`'s
    /// `0x10`.
    #[test]
    fn an_object_blown_up_flies_apart_as_it_is_drawn() {
        let at = |be_flg: u32, x: i32| {
            let mut record = hung(SuperParent::World, [x, 0, 50]);
            record.world.t = [x, 0, 50];
            record.be_flg = be_flg;
            record.blown_up = Some(crate::objects::BlownUp::default());
            record
        };
        let mut whole = at(BE_ACTIVE, 50);
        whole.blown_up = None;
        let mut game = objects(&[
            at(BE_ACTIVE, 50),
            at(BE_ACTIVE | BE_HIDDEN, 50),
            at(0, 50),
            at(BE_ACTIVE, 500),
            at(BE_ACTIVE | 0x10, 500),
            whole,
        ]);
        let room = crate::state::RoomState {
            zones: [(1, 10), (2, 100)]
                .map(|(cam_from, far)| crate::state::Zone {
                    cam_to: 0,
                    cam_from,
                    corners: [[0, 0], [0, far], [far, far], [far, 0]],
                })
                .to_vec(),
            // The cut the tick has moved on to, which `Swap_Cbuff` hasn't
            // loaded.
            current_cut: 1,
            ..Default::default()
        };
        game.re2.shown_cut = 2;
        game.om_trans_blown_up(&room);
        game.om_trans_blown_up(&room);
        let drawn: Vec<Option<u8>> = (game.objects.records.iter())
            .map(|record| record.blown_up.map(|blown| blown.count))
            .collect();
        assert_eq!(drawn, [Some(2), Some(0), Some(0), Some(0), Some(2), None]);
        // `WinMain`'s draw, which clears `Can_draw`, is the one that steps it.
        game.re2.can_draw = 74;
        game.om_trans_blown_up(&room);
        assert_eq!(game.objects.records[0].blown_up.unwrap().count, 2);
    }

    #[test]
    fn the_draw_keeps_every_box_in_play_even_a_stopped_partners() {
        let mut game = GameState::default();
        let mut stopped = offset_body([500, -1000, 900], [0, 0, 672]);
        stopped.work.kind = crate::player2::KIND_NOT_MOVED;
        let mut out = offset_body([0, 0, 0], [0, 0, 0]);
        out.be_flg = 0;
        game.re2.characters.0 = vec![Some(Box::new(stopped)), Some(Box::new(out))];
        crate::character2::keep_old_boxes(&mut game, [100, 0, 200]);
        let kept = |slot: usize| game.re2.characters.0[slot].as_ref().unwrap().work.old_box;
        assert_eq!(
            kept(0),
            Some([500, -1000, 900]),
            "the box, not the position"
        );
        assert_eq!(kept(1), None, "out of play");
        assert_eq!(
            game.re2.player.old_box,
            Some([100, -i32::from(crate::character2::PLAYER_HEIGHT), 200])
        );
    }

    /// Statue 1 of the hall as an `Id` 2 box.
    fn crate_at(z: i32) -> ObjectRecord {
        let mut record = statue(z);
        record.id = ID_BOX;
        record
    }

    /// A record across the hall's x from z `z` for `depth`.
    fn across(z: i16, depth: u16, id: u16) -> ScaRect {
        ScaRect {
            x: -24000,
            z,
            width: 3000,
            depth,
            id,
            kind: 0xF,
            floor: 0x1F,
        }
    }

    #[test]
    fn a_box_against_a_wall_has_its_box_pushed_out_not_itself() {
        let (mut game, mut room, mut player) = hall(&[crate_at(-20000), crate_at(-13000)]);
        // The box reaches z -13432; the wall's +z face is at -13400.
        room.sca
            .as_mut()
            .unwrap()
            .records
            .push(across(-13500, 100, 0xFC80));
        game.objects.records[1].sca_old = [-22900, -13000 + 200];
        assert_eq!(game.om_move(&room, &mut player), None);
        let record = game.objects.records[1];
        assert_eq!(record.pos[2], -13000, "the position stays");
        assert_eq!(record.at[2], -13400 + 432 + 1, "the box is out of the wall");
        assert_eq!(record.routine[0], 0);
        assert_eq!(record.sca_old, [-22900, -13400 + 432 + 1]);
    }

    #[test]
    fn a_box_over_a_hole_falls_away_from_the_player() {
        let (mut game, mut room, mut player) = hall(&[crate_at(-20000), crate_at(-13000)]);
        room.sca
            .as_mut()
            .unwrap()
            .records
            .push(across(-13200, 400, 0xDC0A));
        // A hole whose id has 0x100 isn't the fall's.
        room.sca.as_mut().unwrap().records[0].id = 0xDD0A;
        assert_eq!(game.om_move(&room, &mut player), None);
        room.sca.as_mut().unwrap().records[0].id = 0xDC0A;
        assert_eq!(game.om_move(&room, &mut player), Some(1));
        assert_eq!(game.objects.records[1].routine[0], FALL_START);
        // Within 900 of the player in x: along z, away from the player (-z).
        assert_eq!(game.objects.box_fall.dir, [0, -1]);
        // Once falling it isn't tested again.
        let fall = game.objects.box_fall;
        game.objects.records[1].routine[0] = FALL_SLIDE;
        assert_eq!(game.om_move(&room, &mut player), None);
        assert_eq!(game.objects.box_fall.dir, fall.dir);
    }

    #[test]
    fn om_set_fall_dir_takes_the_axis_by_the_players_x() {
        let mut fall = crate::objects::BoxFall::default();
        let obj = crate_at(-13000);
        crate::objects::om_set_fall_dir(&mut fall, &obj, [-22900 + 899, 0, -13000]);
        assert_eq!(fall.dir, [0, 1], "a difference of 0 is +1");
        crate::objects::om_set_fall_dir(&mut fall, &obj, [-22900 + 900, 0, 0]);
        assert_eq!(fall.dir, [-1, 0]);
        crate::objects::om_set_fall_dir(&mut fall, &obj, [-22900 - 900, 0, 0]);
        assert_eq!(fall.dir, [1, 0]);
    }

    /// `Om_move_box` from `Routine_0` 1, falling +z in an empty hall: the
    /// slide, the tilt, the sink and the drop, then the ground the box finds
    /// at its own box on the thirteenth tick (its own `Atd.Y - 1`, 901 above
    /// its position) and the bounce.
    #[test]
    fn om_move_box_slides_tips_drops_and_lands() {
        let (mut game, room, _) = hall(&[crate_at(-13000)]);
        game.objects.records[0].pos[1] = 0;
        game.objects.records[0].routine[0] = FALL_START;
        game.objects.box_fall.dir = [0, 1];
        let mut zs = Vec::new();
        let mut ys = Vec::new();
        for _ in 0..13 {
            let before = game.objects.records[0].pos;
            game.om_move_box(&room, 0);
            let after = game.objects.records[0].pos;
            zs.push(after[2] - before[2]);
            ys.push(after[1] - before[1]);
        }
        assert_eq!(
            zs,
            [13, 26, 39, 52, 65, 78, 91, 104, 117, 130, 143, 156, 169]
        );
        assert_eq!(ys[..12], [8, 13, 17, 21, 26, 30, 34, 39, 43, 47, 52, 56]);
        let record = game.objects.records[0];
        assert_eq!(game.objects.box_fall.ground, 386 - 900 - 1);
        assert_eq!((record.pos[1], record.routine[0]), (-515, FALL_BOUNCE_UP));
        assert_eq!(record.old[2], record.pos[2] as i16);
        assert_eq!(game.objects.box_fall.tilt, 4 * 12 * 13);
        game.om_move_box(&room, 0);
        assert_eq!(game.objects.records[0].pos[1], -545);
        assert_eq!(game.objects.records[0].pos[2], record.pos[2] + 20);
        game.om_move_box(&room, 0);
        assert_eq!(game.objects.records[0].pos[1], -515);
        assert_eq!(game.objects.records[0].routine[0], FALL_REST);
        let at_rest = game.objects.records[0];
        game.om_move_box(&room, 0);
        assert_eq!(game.objects.records[0], at_rest, "at rest it does nothing");
    }

    /// `Rot_add_matrix` on the x87: exact, not within a unit.
    #[test]
    fn rot_add_matrix_takes_cdir_back_from_the_turned_matrix() {
        let start = crate::player2::rot_matrix([0, 0, 0]);
        let (matrix, cdir) = rot_add_matrix(&start, [0x100, 0, 0]);
        assert_eq!(matrix, [[4096, 0, 0], [0, 3784, -1567], [0, 1567, 3784]]);
        assert_eq!(cdir, [0x100, 0, 0]);
        // Row 2 isn't normalised: 2895 against row 1's 2896.
        let (matrix, cdir) = rot_add_matrix(&matrix, [0x100, 0, 0]);
        assert_eq!(matrix, [[4096, 0, 0], [0, 2896, -2896], [0, 2895, 2896]]);
        assert_eq!(cdir, [0x200, 0, 0]);
        let (matrix, cdir) = rot_add_matrix(&start, [0, 0, -0x80]);
        assert_eq!(matrix, [[4017, 799, 0], [-799, 4017, 0], [0, 0, 4096]]);
        assert_eq!(cdir, [0, 0, -0x80]);
        let (matrix, cdir) =
            rot_add_matrix(&crate::player2::rot_matrix([100, -1024, 30]), [-64, 0, 200]);
        assert_eq!(
            matrix,
            [[131, -1229, -3904], [-19, 3906, -1230], [4093, 56, 122]]
        );
        assert_eq!(cdir, [960, -824, 954]);
    }

    /// A +z fall's `Cdir`, each tick from `RotMatrix(Cdir)` as `Om_trans`
    /// rebuilds it: x ends at -619, as a model of the original's x87 path
    /// gives (the kept matrix gave -622).
    #[test]
    fn a_falls_tilt_restarts_from_cdir_each_tick() {
        let (mut game, room, _) = hall(&[crate_at(-13000)]);
        game.objects.records[0].pos[1] = 0;
        game.objects.records[0].routine[0] = FALL_START;
        game.objects.box_fall.dir = [0, 1];
        let mut xs = Vec::new();
        for _ in 0..16 {
            game.om_move_box(&room, 0);
            let cdir = game.objects.records[0].rotation;
            assert_eq!(cdir[1..], [0, 0]);
            xs.push(cdir[0]);
        }
        assert_eq!(
            xs,
            [
                0, -7, -22, -45, -77, -117, -164, -220, -283, -355, -435, -523, -619, -649, -619,
                -619
            ]
        );
    }

    /// Room 203's box at rest against the shelf, as `box_203` leaves it.
    fn box_203() -> ObjectRecord {
        let mut record = ObjectRecord {
            flag: crate::objects::OBJECT_FLAG_ACTIVE,
            pos: [-18673, 0, -25236],
            rotation: [0, -1024, 0],
            be_flg: 0x181,
            id: ID_BOX,
            atd2: ObjectAtd {
                ofs: [50, -900, 0],
                at_w: 675,
                at_h: 900,
                at_d: 600,
            },
            ..ObjectRecord::default()
        };
        record.set_ofs();
        record.om_trans_old();
        record
    }

    /// Leon on 203's box top at `z`, walking -z.
    fn on_box(z: i32) -> (GameState, RoomState, PlayerState) {
        let (mut game, room, mut player) = hall(&[box_203()]);
        game.re2.player.floor = 1;
        game.re2.player.on_object = Some(0);
        player.pos = [-18700, -1800, z];
        crate::character2::keep_old_boxes(&mut game, player.pos);
        (game, room, player)
    }

    #[test]
    fn the_object_stood_on_is_pulled_on_not_pushed() {
        let edge = -25186 - 450;
        let (mut game, room, mut player) = on_box(edge + 60);
        for _ in 0..10 {
            walk(&mut game, &room, &mut player);
            let record = game.objects.records[0];
            assert_eq!(record.push_cnt, 0, "never counted");
            assert_eq!(record.pos[2], -25236, "never pushed");
            assert_eq!(game.re2.player.on_object, Some(0));
        }
        assert_eq!(player.pos, [-18700, -1800, edge], "held on the edge");
    }

    #[test]
    fn the_object_bits_go_with_the_object() {
        let (mut game, room, mut player) = on_box(-25186);
        game.re2.player.status_flg = 0x0601;
        game.om_move(&room, &mut player);
        assert_eq!(game.re2.player.status_flg, 0x0601, "still on it");
        game.re2.player.on_object = None;
        game.om_move(&room, &mut player);
        assert_eq!(game.re2.player.status_flg, 0x0001, "off it");
    }

    /// An object in play, at `pos` on `parent`.
    fn hung(parent: SuperParent, pos: [i32; 3]) -> ObjectRecord {
        let mut record = ObjectRecord {
            flag: crate::objects::OBJECT_FLAG_ACTIVE,
            be_flg: BE_ACTIVE,
            pos,
            ..ObjectRecord::default()
        };
        record.set_super_parent(parent);
        record
    }

    fn objects(records: &[ObjectRecord]) -> GameState {
        let mut game = GameState {
            is_re2_room: true,
            objects: ObjectTable::new(records.len()),
            ..GameState::default()
        };
        game.objects.records.copy_from_slice(records);
        game
    }

    fn on(parent: &Mat4x3, pos: [i32; 3]) -> Mat4x3 {
        let r = Arithmetic::Re2.rotation([0; 3]);
        Arithmetic::Re2.compose(parent, &Mat4x3 { r, t: pos })
    }

    #[test]
    fn om_trans_composes_a_hung_object_on_each_frames_joint() {
        // Room 115's `main_18`: object 8 on Claire's (enemy slot 0, work 2)
        // joint 14.
        let mut game = objects(&[hung(SuperParent::WorkJoint(2, 14), [-1, 365, -40])]);
        let mut joints = vec![IDENTITY; 15];
        joints[14] = crate::anim::entity_matrix([-24000, -800, -19000], 1024);
        game.re2.character_joints = vec![joints.clone()];
        game.om_trans_old(([0; 3], 0));
        assert_eq!(
            game.objects.records[0].world,
            on(&joints[14], [-1, 365, -40])
        );
        // The next frame's pose moves the hand, and the object with it.
        joints[14] = crate::anim::entity_matrix([-23900, -820, -19050], 1100);
        game.re2.character_joints = vec![joints.clone()];
        game.om_trans_old(([0; 3], 0));
        assert_eq!(
            game.objects.records[0].world,
            on(&joints[14], [-1, 365, -40])
        );
        // With no pose kept for the slot, the character's own matrix; with
        // no character, the identity.
        game.re2.character_joints.clear();
        game.om_trans_old(([0; 3], 0));
        assert_eq!(game.objects.records[0].world, on(&IDENTITY, [-1, 365, -40]));
        // The player's joint: the pose the tick composed.
        game.objects.records[0].set_super_parent(SuperParent::PlayerJoint(1));
        game.joint_worlds[0] = joints.clone();
        game.om_trans_old(([0; 3], 0));
        assert_eq!(
            game.objects.records[0].world,
            on(&joints[1], [-1, 365, -40])
        );
    }

    /// A body's own matrix is `RotMatrix` of its yaw, to the bit: RE 1's
    /// differs by a unit at some yaws.
    #[test]
    fn a_bodys_own_matrix_is_rot_matrix_of_its_yaw() {
        let mut game = objects(&[]);
        let pos = [1000, -200, 3000];
        let mut enemy = offset_body(pos, [0; 3]);
        enemy.body.pos = pos;
        game.re2.characters.0 = vec![Some(Box::new(enemy))];
        let mut apart = 0;
        for angle in 0..0x1000_u16 {
            let body = crate::player2::Matrix {
                m: crate::player2::rot_matrix([0, angle as i16, 0]),
                t: pos,
            };
            let enemy = game.re2.characters.0[0].as_mut().unwrap();
            enemy.body.angle = angle;
            for parent in [
                SuperParent::Player,
                SuperParent::Work(0),
                SuperParent::Work(2),
            ] {
                assert_eq!(game.super_matrix(parent, (pos, angle)), body.drawn());
            }
            apart += u32::from(crate::anim::entity_matrix(pos, angle) != body.drawn());
        }
        assert_ne!(apart, 0);
    }

    #[test]
    fn a_parent_in_a_later_slot_gives_last_frames_matrix() {
        let mut game = objects(&[
            hung(SuperParent::Object(1), [0, 100, 0]),
            hung(SuperParent::World, [1000, 0, 2000]),
            hung(SuperParent::Object(1), [0, 100, 0]),
        ]);
        game.om_trans_old(([0; 3], 0));
        let first = game.objects.records[1].world;
        game.objects.records[1].pos = [3000, 0, 4000];
        game.om_trans_old(([0; 3], 0));
        let second = game.objects.records[1].world;
        assert_eq!(second.t, [3000, 0, 4000]);
        // Slot 0 composes before slot 1 does: last frame's matrix.
        assert_eq!(game.objects.records[0].world, on(&first, [0, 100, 0]));
        // Slot 2 composes after it: this frame's.
        assert_eq!(game.objects.records[2].world, on(&second, [0, 100, 0]));
        // The frame after, slot 0 catches up.
        game.om_trans_old(([0; 3], 0));
        assert_eq!(game.objects.records[0].world, on(&second, [0, 100, 0]));
        // An object out of play isn't composed.
        game.objects.records[2].be_flg = BE_ACTIVE | BE_HIDDEN;
        game.objects.records[1].pos = [0; 3];
        game.om_trans_old(([0; 3], 0));
        assert_eq!(game.objects.records[2].world, on(&second, [0, 100, 0]));
    }

    #[test]
    fn room_409s_cut_12_turns_slot_4_about_z() {
        let records = [hung(SuperParent::World, [0; 3]); 6];
        for (room, cut, turned) in [
            ((4, 9), 12, true),
            ((13, 9), 12, true),
            ((4, 9), 11, false),
            ((4, 8), 12, false),
        ] {
            let mut game = objects(&records);
            game.id.stage = room.0;
            game.id.room = room.1;
            game.re2.var_cut = Some(cut);
            game.om_trans_old(([0; 3], 0));
            let z = |slot: usize| game.objects.records[slot].rotation[2];
            assert_eq!(z(4), if turned { -40 } else { 0 }, "{room:?} cut {cut}");
            assert_eq!(z(3), 0);
            assert_eq!(z(5), 0);
        }
        // `scd_var_cut`, not a live cut a zone has just switched to.
        let mut game = objects(&records);
        (game.id.stage, game.id.room) = (4, 9);
        game.camera.current_cut = 12;
        game.re2.var_cut = Some(11);
        game.om_trans_old(([0; 3], 0));
        assert_eq!(game.objects.records[4].rotation[2], 0);
    }
}
