//! Extreme Battle's door (`Ex_door`, `0x4CB260`): what `Set_door`
//! (`0x4C0840`) runs as task 1 in place of a door's animation once
//! `fg_zapping`'s 63 is up. A stage's last door raises it (rooms F06 and
//! D00, whose scripts `set 29,63,1` before they open it), and `Game_loop`
//! raises it at any door once the bomb byte (`fg_item`'s flags 248 to 255,
//! `DWORD_0098EBD0`'s low byte) is 0xFF: the four special bombs are held.
//!
//! The task runs `funcs_4CB267`'s five routines in turn, one pass a frame:
//! a routine that returns without sleeping hands over to the next on the
//! following frame, and the task exits past the last.
//!
//! | routine | what |
//! |---|---|
//! | `Ex_trans_mv00` | reads the clock (`SetGameSeconds(1)`) and keeps it as the stage's time. With the bomb byte 0xFF it is the final room's door: the player's clip 1, a count of 0x78. Otherwise a stage's end: the music fades, the clear picture (`clear2.adt` after stage F, else `clear1.adt`) goes to the background, clip 2, `Stg.tim`, the door's sound bank, voice line 0 of stage 8, a count of 0x3C. Both set the camera up (`FUN_004CBB50`) and make its first step |
//! | `Ex_trans_mv01` | counts down a pass at a time: the clip plays on, fades 0 and 3 dim the kept frame, and the camera turns round the player (`FUN_004CBCA0`). A stage's end starts clip 1 at 10. At 0 the count is 0x3C again |
//! | `Ex_trans_mv02` | counts down with the player still drawn; at 0xF fade 0 goes to black. At 0 the final room's door rewrites the door record to room G00 (`FUN_004CBF60`), puts `fg_system`'s `0x2000000` and `fg_zapping`'s 63 down, flips the bomb byte and ends the task; a stage's end sets its two lines' places and goes on |
//! | `Ex_trans_mv03` | waits for the voice line (`fg_status`'s 0x20), the banner drawn |
//! | `Ex_trans_mv04` | types CLEAR TIME and the next goal a character at a time with the banner over them, then blinks PRESS ANY BUTTON until a key: the clock goes back to 0 and the flags come down |
//!
//! `Set_door` waits while `fg_system`'s `0x2000000` is up and the routine
//! isn't the last, so the next room loads behind the typed lines, and then
//! holds its end until the bit is down.
//!
//! [`ExDoor::tick`] is one pass of the task. It knows nothing of the game:
//! it takes what the pass reads as an [`Input`] and returns what it asks as
//! [`Effect`]s, so it is tested on its own.

use crate::player2::{rcos, rsin};

/// The counts `Ex_trans_mv00` starts: the final room's door's and a
/// stage's end's, which is also what `Ex_trans_mv01` leaves for
/// `Ex_trans_mv02`.
const COUNT_FINAL: u8 = 0x78;
const COUNT_CLEAR: u8 = 0x3C;
/// The flags (`DWORD_0098149C`'s top byte): a stage other than F, the
/// final room's door, and the lines' fade made.
const FLAG_OTHER: u8 = 0x01;
const FLAG_FINAL: u8 = 0x40;
const FLAG_FADED: u8 = 0x80;
/// The stage (`scd_var_stage`) whose end shows `clear2.adt` and the goal
/// "Fight to the police precinct.": F.
const STAGE_F: u8 = 5;
/// The banner's grow word as `Ex_trans_mv00` sets it.
const BANNER_GROW: i16 = 0x36;
/// The lines' counts (`WORD_00981436`, `WORD_0098143E`) and their places.
const LINE_COUNTS: [i16; 2] = [0x15, 0x1D];
pub const LINE_PLACES: [[i32; 2]; 2] = [[0x36, 0x5F], [0x26, 0x7B]];
/// PRESS ANY BUTTON's place.
pub const PRESS_PLACE: [i32; 2] = [0x3E, 0xB9];
/// The typing's first wait (`WORD_00689AC0`), and the waits after a line's
/// end, a space and a letter.
const WAIT_FIRST: u16 = 0x10;
const WAIT_END: u16 = 6;
const WAIT_SPACE: u16 = 5;
const WAIT_LETTER: u16 = 4;
/// The cues (`Snd_se_on`'s word's third byte): a letter, a line's end and
/// a space.
pub const CUE_LETTER: u8 = 0;
pub const CUE_END: u8 = 1;
pub const CUE_SPACE: u8 = 2;
/// The most the clear time shows: 99:59:59.
const TIME_CAP: u32 = 359_999;
/// A string's end in the message font's codes, and digit 0.
const END: u8 = 0xFE;
const DIGIT: u8 = 0x0C;
/// `SetGeomScreen`'s value the camera's turn closes on (`0x6800 >> 7`).
const SCREEN: i32 = 0xD0;
/// How near the camera comes (`0x9C4`), and the parts of the way its
/// centre and target go to the player each pass.
const NEAR: i32 = 0x9C4;
const FOLLOW: i32 = 0x1E;

