//! `Em_22` and its copy `Em_24`: the lickers.
//!
//! Their behaviour is the script `lib/licker.lua`, behind a thin
//! `enemy/{id:02x}/enemy.lua` for each id; this is what the script
//! stands on: the fields the engine reads, the tongue's blend, the turn of the
//! surface it's on and the pushes at the end of its tick.

use super::{Atd, Em, NO_BODY};
use crate::player2;

/// `Be_flg`: no pushes, no `Sca_ck_em`.
const BE_NO_OBA: u32 = 2;
const BE_NO_SCA: u32 = 8;

/// The tongue's part, which isn't in the skeleton: `Em22_Init` hangs it from
/// the part below, turned this way.
pub const TONGUE_PART: u8 = 0x16;
pub const TONGUE_PARENT: usize = 8;
pub const TONGUE_TURN: [i16; 3] = [0x400, 0, 0x400];

/// `+0x22c`: its feet make no sound, and `Sca_ck_em` is off for a tick.
const FLAG_QUIET: u16 = 4;
const FLAG_NO_SCA: u16 = 0x100;

/// How many of the work's fields the script keeps for itself.
pub(super) const VARS: usize = 20;

/// The blend of each of the tongue's nine shapes, 0x1000 the whole of it.
pub type TongueWeights = [i16; 9];

/// What `Em_22` keeps at the end of the work, and in its `Timer`s.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Licker {
    /// `Atd[1]`, the head.
    pub head: Atd,
    /// `Atd[2]`, its back, which only counts on a wall or the ceiling
    /// (`Em22_Atd_set_2`).
    pub back: Option<Atd>,
    /// `DAT_006894f0`: the turn the script asks of the surface this tick.
    pub(super) super_add: [i16; 3],
    /// The script's fields (`e:var`), which only it reads.
    pub(super) vars: [i32; VARS],
    /// `+0x22c`.
    pub(super) flags: u16,
    /// `+0x21a`: how far along the tongue is.
    pub(super) tongue: u8,
    /// `+0x240`.
    tongue_count: u8,
    /// While the tongue is out (its `Be_flg`), the weights its own
    /// `Sa_parts_allmv` last blended by.
    tongue_shape: Option<TongueWeights>,
    /// `+0x23a`: how far ahead of its chest `Sca_ck_em` checks.
    pub(super) reach: i16,
    /// `+0x21b`: once it's dead, its shadow becomes its pool of blood.
    pub(super) fading: u8,
    /// The pool's `Prim`s' colour, and how far each half has grown.
    pub shadow_color: Option<u32>,
    pub shadow_grown: i32,
    /// `Timer1`.
    pub(super) timer1: i16,
    /// `Sca_old_x`, `Sca_old_z`.
    pub(crate) sca_old: [i32; 2],
    /// `Atd[0]`'s `Atw_x` and `Atw_z`: its `Ofs` turned with the body, as the
    /// last `Oba_set_ofs` left them for `Sca_ck_em`.
    atw: [i32; 2],
    shadow_scale: Option<i32>,
    /// `Workm.t` of parts 0 and 1, which `Oba_set_ofs` reads from the last
    /// `Joint_trans2`.
    pub(super) part0: [i32; 3],
    pub(super) part1: [i32; 3],
    /// `Workm.t` of part 9 as the last draw left it, where `Em22_before`
    /// starts its drool.
    drool: [i16; 3],
    /// It ran this tick, so `drool` is this tick's.
    ran: bool,
    /// Every part's `Workm` from the last `Joint_trans2`, which a part the
    /// script hides keeps.
    parts: Vec<Option<player2::Matrix>>,
    /// `parts` are from the room's load, whose `Em_init_move` draws nothing.
    undrawn: bool,
}

