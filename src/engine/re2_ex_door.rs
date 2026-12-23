//! Extreme Battle's door in play (`Ex_door`, `0x4CB260`;
//! [`game::ex_door2`]): `Set_door` (`0x4C0840`) starts it as task 1 on the
//! door's first frame when `fg_zapping`'s 63 is up, in place of the door's
//! load and animation, and the door's timeline waits on it
//! ([`transition::Transition::with_ex_door`]).
//!
//! | frame | what |
//! |---|---|
//! | D | the door fires (`Sce_Door`: `Game` 1) |
//! | D+1 | `Game_loop`'s door branch: the bomb byte at 0xFF raises `fg_zapping`'s 63; `Set_door`: `Door_snd_trans`, `fg_system`'s `0x2000000`, the task, whose first pass (`Ex_trans_mv00`) runs in the same frame |
//! | D+2 on | the task alone, a pass a frame, after `Set_door`'s wait |
//! | R | the task's last routine (a stage's end), or its end (the final room's door) |
//! | R+1 | `Set_door` places the player in the next room and goes on to its load, as any door |
//! | E | the task's end: `fg_system`'s `0x2000000` down |
//! | E+1 | `Set_door`'s end, or the load's frame if that is later |
//!
//! With `Bg_set_mode(1, 0)` nothing draws a background, so the last frame
//! stays on the screen: the fades dim it a little more each pass, and what
//! a pass draws is drawn into it. While the camera turns that is the player
//! ([`game::GameState::re2_ex_door_view`]), whose earlier places stay as a
//! fading trail, and then a stage's end's banner, which trails as it grows
//! down. The two lines are typed over it and, once the first is typed, the
//! clear picture comes up as any background.

use super::*;

use game::ex_door2::{Effect, ExDoor, Input, LINE_PLACES, PRESS, PRESS_PLACE, View};

/// The clear pictures (`clear1.adt`, `clear2.adt`) and the banner's sheet
/// (`Stg.tim`, texture 0x12).
const PICTURES: [&str; 2] = ["ui/exbattle/clear1", "ui/exbattle/clear2"];
const BANNER: &str = "ui/exbattle/stg";
/// The banner's last texel each way (`0x98141C`..), from the sheet's corner.
const BANNER_TEXELS: [i32; 2] = [0xD4, 0x28];
/// `SsLoadBanks(ST_DOOR, 99)`: the door bank the lines' cues play from.
const DOOR_BANK: u8 = 99;
/// The eighth stage's voice bank, which `Xa_play(0, 0)` reads with
/// `scd_var_stage` 7, and its line.
const VOICE_STAGE: u8 = 8;
/// The strength fades 0 and 3 stand at over the kept frame
/// (`Fade_adjust(n, 0x400, ..)`), out of 0x7F80.
const DIM: u8 = (0x400 >> 7) as u8;
/// The passes fade 0 takes to black (`Fade_set(0x200, 0x800, 7, 3)`), and
/// those the clear picture takes to come up (`Fade_set(0x203, -0x100, 7,
/// 3)`).
const FADE_OUT_STEP: u32 = 0x800;
const REVEAL_STEP: u32 = 0x100;

/// A door that runs `Ex_door`: its task and what it has loaded.
#[derive(Default)]
pub(super) struct ExDoorRun {
    task: ExDoor,
    view: Option<View>,
    /// The last frame, which stays while nothing draws a background.
    kept: Option<Framebuffer>,
    fades: Fades,
    picture: Option<Image>,
    banner: Option<Image>,
}

/// The fades that stand over the kept frame, which every frame draws
/// (`System_trans`, `0x4C4AF0`: fade 3 goes to the back list, under the
/// bodies, fade 0 to the front one, over them).
#[derive(Default)]
struct Fades {
    /// Fade 3 at [`DIM`], behind the player.
    behind: bool,
    /// Fade 0 at [`DIM`], over the player. The banner and the lines are in
    /// the front list before it, so they are drawn after it.
    over: bool,
    /// The passes since fade 0 began its way to black.
    out: Option<u32>,
}

impl Fades {
    /// Fade what is on `frame` before the pass draws.
    fn draw_behind(&self, frame: &mut Framebuffer) {
        if self.behind {
            frame.fade_to_black(DIM);
        }
    }