/// `mesClearTime` (`0x533160`), "CLEAR TIME 00:00:00", with the byte after
/// its end, which the typing also reads (its count is one more than the
/// string holds).
const CLEAR_TIME: [u8; 21] = [
    0x1F, 0x28, 0x21, 0x1D, 0x2E, 0x00, 0x30, 0x25, 0x29, 0x21, 0x00, 0x0C, 0x0C, 0x16, 0x0C, 0x0C,
    0x16, 0x0C, 0x0C, END, 0x00,
];
/// The goals: after stage F (`0x533187`, "Fight to the police precinct."),
/// and after any other (`0x5331A6`, "Obtain the 4 special bombs.").
const GOAL_F: [u8; 30] = [
    0x22, 0x45, 0x43, 0x44, 0x50, 0x00, 0x50, 0x4B, 0x00, 0x50, 0x44, 0x41, 0x00, 0x4C, 0x4B, 0x48,
    0x45, 0x3F, 0x41, 0x00, 0x4C, 0x4E, 0x41, 0x3F, 0x45, 0x4A, 0x3F, 0x50, 0x1A, END,
];
const GOAL_OTHER: [u8; 28] = [
    0x2B, 0x3E, 0x50, 0x3D, 0x45, 0x4A, 0x00, 0x50, 0x44, 0x41, 0x00, 0x10, 0x00, 0x4F, 0x4C, 0x41,
    0x3F, 0x45, 0x3D, 0x48, 0x00, 0x3E, 0x4B, 0x49, 0x3E, 0x4F, 0x1A, END,
];
/// `messPressAnyButton` (`0x533175`).
pub const PRESS: [u8; 16] = [
    0x2C, 0x2E, 0x21, 0x2F, 0x2F, 0x00, 0x1D, 0x2A, 0x35, 0x00, 0x1E, 0x31, 0x30, 0x30, 0x2B, 0x2A,
];

/// The final room's door as `FUN_004CBF60` rewrites the door record:
/// stage 6 (the letter G), room 0, cut 0, floor 0, and the place and
/// facing.
pub const FINAL_STAGE: u8 = 6;
pub const FINAL_ROOM: u8 = 0;
pub const FINAL_POS: [i16; 3] = [0x17F4, 0, 0x6DB5];
pub const FINAL_ANGLE: i16 = 0x400;

/// The task's light (`FUN_004CBEF0`): its first source's colour on every
/// channel, its reach and its height over the player's part 8. The other two
/// sources go dark. It writes the cut's ambient light too (0x80 a channel),
/// which nothing reads: `Game_loop` hands that on (`Set_clear_color`) and
/// draws nothing while the task runs.
pub const LIGHT_COLOUR: u8 = 0x78;
pub const LIGHT_REACH: u16 = 4000;
const LIGHT_RISE: i16 = -400;

/// What a pass reads of the game.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Input {
    /// `scd_var_stage`, the room's stage from 0.
    pub stage: u8,
    /// The bomb byte: `fg_item`'s flags 248 to 255.
    pub bombs: u8,
    /// `SetGameSeconds(1)`: the clock's seconds.
    pub seconds: u32,
    /// The cut's camera (`rdt + 0x24`'s record): the eye, the point it
    /// looks at and `SetGeomScreen`'s value.
    pub eye: [i32; 3],
    pub target: [i32; 3],
    pub screen: i32,
    /// The player's `Cdir_y`.
    pub facing: i16,
    /// The player's part 0 as the last frame drew it (`Workm`'s place).
    pub root: [i32; 3],
    /// Its part 8 likewise, which the task's light goes over.
    pub part_8: [i32; 3],
    /// `fg_status`'s 0x20: a voice line plays.
    pub voice: bool,
    /// `Pad_set`'s trigger word (`0x9885FE`).
    pub trigger: u16,
}

