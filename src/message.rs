//! The message window: the original's seven-state text machine and its byte
//! grammar.
//!
//! A room or global message is an encoded byte stream. [`MessageWindow`] walks
//! it one step per character delay and remembers how much has been revealed;
//! [`MessageWindow::draw`] re-walks the revealed prefix and paints it through
//! [`crate::font::Font::draw_text`], so the window carries no display list of
//! its own.
//!
//! # Byte grammar
//!
//! | Byte | Meaning |
//! |---|---|
//! | `0x01` | end; the next byte is `0` (wait for input) or a frame count |
//! | `0x02` | newline: `x` resets to the margin and `y += 16` |
//! | `0x03` | page break; five settle passes, then a paged delay operand |
//! | `0x04` | skip embedded tags: reveal jumps to the closing `0x04`, sets the |
//! | | character delay from the operand after it, and the render pass paints |
//! | | the block contents |
//! | `0x05` | select the CLUT colour, operand `0`..`3`/other for the tint |
//! | `0x06` | item-name substitution, operand `0` = the selected item |
//! | `0x07` | return from the item name |
//! | `0x08` | yes/no prompt |
//! | `0xF8`/`0xF9`/`0xFA` | extended glyphs (operand is the glyph index) |
//! | `0x00` | one-cell space |
//! | `0xFB` | no-op |
//! | `0xFF` | half-cell advance |
//!
//! # States
//!
//! `Init` (0) seeds the timers and falls straight into `Reveal` (1), which
//! advances one glyph per character delay. `PageWait` (2) is the blinking ▼
//! after a page break and continues when the action key is pressed. `Delay`
//! (3) is the paged pause that returns to the reveal. `YesNo` (4) draws the
//! ► cursor next to Yes/No and flips the choice with left/right. `WaitInput`
//! (5) and `AutoDismiss` (6) hold the finished text until the action key or a
//! frame count dismisses it.
//!
//! Dismissal clears bit `0x80` of the menu-choice byte and keeps its low bit;
//! on a yes/no confirmation the post-action stream after the `0x08` tag is
//! read as `[no-branch offset][tag][arg]` and dispatched as a
//! [`MessageAction`]: tag `9` chains into another message, tag `10` runs one of
//! the item actions.
//!
//! # Engine hook
//!
//! The engine owns the pack's [`Text`] tables and the active [`RoomState`](crate::state::RoomState), so
//! it drives the window through [`crate::game::GameState::update_message`]
//! once per fixed tick, feeding the held keys the same way the room tick does:
//!
//! ```ignore
//! // In the gameplay tick, after the room scripts and entity pass (the
//! // original's `main_loop` order):
//! game.update_message(
//!     MessageInput { action, left: input.left, right: input.right },
//!     &room,
//!     &text,
//! );
//!
//! // In the frame draw, after the gameplay scene is blitted and before the
//! // room transition/fade overlay, so the window is never dimmed:
//! game.message.draw(&mut framebuffer, &font, &text);
//! ```
//!
//! [`crate::game::GameState::show_message`] masks the request's pause word out
//! of [`crate::game::GameState::message_flags`]; while that masks the control
//! bit, [`crate::game::GameState::message_locks_controls`] is true and the
//! engine blanks the player's movement and action input for the tick (the
//! original's cleared d-pad word). Dismissal restores the captured flags.
//! The door-animation adapter arms its message through `show_message` too, so
//! an already-displaying window is refused rather than clobbered. Requesting
//! a second message while one is up is refused, exactly like the original's
//! `set_message_display`.

use crate::font::Font;
use crate::items;
use crate::render::{Framebuffer, Tint};
use crate::text::Text;

/// What a yes/no did on a tick, for the cue RE2's message plays with it
/// (`0x4C9600`): moving the choice plays the cursor cue, a yes the decide cue
/// and a no the cancel cue. An RE2 selection's later choices play the
/// decide cue (`Yes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChoiceCue {
    Move,
    Yes,
    No,
}

/// One tick of held inputs the window reads.
///
/// The window derives the press edges itself, because the original tests both
/// held and freshly pressed pad bits at different points.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MessageInput {
    /// Action/confirm key held.
    pub action: bool,
    /// Left d-pad held.
    pub left: bool,
    /// Right d-pad held.
    pub right: bool,
    /// Cancel/run held. The original dismisses a finished page or a closing
    /// wait on either button (`0xC000`), but only confirm answers a yes/no.
    pub cancel: bool,
}

/// The visible phase of [`MessageWindow`]. `Idle` is the Rust-side resting
/// state; the original's seven counters are `Init` through `AutoDismiss`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MessagePhase {
    /// No message is displayed.
    #[default]
    Idle,
    /// State 0: seed the timers and fall into the reveal.
    Init,
    /// State 1: character-by-character reveal.
    Reveal,
    /// State 2: page break waiting with the blinking ▼ cursor.
    PageWait,
    /// State 3: paged delay before the reveal resumes.
    Delay,
    /// State 4: the yes/no prompt.
    YesNo,
    /// State 5: text complete, waiting for the action key.
    WaitInput,
    /// State 6: text complete, dismissing after a frame count.
    AutoDismiss,
}

/// A side effect a confirmed yes/no message asks the game to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageAction {
    /// Post-action 0: take the room action item the message was armed for.
    TakeItem,
    /// Post-action 1: consume the selected item.
    UseSelectedItem,
    /// Post-action 2: discard the selected item (script-only path).
    DiscardSelectedItem,
    /// Post-action 9: chain into a new message id.
    Chain(u8),
}

/// Position inside the message stream or the active item-name substitution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cursor {
    /// Offset into the message bytes.
    Message(usize),
    /// Offset into the current item-name bytes.
    Name(usize),
}

impl Cursor {
    fn index(self) -> usize {
        match self {
            Cursor::Message(index) | Cursor::Name(index) => index,
        }
    }
}

fn next(cursor: Cursor) -> Cursor {
    match cursor {
        Cursor::Message(index) => Cursor::Message(index + 1),
        Cursor::Name(index) => Cursor::Name(index + 1),
    }
}

fn skip(cursor: Cursor) -> Cursor {
    next(next(cursor))
}

/// Whether a message stream ends on a timed dismissal (`0x01 <frames>`, frames
/// non-zero) without a yes/no prompt before it.
fn timed_line(bytes: &[u8]) -> bool {
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            0x01 => return bytes.get(index + 1).is_some_and(|&frames| frames != 0),
            0x08 => return false,
            0x03..=0x06 | 0xF8..=0xFA => index += 2,
            _ => index += 1,
        }
    }
    false
}

/// Resolve the stream drawn for an item-name substitution.
///
/// Item ids with a real name draw from the name table; an item the player has
/// not examined yet (ids below `0x4E` whose lookup record has bit `0x80`
/// clear) prefers the generic `ITEM_<id>_NAME_UNCHECKED` entry and falls back
/// to the real name.
pub fn item_name_bytes(text: &Text, item: u8, examined: &[u8; 4]) -> Vec<u8> {
    if item < 0x4E
        && let Some(record) = items::record(item)
        && !record.name_valid()
        && !examined_bit(examined, record.name_class)
    {
        return text
            .item_name_unchecked(u16::from(item))
            .or_else(|| text.item_name(u16::from(item)))
            .unwrap_or(&[])
            .to_vec();
    }
    text.item_name(u16::from(item)).unwrap_or(&[]).to_vec()
}

/// The name the menus (inventory, item box, viewer) draw for `item`: the
/// same unexamined-name rule as [`item_name_bytes`], applied to every item
/// id, and `None` when the item has no name at all.
pub fn menu_item_name<'a>(text: &'a Text, item: u8, examined: &[u8; 4]) -> Option<&'a [u8]> {
    match items::record(item) {
        Some(record) if !record.name_valid() && !examined_bit(examined, record.name_class) => text
            .item_name_unchecked(u16::from(item))
            .or_else(|| text.item_name(u16::from(item))),
        _ => text.item_name(u16::from(item)),
    }
}

/// RE 2's class of an item whose name CHECK changes (the item table's
/// second byte, `0x53DE29`): the flag of the checked bank (`0x98EBE4`) and,
/// past the names by id, the entry of the name table. 0 for an item with
/// the one name.
pub const fn re2_name_class(item: u8) -> u8 {
    match item {
        // The Red Jewel, the Virgin Heart once checked.
        0x33 => 6,
        // The Crank, the Square Crank.
        0x43 => 7,
        // The Special Key, the Locker Key.
        0x53 => 0xA,
        // The Precinct Keys: the Spade, Diamond, Heart and Club Keys.
        0x59 => 1,
        0x5A => 2,
        0x5B => 4,
        0x5C => 5,
        // The C. Panel Keys: the Down and Up Keys.
        0x5D => 8,
        0x5E => 9,
        _ => 0,
    }
}

/// RE 2's name of `item` (`name_ptr_set`, `0x4C9909`, for a message): the
/// name by its id (the pack's `ITEM_<id>_NAME_UNCHECKED`, "Precinct Key")
/// until CHECK has set its class's flag, then the one CHECK gives it
/// (`ITEM_<id>_NAME`, "Spade Key"). An item with one name has
/// `ITEM_<id>_NAME` alone.
pub fn re2_item_name<'a>(text: &'a Text, item: u8, checked: &[u8; 4]) -> Option<&'a [u8]> {
    let class = re2_name_class(item);
    (class != 0 && !examined_bit(checked, class))
        .then(|| text.item_name_unchecked(u16::from(item)))
        .flatten()
        .or_else(|| text.item_name(u16::from(item)))
}

/// The name RE 2's status screen draws for `name` (`St_disp_name`,
/// `0x502460`): an item's as [`re2_item_name`] gives it.
///
/// The screen reads the class of a file's name too (the FILE page's list,
/// names `0x68` and up), past the item table's end, and masks it to four
/// bits, which a message doesn't: three of those bytes give class 8, so the
/// Sewer Manager Fax, the Vaccine Synthesis and the Rookie Files are listed
/// as the "Down Key" once that key is checked. (A fourth, name `0x7D`,
/// reads class 15, which no item sets.) A pack without the key's second
/// name has none to list them by.
pub fn re2_screen_name<'a>(text: &'a Text, name: u8, checked: &[u8; 4]) -> Option<&'a [u8]> {
    /// The Down Key, whose class the three files' names read.
    const DOWN_KEY: u8 = 0x5D;
    let down_key = || {
        text.item_name_unchecked(u16::from(DOWN_KEY))
            .and_then(|_| text.item_name(u16::from(DOWN_KEY)))
    };
    (matches!(name, 0x7A | 0x7C | 0x80) && examined_bit(checked, re2_name_class(DOWN_KEY)))
        .then(down_key)
        .flatten()
        .or_else(|| re2_item_name(text, name, checked))
}

/// Whether `class` is set in the four-byte examined-item flag bank, using the
/// original's most-significant-bit-first selector.
pub fn examined_bit(examined: &[u8; 4], class: u8) -> bool {
    let bank = u32::from_le_bytes(*examined);
    bank & (0x8000_0000u32 >> (class & 0x1F)) != 0
}

/// The encoded `Yes  No` row the yes/no prompt draws to the right of the ►
/// cursor. Upper and lower case exactly match the original's string.
const YES_NO: &[u8] = &[0x35, 0x41, 0x4F, 0x00, 0x00, 0x2A, 0x4B];

/// One of RE2's selections (`BRANCH_DATA`): how many choices it has, the
/// first one's x and the step to the next, as `Branch_disp` (`0x4C9593`)
/// lays them out on the line under the message's first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChoiceForm {
    pub count: u8,
    pub x: i32,
    pub step: i32,
}

/// RE2's selections by the low four bits of a question's argument (the byte
/// after `0xFB`), Classic REbirth's `choice_data_e` (`0x52E554`): Yes/No,
/// Left/Right/No (room 112's shelves), the six digits (room 20B's keypad),
/// Up/Down (room 213), Left/Right/Cancel and Yes/No/Original (room 208's
/// lockers) and Machine Gun/Side Pack (room 214). The converter checks the
/// executable's table against these and writes their strings as
/// [`re2_choice_key`]'s.
pub const RE2_CHOICE_FORMS: [ChoiceForm; 7] = [
    ChoiceForm {
        count: 2,
        x: 210,
        step: 50,
    },
    ChoiceForm {
        count: 3,
        x: 126,
        step: 70,
    },
    ChoiceForm {
        count: 6,
        x: 132,
        step: 28,
    },
    ChoiceForm {
        count: 2,
        x: 196,
        step: 42,
    },
    ChoiceForm {
        count: 3,
        x: 90,
        step: 70,
    },
    ChoiceForm {
        count: 3,
        x: 112,
        step: 56,
    },
    ChoiceForm {
        count: 2,
        x: 48,
        step: 144,
    },
];

/// The language key of choice `index` of [`RE2_CHOICE_FORMS`]' `form`.
pub fn re2_choice_key(form: usize, index: usize) -> String {
    format!("UI_CHOICE_{form}_{index}")
}