    /// Fade `frame` once the player is drawn.
    fn draw_over(&self, frame: &mut Framebuffer) {
        if self.over {
            frame.fade_to_black(DIM);
        }
        if let Some(passes) = self.out {
            frame.fade_to_black(((passes * FADE_OUT_STEP) >> 7).min(255) as u8);
        }
    }
}

/// `FUN_004CBEF0`: the turning camera's player is lit by one white source at
/// `at` in place of the cut's own.
fn task_light(light: &mut crate::state::CameraLight, at: [i16; 3]) {
    use game::ex_door2::{LIGHT_COLOUR, LIGHT_REACH};
    let [first, others @ ..] = &mut light.lights;
    first.kind = 0;
    first.pos = at.map(i32::from);
    first.color = [crate::rdt2::light_colour(LIGHT_COLOUR); 3];
    first.radius = LIGHT_REACH;
    for other in others {
        other.color = [0; 3];
    }
}

impl ExDoorRun {
    /// The lines' words as they stand ([`ExDoor::words`]).
    #[cfg(test)]
    pub(super) fn words(&self) -> game::ex_door2::Words {
        self.task.words()
    }

    /// A door's run, with what the last one left ([`ExDoor::after`]).
    pub(super) fn after(words: game::ex_door2::Words) -> Self {
        Self {
            task: ExDoor::after(words),
            ..Self::default()
        }
    }

    /// Whether the room's frame is still up under the turning camera.
    pub(super) fn turns(&self) -> bool {
        self.view.as_ref().is_some_and(|view| view.camera.is_some())
    }

    /// Whether the lines' screen has the frame: from the camera's last pass
    /// until the door is over, the frames after the key's too, which the
    /// original draws nothing new over.
    fn shows(&self) -> bool {
        !self.task.is_final() && !self.turns() && self.view.is_some()
    }
}

impl GameSession {
    /// Whether the door `record` starts is Extreme Battle's own, and with
    /// the bomb byte full the final room's: `Ex_trans_mv02` rewrites the
    /// door record to room G00 (`FUN_004CBF60`) before `Set_door` reads
    /// it, so the room this door loads is that one.
    pub(super) fn re2_ex_door_starts(
        &mut self,
        record: &mut game::Door,
        transition: &mut game::RoomTransition,
    ) -> bool {
        use game::ex_door2::{FINAL_ANGLE, FINAL_POS, FINAL_ROOM, FINAL_STAGE};
        if record.re2.is_none() || !self.game.re2_ex_door(false) {
            return false;
        }
        if self.game.re2_ex_bombs() == 0xFF {
            let stage = FINAL_STAGE + 1;
            record.re2 = Some(crate::scd2::host::Re2Door {
                stage,
                room: FINAL_ROOM,
                cut: 0,
                floor: 0,
            });
            record.next_pos = FINAL_POS.map(i32::from);
            record.next_angle = FINAL_ANGLE;
            transition.target = RoomId {
                stage: self.game.re2_door_stage(stage),
                room: FINAL_ROOM,
                ..self.game.id
            };
            transition.pos = record.next_pos;
            transition.angle = FINAL_ANGLE as u16;
        }
        true
    }

    /// One frame of the door's task, after `Set_door`'s pass of the frame.
    pub(super) fn tick_re2_ex_door(&mut self, pack: &Pack) {
        let Some(mut session) = self.transition.take() else {
            return;
        };
        if let Some(mut run) = session.ex_door.take() {
            if !run.task.done() {
                if run.view.is_none() {
                    run.kept = Some(self.re2_ex_door_frame(pack));
                }
                let input = self.re2_ex_door_input();
                let effects = run.task.tick(&input);
                if let Some(passes) = run.fades.out.as_mut() {
                    *passes += 1;
                }
                let player = effects.contains(&Effect::Draw);
                self.apply_re2_ex_door(pack, &mut run, effects);
                run.view = Some(run.task.view());
                self.keep_re2_ex_door_frame(pack, &mut run, player);
                if run.task.released() {
                    session.transition.ex_release();
                }
                if run.task.done() {
                    self.game.re2.ex_door_words = run.task.words();
                    session.transition.ex_end();
                }
                // `Psx_main`'s `Swap_Cbuff` ends every frame.
                self.play_re2_load_sounds(pack);
                // `Cd_system_control` runs after the tasks on every frame
                // of the door: it holds the line's bit for its length and
                // takes it down, which `Ex_trans_mv03` waits for.
                tick_voice(&mut self.music, &mut self.voice_cache, &mut self.game, pack);
            }
            if !run.turns() {
                self.game.re2_ex_door_view = None;
            }
            session.ex_door = Some(run);
        }
        self.transition = Some(session);
    }