/// What a pass asks of the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// The stage's time kept (`0x98EF20 + 4 * slot`, and the results' copy
    /// at `0x989EC4 + 4 * slot`): after stage F, after another, and the
    /// final room's.
    Time { slot: usize, seconds: u32 },
    /// `Snd_bgm_fade_ON(0x5A, 0x10)`.
    MusicFade,
    /// The clear picture to the background: `clear2.adt` after stage F,
    /// else `clear1.adt`; and `Stg.tim` as texture 0x12.
    Picture { stage_f: bool },
    /// The player's `Move_no`, with `Move_cnt` 0, and `Hokan_flg`, in the
    /// clips its routines play (`pKan_t_ptr`).
    Clip { clip: u8, blend: u8 },
    /// `Joint_move` with this `Late_flg`.
    Joint(u16),
    /// The door's sound bank (`FUN_004CBFC0`).
    DoorSounds,
    /// `Xa_play(0, 0)` with `scd_var_stage` 7: the eighth stage's line 0.
    Voice,
    /// `FUN_004CBEF0`: the cut's own light becomes the task's
    /// ([`LIGHT_COLOUR`]..), its first source at this place.
    Light([i16; 3]),
    /// `Bg_set_mode(mode, 0)`.
    Background(u8),
    /// `Ex_trans_mv01`'s fades over the kept frame: fade 0 (kind 6) and
    /// fade 3 (kind 7), both at 0x400.
    Dim,
    /// `Fade_set(0x200, 0x800, 7, 3)`: fade 0 to black.
    FadeOut,
    /// `Fade_off(3)`.
    FadeOff,
    /// `Joint_trans2`: the player drawn.
    Draw,
    /// The final room's door: the record rewritten to room G00,
    /// `fg_system`'s `0x2000000` and `fg_zapping`'s 63 down, the bomb byte
    /// flipped.
    Final,
    /// The banner's fade 0 at 0x400: kind 6 while it grows down, 7 after.
    Banner { grown: bool },
    /// `Bg_set_mode(0, 0)` and `Fade_set(0x203, -0x100, 7, 3)`: the clear
    /// picture comes up behind the lines.
    Reveal,
    /// `Snd_se_on(cue << 16)`.
    Cue(u8),
    /// The key at the end: the clock back to 0 (`SetGameSeconds(0)`),
    /// `fg_system`'s `0x2000000` and `fg_zapping`'s 63 down.
    Leave,
    /// The task exits: texture 0x12 freed, `Movie_set(1)`.
    Exit,
}

/// What the task shows, for the frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    /// The camera turns round the player (`Ex_trans_mv01` and `mv02`): the
    /// eye, the point it looks at and `SetGeomScreen`'s value. None once
    /// the lines' screen has the frame.
    pub camera: Option<([i32; 3], [i32; 3], i32)>,
    /// The banner's quad: left, top, right, bottom.
    pub banner: Option<[i32; 4]>,
    /// The two lines as typed so far.
    pub lines: [Vec<u8>; 2],
    /// Whether PRESS ANY BUTTON shows.
    pub press: bool,
    /// The passes since the clear picture began to come up, if it has.
    pub revealed: Option<u16>,
}

/// The lines' words, which nothing clears between two doors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Words {
    grow: [i16; 2],
    col: [i16; 2],
    left: [i16; 2],
    wait: u16,
}

/// The task (`DWORD_0098149C` and what its routines keep beside it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExDoor {
    /// The routine (`funcs_4CB267`'s index), and the task's `+9`.
    sub: u8,
    step: u8,
    /// The count and its start.
    count: u8,
    start: u8,
    flags: u8,
    /// The banner's grow words (`DWORD_00981428`), and its quad.
    grow: [i16; 2],
    banner: Option<[i32; 4]>,
    /// The lines' column and count left, and the typing's wait.
    col: [i16; 2],
    left: [i16; 2],
    wait: u16,
    /// What is typed of each line (`BYTE_00689AE4`, `BYTE_00689AC4`).
    typed: [Vec<u8>; 2],
    /// The camera: the eye, the point it looks at and `SetGeomScreen`'s
    /// value (`0x981460`..).
    eye: [i32; 3],
    target: [i32; 3],
    screen: i32,
    /// The cut's angle from the target to the eye, and the turn to make
    /// (`DWORD_00981484`'s two words).
    angle: i32,
    turn: i32,
    /// The turn's centre (`0x9814A0`, `0x9814A4`), its radius and the
    /// radius's step (`0x981480`, `0x981488`).
    centre: [i32; 2],
    radius: i32,
    radius_step: i32,
    /// The eye's and the target's heights as the cut has them, and how far
    /// each rises (`0x981494`, `0x981498`, `0x98148C`, `0x981490`).
    base_y: [i32; 2],
    rise: [i32; 2],
    /// The clear time (`DWORD_009814A8`).
    time: u32,
    /// The passes since the reveal.
    revealed: Option<u16>,
    press: bool,
    done: bool,
}

impl Default for ExDoor {
    fn default() -> Self {
        Self::new()
    }
}