impl Licker {
    /// `+0x1EE`, which widens the box a shot or a blast tests it with:
    /// 700 from `Em22_Atd_set_1` on the floor, 0x1E4 from `Em22_Atd_set_2`
    /// on a wall or the ceiling, the set that gives it a back box.
    pub fn widen(&self) -> u16 {
        if self.back.is_some() { 0x1E4 } else { 700 }
    }

    /// A new work, with `Sca_old_x` and `Sca_old_z` as `Sce_em_set` leaves them.
    pub fn placed(sca_old: [i16; 2]) -> Self {
        Self {
            sca_old: sca_old.map(i32::from),
            ..Self::default()
        }
    }
}

/// The colour `Kage_work_set` gives a shadow, and what a dead licker's gains a
/// tick: 7 less of red, 4 more of green and blue, which it takes away.
const KAGE_COLOR: u32 = 0x80_8080;
const POOL_STEP: u32 = 0x4_03F9;

/// `Em22_before`, which `Game_loop` calls before `Joint_trans2`: its drool is
/// always a draw while it's alive. Dead, its shadow reddens over 15 ticks and
/// grows by 4 a tick over 0x70.
pub fn before(
    licker: &mut Licker,
    life: i16,
    be_flg: &mut u32,
    rnd: &mut super::Rnd,
    effects: &mut crate::esp2::Effects,
) {
    if licker.fading == 1 {
        *be_flg |= BE_NO_OBA | BE_NO_SCA;
        licker.timer1 = 0;
        licker.fading = 2;
    }
    if licker.fading == 2 && licker.timer1 < 0x70 {
        licker.timer1 += 1;
        if licker.timer1 < 0x10 {
            let color = licker.shadow_color.unwrap_or(KAGE_COLOR);
            licker.shadow_color = Some(color + POOL_STEP);
        }
        licker.shadow_grown += 4;
    }
    if life > 0 && rnd.draw() & 0x1F == 0 {
        effects.call(0, 0x15, 0x800, 0, licker.drool, false);
    }
}

impl Licker {
    /// One whose tongue is about to come out through its shapes.
    #[cfg(test)]
    pub(crate) fn tongue_out() -> Self {
        Self {
            tongue: 3,
            ..Self::default()
        }
    }

    /// `Em22_before` runs after the move and before this tick's
    /// `Joint_trans2`: its drool is on part 9 as the last draw left it. A new
    /// work's parts are at 0 (`PartsWork_link`) until its first draw.
    /// Its run does this, and [`Licker::latch_undriven`] on a tick that
    /// doesn't run it.
    pub(crate) fn latch_drool(&mut self) {
        let drawn = !std::mem::take(&mut self.undrawn);
        self.drool = self
            .parts
            .get(9)
            .copied()
            .flatten()
            .filter(|_| drawn)
            .map_or([0; 3], |part| part.t)
            .map(|axis| axis as i16);
        self.ran = true;
    }

    /// `Game_loop` draws it on a tick that doesn't run it too: `Type`'s
    /// `0x8000`, the tick START opens the status screen on, the countdown's
    /// end.
    pub(crate) fn latch_undriven(&mut self) {
        if !self.ran {
            self.latch_drool();
        }
        self.ran = false;
    }

    #[cfg(test)]
    pub(crate) fn test_drool(&self) -> [i16; 3] {
        self.drool
    }

    /// The run was `Em_init_move`'s, which no draw follows: the first is the
    /// load's last pass's, whether that runs the licker or not.
    pub(crate) fn not_drawn(&mut self) {
        self.undrawn = true;
        self.ran = false;
    }