    /// The room as it is drawn now, in software: the frame the door keeps,
    /// at first and then with each pass's player in it.
    fn re2_ex_door_frame(&mut self, pack: &Pack) -> Framebuffer {
        let mut frame = Framebuffer::new();
        // A frame drawn beside the game's own leaves nothing in the game.
        let mut game = self.game.clone();
        let drawn = on_screen_cut(&mut self.loaded.room, &mut game, |room, game| {
            render_frame_on(
                &mut frame,
                None,
                false,
                pack,
                self.loaded.id,
                room,
                &self.player,
                game,
                self.loaded.player_assets.as_ref(),
                &mut self.npc_models,
                &mut self.masks,
                &mut self.shadows,
                &mut self.effect_pages,
                &mut Tween::default(),
            )
        });
        if let Err(err) = drawn {
            crate::warning!("warning: the door's frame isn't kept: {err:#}");
        }
        frame
    }

    /// One frame over the kept one: the fades behind what the pass draws,
    /// the player from the turning camera, the fades over the player and the
    /// banner. What comes of it is kept for the next.
    fn keep_re2_ex_door_frame(&mut self, pack: &Pack, run: &mut ExDoorRun, player: bool) {
        let (Some(kept), Some(view)) = (run.kept.as_mut(), run.view.as_ref()) else {
            return;
        };
        if view.revealed.is_some() {
            // The clear picture is a background: nothing under it stays.
            return;
        }
        run.fades.draw_behind(kept);
        if let Some(camera) = view.camera {
            self.game.re2_ex_door_view = Some(game::ExDoorView {
                camera,
                kept: std::sync::Arc::new(presented_image(kept)),
                player,
            });
            *kept = self.re2_ex_door_frame(pack);
        }
        run.fades.draw_over(kept);
        if let (Some(place), Some(banner)) = (view.banner, run.banner.as_ref()) {
            draw_banner(kept, banner, place);
        }
    }

    /// What the task's pass reads.
    fn re2_ex_door_input(&self) -> Input {
        use crate::scd2::host::{STATUS_BANK, STATUS_VOICE};
        let room = &self.loaded.room;
        let cut = room.cuts.get(room.current_cut);
        let part = |part: usize| {
            let parts = &self.game.re2.player.parts;
            parts
                .get(part)
                .and_then(Option::as_ref)
                .map_or(self.player.pos, |part| part.t)
        };
        Input {
            stage: self.loaded.id.re2_stage().saturating_sub(1),
            bombs: self.game.re2_ex_bombs(),
            seconds: self.game.re2_game_seconds(),
            eye: cut.map_or([0; 3], |cut| cut.pos),
            target: cut.map_or([0; 3], |cut| cut.look_at),
            screen: cut.map_or(0, |cut| cut.fov),
            facing: self.player.angle as i16,
            root: part(0),
            part_8: part(8),
            voice: self.game.re2.flag(STATUS_BANK, STATUS_VOICE),
            trigger: self.game.pad_repeat.trigger,
        }
    }