impl ExDoor {
    /// `Set_door`'s `Task_execute(1, Ex_door)` with the routine at 0. The
    /// words the routines only write later stand as the last door left them
    /// (`left`), 0 before the first.
    pub fn after(left: Words) -> Self {
        Self {
            grow: left.grow,
            col: left.col,
            left: left.left,
            wait: left.wait,
            ..Self::new()
        }
    }

    /// The words the next door starts with.
    pub fn words(&self) -> Words {
        Words {
            grow: self.grow,
            col: self.col,
            left: self.left,
            wait: self.wait,
        }
    }

    fn new() -> Self {
        Self {
            sub: 0,
            step: 0,
            count: 0,
            start: 0,
            flags: 0,
            grow: [0; 2],
            banner: None,
            col: [0; 2],
            left: [0; 2],
            wait: 0,
            typed: [Vec::new(), Vec::new()],
            eye: [0; 3],
            target: [0; 3],
            screen: 0,
            angle: 0,
            turn: 0,
            centre: [0; 2],
            radius: 0,
            radius_step: 0,
            base_y: [0; 2],
            rise: [0; 2],
            time: 0,
            revealed: None,
            press: false,
            done: false,
        }
    }

    /// Whether the task has exited.
    pub fn done(&self) -> bool {
        self.done
    }

    /// Whether `Set_door` may go on to the next room: the routine is the
    /// last (`DWORD_0098149C`'s third byte is 4).
    pub fn released(&self) -> bool {
        self.sub >= 4
    }

    /// Whether the door is the final room's.
    pub fn is_final(&self) -> bool {
        self.flags & FLAG_FINAL != 0
    }

    /// One pass of the task.
    pub fn tick(&mut self, input: &Input) -> Vec<Effect> {
        let mut effects = Vec::new();
        if self.done {
            return effects;
        }
        let slept = match self.sub {
            0 => self.mv00(input, &mut effects),
            1 => self.mv01(input, &mut effects),
            2 => self.mv02(&mut effects),
            3 => self.mv03(input, &mut effects),
            _ => self.mv04(input, &mut effects),
        };
        if let Some(revealed) = self.revealed.as_mut() {
            *revealed = revealed.saturating_add(1);
        }
        if !slept {
            self.sub += 1;
            if self.sub > 4 {
                self.done = true;
                effects.push(Effect::Exit);
            }
        }
        effects
    }

    fn mv00(&mut self, input: &Input, effects: &mut Vec<Effect>) -> bool {
        self.flags = 0;
        self.time = input.seconds;
        if input.bombs == 0xFF {
            self.flags |= FLAG_FINAL;
            effects.push(Effect::Clip { clip: 1, blend: 7 });
            effects.push(Effect::Joint(0x200));
            self.start = COUNT_FINAL;
            self.count = COUNT_FINAL;
            effects.push(Effect::Time {
                slot: 2,
                seconds: self.time,
            });
        } else {
            effects.push(Effect::MusicFade);
            let other = input.stage != STAGE_F;
            self.flags = if other { FLAG_OTHER } else { 0 };
            effects.push(Effect::Time {
                slot: usize::from(other),
                seconds: self.time,
            });
            effects.push(Effect::Picture { stage_f: !other });
            effects.push(Effect::Clip { clip: 2, blend: 0 });
            effects.push(Effect::Joint(0x100));
            effects.push(Effect::DoorSounds);
            effects.push(Effect::Voice);
            self.grow[0] = BANNER_GROW;
            self.start = COUNT_CLEAR;
            self.count = COUNT_CLEAR;
        }
        self.camera_set(input);
        self.camera_turn(input.root);
        // The original gives the light part 8's x as its z too.
        let [x, y, _] = input.part_8;
        effects.push(Effect::Light([
            x as i16,
            (y as i16).wrapping_add(LIGHT_RISE),
            x as i16,
        ]));
        effects.push(Effect::Background(1));
        false
    }

    fn mv01(&mut self, input: &Input, effects: &mut Vec<Effect>) -> bool {
        if self.step != 0 {
            self.count = self.count.wrapping_sub(1);
        }
        self.step = 1;
        if self.count == 0 {
            self.step = 0;
            self.count = COUNT_CLEAR;
            return false;
        }
        if self.is_final() {
            effects.push(Effect::Joint(0x200));
        } else {
            if self.count == 10 {
                effects.push(Effect::Clip { clip: 1, blend: 7 });
                effects.push(Effect::Joint(0x200));
            }
            effects.push(Effect::Joint(if self.count < 10 { 0x200 } else { 0x100 }));
        }
        effects.push(Effect::Dim);
        self.camera_turn(input.root);
        effects.push(Effect::Draw);
        true
    }

