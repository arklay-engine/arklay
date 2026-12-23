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
//! While its camera turns the room's frame is kept (`Bg_set_mode(1, 0)`
//! draws no background) and the player is drawn into it from the camera
//! ([`game::GameState::re2_ex_door_view`]); a stage's end then draws its
//! own screen over black: the banner, the two lines and, once the first is
//! typed, the clear picture.

use super::*;

use game::ex_door2::{Effect, ExDoor, Input, LINE_PLACES, PRESS, PRESS_PLACE, View};

/// The clear pictures (`clear1.adt`, `clear2.adt`) and the banner's sheet
/// (`Stg.tim`, texture 0x12).
const PICTURES: [&str; 2] = ["ui/exbattle/clear1", "ui/exbattle/clear2"];
const BANNER: &str = "ui/exbattle/stg";
/// The banner's texels (`0x98140C`..: 0xD4 by 0x28 from the sheet's corner).
const BANNER_TEXELS: [i32; 4] = [0, 0, 0xD4, 0x28];
/// `SsLoadBanks(ST_DOOR, 99)`: the door bank the lines' cues play from.
const DOOR_BANK: u8 = 99;
/// The eighth stage's voice bank, which `Xa_play(0, 0)` reads with
/// `scd_var_stage` 7, and its line.
const VOICE_STAGE: u8 = 8;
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
    /// The passes since fade 0 began its way to black.
    fading: Option<u32>,
    picture: Option<Image>,
    banner: Option<Image>,
}

impl ExDoorRun {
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
                let input = self.re2_ex_door_input();
                let effects = run.task.tick(&input);
                if let Some(fading) = run.fading.as_mut() {
                    *fading += 1;
                }
                self.apply_re2_ex_door(pack, &mut run, effects);
                run.view = Some(run.task.view());
                if run.task.released() {
                    session.transition.ex_release();
                }
                if run.task.done() {
                    session.transition.ex_end();
                }
                // `Psx_main`'s `Swap_Cbuff` ends every frame.
                self.play_re2_load_sounds(pack);
                // `Cd_system_control` runs after the tasks on every frame
                // of the door: it holds the line's bit for its length and
                // takes it down, which `Ex_trans_mv03` waits for.
                tick_voice(&mut self.music, &mut self.voice_cache, &mut self.game, pack);
            }
            self.game.re2_ex_door_view = run
                .view
                .as_ref()
                .and_then(|view| view.camera)
                .map(|(eye, target, screen)| (eye, target, screen, run.task.view().dimmed));
            session.ex_door = Some(run);
        }
        self.transition = Some(session);
    }

    /// What the task's pass reads.
    fn re2_ex_door_input(&self) -> Input {
        use crate::scd2::host::{STATUS_BANK, STATUS_VOICE};
        let room = &self.loaded.room;
        let cut = room.cuts.get(room.current_cut);
        let root = self
            .game
            .re2
            .player
            .parts
            .first()
            .and_then(Option::as_ref)
            .map_or(self.player.pos, |part| part.t);
        Input {
            stage: self.loaded.id.re2_stage().saturating_sub(1),
            bombs: self.game.re2_ex_bombs(),
            seconds: self.game.re2_game_seconds(),
            eye: cut.map_or([0; 3], |cut| cut.pos),
            target: cut.map_or([0; 3], |cut| cut.look_at),
            screen: cut.map_or(0, |cut| cut.fov),
            facing: self.player.angle as i16,
            root,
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
                    run.banner = picture(BANNER);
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
                Effect::FadeOut => run.fading = Some(0),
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
                Effect::Background(_)
                | Effect::Dim
                | Effect::FadeOff
                | Effect::Banner { .. }
                | Effect::Reveal
                | Effect::Exit => {}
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

    /// Fade 0's way to black over the turning camera's frame, in
    /// `Ex_trans_mv02`'s last 0xF passes.
    pub(super) fn draw_re2_ex_door_fade(&mut self) {
        let Some(passes) = self.re2_ex_door_run().and_then(|run| run.fading) else {
            return;
        };
        let alpha = ((passes * FADE_OUT_STEP) >> 7).min(255) as u8;
        self.draw_fade(transition::Overlay {
            alpha,
            color: transition::FadeColor::Black,
        });
    }

    /// The stage-clear screen: black, the clear picture once the first
    /// line is typed (coming up from black), the banner, the two lines and
    /// PRESS ANY BUTTON.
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
            if let (Some(passes), Some(picture)) = (view.revealed, run.picture.as_ref()) {
                let veil = 0x7FFFu32.saturating_sub(u32::from(passes) * REVEAL_STEP) >> 7;
                self.framebuffer.with_screen(|screen| {
                    screen.draw_rgba_sprite_scaled(
                        picture,
                        [0, 0, picture.width as i32, picture.height as i32],
                        [0, 0, 320, 240],
                        255,
                    );
                });
                self.draw_fade(transition::Overlay {
                    alpha: veil.min(255) as u8,
                    color: transition::FadeColor::Black,
                });
            }
            if let (Some([left, top, right, bottom]), Some(banner)) =
                (view.banner, run.banner.as_ref())
            {
                let alpha = if view.banner_grown { 255 } else { 128 };
                self.framebuffer.with_screen(|screen| {
                    screen.draw_rgba_sprite_scaled(
                        banner,
                        BANNER_TEXELS,
                        [left, top, right - left, bottom - top],
                        alpha,
                    );
                });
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