    /// What the task's pass asks of the game.
    fn apply_re2_ex_door(&mut self, pack: &Pack, run: &mut ExDoorRun, effects: Vec<Effect>) {
        use crate::scd2::host::{
            EX_DOOR_FLAG, EX_PLACEMENT_BANK, STATUS_BANK, STATUS_PLAYER, STATUS_VOICE, ZAPPING_BANK,
        };
        for effect in effects {
            match effect {
                Effect::Time { slot, seconds } => self.game.re2.ex_times[slot] = seconds,
                Effect::MusicFade => {
                    // Nothing without a sound device (`DirectSoundEnable`).
                    if self.sound_device {
                        let system = self.game.re2_music_place().system;
                        self.game.re2.music.fade_on(0x5A, system);
                    }
                }
                Effect::Picture { stage_f } => {
                    let picture = |stem: &str| {
                        let asset = pack.read_asset(stem, AssetClass::Image).ok().flatten()?;
                        assets::decode_picture(&asset, assets::Geometry::Shipped, None).ok()
                    };
                    run.picture = picture(PICTURES[usize::from(stage_f)]);
                    run.banner = picture(BANNER).map(shown_banner);
                }
                Effect::Clip { clip, blend } => {
                    crate::player2::ex_door_clip(&mut self.game.re2.player, clip, blend);
                }
                Effect::Joint(late) => self.with_re2_player_tick(|work, player, tick| {
                    crate::player2::ex_door_joint(work, player, tick, late);
                }),
                Effect::Draw => self.with_re2_player_tick(crate::player2::ex_door_draw),
                Effect::DoorSounds => self.re2_sounds.banks.load_door(pack, DOOR_BANK),
                Effect::Voice => {
                    // `Xa_play` raises the line's bit only with a sound
                    // device: a silent recording's `fg_status` never has it.
                    if self.sound_device {
                        let re2 = &mut self.game.re2;
                        let player = u8::from(re2.flag(STATUS_BANK, STATUS_PLAYER));
                        // The frame's `Cd_system_control` takes the line
                        // and starts its count ([`Self::tick_re2_ex_door`]).
                        re2.voice.request = Some(format!("voice/{player}/{VOICE_STAGE:02}_00.wav"));
                        re2.set_flag(STATUS_BANK, STATUS_VOICE, 1);
                    }
                }
                Effect::Light(at) => {
                    let cut = usize::from(self.game.re2.scd_var_cut());
                    let cut = self.loaded.room.cuts.get_mut(cut);
                    if let Some(light) = cut.and_then(|cut| cut.light.as_mut()) {
                        task_light(light, at);
                    }
                }
                Effect::Dim => {
                    run.fades.behind = true;
                    run.fades.over = true;
                }
                Effect::FadeOut => {
                    run.fades.over = false;
                    run.fades.out = Some(0);
                }
                Effect::FadeOff => run.fades.behind = false,
                Effect::Banner { .. } => {
                    run.fades.over = true;
                    run.fades.out = None;
                }
                Effect::Final => {
                    let re2 = &mut self.game.re2;
                    re2.set_flag(ZAPPING_BANK, EX_DOOR_FLAG, 0);
                    re2.banks[usize::from(EX_PLACEMENT_BANK)][7] ^= 0xFF;
                }
                Effect::Cue(cue) => {
                    if let Some(id) = crate::se2::SoundId::decode(u32::from(cue) << 16) {
                        self.game
                            .re2
                            .sounds
                            .push(crate::scd2::host::SoundRequest::new(id, [0; 3]));
                    }
                }
                Effect::Leave => {
                    self.game.set_re2_game_seconds(0);
                    self.game.re2.set_flag(ZAPPING_BANK, EX_DOOR_FLAG, 0);
                }
                // The frame's own: the view carries them.
                Effect::Background(_) | Effect::Reveal | Effect::Exit => {}
            }
        }
    }

    /// The running door's task, if it is Extreme Battle's.
    fn re2_ex_door_run(&self) -> Option<&ExDoorRun> {
        self.transition
            .as_ref()
            .and_then(|session| session.ex_door.as_deref())
    }

    /// Whether the room's frame is up under the door's turning camera, so
    /// the door has not taken the screen.
    pub(super) fn re2_ex_door_turns(&self) -> bool {
        self.re2_ex_door_run().is_some_and(ExDoorRun::turns)
    }

    /// Whether the stage-clear screen replaces the frame.
    pub(super) fn re2_ex_door_shows(&self) -> bool {
        self.re2_ex_door_run().is_some_and(ExDoorRun::shows)
    }

    /// Fade 0 over the turning camera's frame: at [`DIM`], then on its way to
    /// black in `Ex_trans_mv02`'s last 0xF passes.
    pub(super) fn draw_re2_ex_door_fade(&mut self) {
        if let Some(session) = self.transition.as_ref()
            && let Some(run) = session.ex_door.as_deref()
            && run.turns()
        {
            run.fades.draw_over(&mut self.framebuffer);
        }
    }