/// The form a question's argument picks, and its index: its low four bits.
/// The original reads past its table for a higher one, which no message
/// has; this takes the first form.
fn re2_choice_form(argument: u8) -> (usize, ChoiceForm) {
    let index = usize::from(argument & 0xF);
    match RE2_CHOICE_FORMS.get(index) {
        Some(form) => (index, *form),
        None => (0, RE2_CHOICE_FORMS[0]),
    }
}

/// The digit `1` in RE2's message bytes, which numbers a choice whose
/// string the pack lacks.
const CHOICE_NUMBER_ONE: u8 = 0x0D;

/// Where the in-play choices' cursor draws against its label: the font's
/// get-item choice has it there ([`crate::font::ChoiceLayout::cursor_dx`]).
const RE2_CURSOR_DX: i32 = -18;

/// Blink period of both cursors: the timer bits the original tests, doubled
/// while the game is inactive.
const BLINK_BITS: u8 = 0x18;

/// The message window state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageWindow {
    /// Message table id, or `None` when no message was requested. Public so
    /// the engine's door-animation adapter can write it directly.
    pub id: Option<u8>,
    /// The higher bits of the message's index, past the six the id holds:
    /// the high byte of its id word ([`crate::text::message_index`]). Zero
    /// for every original message.
    pub id_high: u8,
    /// The pause word passed with the message.
    pub pause: u16,
    /// Whether a message is being displayed. Public for the engine adapter.
    pub active: bool,
    /// The four-byte examined-item bank item-name substitution reads.
    pub examined: [u8; 4],
    /// The item tags' names follow RE 2's classes ([`re2_item_name`]): the
    /// game's, which its owner sets.
    pub re2_names: bool,

    phase: MessagePhase,
    bytes: Vec<u8>,
    source_ready: bool,
    ptr: Cursor,
    render_start: usize,
    saved: usize,
    name: Vec<u8>,
    clut_base: u8,
    clut_copy: u8,
    line_counter: u8,
    char_delay: u8,
    char_timer: u8,
    /// The page wait's arrow or the yes/no row has had its first tick: the
    /// frame the stream reaches either only draws the text so far.
    prompt_shown: bool,
    speed_up: bool,
    menu: bool,
    selected_item: u8,
    menu_choice: u8,
    /// RE2's `Mess_flg & 0x40` (`0x4C9189`): the message has typed a glyph.
    /// `Mess_set` clears it and the close leaves it, so it shows in the
    /// trace's `msg` only.
    typed: bool,
    /// Where the message draws, when its request says rather than the
    /// font: the first line's x and y (`Mess_set`'s `Pos_xy`).
    origin: Option<(i32, i32)>,
    /// The message was placed in play ([`Self::place`]), so a question's
    /// choices draw where its form says (`Branch_disp`) rather than where
    /// the font's [`crate::font::ChoiceLayout`] does, and the page wait's
    /// arrow at its place in play.
    in_play: bool,
    /// The yes/no's cue this tick, for RE2: the answer's or the choice's move.
    choice_cue: Option<ChoiceCue>,
    /// Whether this tick's press turned a page, gave an answer or closed the
    /// window, where RE 2 writes `Key` (`Mess_disp`, `Branch_disp`).
    pub(crate) took_press: bool,
    previous: MessageInput,
    actions: Vec<MessageAction>,
    /// Whether the request was raised with a voice line playing (the
    /// scripts' `voice_play` then `message` pair); see
    /// [`MessageWindow::is_subtitle`].
    voiced: bool,
    /// Whether the window keeps `Mess_disp`'s timing (`0x4C8DCE`) rather
    /// than RE1's: a space costs no tick, a page break has no settle passes,
    /// the speed-up is always on, and a yes/no takes no answer for its first
    /// eight ticks (16 shifted).
    re2_timing: bool,
    /// Whether `Mess_disp` shifts every delay left by one, as it does while
    /// `0x98F07A` is clear: on the status screen and in the get-item window,
    /// which run at 60 Hz. In play the byte is 2 and the counts are the
    /// stream's own.
    re2_shift: bool,
    /// Whether the yes/no's answer always plays its cue: the system and
    /// status messages (flag `0x2000` of the request). A room's question
    /// cues only by its own argument (`& 0x60`).
    re2_cues: bool,
    /// The yes/no's lockout (`+0x3BAA`): an answer counts only once it has
    /// run out.
    answer_lock: u8,
    /// The window's text still draws on the tick a yes/no is answered, as
    /// `Mess_disp` builds it after the answer, without the choice row.
    linger: bool,
    /// How many pages the window has turned since the request.
    page: usize,
}

impl Default for MessageWindow {
    fn default() -> Self {
        Self {
            id: None,
            id_high: 0,
            pause: 0,
            active: false,
            examined: [0; 4],
            re2_names: false,
            phase: MessagePhase::Idle,
            bytes: Vec::new(),
            source_ready: false,
            ptr: Cursor::Message(0),
            render_start: 0,
            saved: 0,
            name: Vec::new(),
            clut_base: 0,
            clut_copy: 0,
            line_counter: 0,
            char_delay: 1,
            char_timer: 0,
            prompt_shown: false,
            speed_up: false,
            menu: false,
            selected_item: 0,
            menu_choice: 0,
            typed: false,
            origin: None,
            in_play: false,
            choice_cue: None,
            took_press: false,
            previous: MessageInput::default(),
            actions: Vec::new(),
            voiced: false,
            re2_timing: false,
            re2_shift: false,
            re2_cues: false,
            answer_lock: 0,
            linger: false,
            page: 0,
        }
    }
}

impl MessageWindow {
    /// The menu-choice byte the scripts read with `cmpb 5`: bit `0x80` while a
    /// message is up, bit `0` the yes/no answer.
    pub fn menu_choice_id(&self) -> u8 {
        self.menu_choice
    }

    /// The whole of RE2's `fg_message` (`0x98504C`), the trace's `msg`: the
    /// menu-choice byte and the typed bit `0x40`.
    pub fn message_state(&self) -> u8 {
        self.menu_choice | if self.typed { 0x40 } else { 0 }
    }

    /// Place the requested message at `origin` (its first line's x and y),
    /// with a question's choices and the page wait's arrow at their places in
    /// play, for a request
    /// whose position isn't the font's (RE2's in-play messages, `Mess_set`'s
    /// attrs `0x100` and `0x300`).
    pub fn place(&mut self, origin: (i32, i32)) {
        self.origin = Some(origin);
        self.in_play = true;
    }

    /// Where [`MessageWindow::place`] put the message, or `None` for the
    /// font's place.
    pub fn origin(&self) -> Option<(i32, i32)> {
        self.origin
    }

    /// Set RE2's typed bit (`fg_message & 0x40`), for a reset that keeps it.
    pub fn set_typed(&mut self, typed: bool) {
        self.typed = typed;
    }

    /// Overwrite the menu-choice byte, e.g. when a script writes state byte 5.
    pub fn set_menu_choice_id(&mut self, value: u8) {
        self.menu_choice = value;
    }

    /// Whether the message source bytes have been resolved yet.
    pub fn has_source(&self) -> bool {
        self.source_ready
    }

    /// The resolved message bytes, for tests and the real-asset check.
    pub fn source(&self) -> &[u8] {
        &self.bytes
    }

    /// The current phase.
    pub fn phase(&self) -> MessagePhase {
        self.phase
    }

    /// Treat every key as already held, so one still down from a screen that
    /// owned the input (the native in-game menu) must be released before it
    /// pages, dismisses or answers the window.
    pub fn hold_input(&mut self) {
        self.previous = MessageInput {
            action: true,
            left: true,
            right: true,
            cancel: true,
        };
    }

    /// Whether the window still takes the action key: a reveal (the press
    /// speeds it up), a page break, finished text held for a press or a
    /// yes/no prompt. A timed page pause or a line timing itself out (a voiced
    /// line's subtitle) ignores the press.
    pub fn takes_input(&self) -> bool {
        self.active && !matches!(self.phase, MessagePhase::Delay | MessagePhase::AutoDismiss)
    }

    /// Whether the window was requested by the pause menu: its text draws on
    /// the menu line and its reveal runs at half speed.
    pub fn uses_menu_position(&self) -> bool {
        self.menu
    }

    /// Request a message: the original's `set_message_display` head.
    ///
    /// Refuses while a message is up (bit `0x80` of the menu-choice byte set),
    /// stores the id and pause word and marks the menu byte. The encoded bytes
    /// arrive with [`MessageWindow::feed_source`] once the caller has looked
    /// the message up in the [`Text`]/[`crate::state::RoomState`] tables.
    pub fn request(&mut self, id: u8, pause: u16, menu: bool) -> bool {
        if self.menu_choice & 0x80 != 0 {
            return false;
        }
        self.menu_choice = 0x80;
        self.typed = false;
        self.origin = None;
        self.in_play = false;
        self.id = Some(id);
        self.id_high = 0;
        self.pause = pause;
        self.active = true;
        self.menu = menu;
        // RE2's requests all set the speed-up (`+0x3B8E`).
        self.speed_up = id & 0x80 != 0 || self.re2_timing;
        self.linger = false;
        self.source_ready = false;
        self.phase = MessagePhase::Init;
        self.bytes.clear();
        self.name.clear();
        self.ptr = Cursor::Message(0);
        self.render_start = 0;
        self.saved = 0;
        self.clut_base = 0;
        self.clut_copy = 0;
        self.line_counter = 0;
        self.char_delay = 0;
        self.char_timer = 0;
        self.actions.clear();
        self.voiced = false;
        self.page = 0;
        true
    }

    /// Mark the request as raised alongside a voice line.
    pub fn set_voiced(&mut self, voiced: bool) {
        self.voiced = voiced;
    }

    /// Keep `Mess_disp`'s timing from now on, for a message whose yes/no
    /// A new window that keeps what isn't a message's: the examined flags
    /// and the game's rule for names.
    pub fn cleared(&self) -> Self {
        Self {
            examined: self.examined,
            re2_names: self.re2_names,
            ..Self::default()
        }
    }

    /// The name a message's item tag draws: RE 2's own rule in its game,
    /// else [`item_name_bytes`]'s.
    fn item_name(&self, text: &Text, item: u8) -> Vec<u8> {
        if self.re2_names {
            re2_item_name(text, item, &self.examined)
                .unwrap_or(&[])
                .to_vec()
        } else {
            item_name_bytes(text, item, &self.examined)
        }
    }

    /// always cues (`cues`, a system or status message) or only by its own
    /// argument (a room's), with its delays shifted (`shift`, a message of
    /// the status screen or the get-item window) or not (one shown in play).
    pub fn set_re2_timing(&mut self, cues: bool, shift: bool) {
        self.re2_timing = true;
        self.re2_shift = shift;
        self.re2_cues = cues;
    }

    /// [`Self::set_re2_timing`]'s choice: whether the window keeps RE2's
    /// timing, whether a yes/no always cues, and whether the delays shift.
    pub fn re2_timing_flags(&self) -> (bool, bool, bool) {
        (self.re2_timing, self.re2_cues, self.re2_shift)
    }

    /// Whether the delays are doubled: the pause menu's in RE1, and an RE2
    /// message's while `0x98F07A` is clear (`Mess_disp`'s shift).
    fn shifted(&self) -> bool {
        self.menu || (self.re2_timing && self.re2_shift)
    }

    /// The RE2 yes/no's argument (the byte after `0xFB`), which the
    /// converter keeps as the `{branch}` tag's third byte.
    fn re2_choice_argument(&self) -> u8 {
        match self.ptr {
            Cursor::Message(position) => self.bytes.get(position + 3).copied().unwrap_or(0),
            Cursor::Name(_) => 0,
        }
    }

    /// Whether the window is showing a voiced line's subtitle: a message
    /// requested while a voice line plays that times itself out (`0x01
    /// <frames>`) and never asks a yes/no question. The engine can draw these
    /// with the native-resolution GUI instead of the window, or hide them.
    pub fn is_subtitle(&self) -> bool {
        self.active && self.source_ready && self.voiced && timed_line(&self.bytes)
    }

    /// The index of the page on screen: 0 until the first page break turns.
    pub fn page(&self) -> usize {
        self.page
    }