    /// `tongue_move`'s states and shapes, and whether it has just gone in.
    /// `weights` are the nine shapes' (`pSa_dat_head[3..]`): they are in the
    /// model's data (`Sa_dat_set`), so every licker on the model steps the
    /// same ones, and two tongues out at once go through their shapes sooner.
    fn step_tongue(&mut self, weights: &mut TongueWeights) -> bool {
        let l = self;
        match l.tongue {
            1 => {
                l.tongue_count = 1;
                l.tongue = 2;
            }
            2 => {
                l.tongue_count += 1;
                if l.tongue_count == 0x11 {
                    l.tongue = 3;
                    l.tongue_count = 0;
                }
            }
            3 => {
                weights[0] = weights[0].wrapping_add(0x800);
                l.tongue_shape = Some(*weights);
                if weights[0] > 0xFFF {
                    l.tongue = 4;
                }
            }
            4 => {
                weights[1] = weights[1].wrapping_add(0x400);
                l.tongue_shape = Some(*weights);
                if weights[1] > 0xFFF {
                    l.tongue = 5;
                    l.tongue_count = 4;
                }
            }
            5 => {
                let shape = &mut weights[usize::from(l.tongue_count) - 2];
                *shape = shape.wrapping_add(0x1000);
                let whole = *shape > 0xFFF;
                l.tongue_shape = Some(*weights);
                l.tongue_count += u8::from(whole);
                if l.tongue_count == 11 {
                    l.tongue = 6;
                    weights[..8].fill(0);
                }
            }
            6 => {
                weights[8] = weights[8].wrapping_sub(0x1000);
                l.tongue_shape = Some(*weights);
                if weights[8] < 1 {
                    l.tongue_shape = None;
                    l.tongue = 0;
                    return true;
                }
            }
            _ => {}
        }
        false
    }

    /// The tongue's shape while it's out: `Be_flg` is up from the first shape
    /// `tongue_move` blends to its last.
    pub fn tongue_weights(&self) -> Option<&TongueWeights> {
        self.tongue_shape.as_ref()
    }

    /// `Em22_before`: how much of the shadow's size is left, the higher the
    /// body the less, in 9000ths.
    pub fn shadow_scale(&self) -> i32 {
        self.shadow_scale.unwrap_or(9000)
    }

    /// A script writes over its shadow's colour, which goes on reddening from
    /// there, and the sizes its pool has grown to, which are drawn as written
    /// from then on and go on growing: what they are to be less.
    pub fn shadow_written(&mut self, color: u32) -> i32 {
        self.shadow_color = Some(color);
        if self.shadow_grown != 0 {
            self.shadow_scale = Some(9000);
        }
        self.shadow_grown
    }

    /// `Em22_before` sizes the shadow for the draw it comes before, by how
    /// high the first part is over the body's new `Ground`: `part0` is its
    /// `Workm.t` as the last draw left it. One that fades is sized no more
    /// (`+0x21b`).
    pub(crate) fn size_shadow(&mut self, part0: [i32; 3], ground: i16) {
        if self.fading == 0 {
            self.shadow_scale = Some((part0[1] - i32::from(ground) + 9000).max(0));
        }
    }
}

/// `Em_24`'s id: its init (`FUN_0046cfa0`) poses it through `Joint_move`.
const EM24_ID: u8 = 0x24;

/// Whether the licker plays through `J_seq2` (`Mot_play2`'s `Joint_move2`)
/// before this tick's script. `Em22_Init` poses through `Joint_move2` too,
/// but `Em_24`'s init (`FUN_0046cfa0`) poses through `Joint_move` and plain
/// `J_seq`, which leaves each part's `M` a raw `RotMatrix`: its `J_seq2`
/// starts from those, after the init.
fn jseq2_from_the_start(id: u8, routine0: u8) -> bool {
    id != EM24_ID || routine0 != 0
}

/// `Em_22`: the script runs the tick's behaviour, and the rest follows.
pub(super) fn run(em: &mut Em<'_, '_, '_>, licker: &mut Licker) {
    Em22 { em, l: licker }.run();
}

struct Em22<'e, 'a, 'b, 'c> {
    em: &'e mut Em<'a, 'b, 'c>,
    l: &'e mut Licker,
}