    /// The stage-clear screen: the kept frame, or the clear picture once the
    /// first line is typed (coming up from black), the banner, the two lines
    /// and PRESS ANY BUTTON.
    pub(super) fn draw_re2_ex_door(&mut self) {
        let (width, height) = (
            self.framebuffer.width as i32,
            self.framebuffer.height as i32,
        );
        self.framebuffer.clear();
        self.framebuffer
            .fill_rect([0, 0, width, height], [0, 0, 0, 255]);
        let Some(session) = self.transition.take() else {
            return;
        };
        if let Some((run, view)) = session
            .ex_door
            .as_deref()
            .and_then(|run| Some((run, run.view.as_ref()?)))
        {
            if view.revealed.is_none()
                && let Some(kept) = &run.kept
            {
                let kept = presented_image(kept);
                let whole = [0, 0, kept.width as i32, kept.height as i32];
                self.framebuffer.with_screen(|screen| {
                    screen.draw_rgba_sprite_scaled(&kept, whole, [0, 0, 320, 240], 255);
                });
            }
            if let (Some(passes), Some(picture)) = (view.revealed, run.picture.as_ref()) {
                let veil = reveal_veil(passes);
                self.framebuffer.with_screen(|screen| {
                    screen.draw_rgba_sprite_scaled(
                        picture,
                        [0, 0, picture.width as i32, picture.height as i32],
                        [0, 0, 320, 240],
                        255,
                    );
                });
                self.framebuffer.fade_to_black(veil);
                run.fades.draw_over(&mut self.framebuffer);
                if let (Some(place), Some(banner)) = (view.banner, run.banner.as_ref()) {
                    self.framebuffer
                        .with_screen(|screen| draw_banner(screen, banner, place));
                }
            }
            if let Some(font) = &self.font {
                let mut lines: Vec<([i32; 2], &[u8])> = LINE_PLACES
                    .into_iter()
                    .zip(view.lines.iter().map(Vec::as_slice))
                    .collect();
                if view.press {
                    lines.push((PRESS_PLACE, &PRESS));
                }
                for ([x, y], text) in lines {
                    self.framebuffer.with_screen(|screen| {
                        font.draw_text(screen, x, y, font::Tint::White, 2, text, true);
                    });
                }
            }
        }
        self.transition = Some(session);
    }

    /// The trace's `exd`: the door's task from its first pass, the frame
    /// after the door fires, while it runs.
    pub(super) fn re2_ex_door_trace(&self) -> String {
        self.re2_ex_door_run()
            .filter(|run| run.view.is_some())
            .map_or_else(|| "-".to_string(), |run| run.task.trace())
    }

    /// The trace's `ext`: the three stage times of an Extreme Battle game,
    /// then the clock they are read from, `GameSeconds` and `WinMain`'s
    /// count to its next second (`FrameCurrent`).
    pub(super) fn re2_ex_times_trace(&self) -> String {
        if !self.game.re2.flag(0, crate::scd2::host::FG_SYSTEM_EXTREME) {
            return "-".to_string();
        }
        let [f, other, last] = self.game.re2.ex_times;
        let (seconds, count) = self.game.re2_play_clock();
        format!("{f},{other},{last},{seconds},{count}")
    }
}

/// Fade 3 over the clear picture on the `passes`th pass that draws it.
fn reveal_veil(passes: u16) -> u8 {
    (0x8000u32.saturating_sub(u32::from(passes) * REVEAL_STEP) >> 7).min(255) as u8
}

/// The banner as the original shows it: Marni draws a texel's level as
/// `c * 8 + 7`.
fn shown_banner(mut banner: Image) -> Image {
    for texel in banner.rgba.as_chunks_mut::<4>().0 {
        for channel in &mut texel[..3] {
            if *channel != 0 {
                *channel |= 7;
            }
        }
    }
    banner
}