    fn mv02(&mut self, effects: &mut Vec<Effect>) -> bool {
        if self.step != 0 {
            self.count = self.count.wrapping_sub(1);
        }
        self.step = 1;
        if self.count == 0 {
            if self.is_final() {
                effects.push(Effect::Final);
                self.sub = 4;
                effects.push(Effect::Background(2));
            } else {
                self.col = [0; 2];
                self.left = LINE_COUNTS;
                effects.push(Effect::Background(1));
            }
            effects.push(Effect::FadeOff);
            self.step = 0;
            return false;
        }
        if self.count == 0x0F {
            effects.push(Effect::FadeOut);
        }
        effects.push(Effect::Draw);
        true
    }

    fn mv03(&mut self, input: &Input, effects: &mut Vec<Effect>) -> bool {
        self.step = 1;
        if !input.voice {
            self.step = 0;
            return false;
        }
        self.banner_step(effects);
        true
    }

    fn mv04(&mut self, input: &Input, effects: &mut Vec<Effect>) -> bool {
        if self.step != 1 {
            self.wait = WAIT_FIRST;
            self.typed = [vec![END], vec![END]];
            self.step = 1;
        }
        self.banner_step(effects);
        // The line to type: the first while it has a count left, then the
        // second, behind which the clear picture comes up.
        let line = if self.left[0] != 0 {
            Some(0)
        } else {
            if self.flags & FLAG_FADED == 0 {
                effects.push(Effect::Background(0));
                effects.push(Effect::Reveal);
                self.flags |= FLAG_FADED;
                self.revealed = Some(0);
            }
            (self.left[1] != 0).then_some(1)
        };
        match line {
            None => {}
            Some(line) if self.wait == 0 => self.type_code(line, effects),
            Some(_) => self.wait = self.wait.wrapping_sub(1),
        }
        self.press = false;
        if self.left == [0; 2] {
            self.wait = self.wait.wrapping_add(1);
            self.press = self.wait & 0x10 == 0;
            if input.trigger != 0 {
                effects.push(Effect::Leave);
                self.step = 0;
                return false;
            }
        }
        true
    }

    /// One code of a line typed, with its cue and the wait to the next.
    fn type_code(&mut self, line: usize, effects: &mut Vec<Effect>) {
        let column = usize::try_from(self.col[line]).unwrap_or(0);
        let code = self.code(line, column);
        let typed = &mut self.typed[line];
        if typed.len() < column + 2 {
            typed.resize(column + 2, 0);
        }
        typed[column] = code;
        if code == END {
            effects.push(Effect::Cue(CUE_END));
            self.wait = WAIT_END;
            if line == 1 {
                self.left[1] = 1;
            }
        } else {
            typed[column + 1] = END;
            if code == 0 {
                effects.push(Effect::Cue(CUE_SPACE));
                self.wait = WAIT_SPACE;
            } else {
                effects.push(Effect::Cue(CUE_LETTER));
                self.wait = WAIT_LETTER;
            }
        }
        self.col[line] += 1;
        self.left[line] -= 1;
    }

    /// A line's code at a column: CLEAR TIME with the time's digits, or
    /// the stage's goal.
    fn code(&self, line: usize, column: usize) -> u8 {
        if line == 1 {
            let goal: &[u8] = if self.flags & 0x1F == 0 {
                &GOAL_F
            } else {
                &GOAL_OTHER
            };
            return goal.get(column).copied().unwrap_or(0);
        }
        let time = self.time.min(TIME_CAP);
        let (hours, rest) = (time / 3600, time % 3600);
        let (minutes, seconds) = (rest / 60, time % 60);
        let digit = |value: u32| DIGIT + (value % 10) as u8;
        match column {
            0x0B => DIGIT + (time / 36000) as u8,
            0x0C => digit(hours),
            0x0E => DIGIT + (rest / 600) as u8,
            0x0F => digit(minutes),
            0x11 => DIGIT + (seconds / 10) as u8,
            0x12 => digit(seconds),
            _ => CLEAR_TIME.get(column).copied().unwrap_or(0),
        }
    }

    /// `FUN_004CC030`: the banner grows down to its place two a pass, then
    /// holds.
    fn banner_step(&mut self, effects: &mut Vec<Effect>) {
        if self.grow[0] < 0 {
            effects.push(Effect::Banner { grown: true });
            return;
        }
        self.grow[0] -= 2;
        self.grow[1] = self.grow[0] >> 2;
        let [wide, high] = self.grow.map(i32::from);
        self.banner = Some([0x36 - wide, 0x30 - high, wide + 0x109, high + 0x57]);
        effects.push(Effect::Banner { grown: false });
    }