impl Em22<'_, '_, '_, '_> {
    fn run(&mut self) {
        self.l.latch_drool();
        let id = self.em.mover.tick.id;
        if jseq2_from_the_start(id, self.em.work().routine[0]) {
            self.em.work().jseq2.get_or_insert_with(Vec::new);
        }
        self.em.root_ck();
        if self.em.world.stopped {
            return;
        }
        if self.em.z.damage_cnt & 0x7F != 0 {
            self.em.z.damage_cnt -= 1;
        }
        self.l.super_add = [0; 3];
        self.em.z.vars[super::DOG_GROUND] = self.em.ground();
        // The parts' `Workm` as the last `Joint_trans2` left them, which the
        // slash's blood starts from (`own_part`).
        self.em.z.parts.clone_from(&self.l.parts);
        self.script();
        if self.em.work().jseq2.is_none() && self.em.work().routine[0] != 0 {
            // `Em_24`'s init has posed it through `J_seq`.
            self.em.mover.start_jseq2();
        }
        if self.l.super_add != [0; 3] {
            let work = self.em.work();
            let (_, surface) = super::surface::turned(work.super_matrix, self.l.super_add);
            work.super_matrix = Some(surface);
        }
        self.tongue_move();
        if self.l.flags & FLAG_QUIET == 0 {
            let seq = self.em.mover.now_seq();
            if seq & super::SEQ_SOUND != 0 {
                self.em
                    .z
                    .sounds
                    .push(((seq >> 28) as u8, self.em.mover.player.pos));
            }
        }
        self.em.z.last_routine = self.em.work().routine;
        self.oba_and_sca();
        self.joint_trans();
    }

    /// `update` of `enemy/22/enemy.lua` or `enemy/24/enemy.lua`. A pack without it leaves the licker
    /// standing.
    fn script(&mut self) {
        let Some(lua) = self.em.world.lua.take() else {
            return;
        };
        let pack = self.em.world.pack;
        let id = self.em.mover.tick.id;
        let mut api = super::script::Api::new(self.em, self.l);
        lua.update_re2(pack, id, &mut api);
        self.em.world.lua = Some(lua);
    }

    /// `tongue_move`.
    fn tongue_move(&mut self) {
        let model = usize::from(self.em.mover.tick.id == EM24_ID);
        if self.l.step_tongue(&mut self.em.world.tongue_weights[model]) {
            *self.em.world.tongue_owner = 0;
        }
    }

    /// The end of `Em_22`: the pushes from `Atd`, which it sets from the parts
    /// and not from the body.
    fn oba_and_sca(&mut self) {
        let at = self.l.part0;
        self.oba_set_ofs(at);
        self.em.z.at_em_no = NO_BODY;
        let old = Some(self.em.oba_old());
        for other in self.em.world.bodies {
            let body = &mut self.em.mover.player.pos;
            let be_flg = *self.em.be_flg;
            if super::oba_hit(other, be_flg, &mut self.em.z.atd, body, old) {
                self.em.z.at_em_no = other.slot;
            }
            if super::oba_hit(other, be_flg, &mut self.l.head, body, old) {
                self.em.z.at_em_no = other.slot;
            }
            if let Some(back) = &mut self.l.back
                && super::oba_hit(other, be_flg, back, body, old)
            {
                self.em.z.at_em_no = other.slot;
            }
        }
        let (x, z) = player2::rotate(self.em.mover.player.angle, i32::from(self.l.reach), 0);
        let chest = self.l.part1;
        self.oba_set_ofs([chest[0] + x, chest[1], chest[2] + z]);
        if self.l.flags & FLAG_NO_SCA == 0 {
            self.sca_ck_em();
        } else {
            self.l.flags &= !FLAG_NO_SCA;
        }
        let at = self.em.z.atd.at;
        self.l.sca_old = [at[0], at[2]];
        self.oba_set_ofs(self.l.part0);
        let body = &mut *self.em.mover.player;
        body.collision_mirror = [body.pos[0], body.pos[2]];
    }