    /// The text the window shows on its current page, decoded in the
    /// session's script: one string per line, each trimmed, with runs of
    /// spaces collapsed and blank lines dropped. Item names are substituted;
    /// tints and timing tags are not text. An English voiced line, whose
    /// stream carries only its timing, reads as no lines.
    pub fn page_lines(&self, text: &Text) -> Vec<String> {
        if !self.active || !self.source_ready {
            return Vec::new();
        }
        let mut glyphs = Vec::new();
        let mut cursor = Cursor::Message(self.render_start);
        let mut saved = 0usize;
        while cursor != self.ptr {
            let Some(byte) = self.peek(cursor) else {
                break;
            };
            match byte {
                0x00 | 0x02 => {
                    glyphs.push(byte);
                    cursor = next(cursor);
                }
                0x03..=0x05 => cursor = skip(cursor),
                0x06 => {
                    let argument = self.peek(next(cursor)).unwrap_or(0);
                    let item = if argument == 0 {
                        self.selected_item
                    } else {
                        argument
                    };
                    saved = cursor.index();
                    cursor = skip(cursor);
                    if !self.item_name(text, item).is_empty() {
                        cursor = Cursor::Name(0);
                    }
                }
                0x07 => {
                    cursor = match cursor {
                        Cursor::Name(_) => Cursor::Message(saved + 2),
                        Cursor::Message(_) => next(cursor),
                    };
                }
                0xF8..=0xFA => {
                    glyphs.push(byte);
                    glyphs.push(self.peek(next(cursor)).unwrap_or(0));
                    cursor = skip(cursor);
                }
                0x01 | 0x08 | 0xFB | 0xFF => cursor = next(cursor),
                _ => {
                    glyphs.push(byte);
                    cursor = next(cursor);
                }
            }
        }
        text.decode(&glyphs)
            .lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|line| !line.is_empty())
            .collect()
    }

    /// Arm a message and its encoded bytes directly. Refuses exactly like
    /// [`MessageWindow::request`].
    pub fn start(&mut self, id: u8, pause: u16, bytes: &[u8], menu: bool) -> bool {
        if !self.request(id, pause, menu) {
            return false;
        }
        self.feed_source(bytes);
        true
    }

    /// The requested message's id word ([`crate::text::message_index`]).
    pub fn id_word(&self) -> Option<u16> {
        self.id.map(|id| u16::from_le_bytes([id, self.id_high]))
    }

    /// Turn the reveal's speed-up on whatever the id says: the item
    /// descriptions force `g_MessageSpeedUpFlag = 0x80`.
    pub fn force_speed_up(&mut self) {
        self.speed_up = true;
    }

    /// Resolve the pending request's bytes. A message id with no stream reads
    /// as an empty message and dismisses.
    pub fn feed_source(&mut self, bytes: &[u8]) {
        self.bytes.clear();
        self.bytes.extend_from_slice(bytes);
        self.source_ready = !bytes.is_empty();
        if !self.source_ready {
            self.dismiss();
        }
    }

    /// The cue the yes/no asked for on the last [`Self::update`], if any.
    pub fn choice_cue(&self) -> Option<ChoiceCue> {
        self.choice_cue
    }

    /// Advance the window one fixed tick.
    pub fn update(&mut self, input: MessageInput, text: &Text, selected_item: u8) {
        self.choice_cue = None;
        self.took_press = false;
        self.linger = false;
        // The engine's door-animation adapter writes `id`/`pause`/`active`
        // directly; turn that into a real request on the next tick.
        if self.active
            && !self.source_ready
            && self.phase == MessagePhase::Idle
            && self.menu_choice & 0x80 == 0
            && let Some(id) = self.id
        {
            let (pause, menu, id_high) = (self.pause, self.menu, self.id_high);
            self.request(id, pause, menu);
            self.id_high = id_high;
        }
        if !self.active || !self.source_ready {
            self.previous = input;
            return;
        }

        self.selected_item = selected_item;
        let pressed_action = input.action && !self.previous.action;
        let pressed_left = input.left && !self.previous.left;
        let pressed_right = input.right && !self.previous.right;
        let pressed_dismiss = pressed_action || (input.cancel && !self.previous.cancel);
        let shifted = self.shifted();
        // RE2's page break turns on the confirm key only (`0x1000`).
        let pressed_page = if self.re2_timing {
            pressed_action
        } else {
            pressed_dismiss
        };

        match self.phase {
            MessagePhase::Idle => {}
            MessagePhase::Init => {
                self.char_delay = if shifted { 2 } else { 1 };
                self.char_timer = self.char_delay;
                self.phase = MessagePhase::Reveal;
                self.update_reveal(input, text, shifted);
            }
            MessagePhase::Reveal => self.update_reveal(input, text, shifted),
            MessagePhase::PageWait => {
                if pressed_page {
                    self.took_press = true;
                    self.page += 1;
                    self.render_start = match self.ptr {
                        Cursor::Message(index) => index,
                        Cursor::Name(_) => self.render_start,
                    };
                    self.clut_base = self.clut_copy;
                    self.phase = MessagePhase::Reveal;
                    self.char_timer = if shifted { 2 } else { 1 };
                } else {
                    self.char_timer = self.char_timer.wrapping_sub(1);
                    self.prompt_shown = true;
                }
            }
            MessagePhase::Delay => {
                self.char_timer = self.char_timer.wrapping_sub(1);
                if self.char_timer == 0 {
                    self.phase = MessagePhase::Reveal;
                    self.page += 1;
                    self.render_start = match self.ptr {
                        Cursor::Message(index) => index,
                        Cursor::Name(_) => self.render_start,
                    };
                    self.clut_base = self.clut_copy;
                    self.char_timer = self.char_delay << u8::from(shifted);
                }
            }
            MessagePhase::YesNo if self.re2_timing => {
                self.update_re2_yes_no(pressed_action, pressed_left, pressed_right)
            }
            MessagePhase::YesNo => {
                self.prompt_shown = true;
                if pressed_action {
                    self.choice_cue = Some(if self.menu_choice & 1 == 0 {
                        ChoiceCue::Yes
                    } else {
                        ChoiceCue::No
                    });
                    self.menu_choice &= 0x7F;
                    self.active = false;
                    self.phase = MessagePhase::Idle;
                    self.run_post_action();
                } else {
                    if pressed_left || pressed_right {
                        self.menu_choice ^= 1;
                        self.char_timer = 0;
                        self.choice_cue = Some(ChoiceCue::Move);
                    }
                    self.char_timer = self.char_timer.wrapping_sub(1);
                }
            }
            MessagePhase::WaitInput => {
                if pressed_dismiss {
                    self.took_press = true;
                    self.menu_choice &= 0x7F;
                    self.active = false;
                    self.phase = MessagePhase::Idle;
                }
            }
            MessagePhase::AutoDismiss => {
                self.char_timer = self.char_timer.wrapping_sub(1);
                if self.char_timer == 0 {
                    self.menu_choice &= 0x7F;
                    self.active = false;
                    self.phase = MessagePhase::Idle;
                }
            }
        }
        self.previous = input;
    }

    /// The state-1 reveal step: decrement the character timer with the
    /// speed-up rule, then process stream bytes until one consumes the tick.
    fn update_reveal(&mut self, input: MessageInput, text: &Text, shifted: bool) {
        if self.re2_timing {
            // `Mess_disp`'s state 1: the held confirm or cancel key takes
            // three more off the timer, and once it runs out types four
            // glyphs a tick at a delay of one, two at two or three.
            self.char_timer = self.char_timer.wrapping_sub(1);
            let mut count = 1;
            if self.speed_up && (input.action || input.cancel) {
                self.char_timer = self.char_timer.wrapping_sub(3);
                if self.char_timer as i8 <= 0 {
                    count = match self.char_delay {
                        0 | 1 => 4,
                        2 | 3 => 2,
                        _ => 1,
                    };
                }
            }
            if self.char_timer as i8 > 0 {
                return;
            }
            self.reveal_bytes(text, shifted, count);
            return;
        }
        let previous = self.char_timer;
        self.char_timer = self.char_timer.wrapping_sub(1);
        if self.speed_up && self.char_timer != 0 {
            if input.action {
                self.char_timer = previous.wrapping_sub(2);
            }
            if self.char_timer != 0 {
                return;
            }
        } else if !self.speed_up && self.char_timer != 0 {
            return;
        }
        self.reveal_bytes(text, shifted, 1);
    }

    /// Process stream bytes until `count` glyphs have typed or a byte ends
    /// the tick.
    fn reveal_bytes(&mut self, text: &Text, shifted: bool, mut count: u8) {
        loop {
            let Some(byte) = self.peek(self.ptr) else {
                self.dismiss();
                return;
            };
            match byte {
                0x00 => {
                    self.ptr = next(self.ptr);
                    if self.re2_timing {
                        continue;
                    }
                    self.char_timer = self.char_delay;
                    return;
                }
                0x01 => {
                    self.ptr = next(self.ptr);
                    let action = self.peek(self.ptr).unwrap_or(0);
                    if action == 0 {
                        self.phase = MessagePhase::WaitInput;
                    } else {
                        self.phase = MessagePhase::AutoDismiss;
                        self.char_timer = if shifted {
                            action.wrapping_mul(2)
                        } else {
                            action
                        };
                    }
                    return;
                }
                0x02 => {
                    self.ptr = next(self.ptr);
                    continue;
                }
                0x03 => {
                    let line = self.line_counter;
                    self.line_counter = line.wrapping_add(1);
                    if line < 5 && !self.re2_timing {
                        self.char_timer = self.char_timer.wrapping_add(1);
                        return;
                    }
                    self.line_counter = 0;
                    self.ptr = next(self.ptr);
                    let operand = self.peek(self.ptr).unwrap_or(0);
                    self.ptr = next(self.ptr);
                    if operand == 0 {
                        self.phase = MessagePhase::PageWait;
                        self.prompt_shown = false;
                    } else {
                        self.phase = MessagePhase::Delay;
                        self.char_timer = if shifted {
                            operand.wrapping_mul(2)
                        } else {
                            operand
                        };
                    }
                    return;
                }
                0x04 => {
                    self.ptr = next(self.ptr);
                    let operand = self.peek(self.ptr).unwrap_or(0);
                    if operand == 0 {
                        self.ptr = next(self.ptr);
                        loop {
                            match self.peek(self.ptr) {
                                Some(0x04) => {
                                    self.ptr = next(self.ptr);
                                    break;
                                }
                                Some(0x05 | 0x06 | 0xF8..=0xFA) => self.ptr = skip(self.ptr),
                                Some(_) => self.ptr = next(self.ptr),
                                None => break,
                            }
                        }
                        let delay = self.peek(self.ptr).unwrap_or(0);
                        self.char_delay = self.tag_delay(delay, shifted);
                        self.ptr = next(self.ptr);
                    } else {
                        self.char_delay = self.tag_delay(operand, shifted);
                        self.ptr = next(self.ptr);
                    }
                    continue;
                }
                0x05 => {
                    self.ptr = next(self.ptr);
                    self.clut_copy = self.peek(self.ptr).unwrap_or(0);
                    self.ptr = next(self.ptr);
                    continue;
                }
                0x06 => {
                    let saved = self.ptr.index();
                    self.ptr = next(self.ptr);
                    let argument = self.peek(self.ptr).unwrap_or(0);
                    self.ptr = next(self.ptr);
                    let item = if argument == 0 {
                        self.selected_item
                    } else {
                        argument
                    };
                    self.saved = saved;
                    self.name = self.item_name(text, item);
                    if !self.name.is_empty() {
                        self.ptr = Cursor::Name(0);
                    }
                    continue;
                }
                0x07 => {
                    self.ptr = match self.ptr {
                        Cursor::Name(_) => Cursor::Message(self.saved + 2),
                        Cursor::Message(_) => next(self.ptr),
                    };
                    continue;
                }
                0x08 => {
                    self.phase = MessagePhase::YesNo;
                    self.prompt_shown = false;
                    self.answer_lock = if self.re2_timing {
                        8 << u8::from(self.re2_shift)
                    } else {
                        0
                    };
                    return;
                }
                0xF8..=0xFA => self.ptr = skip(self.ptr),
                0xFB => {
                    self.ptr = next(self.ptr);
                    continue;
                }
                _ => self.ptr = next(self.ptr),
            }
            // A glyph (or RE1's half-cell advance) typed.
            self.typed = true;
            count = count.saturating_sub(1);
            if count == 0 {
                self.char_timer = self.char_delay;
                return;
            }
        }
    }

    /// A delay tag's character delay. RE2's is at least one before the
    /// shift (`0x4C90A7`; the converter has halved it already).
    fn tag_delay(&self, delay: u8, shifted: bool) -> u8 {
        let delay = if self.re2_timing { delay.max(1) } else { delay };
        if shifted {
            delay.wrapping_mul(2)
        } else {
            delay
        }
    }

    /// `Mess_disp`'s state 4 (`Branch_disp`, `0x4C9593`): the answer
    /// counts once the lockout has run out, and the choice moves on the
    /// direction keys meanwhile, right to the next and left to the one
    /// before, round the form's count. The answer is the choice's index in
    /// the low four bits of the menu-choice byte. The first choice plays the
    /// decide cue unless the argument's `0x20` silences it, the second the
    /// cancel cue and any later one the decide cue, all only for a message
    /// that always cues or whose argument has `0x60`; a move always plays
    /// the cursor cue.
    fn update_re2_yes_no(&mut self, pressed_action: bool, left: bool, right: bool) {
        self.prompt_shown = true;
        self.answer_lock = self.answer_lock.saturating_sub(1);
        let argument = self.re2_choice_argument();
        let count = re2_choice_form(argument).1.count;
        let mut choice = self.menu_choice & 0xF;
        if pressed_action && self.answer_lock == 0 {
            self.took_press = true;
            if self.re2_cues || argument & 0x60 != 0 {
                self.choice_cue = match choice {
                    0 if argument & 0x20 != 0 => None,
                    1 => Some(ChoiceCue::No),
                    _ => Some(ChoiceCue::Yes),
                };
            }
            self.menu_choice &= 0x7F;
            self.active = false;
            self.linger = true;
            self.phase = MessagePhase::Idle;
            self.run_post_action();
            return;
        }
        if !pressed_action {
            if right {
                choice = if choice + 1 >= count { 0 } else { choice + 1 };
                self.char_timer = 0;
                self.choice_cue = Some(ChoiceCue::Move);
            }
            if left {
                choice = if choice == 0 { count - 1 } else { choice - 1 };
                self.char_timer = 0;
                self.choice_cue = Some(ChoiceCue::Move);
            }
        }
        self.menu_choice = (self.menu_choice & 0xF0) | choice;
        self.char_timer = self.char_timer.wrapping_sub(1);
    }

    /// Read the post-action stream after a confirmed yes/no prompt.
    ///
    /// The layout is `[no-branch offset][tag][arg]`: the offset skips to the
    /// No branch's own tag, the Yes branch reads the tag immediately after the
    /// offset. Tag `9` chains into the argument id, tag `10` dispatches the
    /// item action the argument names.
    fn run_post_action(&mut self) {
        let Cursor::Message(position) = self.ptr else {
            return;
        };
        let start = position + 1;
        let no_offset = usize::from(self.bytes.get(start).copied().unwrap_or(0));
        let branch = if self.menu_choice & 1 != 0 {
            no_offset
        } else {
            0
        };
        let tag = self.bytes.get(start + branch + 1).copied().unwrap_or(0);
        let argument = self.bytes.get(start + branch + 2).copied().unwrap_or(0);
        match tag {
            9 => self.actions.push(MessageAction::Chain(argument)),
            10 => match argument {
                0 => self.actions.push(MessageAction::TakeItem),
                1 => self.actions.push(MessageAction::UseSelectedItem),
                2 => self.actions.push(MessageAction::DiscardSelectedItem),
                _ => {}
            },
            _ => {}
        }
    }

    /// Take the side effects queued since the last call.
    pub fn take_actions(&mut self) -> Vec<MessageAction> {
        std::mem::take(&mut self.actions)
    }

    /// Clear the message and leave the menu-choice byte's low bit alone.
    fn dismiss(&mut self) {
        self.menu_choice &= 0x7F;
        self.active = false;
        self.phase = MessagePhase::Idle;
    }

    fn peek(&self, cursor: Cursor) -> Option<u8> {
        match cursor {
            Cursor::Message(index) => self.bytes.get(index).copied(),
            Cursor::Name(index) => self.name.get(index).copied(),
        }
    }

    /// Render the window into `framebuffer`.
    ///
    /// The text starts at the font's left margin on the room line and follows
    /// `0x02` newlines down; the page and yes/no cursors blink on the timer's
    /// own bits. The walk mirrors the original's render pass, so `0x04` blocks
    /// paint their contents and item names paint in the colour `0x05` selected
    /// (the item-name sequence is always bracketed with the green operand).
    ///
    /// The engine calls this after the gameplay scene and before fades. The
    /// line keeps its distance from the bottom when `framebuffer` is a
    /// wider aspect's shorter band.
    pub fn draw(&self, framebuffer: &mut Framebuffer, font: &Font, text: &Text) {
        if !(self.active || self.linger) || !self.source_ready {
            return;
        }
        let metrics = font.metrics;
        let glyph_w = metrics.glyph_w;
        let tight = text.uses_tight_metrics();
        let row = if self.menu {
            metrics.menu_y
        } else {
            metrics.text_y
        };
        let (left, row) = self.origin.unwrap_or((metrics.left_margin, row));
        let base_y = row + framebuffer.height as i32 - crate::render::HEIGHT as i32;
        let mut x = left;
        let mut y = base_y;
        let mut tint = Tint::from_clut_row(i32::from(self.clut_base));
        let mut cursor = Cursor::Message(self.render_start);
        let mut saved = 0usize;
        let mut name: Vec<u8> = Vec::new();

        while cursor != self.ptr {
            let Some(byte) = self.peek(cursor) else {
                break;
            };
            match byte {
                0x00 => {
                    x += font.advance(tight, &[0x00]);
                    cursor = next(cursor);
                }
                0x01 => cursor = next(cursor),
                0x02 => {
                    x = left;
                    y += 16;
                    cursor = next(cursor);
                }
                0x03 | 0x04 => cursor = skip(cursor),
                0x05 => {
                    tint = Tint::from_clut_row(i32::from(self.peek(next(cursor)).unwrap_or(0)));
                    cursor = skip(cursor);
                }
                0x06 => {
                    let tag = cursor.index();
                    let argument = self.peek(next(cursor)).unwrap_or(0);
                    let item = if argument == 0 {
                        self.selected_item
                    } else {
                        argument
                    };
                    name = self.item_name(text, item);
                    saved = tag;
                    cursor = skip(cursor);
                    if !name.is_empty() {
                        cursor = Cursor::Name(0);
                    }
                }
                0x07 => {
                    cursor = match cursor {
                        Cursor::Name(_) => Cursor::Message(saved + 2),
                        Cursor::Message(_) => next(cursor),
                    };
                }
                0xF8..=0xFA => {
                    x += self.draw_step(framebuffer, font, x, y, tint, &name, cursor, 2, tight);
                    cursor = skip(cursor);
                }
                0xFB => cursor = next(cursor),
                0xFF => {
                    x += font.advance(tight, &[0xFF]);
                    cursor = next(cursor);
                }
                _ => {
                    x += self.draw_step(framebuffer, font, x, y, tint, &name, cursor, 1, tight);
                    cursor = next(cursor);
                }
            }
        }

        let blink = BLINK_BITS << u8::from(self.shifted());
        match self.phase {
            MessagePhase::PageWait => {
                if self.prompt_shown && self.char_timer & blink != 0 {
                    // RE 2's (`Mess_disp`, `0x4C927E`) is by the message's
                    // attr, which has `0x400` on the status and get-item
                    // screens, and 2 left of it: the arrow's bearing in
                    // `width_tbl`, which the font leaves out. The original
                    // skips the bearing here, but Classic REbirth's patch at
                    // `0x4CAA54` has it always apply.
                    let (arrow_x, arrow_y) = match (self.re2_timing, self.in_play) {
                        (false, _) => (0x99, 0x1E),
                        (true, true) => (0x99 - 2, 0x1C),
                        (true, false) => (0x6B - 2, 0x2A),
                    };
                    font.draw_text(
                        framebuffer,
                        arrow_x,
                        base_y + arrow_y,
                        Tint::White,
                        2,
                        &[0x0B],
                        false,
                    );
                }
            }
            MessagePhase::YesNo
                if self.prompt_shown && (self.in_play || metrics.choice.is_some()) =>
            {
                self.draw_re2_choices(framebuffer, font, text, (base_y, y), tight);
            }
            MessagePhase::YesNo if self.prompt_shown => {
                let cursor_x = if glyph_w > 8 { 0xA0 } else { 0xD0 };
                // The label starts one cursor cell right of the first cursor,
                // and the second cursor sits one glyph left of `No`; both
                // follow the tight advances so the cursors stay under their
                // labels.
                let label_x = cursor_x + glyph_w;
                let no_x = label_x + font.advance(tight, &YES_NO[..4]);
                if self.char_timer & blink != 0 {
                    let x = if self.menu_choice & 1 == 0 {
                        cursor_x
                    } else {
                        no_x
                    };
                    font.draw_text(framebuffer, x, base_y + 16, Tint::White, 2, &[0x02], false);
                }
                font.draw_text(
                    framebuffer,
                    label_x,
                    base_y + 16,
                    Tint::White,
                    2,
                    YES_NO,
                    tight,
                );
            }
            _ => {}
        }
    }

    /// RE2's choices (`Branch_disp`, `0x4C9593`), each its form's string at
    /// its x and the blinking cursor before the one chosen. A message placed
    /// in play draws them where its form says, on the line under its first
    /// (`Pos_y + 0x10`) whatever line its text ended on; a question whose
    /// argument has `0x80` draws them on the line its text ended on, from
    /// where the text ended, which the font's [`crate::font::ChoiceLayout`] gives (the
    /// status screen's and the get-item window's). `lines` is the first
    /// line's y and the last's.
    fn draw_re2_choices(
        &self,
        framebuffer: &mut Framebuffer,
        font: &Font,
        text: &Text,
        (first_y, last_y): (i32, i32),
        tight: bool,
    ) {
        // RE 1's questions, drawn here by a font with a choice layout, are
        // its yes/no whatever their tag's third byte.
        let argument = if self.re2_timing {
            self.re2_choice_argument()
        } else {
            0
        };
        let (form_index, form) = re2_choice_form(argument);
        let (x, step, y, cursor_dx) = match font.metrics.choice {
            Some(layout) if argument & 0x80 != 0 || !self.in_play => (
                layout.yes_x,
                layout.no_x - layout.yes_x,
                last_y,
                layout.cursor_dx,
            ),
            _ => (form.x, form.step, first_y + 16, RE2_CURSOR_DX),
        };
        let blink = BLINK_BITS << u8::from(self.shifted());
        if self.char_timer & blink != 0 {
            let chosen = i32::from(self.menu_choice & 0xF);
            let cursor_x = x + step * chosen + cursor_dx;
            font.draw_text(framebuffer, cursor_x, y, Tint::White, 2, &[0x02], false);
        }
        for index in 0..usize::from(form.count) {
            // A pack without the choices' strings (its executable's table
            // didn't read) has the first form spelt by the window and every
            // other choice numbered, so each one it can take shows.
            let number = [CHOICE_NUMBER_ONE + index as u8];
            let label = match (text.ui(&re2_choice_key(form_index, index)), form_index) {
                ([], 0) if index == 0 => &YES_NO[..3],
                ([], 0) => &YES_NO[5..],
                ([], _) => &number[..],
                (label, _) => label,
            };
            let label_x = x + step * index as i32;
            font.draw_text(framebuffer, label_x, y, Tint::White, 2, label, tight);
        }
    }

    /// Draw one decoded step at `(x, y)`, reading the bytes from the active
    /// cursor source.
    #[allow(clippy::too_many_arguments)]
    fn draw_step(
        &self,
        framebuffer: &mut Framebuffer,
        font: &Font,
        x: i32,
        y: i32,
        tint: Tint,
        name: &[u8],
        cursor: Cursor,
        len: usize,
        tight: bool,
    ) -> i32 {
        let index = cursor.index();
        let slice = match cursor {
            Cursor::Message(_) => self.bytes.get(index..index + len),
            Cursor::Name(_) => name.get(index..index + len),
        }
        .unwrap_or(&[]);
        font.draw_text(framebuffer, x, y, tint, 2, slice, tight);
        font.advance(tight, slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{PALETTE_ROW_LEN, Texture8};
    use crate::pack::{Pack, PackWriter};

    /// A 768x256 sheet with a white cell at every `(u, v)`.
    fn sheet(cells: &[(i32, i32)]) -> Texture8 {
        let width = 768u32;
        let height = 256u32;
        let mut indices = vec![0u8; (width * height) as usize];
        for &(u, v) in cells {
            for row in v..v + crate::font::GLYPH_HEIGHT {
                for column in u..u + 14 {
                    indices[(row as u32 * width + column as u32) as usize] = 1;
                }
            }
        }
        let mut palettes = vec![[0u8; 4]; PALETTE_ROW_LEN];
        palettes[1] = [255, 255, 255, 255];
        Texture8 {
            width,
            height,
            indices,
            palettes,
            stp: Vec::new(),
        }
    }

    /// The plain-grid cell the font decoder gives byte `byte`.
    fn cell(byte: u8) -> (i32, i32) {
        let byte = i32::from(byte);
        ((byte % 18) * 14, 28 + (byte / 18) * 14)
    }

    /// A font whose sheet carries a white cell for every byte in `bytes`.
    fn font_for(bytes: &[u8]) -> Font {
        let cells: Vec<(i32, i32)> = bytes.iter().map(|&byte| cell(byte)).collect();
        Font::new(sheet(&cells), crate::font::FontDef::japanese())
    }

    /// A language file with the given `ITEM_<id>_NAME` entries (`names[i]` is
    /// item `i + 1`) and `(item id, stream)` unchecked-name entries.
    fn text_tables(names: &[&[u8]], unchecked: &[(u8, &[u8])]) -> Text {
        let mut source = String::from("MESSAGE_00 = \"0\"\n");
        for (index, name) in names.iter().enumerate() {
            if !name.is_empty() {
                source.push_str(&format!(
                    "ITEM_{:02X}_NAME = \"{}\"\n",
                    index + 1,
                    language_value(name)
                ));
            }
        }
        for (item, name) in unchecked {
            source.push_str(&format!(
                "ITEM_{item:02X}_NAME_UNCHECKED = \"{}\"\n",
                language_value(name)
            ));
        }
        let mut writer = PackWriter::new();
        writer
            .add("language/en-US.txt", source.into_bytes())
            .unwrap();
        Text::load(&Pack::from_bytes(writer.to_bytes().unwrap()).unwrap(), None)
    }

    /// RE 2's items with two names (`name_ptr_set`, `0x4C9909`): the
    /// unchecked name until CHECK sets the class's flag (`0x98EBE4`), then
    /// the item's own, in the menus and in a message's item tag alike. An
    /// item with one name, or no unchecked name in the pack, keeps its own.
    #[test]
    fn re2s_checked_name_follows_its_classs_flag() {
        let load = |lines: &[u8]| {
            let mut writer = PackWriter::new();
            writer.add("language/en-US.txt", lines.to_vec()).unwrap();
            Text::load(&Pack::from_bytes(writer.to_bytes().unwrap()).unwrap(), None)
        };
        let text = load(
            b"MESSAGE_00 = \"0\"\nITEM_59_NAME = \"S\"\nITEM_59_NAME_UNCHECKED = \"P\"\nITEM_5A_NAME = \"D\"\nITEM_26_NAME = \"G\"\nITEM_26_NAME_UNCHECKED = \"H\"\nITEM_5D_NAME = \"W\"\nITEM_5D_NAME_UNCHECKED = \"C\"\nITEM_7A_NAME = \"A\"\nITEM_7B_NAME = \"B\"\nITEM_7C_NAME = \"E\"\nITEM_80_NAME = \"R\"\n",
        );
        let (plain, checked) = (text.item_name_unchecked(0x59), text.item_name(0x59));
        assert!(plain.is_some() && checked.is_some() && plain != checked);
        assert_eq!(re2_name_class(0x59), 1);
        let spade = (0x8000_0000u32 >> 1).to_le_bytes();
        assert_eq!(re2_item_name(&text, 0x59, &[0; 4]), plain);
        assert_eq!(re2_item_name(&text, 0x59, &spade), checked);
        // The Diamond Key's class is its own, and this pack names it once.
        let diamond = (0x8000_0000u32 >> 2).to_le_bytes();
        assert_eq!(re2_item_name(&text, 0x5A, &spade), text.item_name(0x5A));
        assert_eq!(re2_item_name(&text, 0x5A, &diamond), text.item_name(0x5A));
        // An item of no class has its own name whatever the pack holds.
        assert_eq!(re2_name_class(0x26), 0);
        assert_eq!(re2_item_name(&text, 0x26, &[0; 4]), text.item_name(0x26));

        // A message's tag: RE 2's rule in RE 2's messages.
        let name = |re2: bool, examined: [u8; 4]| {
            let mut window = MessageWindow {
                examined,
                ..MessageWindow::default()
            };
            window.re2_names = re2;
            // The tag through a message's own update, as `Mess_set` reads it.
            assert!(window.start(1, 0, &[0x06, 0x59, 0x07, 0x01, 0x00], false));
            window.update(held(false), &text, 99);
            window.name.clone()
        };
        assert_eq!(Some(name(true, [0; 4]).as_slice()), plain);
        assert_eq!(Some(name(true, spade).as_slice()), checked);
        // RE 1's rule has no such class: the item's own name.
        assert_eq!(Some(name(false, [0; 4]).as_slice()), checked);

        // The FILE list's three names that read the Down Key's class: on
        // the screen, not in a message.
        let down = (0x8000_0000u32 >> 8).to_le_bytes();
        let file_name = |file: u8| text.item_name(file.into());
        for file in [0x7A, 0x7C, 0x80] {
            assert_eq!(re2_screen_name(&text, file, &[0; 4]), file_name(file));
            assert_eq!(re2_screen_name(&text, file, &down), text.item_name(0x5D));
            assert_eq!(re2_screen_name(&text, file, &spade), file_name(file));
            assert_eq!(re2_item_name(&text, file, &down), file_name(file));
        }
        assert_eq!(re2_screen_name(&text, 0x7B, &down), file_name(0x7B));
        // An item's name is the same on both.
        for flags in [[0; 4], spade, down] {
            for item in [0x26, 0x59, 0x5D] {
                assert_eq!(
                    re2_screen_name(&text, item, &flags),
                    re2_item_name(&text, item, &flags)
                );
            }
        }
        // A pack without the key's second name lists the files as they are.
        let once = load(b"ITEM_5D_NAME = \"C\"\nITEM_7A_NAME = \"A\"\n");
        assert_eq!(re2_screen_name(&once, 0x7A, &down), once.item_name(0x7A));
        // Class 0's flag, which CHECK sets for any other item, names nothing.
        let zero = 0x8000_0000u32.to_le_bytes();
        assert_eq!(re2_item_name(&text, 0x26, &zero), text.item_name(0x26));
        assert_eq!(re2_item_name(&text, 0x59, &zero), plain);
    }

    /// A language-file value for an encoded stream: every byte as `\xNN`,
    /// without the stream's terminator (the encoder appends it again).
    fn language_value(bytes: &[u8]) -> String {
        let bytes = match bytes.last() {
            Some(0x01 | 0x07) => &bytes[..bytes.len() - 1],
            _ => bytes,
        };
        bytes.iter().map(|byte| format!("\\x{byte:02X}")).collect()
    }

    fn text() -> Text {
        text_tables(&[], &[])
    }

    fn pixel(framebuffer: &Framebuffer, x: i32, y: i32) -> [u8; 4] {
        let offset = (y as usize * 320 + x as usize) * 4;
        framebuffer.rgba[offset..offset + 4].try_into().unwrap()
    }

    fn fnv1a(bytes: &[u8]) -> u64 {
        let mut hash = 0xCBF2_9CE4_8422_2325u64;
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
        }
        hash
    }

    fn held(action: bool) -> MessageInput {
        MessageInput {
            action,
            ..MessageInput::default()
        }
    }

    fn tick(window: &mut MessageWindow, text: &Text, input: MessageInput) {
        window.update(input, text, window.selected_item);
    }

    /// Reveal until the window falls out of `Reveal`/`Init` (or a cap).
    fn reveal_all(window: &mut MessageWindow, text: &Text) {
        for _ in 0..10_000 {
            match window.phase() {
                MessagePhase::Init | MessagePhase::Reveal => tick(window, text, held(false)),
                _ => return,
            }
        }
        panic!("message never left the reveal");
    }

    #[test]
    fn request_refuses_while_active_and_stores_the_pause_word() {
        let text = text_tables(&[], &[]);
        let mut window = MessageWindow::default();
        assert!(window.start(0x2A, 79, &[0x0C, 0x01, 0x00], false));
        assert_eq!(window.id, Some(0x2A));
        assert_eq!(window.pause, 79);
        assert!(window.active);
        assert_eq!(window.menu_choice_id(), 0x80);

        assert!(!window.start(0x2B, 3, &[0x0D, 0x01, 0x00], false));
        assert_eq!(window.id, Some(0x2A), "the active message is untouched");
        assert_eq!(window.pause, 79);

        reveal_all(&mut window, &text);
        assert_eq!(window.phase(), MessagePhase::WaitInput);
        tick(&mut window, &text, held(false));
        tick(&mut window, &text, held(true));
        assert!(
            window.start(0x2B, 3, &[0x0D, 0x01, 0x00], false),
            "a dismissed message releases the menu byte"
        );
        assert_eq!(window.menu_choice_id(), 0x80);
    }

    #[test]
    fn reveal_releases_one_glyph_per_character_delay() {
        let bytes = [0x0C, 0x0D, 0x0E, 0x01, 0x00];
        let text = text();
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &bytes, false));

        tick(&mut window, &text, held(false));
        assert_eq!(window.ptr, Cursor::Message(1));
        assert_eq!(window.char_timer, 1);
        tick(&mut window, &text, held(false));
        assert_eq!(window.ptr, Cursor::Message(2));
        tick(&mut window, &text, held(false));
        assert_eq!(window.ptr, Cursor::Message(3));
        tick(&mut window, &text, held(false));
        assert_eq!(window.phase(), MessagePhase::WaitInput);
        assert_eq!(window.ptr, Cursor::Message(4), "the action byte is current");
    }

    #[test]
    fn menu_messages_reveal_at_half_speed_and_speed_up_with_action() {
        let bytes = [0x0C, 0x0D, 0x01, 0x00];
        let text = text();

        let mut slow = MessageWindow::default();
        assert!(slow.start(1, 0, &bytes, true));
        tick(&mut slow, &text, held(false));
        assert_eq!(slow.ptr, Cursor::Message(0), "delay 2 waits one tick");
        tick(&mut slow, &text, held(false));
        assert_eq!(slow.ptr, Cursor::Message(1));

        let mut fast = MessageWindow::default();
        assert!(fast.start(0x81, 0, &bytes, true));
        tick(&mut fast, &text, held(true));
        assert_eq!(fast.ptr, Cursor::Message(1), "speed-up while action held");
        tick(&mut fast, &text, held(true));
        assert_eq!(fast.ptr, Cursor::Message(2));
    }

    #[test]
    fn newline_advances_to_the_next_row_without_spending_a_tick() {
        let font = font_for(&[0x0C]);
        let text = text();
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &[0x0C, 0x02, 0x0C, 0x01, 0x00], false));

        let mut framebuffer = Framebuffer::new();
        tick(&mut window, &text, held(false));
        window.draw(&mut framebuffer, &font, &text);
        assert_eq!(pixel(&framebuffer, 0x22, 181), [255, 255, 255, 255]);
        assert_eq!(pixel(&framebuffer, 0x22, 197), [0, 0, 0, 0]);

        tick(&mut window, &text, held(false));
        let mut framebuffer = Framebuffer::new();
        window.draw(&mut framebuffer, &font, &text);
        assert_eq!(pixel(&framebuffer, 0x22, 181), [255, 255, 255, 255]);
        assert_eq!(pixel(&framebuffer, 0x22, 197), [255, 255, 255, 255]);
    }

    #[test]
    fn page_break_settles_for_five_lines_then_waits_for_action() {
        let text = text();
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &[0x0C, 0x03, 0x00, 0x0D, 0x01, 0x00], false));

        tick(&mut window, &text, held(false));
        assert_eq!(window.ptr, Cursor::Message(1));
        for line in 0..5 {
            tick(&mut window, &text, held(false));
            assert_eq!(window.line_counter, line + 1, "settle pass {line}");
            assert_eq!(window.phase(), MessagePhase::Reveal);
        }
        tick(&mut window, &text, held(false));
        assert_eq!(window.phase(), MessagePhase::PageWait);
        assert_eq!(window.ptr, Cursor::Message(3));

        // The action key resumes the page and the reveal restarts from it.
        for _ in 0..10 {
            tick(&mut window, &text, held(false));
            assert_eq!(window.phase(), MessagePhase::PageWait);
        }
        tick(&mut window, &text, held(true));
        assert_eq!(window.phase(), MessagePhase::Reveal);
        assert_eq!(window.render_start, 3);
        assert_eq!(window.ptr, Cursor::Message(3), "resuming spends a tick");
        tick(&mut window, &text, held(false));
        assert_eq!(window.ptr, Cursor::Message(4));
    }

    #[test]
    fn page_wait_blink_draws_the_sheet_arrow() {
        // The sheet carries a white cell at byte 0x0B (the shipped ▼); if the
        // renderer used the synthetic missing box the pixel would be the
        // palette-8 ink, which the test sheet leaves transparent.
        let font = font_for(&[0x0B]);
        let text = text();
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &[0x0C, 0x03, 0x00, 0x0D, 0x01, 0x00], false));
        reveal_all(&mut window, &text);
        assert_eq!(window.phase(), MessagePhase::PageWait);

        tick(&mut window, &text, held(false));
        window.char_timer = BLINK_BITS; // force the blink on
        let mut framebuffer = Framebuffer::new();
        window.draw(&mut framebuffer, &font, &text);
        assert_eq!(
            pixel(&framebuffer, 0x99, 181 + 0x1E),
            [255, 255, 255, 255],
            "the page-wait hint must be the sheet's 0x0B arrow"
        );
    }

    #[test]
    fn re2s_page_wait_arrow_sits_by_where_the_message_is_shown() {
        // `Mess_disp`: (0x99, first line + 0x1C) in play, and (0x6B,
        // first line + 0x2A) for the status and get-item screens' messages,
        // each less the arrow's bearing of 2.
        let font = font_for(&[0x0B]);
        let text = text();
        let arrow = |origin: Option<(i32, i32)>| {
            let mut window = MessageWindow::default();
            assert!(window.start(1, 0, &[0x0C, 0x03, 0x00, 0x0D, 0x01, 0x00], false));
            window.set_re2_timing(false, false);
            if let Some(origin) = origin {
                window.place(origin);
            }
            reveal_all(&mut window, &text);
            assert_eq!(window.phase(), MessagePhase::PageWait);
            let shown = |window: &MessageWindow| {
                let mut framebuffer = Framebuffer::new();
                window.draw(&mut framebuffer, &font, &text);
                (0..240)
                    .flat_map(|y| (0..320).map(move |x| (x, y)))
                    .find(|&(x, y)| pixel(&framebuffer, x, y)[3] != 0)
            };
            // The held key's speed-up can leave the timer below 0, with the
            // blink's bits up, on the tick the page fills; the arrow waits
            // for the next.
            window.char_timer = -3i8 as u8;
            assert_eq!(shown(&window), None);
            tick(&mut window, &text, held(false));
            shown(&window)
        };
        assert_eq!(arrow(Some((34, 185))), Some((0x97, 185 + 0x1C)));
        assert_eq!(arrow(None), Some((0x69, 181 + 0x2A)));
    }

    #[test]
    fn page_break_with_an_operand_delays_then_continues() {
        let text = text();
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &[0x0C, 0x03, 0x04, 0x0D, 0x01, 0x00], false));
        reveal_all(&mut window, &text);

        // `reveal_all` stops at Delay; four more ticks finish the delay.
        assert_eq!(window.phase(), MessagePhase::Delay);
        assert_eq!(window.char_timer, 4);
        for _ in 0..3 {
            tick(&mut window, &text, held(false));
            assert_eq!(window.phase(), MessagePhase::Delay);
        }
        tick(&mut window, &text, held(false));
        assert_eq!(window.phase(), MessagePhase::Reveal);
        assert_eq!(window.render_start, 3);
    }

    #[test]
    fn skip_block_jumps_to_the_closing_tag_and_sets_the_character_delay() {
        let text = text();
        let bytes = [0x04, 0x00, 0x0C, 0x02, 0x04, 0x03, 0x0D, 0x01, 0x00];
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &bytes, false));

        tick(&mut window, &text, held(false));
        assert_eq!(window.char_delay, 3);
        assert_eq!(
            window.ptr,
            Cursor::Message(7),
            "the block's text is visible"
        );

        // A nonzero operand sets the delay directly.
        let mut direct = MessageWindow::default();
        assert!(direct.start(1, 0, &[0x04, 0x02, 0x0D, 0x01, 0x00], false));
        tick(&mut direct, &text, held(false));
        assert_eq!(direct.char_delay, 2);
        assert_eq!(direct.ptr, Cursor::Message(3));
    }

    #[test]
    fn color_tag_changes_the_tint_and_item_names_stay_green() {
        let font = font_for(&[0x0C, 0x0D]);
        let text = text_tables(&[&[0x0C, 0x07]], &[]);
        let bytes = [0x05, 0x01, 0x0C, 0x05, 0x03, 0x0D, 0x01, 0x00];
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &bytes, false));
        reveal_all(&mut window, &text);

        let mut framebuffer = Framebuffer::new();
        window.draw(&mut framebuffer, &font, &text);
        assert_eq!(pixel(&framebuffer, 0x22, 181), [0, 255, 0, 255], "green");
        assert_eq!(
            pixel(&framebuffer, 0x22 + 14, 181),
            [204, 204, 204, 255],
            "grey"
        );
    }

    #[test]
    fn item_name_substitution_resolves_and_returns() {
        let name = [0xAA, 0xBB, 0x07];
        let text = text_tables(&[&name], &[]);
        let bytes = [0x05, 0x01, 0x06, 0x00, 0x05, 0x00, 0x0C, 0x01, 0x00];
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &bytes, false));
        window.selected_item = 1;

        // 05, 06 -> the name starts on the first tick.
        window.update(held(false), &text, 1);
        assert_eq!(window.name, name);
        assert_eq!(window.ptr, Cursor::Name(1));
        window.update(held(false), &text, 1);
        assert_eq!(window.ptr, Cursor::Name(2));
        window.update(held(false), &text, 1);
        assert_eq!(
            window.ptr,
            Cursor::Message(7),
            "0x07 returns past the 06 operand and the reveal continues"
        );

        // A nonzero operand selects the id directly, ignoring the cursor.
        let mut explicit = MessageWindow::default();
        assert!(explicit.start(1, 0, &[0x06, 0x01, 0x0C, 0x01, 0x00], false));
        explicit.update(held(false), &text, 9);
        assert_eq!(explicit.name, name);
    }

    #[test]
    fn the_item_name_in_a_key_turn_message_draws_its_letter() {
        // Issue #28's screen: the key-turn message names the selected item, and
        // the shipped charset spells "Lockpick"'s L as the plain byte 0x28.
        // Only the letter's own cell is inked on this sheet, so a renderer that
        // still redirected 0x28 to the ASCII path's parenthesis cell would
        // leave the name blank.
        let font = Font::new(sheet(&[cell(0x28)]), crate::font::FontDef::japanese());
        let text = text_tables(&[&[0x28, 0x07]], &[]);
        let bytes = [0x05, 0x01, 0x06, 0x00, 0x05, 0x00, 0x01, 0x00];
        let mut window = MessageWindow::default();
        assert!(window.start(0x43, 0xFF, &bytes, false));
        window.selected_item = 1;
        reveal_all(&mut window, &text);

        let mut framebuffer = Framebuffer::new();
        window.draw(&mut framebuffer, &font, &text);
        assert_eq!(
            pixel(&framebuffer, 0x22, 181),
            [0, 255, 0, 255],
            "the substituted name's L draws the letter cell in the item-name green"
        );
    }

    #[test]
    fn unexamined_items_substitute_the_generic_name() {
        let item = (1..=items::MAX_ITEM)
            .find(|&item| items::record(item).is_some_and(|record| !record.name_valid()))
            .expect("an item with a generic name class");
        let class = usize::from(items::record(item).unwrap().name_class);
        let mut names: Vec<Vec<u8>> = vec![Vec::new(); usize::from(item)];
        names[usize::from(item) - 1] = vec![0xAA, 0x07];
        let name_refs: Vec<&[u8]> = names.iter().map(Vec::as_slice).collect();
        let text = text_tables(&name_refs, &[(item, &[0xCC, 0x07])]);

        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &[0x06, item, 0x07, 0x01, 0x00], false));
        window.update(held(false), &text, 99);
        assert_eq!(window.name, vec![0xCC, 0x07]);

        // Examining the class makes the real name appear.
        let examined_flags = (0x8000_0000u32 >> (class & 0x1F)).to_le_bytes();
        let mut examined = MessageWindow {
            examined: examined_flags,
            ..MessageWindow::default()
        };
        assert!(examined.start(1, 0, &[0x06, item, 0x07, 0x01, 0x00], false));
        examined.update(held(false), &text, 99);
        assert_eq!(examined.name, vec![0xAA, 0x07]);

        // The direct item-name lookup (menu, item box, viewer) reads the same
        // bank: generic before, real after.
        assert_eq!(
            menu_item_name(&text, item, &[0; 4]),
            Some([0xCC, 0x07].as_slice())
        );
        assert_eq!(
            menu_item_name(&text, item, &examined_flags),
            Some([0xAA, 0x07].as_slice())
        );
    }

    #[test]
    fn yes_no_flips_with_left_and_right_and_keeps_the_answer() {
        let text = text();
        let bytes = [0x0C, 0x08, 0x00, 0x01, 0x00];
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &bytes, false));
        reveal_all(&mut window, &text);
        assert_eq!(window.phase(), MessagePhase::YesNo);
        assert_eq!(window.menu_choice_id(), 0x80, "yes is the default");

        window.update(
            MessageInput {
                left: true,
                ..MessageInput::default()
            },
            &text,
            0,
        );
        assert_eq!(window.menu_choice_id(), 0x81, "left selects No");
        assert_eq!(window.choice_cue(), Some(ChoiceCue::Move));
        window.update(
            MessageInput {
                right: true,
                ..MessageInput::default()
            },
            &text,
            0,
        );
        assert_eq!(window.menu_choice_id(), 0x80, "right selects Yes");

        // Pressing twice flips to No, then confirm keeps the low bit.
        window.update(
            MessageInput {
                left: true,
                ..MessageInput::default()
            },
            &text,
            0,
        );
        window.update(MessageInput::default(), &text, 0);
        assert_eq!(window.choice_cue(), None, "a quiet tick has no cue");
        window.update(held(true), &text, 0);
        assert!(!window.active);
        assert_eq!(window.menu_choice_id(), 1);
        assert_eq!(window.choice_cue(), Some(ChoiceCue::No));
        assert!(window.take_actions().is_empty());
    }

    #[test]
    fn the_message_state_keeps_its_typed_bit_until_the_next_request() {
        let text = text();
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &[0x0C, 0x01, 0x00], false));
        assert_eq!(window.message_state(), 0x80);
        reveal_all(&mut window, &text);
        assert_eq!(window.message_state(), 0xC0);
        tick(&mut window, &text, held(false));
        tick(&mut window, &text, held(true));
        assert!(!window.active);
        assert_eq!(window.message_state(), 0x40);
        assert!(window.start(1, 0, &[0x0C, 0x01, 0x00], false));
        assert_eq!(window.message_state(), 0x80);
    }

    #[test]
    fn wait_for_input_holds_until_the_action_key_is_pressed() {
        let text = text();
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &[0x0C, 0x01, 0x00], false));
        // Holding the key through the reveal must not dismiss the message.
        for _ in 0..10 {
            tick(&mut window, &text, held(true));
        }
        assert_eq!(window.phase(), MessagePhase::WaitInput);
        assert!(window.active);

        tick(&mut window, &text, held(false));
        tick(&mut window, &text, held(true));
        assert!(!window.active);
        assert_eq!(window.phase(), MessagePhase::Idle);
        assert_eq!(window.menu_choice_id(), 0);
    }

    #[test]
    fn cancel_dismisses_a_page_or_a_wait_but_never_answers_a_yes_no() {
        let text = text();
        let cancel = MessageInput {
            cancel: true,
            ..MessageInput::default()
        };

        // A page break resumes on cancel like on confirm.
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &[0x0C, 0x03, 0x00, 0x0D, 0x01, 0x00], false));
        for _ in 0..7 {
            tick(&mut window, &text, held(false));
        }
        assert_eq!(window.phase(), MessagePhase::PageWait);
        tick(&mut window, &text, cancel);
        assert_eq!(window.phase(), MessagePhase::Reveal);

        // The closing wait dismisses on a fresh cancel press only.
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &[0x0C, 0x01, 0x00], false));
        for _ in 0..10 {
            tick(&mut window, &text, cancel);
        }
        assert_eq!(window.phase(), MessagePhase::WaitInput);
        assert!(window.active, "a held cancel is not a press");
        tick(&mut window, &text, held(false));
        tick(&mut window, &text, cancel);
        assert!(!window.active);

        // The yes/no prompt reads confirm alone.
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &[0x0C, 0x08, 0x00, 0x01, 0x00], false));
        reveal_all(&mut window, &text);
        assert_eq!(window.phase(), MessagePhase::YesNo);
        window.update(MessageInput::default(), &text, 0);
        window.update(cancel, &text, 0);
        assert_eq!(window.phase(), MessagePhase::YesNo);
        assert!(window.active);
    }

    #[test]
    fn auto_dismiss_counts_down_the_action_frames() {
        let text = text();
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &[0x0C, 0x01, 0x03], false));
        reveal_all(&mut window, &text);
        assert_eq!(window.phase(), MessagePhase::AutoDismiss);
        assert_eq!(window.char_timer, 3);

        tick(&mut window, &text, held(false));
        tick(&mut window, &text, held(false));
        assert!(window.active);
        tick(&mut window, &text, held(false));
        assert!(!window.active);
        assert_eq!(window.menu_choice_id(), 0);
    }

    #[test]
    fn auto_dismiss_doubles_while_the_game_is_inactive() {
        let text = text();
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &[0x0C, 0x01, 0x03], true));
        reveal_all(&mut window, &text);
        assert_eq!(window.char_timer, 6);
    }

    #[test]
    fn extended_glyphs_spend_their_operand_and_one_tick() {
        let font = Font::new(
            sheet(&[cell(0x0C), (256 + 28, 14)]),
            crate::font::FontDef::japanese(),
        );
        let text = text();
        let bytes = [0xF9, 20, 0x01, 0x00];
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &bytes, false));
        tick(&mut window, &text, held(false));
        assert_eq!(window.ptr, Cursor::Message(2));
        let mut framebuffer = Framebuffer::new();
        window.draw(&mut framebuffer, &font, &text);
        assert_eq!(pixel(&framebuffer, 0x22, 181), [255, 255, 255, 255]);
    }

    #[test]
    fn post_action_nine_chains_on_each_branch() {
        let text = text();
        let bytes = [0x0C, 0x08, 0x02, 0x09, 0x22, 0x09, 0x33];
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &bytes, false));
        reveal_all(&mut window, &text);
        window.update(held(true), &text, 0);
        assert_eq!(window.take_actions(), vec![MessageAction::Chain(0x22)]);

        let mut no = MessageWindow::default();
        assert!(no.start(1, 0, &bytes, false));
        reveal_all(&mut no, &text);
        no.update(
            MessageInput {
                left: true,
                ..MessageInput::default()
            },
            &text,
            0,
        );
        no.update(MessageInput::default(), &text, 0);
        no.update(held(true), &text, 0);
        assert_eq!(no.take_actions(), vec![MessageAction::Chain(0x33)]);
    }

    #[test]
    fn post_action_ten_dispatches_the_item_actions() {
        let text = text();
        for (case, expected) in [
            (0u8, MessageAction::TakeItem),
            (1, MessageAction::UseSelectedItem),
            (2, MessageAction::DiscardSelectedItem),
        ] {
            let bytes = [0x0C, 0x08, 0x00, 0x0A, case];
            let mut window = MessageWindow::default();
            assert!(window.start(1, 0, &bytes, false));
            reveal_all(&mut window, &text);
            window.update(held(true), &text, 0);
            assert_eq!(window.take_actions(), vec![expected], "case {case}");
        }

        for case in [3u8, 4, 5, 6] {
            let bytes = [0x0C, 0x08, 0x00, 0x0A, case];
            let mut window = MessageWindow::default();
            assert!(window.start(1, 0, &bytes, false));
            reveal_all(&mut window, &text);
            window.update(held(true), &text, 0);
            assert!(window.take_actions().is_empty(), "case {case} is inert");
        }
    }

    #[test]
    fn synthetic_message_renders_deterministically() {
        let cells = [cell(0x02), cell(0x0C), cell(0x0D), cell(0x11)];
        let font = Font::new(sheet(&cells), crate::font::FontDef::japanese());
        let text = text_tables(&[&[0x0C, 0x07]], &[]);
        // "AB\nC" with the second line green.
        let bytes = [0x0C, 0x0D, 0x02, 0x05, 0x01, 0x11, 0x08, 0x00, 0x01, 0x00];
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &bytes, false));
        reveal_all(&mut window, &text);
        tick(&mut window, &text, held(false));

        let mut first = Framebuffer::new();
        window.draw(&mut first, &font, &text);
        let mut second = Framebuffer::new();
        window.draw(&mut second, &font, &text);
        assert_eq!(first.rgba, second.rgba);
        assert_eq!(pixel(&first, 0x22, 181), [255, 255, 255, 255]);
        assert_eq!(pixel(&first, 0x22 + 14, 181), [255, 255, 255, 255]);
        assert_eq!(pixel(&first, 0x22, 197), [0, 255, 0, 255]);
        assert_eq!(pixel(&first, 0x22 + 14, 197), [0, 0, 0, 0]);
        // The yes/no row sits one glyph right of the cursor column.
        assert_eq!(pixel(&first, 0xA0, 181 + 16), [255, 255, 255, 255]);
    }

    #[test]
    fn tight_messages_advance_by_the_space_metric() {
        let font = font_for(&[0x1D]);
        let text = text();
        let mut window = MessageWindow::default();
        // "A A": the full `A` cells are 14px, the tight space is 8px.
        assert!(window.start(1, 0, &[0x1D, 0x00, 0x1D, 0x01, 0x00], false));
        reveal_all(&mut window, &text);
        let mut framebuffer = Framebuffer::new();
        window.draw(&mut framebuffer, &font, &text);
        assert_eq!(pixel(&framebuffer, 0x22, 181), [255, 255, 255, 255]);
        assert_eq!(pixel(&framebuffer, 0x22 + 14, 181), [0, 0, 0, 0]);
        assert_eq!(pixel(&framebuffer, 0x22 + 22, 181), [255, 255, 255, 255]);
    }

    #[test]
    fn tight_yes_no_cursor_follows_the_label_advances() {
        let font = font_for(&[0x02]);
        let text = text();
        let bytes = [0x0C, 0x08, 0x00, 0x01, 0x00];
        let mut window = MessageWindow::default();
        assert!(window.start(1, 0, &bytes, false));
        reveal_all(&mut window, &text);
        // Select No and let the blink timer run so the cursor is drawn.
        window.update(
            MessageInput {
                left: true,
                ..MessageInput::default()
            },
            &text,
            0,
        );
        window.update(MessageInput::default(), &text, 0);
        let mut framebuffer = Framebuffer::new();
        window.draw(&mut framebuffer, &font, &text);
        // The label starts one cursor cell right of the base; the No cursor
        // sits past `Yes ` at Classic REbirth's Japanese-sheet widths: `Y` 12,
        // `e` and `s` 8 and the space 8.
        let cursor_x = 0xA0;
        let no_cursor = cursor_x + 14 + (12 + 8 + 8 + 8);
        assert_eq!(pixel(&framebuffer, cursor_x, 197), [0, 0, 0, 0]);
        assert_eq!(pixel(&framebuffer, no_cursor, 197), [255, 255, 255, 255]);
    }

    #[test]
    fn missing_source_dismisses_cleanly() {
        let mut window = MessageWindow::default();
        assert!(window.start(1, 5, &[], false));
        assert!(!window.active);
        assert_eq!(window.phase(), MessagePhase::Idle);
        assert_eq!(window.menu_choice_id(), 0);
        let mut framebuffer = Framebuffer::new();
        window.draw(&mut framebuffer, &font_for(&[]), &text());
    }

    #[test]
    #[ignore = "requires ARKLAY_RE1_ROOT and ARKLAY_RE1_PACK"]
    fn real_room1001_rdt_message_render_is_stable() {
        let Some(root) = std::env::var("ARKLAY_RE1_ROOT").ok() else {
            return;
        };
        let Ok(path) = std::env::var("ARKLAY_RE1_PACK") else {
            return;
        };
        let pack = Pack::open(std::path::Path::new(&path)).unwrap();
        let font = crate::font::load(&pack, crate::font::JAPANESE_ID).unwrap();
        // This draws the RDT's own Japanese message bytes, the ja-JP flow, so
        // the golden below also pins that the tight metrics leave Japanese
        // rendering byte-identical to the original.
        let text = Text::load(&pack, Some("ja-JP"));

        let data = std::fs::read(std::path::Path::new(&root).join("JPN/STAGE1/ROOM1001.RDT"))
            .expect("ROOM1001.RDT");
        let room = crate::rdt::parse(&data, crate::state::RoomId::parse("1001").unwrap()).unwrap();

        // ROOM1001 ships no locked door record (its only door is unlocked), so
        // the locked-door wording in the milestone maps to the first room
        // message of the room's RDT block.
        let id = 0u8;
        let bytes = room
            .message(u16::from(id))
            .expect("room message 0")
            .to_vec();
        let mut window = MessageWindow::default();
        assert!(window.start(id, 0xFF, &bytes, false));
        assert_eq!(window.source(), bytes.as_slice());

        for _ in 0..600 {
            window.update(held(false), &text, 0);
            if window.phase() != MessagePhase::Reveal && window.phase() != MessagePhase::Init {
                break;
            }
        }
        assert!(window.active, "message dismissed before it rendered");
        assert_ne!(
            window.phase(),
            MessagePhase::Reveal,
            "message still revealing"
        );

        let mut first = Framebuffer::new();
        window.draw(&mut first, &font, &text);
        let mut second = Framebuffer::new();
        window.draw(&mut second, &font, &text);
        assert_eq!(first.rgba, second.rgba);
        // Re-baselined after the message drop shadow was removed (25eafc7):
        // the reference's text renderers leave the colour multipliers at
        // 0x80, so the port no longer darkens every glyph edge. The checksum
        // returns to the pre-M16 value now that the extra shadow pass is
        // gone; the JPN sheet renders deterministic pixels.
        assert_eq!(
            fnv1a(&first.rgba),
            0xC284_792B_7C4E_4157,
            "ROOM1001 message 0 render changed"
        );
        let opaque = first
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[3] != 0)
            .count();
        assert!(opaque > 0, "the room message drew no pixels");
    }

    /// A session whose `MESSAGE_00` is `source`, and that message's stream.
    fn latin_message(source: &str) -> (Text, Vec<u8>) {
        let mut writer = PackWriter::new();
        writer
            .add(
                "language/en-US.txt",
                format!("MESSAGE_00 = \"{source}\"\n").into_bytes(),
            )
            .unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let text = Text::load(&pack, Some("en-US"));
        let bytes = text.global(0).unwrap().to_vec();
        (text, bytes)
    }

    /// Tick `window` with no input until `done` holds, at most 200 ticks.
    fn run_until(window: &mut MessageWindow, text: &Text, done: impl Fn(&MessageWindow) -> bool) {
        for _ in 0..200 {
            if done(window) {
                return;
            }
            window.update(MessageInput::default(), text, 0);
        }
        panic!("the window never got there: {:?}", window.phase());
    }

    #[test]
    fn a_voiced_timed_line_is_a_subtitle_and_reads_page_by_page() {
        let (text, bytes) = latin_message(
            "{scroll 0}Hello   there\\n\\n  friend {scroll 2}{clear 10}\
             {scroll 0}Page two{scroll 2}{timed 30}",
        );
        let mut window = MessageWindow::default();
        assert!(window.start(0x40, 0, &bytes, false));
        assert!(!window.is_subtitle(), "not raised with a voice line");
        window.set_voiced(true);
        assert!(window.is_subtitle());
        run_until(&mut window, &text, |w| w.phase() == MessagePhase::Delay);
        assert_eq!(window.page(), 0);
        assert_eq!(window.page_lines(&text), ["Hello there", "friend"]);
        run_until(&mut window, &text, |w| {
            w.phase() == MessagePhase::AutoDismiss
        });
        assert_eq!(window.page(), 1);
        assert_eq!(window.page_lines(&text), ["Page two"]);
        run_until(&mut window, &text, |w| !w.active);
        assert!(!window.is_subtitle());
        assert!(window.page_lines(&text).is_empty());
    }

    #[test]
    fn prompts_and_lines_held_for_a_press_are_not_subtitles() {
        for source in ["Take it?{branch 2 10 0}", "Wait for me.", "A{timed 0}"] {
            let (_, bytes) = latin_message(source);
            let mut window = MessageWindow::default();
            assert!(window.start(0x40, 0, &bytes, false));
            window.set_voiced(true);
            assert!(!window.is_subtitle(), "{source}");
        }
    }

    #[test]
    fn re2_timing_has_free_spaces_and_no_settle_passes() {
        let (text, bytes) = latin_message("{scroll 1}A  B{clear 3}C{timed 9}");
        let ticks = |re2: bool| {
            let mut window = MessageWindow::default();
            if re2 {
                window.set_re2_timing(true, true);
            }
            assert!(window.start(0x40, 0, &bytes, false));
            let mut ticks = 0;
            while window.active {
                window.update(MessageInput::default(), &text, 0);
                ticks += 1;
            }
            ticks
        };
        // RE1 spends a tick on each space and five settle passes on the page.
        // RE2's spaces are free and its delays doubled: A on the second tick,
        // B on the fourth, the page on the sixth, its 6 ticks, C four ticks
        // later (the delay shifted again), the end two after and its 18.
        assert_eq!(ticks(false), 24);
        assert_eq!(ticks(true), 2 + 2 + 2 + 6 + 4 + 2 + 18);
    }

    /// The text an RE2 window shows after each of `ticks` ticks, holding the
    /// confirm key on the ticks `held` says.
    fn re2_typing(source: &str, ticks: usize, held: impl Fn(usize) -> bool) -> Vec<String> {
        let (text, bytes) = latin_message(source);
        let mut window = MessageWindow::default();
        window.set_re2_timing(true, true);
        assert!(window.start(0x40, 0, &bytes, false));
        (0..ticks)
            .map(|tick| {
                window.update(
                    MessageInput {
                        action: held(tick),
                        ..MessageInput::default()
                    },
                    &text,
                    0,
                );
                window.page_lines(&text).concat()
            })
            .collect()
    }

    #[test]
    fn re2_types_a_glyph_every_two_ticks_from_the_tick_after_the_request() {
        // `Mess_disp`: the request's tick sets the timer to 2 and takes one
        // off; each glyph sets it to 2 again. Spaces cost nothing.
        let shown = re2_typing("Ab c{timed 0}", 6, |_| false);
        assert_eq!(shown, ["", "A", "A", "Ab", "Ab", "Ab c"]);
    }

    /// The updates an RE2 message takes from its request until it closes.
    fn re2_ticks_open(source: &str, shift: bool) -> usize {
        let (text, bytes) = latin_message(source);
        let mut window = MessageWindow::default();
        window.set_re2_timing(false, shift);
        assert!(window.start(0x40, 0, &bytes, false));
        let mut ticks = 0;
        while window.active {
            window.update(MessageInput::default(), &text, 0);
            ticks += 1;
            assert!(ticks < 1000);
        }
        ticks
    }

    #[test]
    fn an_re2_message_in_play_keeps_the_streams_counts() {
        // Room 101's first voiced line: the original's message state shows
        // it on 20 traced ticks, and the second (`{timed 87}`) on 87.
        // `0x98F07A` is 2 in play, so `Mess_disp` doesn't shift: the
        // request's tick reaches the end, and the count runs out 20 ticks
        // later.
        assert_eq!(re2_ticks_open("{timed 20}", false), 1 + 20);
        assert_eq!(re2_ticks_open("{timed 87}", false), 1 + 87);
        // Shifted, as on the status screen, the request's tick waits and the
        // count doubles.
        assert_eq!(re2_ticks_open("{timed 20}", true), 2 + 40);
        // Typing in play: a glyph a tick, from the request's.
        let (text, bytes) = latin_message("Ab c{timed 0}");
        let mut window = MessageWindow::default();
        window.set_re2_timing(false, false);
        assert!(window.start(0x40, 0, &bytes, false));
        let shown: Vec<String> = (0..3)
            .map(|_| {
                window.update(MessageInput::default(), &text, 0);
                window.page_lines(&text).concat()
            })
            .collect();
        assert_eq!(shown, ["A", "Ab", "Ab c"]);
    }

    #[test]
    fn re2_types_two_glyphs_a_tick_while_confirm_is_held() {
        // The held key takes three more off the timer; at a delay of two the
        // tick types two glyphs.
        let shown = re2_typing("abcdefgh{timed 0}", 4, |tick| tick != 2);
        assert_eq!(shown, ["ab", "abcd", "abcd", "abcdef"]);
    }

    /// An RE2 yes/no that has just typed and drawn its choice row.
    fn re2_question(source: &str, cues: bool) -> (Text, MessageWindow) {
        let (text, bytes) = latin_message(source);
        let mut window = MessageWindow::default();
        window.set_re2_timing(cues, true);
        assert!(window.start(0x40, 0, &bytes, false));
        run_until(&mut window, &text, |w| w.phase() == MessagePhase::YesNo);
        (text, window)
    }

    #[test]
    fn an_re2_yes_no_takes_its_answer_only_after_sixteen_ticks() {
        let (text, mut window) = re2_question("Take?{branch 0 0 128}", true);
        let press = MessageInput {
            action: true,
            ..MessageInput::default()
        };
        // Presses on the 4th, 8th, 12th and 16th tick: the lockout (`8 << 1`)
        // runs out on the 16th, so that one answers.
        for tick in 1..=16 {
            let input = if tick % 4 == 0 {
                press
            } else {
                MessageInput::default()
            };
            window.update(input, &text, 0);
            assert_eq!(window.active, tick != 16, "tick {tick}");
        }
        assert_eq!(window.choice_cue(), Some(ChoiceCue::Yes));
    }

    #[test]
    fn an_re2_yes_no_moves_during_its_lockout() {
        let (text, mut window) = re2_question("Take?{branch 0 0 128}", true);
        let right = MessageInput {
            right: true,
            ..MessageInput::default()
        };
        window.update(right, &text, 0);
        assert_eq!(window.choice_cue(), Some(ChoiceCue::Move));
        assert_eq!(window.menu_choice_id() & 1, 1);
    }

    /// Answer `window`'s question with the current choice once its lockout
    /// is over, and return the cue.
    fn answer(window: &mut MessageWindow, text: &Text) -> Option<ChoiceCue> {
        run_until(window, text, |w| w.answer_lock == 0);
        let press = MessageInput {
            action: true,
            ..MessageInput::default()
        };
        window.update(press, text, 0);
        assert!(!window.active);
        window.choice_cue()
    }

    #[test]
    fn an_re2_yes_cues_unless_its_argument_silences_it() {
        let (text, mut window) = re2_question("Take?{branch 0 0 128}", true);
        assert_eq!(answer(&mut window, &text), Some(ChoiceCue::Yes));
        let (text, mut window) = re2_question("Take?{branch 0 0 160}", true);
        assert_eq!(answer(&mut window, &text), None);
        let (text, mut window) = re2_question("Take?{branch 0 0 160}", true);
        window.menu_choice ^= 1;
        assert_eq!(answer(&mut window, &text), Some(ChoiceCue::No));
        // A room's question cues only by its argument's 0x60.
        let (text, mut window) = re2_question("Take?{branch 0 0 128}", false);
        assert_eq!(answer(&mut window, &text), None);
        let (text, mut window) = re2_question("Take?{branch 0 0 64}", false);
        assert_eq!(answer(&mut window, &text), Some(ChoiceCue::Yes));
    }

    fn press(right: bool, left: bool) -> MessageInput {
        MessageInput {
            right,
            left,
            ..MessageInput::default()
        }
    }

    /// Room 112's shelves ask with form 1, Left/Right/No: the cursor steps
    /// round its three choices, and the answer is the choice's index.
    #[test]
    fn an_re2_selection_steps_round_its_choices() {
        let (text, mut window) = re2_question("Push?{branch 0 0 1}", true);
        let mut chosen = Vec::new();
        for input in [press(true, false), press(true, false), press(true, false)] {
            window.update(input, &text, 0);
            assert_eq!(window.choice_cue(), Some(ChoiceCue::Move));
            chosen.push(window.menu_choice_id() & 0xF);
            window.update(MessageInput::default(), &text, 0);
        }
        window.update(press(false, true), &text, 0);
        chosen.push(window.menu_choice_id() & 0xF);
        assert_eq!(chosen, [1, 2, 0, 2]);
        // Both keys on one tick: right steps on and left back.
        window.update(MessageInput::default(), &text, 0);
        window.update(press(true, true), &text, 0);
        assert_eq!(window.menu_choice_id() & 0xF, 2);
        // A later choice than the second answers with the decide cue.
        assert_eq!(answer(&mut window, &text), Some(ChoiceCue::Yes));
        assert_eq!(window.menu_choice_id(), 2);

        let (text, mut window) = re2_question("Push?{branch 0 0 1}", true);
        window.update(press(true, false), &text, 0);
        assert_eq!(answer(&mut window, &text), Some(ChoiceCue::No));
        assert_eq!(window.menu_choice_id(), 1);
        // The six digits wrap from the first to the last.
        let (text, mut window) = re2_question("Digit?{branch 0 0 2}", true);
        window.update(press(false, true), &text, 0);
        assert_eq!(window.menu_choice_id() & 0xF, 5);
    }

    /// A question placed in play draws its form's choices at the form's x,
    /// on the line under its first, even when its text is one line: `A`,
    /// `B` and `C` for form 1 at 126, 196 and 266, and the cursor before the
    /// chosen one.
    #[test]
    fn an_re2_selection_in_play_draws_its_forms_choices_under_the_first_line() {
        let mut writer = PackWriter::new();
        writer
            .add(
                "language/en-US.txt",
                b"MESSAGE_00 = \"A{branch 0 0 1}\"\nUI_CHOICE_1_0 = \"A\"\n\
                  UI_CHOICE_1_1 = \"B\"\nUI_CHOICE_1_2 = \"C\"\n"
                    .to_vec(),
            )
            .unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let text = Text::load(&pack, Some("en-US"));
        let bytes = text.global(0).unwrap().to_vec();
        let font = font_for(&[0x1D, 0x1E, 0x1F, 0x02]);
        let mut window = MessageWindow::default();
        window.set_re2_timing(false, false);
        assert!(window.start(0x40, 0, &bytes, false));
        window.place((34, 185));
        run_until(&mut window, &text, |w| w.phase() == MessagePhase::YesNo);
        window.update(MessageInput::default(), &text, 0);
        window.update(press(true, false), &text, 0);
        window.update(MessageInput::default(), &text, 0);
        window.update(press(true, false), &text, 0);
        assert_eq!(window.menu_choice_id() & 0xF, 2);
        let mut framebuffer = Framebuffer::new();
        window.draw(&mut framebuffer, &font, &text);
        let lit = |x: i32, y: i32| pixel(&framebuffer, x, y)[3] != 0;
        // The question's own letter, on the first line.
        // Each glyph's ink starts a row under its line's y.
        assert!(lit(34, 186));
        for x in [126, 196, 266] {
            assert!(lit(x, 202), "a choice at {x}");
            assert!(!lit(x, 186), "nothing at {x} on the first line");
        }
        assert!(lit(266 + RE2_CURSOR_DX, 202), "the cursor before `C`");
        assert!(!lit(126 + RE2_CURSOR_DX, 202), "no cursor before `A`");
    }

    /// The columns of row `y` that hold ink.
    fn lit_columns(framebuffer: &Framebuffer, y: i32) -> Vec<i32> {
        (0..320)
            .filter(|&x| pixel(framebuffer, x, y)[3] != 0)
            .collect()
    }

    /// Without the choices' strings in the pack, a selection past the first
    /// numbers its choices, so each one the cursor can take shows.
    #[test]
    fn a_selection_without_its_strings_numbers_its_choices() {
        let (text, mut window) = re2_question("Digit?{branch 0 0 2}", true);
        window.place((34, 185));
        window.update(MessageInput::default(), &text, 0);
        // Only the digits' cells are lit, so each drawn number shows.
        let digits: Vec<u8> = (0..6).map(|index| CHOICE_NUMBER_ONE + index).collect();
        let font = font_for(&digits);
        let mut framebuffer = Framebuffer::new();
        window.draw(&mut framebuffer, &font, &text);
        let lit = lit_columns(&framebuffer, 202);
        for index in 0..6 {
            let x = 132 + 28 * index;
            assert!(lit.contains(&x), "choice {index} at {x}: {lit:?}");
        }
    }

    /// An RE 1 question drawn by a font with a choice layout is a yes/no,
    /// whatever its tag's third byte.
    #[test]
    fn an_re1_question_under_a_choice_layout_draws_two_choices() {
        let (text, bytes) = latin_message("Take?{branch 0 0 1}");
        let mut def = crate::font::FontDef::japanese();
        def.metrics.choice = Some(crate::font::ChoiceLayout {
            yes_x: 100,
            no_x: 150,
            cursor_dx: -18,
        });
        let font = Font::new(sheet(&[cell(0x35), cell(0x2A)]), def);
        let mut window = MessageWindow::default();
        assert!(window.start(0x40, 0, &bytes, false));
        run_until(&mut window, &text, |w| w.phase() == MessagePhase::YesNo);
        window.update(MessageInput::default(), &text, 0);
        let mut framebuffer = Framebuffer::new();
        window.draw(&mut framebuffer, &font, &text);
        let lit = lit_columns(&framebuffer, 186);
        assert!(lit.contains(&100) && lit.contains(&150), "{lit:?}");
        assert!(!lit.contains(&200), "no third choice: {lit:?}");
    }

    #[test]
    fn an_answered_re2_question_draws_its_text_on_the_answers_tick() {
        let (text, mut window) = re2_question("Take?{branch 0 0 128}", true);
        answer(&mut window, &text);
        assert!(window.linger);
        window.update(MessageInput::default(), &text, 0);
        assert!(!window.linger);
    }

    #[test]
    fn an_english_voiced_line_has_no_text() {
        // The USA release keeps only the timing of its voiced lines.
        let (text, bytes) = latin_message("{scroll 0}\\n{scroll 2}{timed 70}");
        let mut window = MessageWindow::default();
        assert!(window.start(0x40, 0, &bytes, false));
        window.set_voiced(true);
        assert!(window.is_subtitle());
        run_until(&mut window, &text, |w| {
            w.phase() == MessagePhase::AutoDismiss
        });
        assert!(window.page_lines(&text).is_empty());
    }

    #[test]
    #[ignore = "requires ARKLAY_RE1_ROOT and ARKLAY_RE1_PACK"]
    fn real_locked_door_global_message_render_is_stable() {
        use crate::game::{GameState, ScdGameHost};

        let Some(root) = std::env::var("ARKLAY_RE1_ROOT").ok() else {
            return;
        };
        let Ok(path) = std::env::var("ARKLAY_RE1_PACK") else {
            return;
        };
        let pack = Pack::open(std::path::Path::new(&path)).unwrap();
        let font = crate::font::load(&pack, crate::font::JAPANESE_ID).unwrap();
        let text = Text::load(&pack, Some("en-US"));

        // ROOM1010 slot 1 is the sword-key locked door; probe it without the
        // key so the door handler requests its locked message through the game
        // state, then resolve and draw it exactly like the engine will.
        let data = std::fs::read(std::path::Path::new(&root).join("JPN/STAGE1/ROOM1010.RDT"))
            .expect("ROOM1010.RDT");
        let id = crate::state::RoomId::parse("1010").unwrap();
        let room = crate::rdt::parse(&data, id).unwrap();
        let scripts = crate::scd::reader::parse(&data).unwrap();
        let mut state = GameState::new(id, &room);
        {
            let mut host = ScdGameHost::new(&mut state);
            let mut vm = crate::scd::vm::CommandVm::new(&scripts);
            vm.run_init(&mut host);
        }
        let door = state.doors[1].expect("key door");
        let center_x = i32::from(door.zone[0]) + i32::from(door.zone[2]) / 2;
        let center_z = i32::from(door.zone[1]) + i32::from(door.zone[3]) / 2;
        let (dx, dz) = crate::player::reach_offset(0);
        state.interact([center_x - dx, 0, center_z - dz], 0, true);
        let message_id = state.message.id.expect("locked message requested");

        for _ in 0..600 {
            state.update_message(MessageInput::default(), &room, &text);
            if state.message.has_source()
                && !matches!(
                    state.message.phase(),
                    MessagePhase::Init | MessagePhase::Reveal
                )
            {
                break;
            }
        }
        let expected = text.message(&room, u16::from(message_id)).unwrap();
        assert!(!expected.is_empty(), "global message {message_id} is empty");
        assert_eq!(state.message.source(), expected, "text comes from the pack");

        let mut first = Framebuffer::new();
        state.message.draw(&mut first, &font, &text);
        let mut second = Framebuffer::new();
        state.message.draw(&mut second, &font, &text);
        assert_eq!(first.rgba, second.rgba);
        let opaque = first
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[3] != 0)
            .count();
        assert!(opaque > 0, "the locked door message drew no pixels");
    }
}