    /// `FUN_004CBB50`: the camera's turn set up from the cut's camera and
    /// the player.
    fn camera_set(&mut self, input: &Input) {
        self.eye = input.eye;
        self.target = input.target;
        self.screen = input.screen;
        let (dx, dz) = (
            self.eye[0].wrapping_sub(self.target[0]),
            self.eye[2].wrapping_sub(self.target[2]),
        );
        self.angle = crate::game::objects2::ratan2(dz, dx) & 0xFFF;
        self.turn = (i32::from(input.facing) + self.angle - 300) & 0xFFF;
        if self.is_final() {
            self.turn += 0x1000;
        }
        self.centre = [self.target[0], self.target[2]];
        self.radius =
            crate::sca::square_root0(dz.wrapping_mul(dz).wrapping_add(dx.wrapping_mul(dx)));
        self.radius_step = if self.is_final() {
            (self.radius - NEAR) >> 1
        } else {
            (self.radius - NEAR) / i32::from(self.start)
        };
        self.base_y = [self.eye[1], self.target[1]];
        self.rise = [
            input.root[1] + 400 - self.eye[1],
            input.root[1] - 200 - self.target[1],
        ];
    }

    /// `FUN_004CBCA0`: one step of the camera's turn round the player.
    fn camera_turn(&mut self, root: [i32; 3]) {
        let (start, count) = (i32::from(self.start), i32::from(self.count));
        let along = (start - count) * 0x800 / start;
        let swing = along - 0x400;
        let ease = rsin(swing) + 0x1000;
        let angle = (self.angle - ((self.turn * ease) >> 13)) & 0xFFF;
        if self.is_final() {
            if self.count == 0x50 {
                self.radius_step /= 2;
            }
            let cos = rcos(along + 0x800 + swing * 2);
            self.radius = (((cos + 0x1000) * self.radius_step) >> 12) + NEAR;
        } else {
            self.radius -= self.radius_step;
        }
        self.eye[0] = ((rcos(angle) * self.radius) >> 12) + self.centre[0];
        self.eye[2] = ((rsin(angle) * self.radius) >> 12) + self.centre[1];
        self.eye[1] = ((self.rise[0] * ease) >> 13) + self.base_y[0];
        self.centre[0] += (root[0] - self.centre[0]) / FOLLOW;
        self.centre[1] += (root[2] - self.centre[1]) / FOLLOW;
        self.target[0] += (root[0] - self.target[0]) / FOLLOW;
        self.target[2] += (root[2] - self.target[2]) / FOLLOW;
        self.target[1] = ((self.rise[1] * ease) >> 13) + self.base_y[1];
        if self.screen > SCREEN {
            self.screen -= 1;
        }
    }

    /// What the frame shows.
    pub fn view(&self) -> View {
        let line = |typed: &Vec<u8>| -> Vec<u8> {
            typed
                .iter()
                .copied()
                .take_while(|&code| code != END)
                .collect()
        };
        View {
            camera: (self.sub < 3 && !self.done).then_some((self.eye, self.target, self.screen)),
            banner: self.banner,
            lines: [line(&self.typed[0]), line(&self.typed[1])],
            press: self.press,
            revealed: self.revealed,
        }
    }