    /// `Oba_set_ofs`: every box, each from its own offset on the surface.
    fn oba_set_ofs(&mut self, at: [i32; 3]) {
        let angle = self.em.mover.player.angle;
        let m = self.em.work().body_rotation(angle);
        place_boxes(self.l, &mut self.em.z.atd, &m, at);
    }

    /// `Sca_ck_em`, on `Atd[0]`.
    fn sca_ck_em(&mut self) {
        self.em.z.sca_info = 0;
        let room = self.em.mover.tick.room;
        if *self.em.be_flg & BE_NO_SCA != 0 {
            return;
        }
        let Some(sca) = &room.sca else {
            return;
        };
        let at = self.em.z.atd.at;
        let [old_x, old_z] = self.l.sca_old;
        let prev = [old_x, self.em.mover.player.pos[1], old_z];
        let resolved = sca_resolve(sca, prev, &self.em.z.atd, self.l, self.em.z.floor);
        let (dx, dz) = (resolved.pos[0] - at[0], resolved.pos[2] - at[2]);
        let body = &mut *self.em.mover.player;
        body.pos[0] += dx;
        body.pos[2] += dz;
        self.em.z.atd.at[0] += dx;
        self.em.z.atd.at[2] += dz;
        self.em.z.sca_info = u32::from(resolved.hit);
    }

    /// What `Joint_trans2` leaves for the next tick.
    fn joint_trans(&mut self) {
        let hidden = self.em.work().hidden_parts;
        self.em.mover.joint_trans2(hidden, &mut self.l.parts);
        let parts = &self.l.parts;
        let t = |part: usize| parts.get(part).copied().flatten().map(|matrix| matrix.t);
        let pos = self.em.mover.player.pos;
        self.l.part0 = t(0).unwrap_or(pos);
        self.l.part1 = t(1).unwrap_or(pos);
        self.em.work().neck.position = t(8);
    }
}

/// `Oba_set_ofs` for one box: `Ofs` turned by `m` and added to `at`. It
/// gives back `Atw_x` and `Atw_z`, the turned offset as words.
fn place(m: &super::surface::Rotation, at: [i32; 3], atd: &mut Atd) -> [i32; 2] {
    let ofs = super::surface::apply(m, [i32::from(atd.ofs_x), i32::from(atd.ofs_y), 0]);
    atd.at = std::array::from_fn(|axis| at[axis] + ofs[axis]);
    [i32::from(ofs[0] as i16), i32::from(ofs[2] as i16)]
}

/// `Oba_set_ofs` on the licker's boxes: `Atd[0]`, the head and, on a wall or
/// the ceiling, the back. It leaves `Atd[0]`'s turned offset in `Licker::atw`
/// for `Sca_ck_em`.
fn place_boxes(l: &mut Licker, atd: &mut Atd, m: &super::surface::Rotation, at: [i32; 3]) {
    l.atw = place(m, at, atd);
    place(m, at, &mut l.head);
    if let Some(back) = &mut l.back {
        place(m, at, back);
    }
}