/// The banner at `place` (left, top, right, bottom). `MarniDrawPolyFT4`
/// (`0x40DBA0`) draws the right and bottom edges and the last texels too, and
/// the stretch is the 640 x 480 frame's.
fn draw_banner(screen: &mut Framebuffer, banner: &Image, place: [i32; 4]) {
    let [left, top, right, bottom] = place;
    let [last_u, last_v] = BANNER_TEXELS;
    screen.draw_rgba_sprite_blended(
        banner,
        [0, 0, last_u + 1, last_v + 1],
        [left, top, right - left + 1, bottom - top + 1],
        0,
        render::SpriteBlend::Alpha(255),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The grown banner's quad, 0x38, 0x31 to 0x107, 0x56, is 208 by 38
    /// pixels, edges and all, and takes the texels to 0xD4 and 0x28.
    #[test]
    fn the_banner_is_drawn_to_its_last_row_and_column() {
        let mut rgba = Vec::new();
        for v in 0..=0xFF_u8 {
            for u in 0..=0xFF_u8 {
                rgba.extend_from_slice(&[u, v, 0x40, 0xFF]);
            }
        }
        let banner = Image {
            width: 0x100,
            height: 0x100,
            rgba,
        };
        let mut frame = Framebuffer::with_size(320, 240);
        draw_banner(&mut frame, &banner, [0x38, 0x31, 0x107, 0x56]);
        let at = |x: usize, y: usize| &frame.rgba[(y * 320 + x) * 4..][..3];
        assert_eq!(at(0x37, 0x31), [0; 3]);
        assert_eq!(at(0x38, 0x30), [0; 3]);
        assert_eq!(at(0x38, 0x31), [0, 0, 0x40]);
        assert_eq!(at(0x107, 0x56), [0xD4, 0x28, 0x40]);
        assert_eq!(at(0x108, 0x56), [0; 3]);
        assert_eq!(at(0x107, 0x57), [0; 3]);
    }

    /// `FUN_004CBEF0` writes the light's first source and blackens the other
    /// two where they stand; the ambient light it writes is never handed on.
    #[test]
    fn the_task_lights_the_player_from_over_it() {
        let own = crate::state::Light {
            pos: [1, 2, 3],
            color: [9, 9, 9],
            kind: 1,
            radius: 100,
            re2_gain: Some(2),
        };
        let mut light = crate::state::CameraLight {
            ambient: [5; 3],
            lights: [own; 3],
        };
        task_light(&mut light, [12860, -4800, 12860]);
        let dark = crate::state::Light {
            color: [0; 3],
            ..own
        };
        let first = crate::state::Light {
            pos: [12860, -4800, 12860],
            color: [0x3D; 3],
            kind: 0,
            radius: 4000,
            ..own
        };
        assert_eq!(light.lights, [first, dark, dark]);
        assert_eq!(light.ambient, [5; 3]);
    }

    /// `Fade_set(0x203, -0x100, 7, 3)` starts at `0x7F00`, which the first
    /// pass draws.
    #[test]
    fn the_clear_picture_comes_up_from_254() {
        assert_eq!(
            [1, 2, 64, 127, 128, 200].map(reveal_veil),
            [254, 252, 128, 2, 0, 0]
        );
    }

    /// The recordings show the banner's level 3 as 31 and 18 as 151.
    #[test]
    fn the_banners_levels_are_shown_as_marni_draws_them() {
        let banner = shown_banner(Image {
            width: 2,
            height: 1,
            rgba: vec![24, 148, 0, 0xFF, 255, 8, 123, 0],
        });
        assert_eq!(banner.rgba, [31, 151, 0, 0xFF, 255, 15, 127, 0]);
    }

    /// `Ex_trans_mv01`'s two fades over the kept frame, as the pictures of
    /// `exdoor_clear_f06` have them after 2, 10, 18, 26 and 34 passes at 240,
    /// 160: all go down to 15, where a blend's rounding leaves them. Fade 0's
    /// way to black goes over what it has already darkened.
    #[test]
    fn the_kept_frame_dims_a_pass_at_a_time() {
        let mut frame = Framebuffer::with_size(1, 1);
        frame.rgba.copy_from_slice(&[115, 107, 99, 255]);
        let mut fades = Fades {
            behind: true,
            over: true,
            out: None,
        };
        let mut seen = Vec::new();
        for pass in 1..=34 {
            fades.draw_behind(&mut frame);
            fades.draw_over(&mut frame);
            if pass % 8 == 2 {
                seen.push([frame.rgba[0], frame.rgba[1], frame.rgba[2]]);
            }
        }
        assert_eq!(
            seen,
            [
                [102, 95, 87],
                [62, 57, 52],
                [38, 36, 33],
                [22, 20, 17],
                [15, 15, 15],
            ]
        );
        fades.over = false;
        for pass in 0..=7 {
            fades.out = Some(pass);
            fades.draw_over(&mut frame);
        }
        assert!(frame.rgba[1] <= 3, "{:?}", frame.rgba);
    }
}