    /// The trace's `exd`: the routine, the task's `+9`, the count and its
    /// start, the flags, the banner's grow words, the lines' column and
    /// count left, the typing's wait, the camera's eye and the point it
    /// looks at, and the clear time.
    pub fn trace(&self) -> String {
        if self.done {
            return "-".to_string();
        }
        format!(
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            self.sub,
            self.step,
            self.count,
            self.start,
            self.flags,
            self.grow[0],
            self.grow[1],
            self.col[0],
            self.left[0],
            self.col[1],
            self.left[1],
            self.wait,
            self.eye[0],
            self.eye[1],
            self.eye[2],
            self.target[0],
            self.target[1],
            self.target[2],
            self.time,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(bombs: u8, stage: u8) -> Input {
        Input {
            stage,
            bombs,
            seconds: 7,
            eye: [-1000, -3000, -8000],
            target: [10000, -1500, -11000],
            screen: 0xE0,
            facing: 0x800,
            root: [12856, -2900, -17224],
            part_8: [12860, -4400, -17230],
            voice: false,
            trigger: 0,
        }
    }

    /// Passes until the task's routine is `sub`, with what they asked.
    fn run_to(door: &mut ExDoor, input: &Input, sub: u8) -> Vec<Effect> {
        let mut effects = Vec::new();
        for _ in 0..2000 {
            if door.sub == sub || door.done() {
                return effects;
            }
            effects.extend(door.tick(input));
        }
        panic!("the task never reached routine {sub}");
    }

    /// A stage's end: the first pass keeps the stage's time, fades the
    /// music and loads the picture; the count runs 0x3C passes with the
    /// run's clip from 10, then 0x3C more, and with no voice line the
    /// lines' routine has the next room's go-ahead two passes later.
    #[test]
    fn a_stages_end_turns_the_camera_then_types_its_lines() {
        let mut door = ExDoor::new();
        let input = input(0x0F, 5);
        let first = door.tick(&input);
        assert_eq!(first[0], Effect::MusicFade);
        assert!(first.contains(&Effect::Time {
            slot: 0,
            seconds: 7
        }));
        assert!(first.contains(&Effect::Picture { stage_f: true }));
        assert!(first.contains(&Effect::Light([12860, -4800, 12860])));
        assert_eq!(
            door.trace().split(',').take(6).collect::<Vec<_>>(),
            ["1", "0", "60", "60", "0", "54"]
        );
        // The first pass of the count takes nothing off it.
        door.tick(&input);
        assert_eq!((door.sub, door.step, door.count), (1, 1, 60));
        let mut passes = 1;
        let mut clips = Vec::new();
        while door.sub == 1 {
            let effects = door.tick(&input);
            if effects.contains(&Effect::Clip { clip: 1, blend: 7 }) {
                // Two `Joint_move`s on the pass the run's clip starts.
                assert_eq!(
                    effects
                        .iter()
                        .filter(|e| matches!(e, Effect::Joint(_)))
                        .count(),
                    2
                );
                clips.push(door.count);
            }
            passes += 1;
        }
        assert_eq!((passes, clips), (61, vec![10]));
        assert_eq!((door.sub, door.step, door.count), (2, 0, 60));
        assert!(!door.released());
        let effects = run_to(&mut door, &input, 3);
        assert_eq!(effects.iter().filter(|e| **e == Effect::FadeOut).count(), 1);
        assert_eq!(door.left, [0x15, 0x1D]);
        // No voice line: the wait hands over at once.
        door.tick(&input);
        assert!(door.released() && !door.done());
    }

    /// The second stage's door shows the first's last words until its lines'
    /// routine writes them (`special_ex_game`'s `exd` on 8239).
    #[test]
    fn a_door_starts_with_the_lines_words_the_last_one_left() {
        let mut door = ExDoor::new();
        door.grow = [-2, -1];
        door.col = [21, 29];
        door.wait = 344;
        let mut next = ExDoor::after(door.words());
        next.tick(&input(0x01, 4));
        assert_eq!(
            next.trace().split(',').skip(4).take(8).collect::<Vec<_>>(),
            ["1", "54", "-1", "21", "0", "29", "0", "344"]
        );
    }

    /// `Ex_trans_mv03` (`0x4CB770`) holds while the stage's line plays
    /// (`fg_status`'s 0x20): the next room's go-ahead comes on the pass
    /// that finds the bit down, however long the line.
    #[test]
    fn the_lines_wait_for_the_voice_line_to_end() {
        let mut door = ExDoor::new();
        let quiet = input(0x0F, 5);
        let voiced = Input {
            voice: true,
            ..input(0x0F, 5)
        };
        let effects = run_to(&mut door, &quiet, 3);
        assert_eq!(effects.iter().filter(|e| **e == Effect::Voice).count(), 1);
        for _ in 0..200 {
            door.tick(&voiced);
            assert_eq!(door.sub, 3, "the line still plays");
            assert!(!door.released());
        }
        door.tick(&quiet);
        assert!(door.released() && !door.done());
    }

    /// The lines: CLEAR TIME with the clock's digits, typed a code at a
    /// time on its waits, one code past its end; then the goal, the clear
    /// picture's reveal, and PRESS ANY BUTTON until a key.
    #[test]
    fn the_lines_are_typed_and_a_key_ends_them() {
        let mut door = ExDoor::new();
        let mut input = input(0x0F, 5);
        input.seconds = 3 * 3600 + 25 * 60 + 9;
        run_to(&mut door, &input, 4);
        let mut effects = Vec::new();
        let mut passes = 0;
        while door.left != [0; 2] {
            effects.extend(door.tick(&input));
            passes += 1;
            assert!(passes < 2000, "the lines never ended");
        }
        let view = door.view();
        // "CLEAR TIME 03:25:09" in the font's codes.
        assert_eq!(
            &view.lines[0][11..],
            [0x0C, 0x0F, 0x16, 0x0E, 0x11, 0x16, 0x0C, 0x15]
        );
        assert_eq!(view.lines[1], GOAL_F[..29]);
        assert_eq!(door.col, [21, 29]);
        assert_eq!(effects.iter().filter(|e| **e == Effect::Reveal).count(), 1);
        assert_eq!(
            effects
                .iter()
                .filter(|e| **e == Effect::Cue(CUE_END))
                .count(),
            1
        );
        assert_eq!(door.flags, FLAG_FADED);
        // The banner has grown down to its place by now.
        assert_eq!(door.grow, [-2, -1]);
        assert_eq!(view.banner, Some([0x38, 0x31, 0x107, 0x56]));
        // A key ends the task on its pass.
        input.trigger = 0x80;
        let last = door.tick(&input);
        assert_eq!(
            last,
            [Effect::Banner { grown: true }, Effect::Leave, Effect::Exit]
        );
        assert!(door.done());
        assert_eq!(door.trace(), "-");
    }

    /// `Ex_trans_mv04` prints PRESS ANY BUTTON before it tests the key, and
    /// the picture it leaves is held: the text stays if it was lit.
    #[test]
    fn the_key_leaves_press_any_button_as_it_was() {
        for lit in [true, false] {
            let mut door = ExDoor::new();
            let mut input = input(0x0F, 5);
            run_to(&mut door, &input, 4);
            let mut passes = 0;
            // The key's pass counts on, so the text must be steady over it.
            while door.left != [0; 2] || (door.wait & 0x1F) != if lit { 4 } else { 0x14 } {
                door.tick(&input);
                passes += 1;
                assert!(passes < 2000, "the text never came");
            }
            assert_eq!(door.view().press, lit);
            input.trigger = 0x80;
            door.tick(&input);
            assert!(door.done());
            assert_eq!(door.view().press, lit);
        }
    }

    /// The other stages' goal ends on its own end code, which leaves one
    /// more count that the same pass takes.
    #[test]
    fn another_stages_goal_is_the_bombs() {
        let mut door = ExDoor::new();
        let input = input(0x0F, 3);
        let first = door.tick(&input);
        assert!(first.contains(&Effect::Time {
            slot: 1,
            seconds: 7
        }));
        assert!(first.contains(&Effect::Picture { stage_f: false }));
        run_to(&mut door, &input, 4);
        while door.left != [0; 2] {
            door.tick(&input);
        }
        assert_eq!(door.view().lines[1], GOAL_OTHER[..27]);
        assert_eq!(door.col, [21, 28]);
        assert_eq!(door.flags, FLAG_OTHER | FLAG_FADED);
    }

    /// With the bomb byte full the door is the final room's: its time is
    /// the third, the count is 0x78 then 0x3C, and the pass that ends it
    /// rewrites the door and exits, the lines never shown.
    #[test]
    fn the_final_rooms_door_ends_after_its_turn() {
        let mut door = ExDoor::new();
        let input = input(0xFF, 2);
        let first = door.tick(&input);
        assert_eq!(first[0], Effect::Clip { clip: 1, blend: 7 });
        assert!(first.contains(&Effect::Time {
            slot: 2,
            seconds: 7
        }));
        assert!(
            !first
                .iter()
                .any(|e| matches!(e, Effect::Picture { .. } | Effect::MusicFade))
        );
        assert!(door.is_final());
        let mut passes = 0;
        let mut last = Vec::new();
        while !door.done() {
            last = door.tick(&input);
            passes += 1;
            assert!(passes < 1000);
        }
        // 0x78 passes of the turn and the one that ends it, then 0x3C more
        // and the one that ends the task.
        assert_eq!(passes, 0x78 + 1 + 0x3C + 1);
        assert_eq!(
            last,
            [
                Effect::Final,
                Effect::Background(2),
                Effect::FadeOff,
                Effect::Exit
            ]
        );
        assert!(door.released());
    }

    /// The camera's turn: its first step is at the cut's own angle (the
    /// ease starts at 0), a stage's end closes the radius by its step each
    /// pass, and the screen closes on 0xD0.
    #[test]
    fn the_camera_starts_at_the_cuts_angle_and_closes_in() {
        let mut door = ExDoor::new();
        let input = input(0x0F, 5);
        door.tick(&input);
        let (dx, dz) = (
            input.eye[0] - input.target[0],
            input.eye[2] - input.target[2],
        );
        let radius = crate::sca::square_root0(dx * dx + dz * dz);
        let step = (radius - NEAR) / 60;
        assert_eq!(door.radius, radius - step);
        assert_eq!(door.eye[1], input.eye[1]);
        assert_eq!(door.screen, 0xDF);
        run_to(&mut door, &input, 2);
        assert_eq!(door.radius, radius - step * 61);
        assert_eq!(door.screen, 0xD0);
        // The eye has risen nearly to the player's part 0 plus 400.
        assert!((door.eye[1] - (input.root[1] + 400)).abs() < 8);
        assert!(door.view().camera.is_some());
    }
}