/// `Sca_ck_info` on `Atd[0]`, with the room's records for the enemies.
/// `Sca_hit_hishi` reads the box's `Atw_x` and `Atw_z` as well, so a diamond
/// is tested `Ofs` further on (`0x2A0` ahead of a licker on the floor): the
/// offset is the one the licker's last `Oba_set_ofs` left.
fn sca_resolve(
    sca: &crate::state::Sca,
    prev: [i32; 3],
    atd: &Atd,
    l: &Licker,
    floor: u8,
) -> crate::sca::Resolved {
    let half = [i32::from(atd.w); 2];
    crate::sca::resolve_with_offset(sca, super::MASK, prev, atd.at, half, floor, l.atw)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Em22_before` leaves the shadow's size alone once `+0x21b` is up.
    #[test]
    fn a_shadow_is_sized_by_the_first_parts_height() {
        let mut licker = Licker::default();
        assert_eq!(licker.shadow_scale(), 9000);
        licker.size_shadow([0, -3000, 0], -900);
        assert_eq!(licker.shadow_scale(), 6900);
        licker.size_shadow([0, -12000, 0], 0);
        assert_eq!(licker.shadow_scale(), 0);
        licker.fading = 1;
        licker.size_shadow([0; 3], 0);
        assert_eq!(licker.shadow_scale(), 0);
    }

    /// The drool starts on part 9's `Workm.t` from the last draw: in
    /// `esp_licker24_fight` the tick's own pose put it up to 70 units off
    /// in a long blend. On its first tick in room 616 (`sweep_60e_leon_a_area_03`,
    /// tick 403) the drool starts at 0, the place of a part never drawn.
    #[test]
    fn its_drool_is_on_the_last_draws_ninth_part() {
        let mut licker = Licker {
            drool: [10, 20, 30],
            ..Licker::default()
        };
        licker.latch_drool();
        assert_eq!(licker.drool, [0; 3], "not drawn yet");
        licker.parts = vec![None; 10];
        licker.parts[9] = Some(player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [-11827, -282, -15767],
        });
        // Posed as the room loads, which draws nothing: the next tick's
        // drool is still at 0.
        licker.not_drawn();
        licker.latch_drool();
        assert_eq!(licker.drool, [0; 3], "only posed");
        licker.latch_drool();
        assert_eq!(licker.drool, [-11827, -282, -15767]);
    }

    /// `Em22_Init` poses through `Joint_move2`, `Em_24`'s init through
    /// `Joint_move`; both play through `J_seq2` after.
    #[test]
    fn only_em24s_init_poses_through_j_seq() {
        assert!(jseq2_from_the_start(0x22, 0));
        assert!(jseq2_from_the_start(0x22, 1));
        assert!(!jseq2_from_the_start(EM24_ID, 0));
        assert!(jseq2_from_the_start(EM24_ID, 1));
    }

    #[test]
    fn it_drools_on_one_draw_in_thirty_two_while_it_lives() {
        let mut licker = Licker::default();
        let mut be_flg = 0;
        let mut rnd = super::super::Rnd::default();
        let mut effects = crate::esp2::Effects::default();
        let start = rnd;
        before(&mut licker, 0, &mut be_flg, &mut rnd, &mut effects);
        assert_eq!(rnd, start, "a dead licker draws nothing");
        before(&mut licker, 1, &mut be_flg, &mut rnd, &mut effects);
        assert_ne!(rnd, start);
    }

    #[test]
    fn the_tongue_blends_out_shape_by_shape_and_goes_at_the_end() {
        let mut licker = Licker {
            tongue: 3,
            ..Licker::default()
        };
        let mut steps = 0;
        let mut seen = Vec::new();
        let mut weights = TongueWeights::default();
        assert_eq!(licker.tongue_weights(), None);
        while licker.tongue != 0 {
            licker.step_tongue(&mut weights);
            seen.push(weights);
            steps += 1;
            assert!(steps < 20);
        }
        // Two ticks, four, seven, and the one that puts it away.
        assert_eq!(steps, 14);
        assert_eq!(seen[0][0], 0x800);
        assert_eq!(seen[1][0], 0x1000);
        assert_eq!(seen[5][1], 0x1000);
        assert_eq!(seen[6][2], 0x1000);
        assert_eq!(seen[12], [0, 0, 0, 0, 0, 0, 0, 0, 0x1000]);
        assert_eq!(licker.tongue_weights(), None);
    }

    /// Two lickers' tongues out at once blend the same weights: room 60F's
    /// third licker, seven ticks behind the first, has its own back in after
    /// nine ticks and not thirteen.
    #[test]
    fn two_tongues_out_at_once_share_their_shapes() {
        let mut weights = TongueWeights::default();
        let (mut first, mut second) = (Licker::tongue_out(), Licker::tongue_out());
        let mut shown = [0; 2];
        for tick in 0..20 {
            first.step_tongue(&mut weights);
            if tick >= 7 {
                second.step_tongue(&mut weights);
            }
            for (shown, licker) in shown.iter_mut().zip([&first, &second]) {
                *shown += i32::from(licker.tongue_weights().is_some());
            }
        }
        assert_eq!(shown, [13, 9]);
    }

    /// `Sca_hit_hishi` tests a diamond at `Atd[0]` plus its `Atw`, so the
    /// licker's floor box (`Ofs_x` 0x2A0) meets one 672 units ahead of where
    /// it stands: room 110's licker in `leon_a_116_112` slid along the
    /// walkway's diamonds from tick 1264.
    #[test]
    fn a_diamond_is_met_at_the_box_and_its_turned_offset() {
        let sca = crate::state::Sca {
            cell_x: -30000,
            cell_z: -30000,
            records: vec![crate::state::ScaRect {
                x: 0,
                z: 0,
                width: 4000,
                depth: 4000,
                id: 0xDC05,
                kind: 1,
                floor: 1 << 4,
            }],
            ..crate::state::Sca::default()
        };
        let mut atd = Atd {
            ofs_x: 0x2A0,
            w: 1000,
            ..Atd::default()
        };
        // Facing -x, towards the diamond's right-hand corner.
        let m = player2::rot_matrix([0, 0x800, 0]);
        // The licker's own `Oba_set_ofs` leaves the offset `Sca_ck_em` reads.
        let mut licker = Licker::default();
        place_boxes(&mut licker, &mut atd, &m, [3828, 0, 3000]);
        assert_eq!(licker.atw, [-672, 0]);
        assert_eq!(atd.at, [3156, 0, 3000]);
        let prev = [3256, 0, 3100];
        let at_the_edge = Atd {
            at: [4500, 0, 3000],
            ..atd
        };
        let clear = sca_resolve(&sca, prev, &at_the_edge, &Licker::default(), 4);
        assert!(!clear.hit, "1060 from the edge, outside the box's reach");
        let met = sca_resolve(&sca, prev, &at_the_edge, &licker, 4);
        assert!(met.hit, "585 from the edge once Atw is added");
        assert_ne!(met.pos, [4500, 0, 3000]);
    }

    #[test]
    fn a_dead_licker_stops_colliding_and_its_shadow_becomes_a_pool() {
        let mut licker = Licker {
            fading: 1,
            timer1: 9,
            ..Licker::default()
        };
        let mut be_flg = 0;
        let mut rnd = super::super::Rnd::default();
        let mut effects = crate::esp2::Effects::default();
        before(&mut licker, 0, &mut be_flg, &mut rnd, &mut effects);
        assert_eq!(be_flg, BE_NO_OBA | BE_NO_SCA);
        assert_eq!((licker.fading, licker.timer1), (2, 1));
        assert_eq!(licker.shadow_color, Some(0x84_8479));
        assert_eq!(licker.shadow_grown, 4);
        // A script's sizes are drawn as it writes them, however high it died.
        let mut written = licker.clone();
        written.shadow_scale = Some(8600);
        assert_eq!(
            (written.shadow_written(0x10_2030), written.shadow_scale()),
            (4, 9000)
        );
        assert_eq!(written.shadow_color, Some(0x10_2030));
        before(&mut written, 0, &mut be_flg, &mut rnd, &mut effects);
        assert_eq!(written.shadow_color, Some(0x10_2030 + POOL_STEP));
        for _ in 0..0x100 {
            before(&mut licker, 0, &mut be_flg, &mut rnd, &mut effects);
        }
        assert_eq!(licker.shadow_color, Some(0xBC_BC17));
        assert_eq!((licker.timer1, licker.shadow_grown), (0x70, 0x1C0));
    }
}
