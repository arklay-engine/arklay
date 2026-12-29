//! RE 2's save screen (`games/re2/ui/save_load.lua`, `Card_access` in save
//! mode) over a pack holding only the script, against the original's
//! traces (`oracle/re2.md`, "The save screen").

use std::path::{Path, PathBuf};

use super::*;

use crate::game::GameState;
use crate::pack::Pack;
use crate::render::Framebuffer;
use crate::save::SaveFile;
use crate::state::{RoomId, RoomState};
use crate::ui::{Screen, ScreenResult, UiCue, UiInput};

fn pack() -> &'static Pack {
    use std::sync::OnceLock;
    static PACK: OnceLock<Pack> = OnceLock::new();
    PACK.get_or_init(|| {
        let mut writer = crate::pack::PackWriter::new();
        writer
            .add(
                "ui/cr_text.lua",
                include_str!("../../../games/re2/ui/cr_text.lua")
                    .as_bytes()
                    .to_vec(),
            )
            .unwrap();
        writer
            .add(
                "ui/save_load.lua",
                include_str!("../../../games/re2/ui/save_load.lua")
                    .as_bytes()
                    .to_vec(),
            )
            .unwrap();
        Pack::from_bytes(writer.to_bytes().unwrap()).unwrap()
    })
}

/// A fresh, empty save folder for one test, removed when it drops.
struct Folder(PathBuf);

impl std::ops::Deref for Folder {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Folder {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn folder(name: &str) -> Folder {
    let dir = std::env::temp_dir().join(format!("arklay-re2-save-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Folder(dir)
}

fn context(dir: &Path) -> UiContext<'_> {
    UiContext {
        statics: None,
        authentic: false,
        pack: pack(),
        save_dir: dir,
        font: None,
        text: None,
        ticks: 0,
        cues: Default::default(),
        game: None,
    }
}

/// Room 200's block with `saves` saves made.
fn block(saves: u8) -> SaveFile {
    re_block(saves, true)
}

/// A block with `saves` saves made, RE 2's (with its trailer) or RE 1's.
fn re_block(saves: u8, re2: bool) -> SaveFile {
    let mut game = GameState::new(RoomId::parse("2000").unwrap(), &RoomState::default());
    game.is_re2_room = re2;
    game.state_bytes[usize::from(crate::game::STATE_BYTE_SAVES)] = saves;
    SaveFile::from_state(&game)
}

/// `count` saves in `dir`, the first the oldest.
fn saves_in(dir: &Path, count: u8) {
    for index in 0..count {
        write_at(
            dir,
            &format!("save{index:02}.dat"),
            &block(index + 1),
            index,
        );
    }
}

/// `file` written as `name`, `minute` minutes into the test's clock.
fn write_at(dir: &Path, name: &str, file: &SaveFile, minute: u8) {
    let path = dir.join(name);
    crate::save::save_to_path(&path, file).unwrap();
    let time = std::time::SystemTime::UNIX_EPOCH
        + std::time::Duration::from_secs(1_000_000 + u64::from(minute) * 60);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

fn open(dir: &Path) -> LuaScreen {
    let mut cx = context(dir);
    LuaScreen::open_save("ui/save_load.lua", &mut cx, block(0), true).unwrap()
}

fn open_load(dir: &Path) -> LuaScreen {
    let mut cx = context(dir);
    LuaScreen::open_load("ui/save_load.lua", &mut cx).unwrap()
}

/// One tick, with its cues.
fn tick(screen: &mut LuaScreen, dir: &Path, input: UiInput) -> (ScreenResult, Vec<UiCue>) {
    let cx = context(dir);
    let result = screen.update(&cx, input);
    (result, cx.cues.into_inner())
}

/// The trace's `sv` from the values the script publishes, without the
/// engine's save count: step, init/exit step, state, mode, cursor, top,
/// rows, timer, choice, typed, saves.
fn sv(screen: &LuaScreen) -> Vec<i64> {
    [
        "sv_sub",
        "sv_step",
        "sv_state",
        "sv_mode",
        "sv_cursor",
        "sv_top",
        "sv_rows",
        "sv_timer",
        "sv_choice",
        "sv_typed",
        "sv_saves",
    ]
    .iter()
    .map(|key| screen.value(key))
    .collect()
}

fn held_down() -> UiInput {
    UiInput {
        down: true,
        held_down: true,
        ..UiInput::default()
    }
}

/// From the open to the list: `typewriter_200_yes_cancel`'s 547 to 555.
fn to_the_list(screen: &mut LuaScreen, dir: &Path) {
    for _ in 0..8 {
        tick(screen, dir, UiInput::default());
    }
}

#[test]
fn the_save_screen_steps_one_state_a_tick() {
    let dir = folder("steps");
    saves_in(&dir, 3);
    let mut screen = open(&dir);
    assert_eq!(screen.value("game_active"), 1, "the game's limiter");
    // 547: `Cardaccess_init`'s step 0 ran with the open.
    assert_eq!(sv(&screen), [3, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    // 548 to 551: the fade in; 552 its end.
    for _ in 0..4 {
        tick(&mut screen, &dir, UiInput::default());
        assert_eq!(sv(&screen)[..2], [3, 1]);
    }
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(sv(&screen)[..2], [3, 2], "552");
    // 553: `Task_sleep(2)`'s skipped tick.
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(sv(&screen)[..3], [3, 2, 0], "553");
    // 554: state 0, 555: state 1 lists the three saves.
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(sv(&screen)[..3], [2, 0, 1], "554");
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(sv(&screen), [2, 0, 2, 0, 0, 0, 5, 0, 0, 0, 3], "555");
    // `Card_write`'s order: the newest first.
    let first: String = screen.test_eval("return M.state.saves[1].name");
    assert_eq!(first, "save02.dat");
}

#[test]
fn down_moves_every_fourth_tick_while_held_and_wraps() {
    let dir = folder("down");
    saves_in(&dir, 3);
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    let mut cursors = Vec::new();
    for at in 0..20 {
        let (_, cues) = tick(&mut screen, &dir, held_down());
        let moved = at % 4 == 0;
        assert_eq!(
            cues,
            if moved { vec![UiCue::Core(4)] } else { vec![] },
            "tick {at}"
        );
        if moved {
            cursors.push(sv(&screen)[4]);
        }
        assert_eq!(
            sv(&screen)[7],
            [3, 2, 1, 0][at % 4],
            "the timer on tick {at}"
        );
    }
    // New file, three saves, leave: down from the new file wraps past leave.
    assert_eq!(cursors, [1, 2, 3, 4, 0]);
}

#[test]
fn decide_on_new_file_writes_and_reveals() {
    let dir = folder("new");
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    let confirm = UiInput {
        confirm: true,
        ..UiInput::default()
    };
    // P: the decide cue and state 3.
    let (_, cues) = tick(&mut screen, &dir, confirm);
    assert_eq!(cues, [UiCue::Core(6)]);
    assert_eq!(sv(&screen)[2], 3);
    assert!(screen.take_outcome().is_none());
    // P+1: the write, once.
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(sv(&screen)[2], 0x22);
    assert!(
        screen
            .take_outcome()
            .is_some_and(|outcome| outcome.ink_ribbon)
    );
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    // From P+2, a character on each tick the timer is 0: 5 ticks a
    // character, 9 after a space or `_`.
    let name: String = screen.test_eval("return M.state.name");
    assert!(name.starts_with("Leon A_01_"), "{name}");
    let mut next = 0;
    for typed in 1..=name.len() {
        for _ in 0..next {
            let (_, cues) = tick(&mut screen, &dir, UiInput::default());
            assert!(cues.is_empty());
        }
        let (_, cues) = tick(&mut screen, &dir, UiInput::default());
        assert_eq!(sv(&screen)[9], typed as i64);
        let space = matches!(name.as_bytes()[typed - 1], b' ' | b'_');
        assert_eq!(cues, [UiCue::RoomSound(if space { 0x24 } else { 0x22 })]);
        next = if space { 8 } else { 4 };
    }
    for _ in 0..next {
        tick(&mut screen, &dir, UiInput::default());
    }
    // The reveal's end: 0x24 with the timer at 60, then 61 ticks of wait.
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(
        sv(&screen)[2..],
        [0x24, 0, 0, 0, 2, 60, 0, name.len() as i64, 0]
    );
    for _ in 0..60 {
        tick(&mut screen, &dir, UiInput::default());
        assert_eq!(sv(&screen)[2], 0x24);
    }
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(sv(&screen)[2], 0x61);
    // 0x61, then the exit's fade over six ticks and the black.
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(sv(&screen)[..2], [4, 1]);
    for _ in 0..6 {
        let (result, _) = tick(&mut screen, &dir, UiInput::default());
        assert_eq!(result, ScreenResult::Continue);
    }
    assert_eq!(sv(&screen)[..2], [4, 2]);
    let (result, _) = tick(&mut screen, &dir, UiInput::default());
    assert_ne!(result, ScreenResult::Continue, "Mem_card ends");
}

/// One press of a button.
fn press(set: impl Fn(&mut UiInput)) -> UiInput {
    let mut input = UiInput::default();
    set(&mut input);
    input
}

/// From the list to the overwrite choice of the folder's only save:
/// `save_200_overwrite`'s 1140 to 1180.
fn to_the_choice(screen: &mut LuaScreen, dir: &Path) {
    let (_, cues) = tick(screen, dir, held_down());
    assert_eq!(cues, [UiCue::Core(4)]);
    for _ in 0..3 {
        tick(screen, dir, UiInput::default());
    }
    let (_, cues) = tick(screen, dir, press(|input| input.confirm = true));
    assert_eq!(cues, [UiCue::Core(6)]);
    assert_eq!(sv(screen)[2..], [0x1E, 0, 1, 0, 3, 0, 0, 0, 1]);
}

#[test]
fn the_overwrite_choice_moves_and_cancels() {
    let dir = folder("choice");
    saves_in(&dir, 1);
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    assert_eq!(sv(&screen)[2..], [2, 0, 0, 0, 3, 0, 0, 0, 1]);
    to_the_choice(&mut screen, &dir);
    // Cancel: the cancel cue, and the list again on the save's row.
    let (_, cues) = tick(&mut screen, &dir, press(|input| input.cancel = true));
    assert_eq!(cues, [UiCue::Core(5)]);
    assert_eq!(sv(&screen)[2..], [2, 0, 1, 0, 3, 0, 0, 0, 1]);
    // Right and left are edges: each moves the choice, with the move cue
    // and no timer, and it has two answers.
    let (_, cues) = tick(&mut screen, &dir, press(|input| input.confirm = true));
    assert_eq!(cues, [UiCue::Core(6)]);
    for (set, choice) in [
        (press(|input| input.right = true), 1),
        (press(|input| input.left = true), 0),
        (press(|input| input.left = true), 1),
        (press(|input| input.right = true), 0),
        (press(|input| input.right = true), 1),
    ] {
        let (_, cues) = tick(&mut screen, &dir, set);
        assert_eq!(cues, [UiCue::Core(4)]);
        assert_eq!(sv(&screen)[2..], [0x1E, 0, 1, 0, 3, 0, choice, 0, 1]);
    }
    // A held direction is no move, and unlike the list's it doesn't hide
    // a decide. Decide on Cancel is a cancel: the save stays.
    let held = UiInput {
        held_right: true,
        ..UiInput::default()
    };
    let (_, cues) = tick(&mut screen, &dir, held);
    assert!(cues.is_empty());
    assert_eq!(sv(&screen)[8], 1);
    let decide = UiInput {
        confirm: true,
        ..held
    };
    let (_, cues) = tick(&mut screen, &dir, decide);
    assert_eq!(cues, [UiCue::Core(5)]);
    assert_eq!(sv(&screen)[2], 2);
    assert!(dir.join("save00.dat").exists());
    assert!(screen.take_outcome().is_none());
    // The next decide starts on Overwrite again.
    tick(&mut screen, &dir, press(|input| input.confirm = true));
    assert_eq!(sv(&screen)[2..], [0x1E, 0, 1, 0, 3, 0, 0, 0, 1]);
    // A direction's press comes before a decide on the same tick, and a
    // decide before a cancel.
    let both = UiInput {
        right: true,
        confirm: true,
        ..UiInput::default()
    };
    let (_, cues) = tick(&mut screen, &dir, both);
    assert_eq!(cues, [UiCue::Core(4)]);
    assert_eq!(sv(&screen)[2..], [0x1E, 0, 1, 0, 3, 0, 1, 0, 1]);
    tick(&mut screen, &dir, press(|input| input.left = true));
    let both = UiInput {
        confirm: true,
        cancel: true,
        ..UiInput::default()
    };
    let (_, cues) = tick(&mut screen, &dir, both);
    assert_eq!(cues, [UiCue::Core(6)]);
    assert_eq!(sv(&screen)[2], 0x1F);
}

/// With the list scrolled, the save overwritten is the one under the
/// cursor: the row's index is the cursor's and the top row's together.
#[test]
fn a_scrolled_lists_overwrite_takes_the_row_under_the_cursor() {
    let dir = folder("overwrite-scrolled");
    saves_in(&dir, 12);
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    // Eleven rows down: the cursor on the last of ten rows, the list two
    // down. Row 0 is the new file, so the row is the eleventh newest save.
    for _ in 0..11 {
        tick(&mut screen, &dir, held_down());
        for _ in 0..3 {
            tick(&mut screen, &dir, UiInput::default());
        }
    }
    assert_eq!(sv(&screen)[4..6], [9, 2]);
    tick(&mut screen, &dir, press(|input| input.confirm = true));
    assert_eq!(sv(&screen)[2], 0x1E);
    tick(&mut screen, &dir, press(|input| input.confirm = true));
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(sv(&screen)[2], 0x20);
    let left: Vec<bool> = (0..12)
        .map(|index| dir.join(format!("save{index:02}.dat")).exists())
        .collect();
    let mut expected = [true; 12];
    expected[1] = false;
    assert_eq!(left, expected);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 12);
}

/// A write that fails loses no save: the row's file is deleted only once
/// the new one is written. The screen carries on as after a save, as a new
/// file's failed write does.
#[test]
fn a_failed_overwrite_keeps_the_old_save() {
    let dir = folder("overwrite-failed");
    saves_in(&dir, 1);
    let mut screen = open(&dir);
    // A folder stands where the new file would go.
    screen.test_eval::<()>("M.save_name = function() return 'blocked' end");
    std::fs::create_dir(dir.join("blocked.dat")).unwrap();
    to_the_list(&mut screen, &dir);
    to_the_choice(&mut screen, &dir);
    tick(&mut screen, &dir, press(|input| input.confirm = true));
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(sv(&screen)[2], 0x20);
    assert!(dir.join("save00.dat").exists());
}

/// A save whose name is the new one's but for its case is one file with it
/// where the folder folds case, and another where it doesn't: either way
/// the overwrite leaves the new save, alone.
#[test]
fn an_overwrite_of_a_name_differing_in_case_leaves_the_new_save() {
    let dir = folder("overwrite-case");
    write_at(&dir, "FIXED.DAT", &block(1), 0);
    let mut screen = open(&dir);
    screen.test_eval::<()>("M.save_name = function() return 'fixed' end");
    to_the_list(&mut screen, &dir);
    to_the_choice(&mut screen, &dir);
    tick(&mut screen, &dir, press(|input| input.confirm = true));
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(sv(&screen)[2], 0x20);
    let left = crate::save::scan_dir(&dir);
    assert_eq!(left.len(), 1, "{:?}", left[0].name);
    assert!(left[0].name.eq_ignore_ascii_case("fixed.dat"));
    assert!(left[0].info.is_some(), "a whole save");
}

/// A font sheet whose every cell is a solid white block, so a drawn glyph
/// shows in a frame without the pack's art.
fn solid_font() -> crate::font::Font {
    let (width, height) = (256u32, 224u32);
    let texture = crate::model::Texture8 {
        width,
        height,
        indices: vec![1; (width * height) as usize],
        palettes: vec![[255, 255, 255, 255]; 256],
        stp: vec![false; 256],
    };
    crate::font::Font::new(texture, crate::font::FontDef::western())
}

/// A frame of the list, the choice and the retyped row, over a solid-cell
/// font: a save whose file name isn't ASCII draws, the answers' arrowhead
/// shows only while the blink is under 15, and the new label types in the
/// save's own row.
#[test]
fn the_overwrite_draws_its_arrowhead_and_types_in_the_row() {
    let dir = folder("overwrite-draw");
    write_at(&dir, "Caf\u{e9} \u{4e16}.dat", &block(1), 0);
    let font = solid_font();
    let frame = |screen: &mut LuaScreen| {
        let mut cx = context(&dir);
        cx.font = Some(&font);
        let mut framebuffer = Framebuffer::new();
        screen.draw(&cx, &mut framebuffer);
        assert!(!screen.failed(), "the draw ran");
        framebuffer
    };
    let pixel = |framebuffer: &Framebuffer, x: usize, y: usize| {
        let at = (y * framebuffer.width as usize + x) * 4;
        [
            framebuffer.rgba[at],
            framebuffer.rgba[at + 1],
            framebuffer.rgba[at + 2],
        ]
    };
    // Whether any pixel of the row at `y` (15 high) isn't black.
    let row_drawn = |framebuffer: &Framebuffer, y: usize| {
        (y..y + 14).any(|y| (20..300).any(|x| pixel(framebuffer, x, y) != [0, 0, 0]))
    };
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    let list = frame(&mut screen);
    assert!(row_drawn(&list, 0x31 + 15), "the save's row");
    // The label starts where a line of its six characters centres, which
    // a count of its bytes would move, and its accented letter is drawn:
    // four cells of ink, then the space and a character the font lacks.
    let inked: Vec<usize> = (20..300)
        .filter(|&x| (0x31 + 15..0x31 + 29).any(|y| pixel(&list, x, y) != [0, 0, 0]))
        .collect();
    assert_eq!((inked[0], *inked.last().unwrap()), (137, 166));
    to_the_choice(&mut screen, &dir);
    // The arrowhead's body, 7 left of the lit answer and 4 down its row.
    const BODY: [u8; 3] = [206, 206, 189];
    let arrow = |framebuffer: &Framebuffer, answer_x: usize| {
        pixel(framebuffer, answer_x - 7 + 1, 0xDE + 4 + 4) == BODY
    };
    let lit = frame(&mut screen);
    assert!(arrow(&lit, 0x38) && !arrow(&lit, 0xCC));
    for _ in 0..14 {
        tick(&mut screen, &dir, UiInput::default());
    }
    let out = frame(&mut screen);
    assert!(!arrow(&out, 0x38), "out from the blink's 15th tick");
    tick(&mut screen, &dir, press(|input| input.right = true));
    let moved = frame(&mut screen);
    assert!(arrow(&moved, 0xCC) && !arrow(&moved, 0x38));
    // The overwrite: the row is empty on the write's tick and fills as the
    // label types; the new file's row keeps "Create New".
    tick(&mut screen, &dir, press(|input| input.left = true));
    tick(&mut screen, &dir, press(|input| input.confirm = true));
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(sv(&screen)[2], 0x20);
    let empty = frame(&mut screen);
    assert!(row_drawn(&empty, 0x31));
    let bar_only = |framebuffer: &Framebuffer| {
        let first = pixel(framebuffer, 20, 0x31 + 15 + 3);
        (20..300).all(|x| pixel(framebuffer, x, 0x31 + 15 + 3) == first)
    };
    assert!(bar_only(&empty), "nothing typed yet");
    tick(&mut screen, &dir, UiInput::default());
    let typed = frame(&mut screen);
    assert!(!bar_only(&typed), "the first character, in the save's row");
}

/// The question a save left without a file asks after the results: its
/// answers at the places the original's frames show (`result_claire_b_bonus`),
/// the arrowhead 7 left of the lit one.
#[test]
fn leaving_without_a_save_asks_at_the_originals_places() {
    let dir = folder("unsaved-draw");
    let font = solid_font();
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    for (choice, answer_x) in [(0, 93), (1, 177)] {
        screen.test_eval::<()>(&format!(
            "M.state.state, M.state.choice, M.state.blink = 0x60, {choice}, 0"
        ));
        let mut cx = context(&dir);
        cx.font = Some(&font);
        let mut framebuffer = Framebuffer::new();
        screen.draw(&cx, &mut framebuffer);
        assert!(!screen.failed(), "the draw ran");
        // The arrowhead's middle row: its edge, its body and its tip.
        let row = |x: usize| framebuffer.rgba[((0xDE + 8) * framebuffer.width as usize + x) * 4];
        let left = answer_x - 7;
        assert_eq!(
            [left - 1, left, left + 1, left + 3, left + 4].map(row),
            [0, 57, 206, 206, 115],
            "answer {choice}"
        );
    }
}

#[test]
fn the_choices_cursor_blinks_15_of_32_ticks_and_restarts_on_a_move() {
    let dir = folder("blink");
    saves_in(&dir, 1);
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    let count = |screen: &LuaScreen| screen.test_eval::<i64>("return M.state.blink");
    assert_eq!(count(&screen), 0, "not stepped outside the choice");
    to_the_choice(&mut screen, &dir);
    // `save_200_overwrite`: lit from 1180 to 1193, out to 1210, lit to
    // the cancel on 1220.
    assert_eq!(count(&screen), 1);
    for tick_no in 1..40 {
        tick(&mut screen, &dir, UiInput::default());
        assert_eq!(count(&screen), (1 + tick_no) & 0x1F);
    }
    // The list doesn't step it, and the choice carries on from it (1260:
    // six more ticks lit).
    tick(&mut screen, &dir, press(|input| input.cancel = true));
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(count(&screen), 8);
    tick(&mut screen, &dir, press(|input| input.confirm = true));
    assert_eq!(count(&screen), 9);
    // A move starts it again, lit (1300 and 1320: 15 ticks each).
    tick(&mut screen, &dir, press(|input| input.right = true));
    assert_eq!(count(&screen), 0);
    tick(&mut screen, &dir, UiInput::default());
    tick(&mut screen, &dir, press(|input| input.left = true));
    assert_eq!(count(&screen), 0);
}

#[test]
fn decide_on_overwrite_replaces_the_save_and_types_in_its_row() {
    let dir = folder("overwrite");
    saves_in(&dir, 1);
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    to_the_choice(&mut screen, &dir);
    // P: the decide cue and state 0x1F; the old file is still there.
    let (_, cues) = tick(&mut screen, &dir, press(|input| input.confirm = true));
    assert_eq!(cues, [UiCue::Core(6)]);
    assert_eq!(sv(&screen)[2..], [0x1F, 0, 1, 0, 3, 0, 0, 0, 1]);
    assert!(dir.join("save00.dat").exists());
    assert!(screen.take_outcome().is_none());
    // P+1: the write, once, under the new name, and the old file goes;
    // the folder's count isn't read again.
    tick(&mut screen, &dir, UiInput::default());
    assert!(!dir.join("save00.dat").exists());
    assert_eq!(sv(&screen)[2..], [0x20, 0, 1, 0, 3, 0, 0, 0, 1]);
    assert!(
        screen
            .take_outcome()
            .is_some_and(|outcome| outcome.ink_ribbon)
    );
    let name: String = screen.test_eval("return M.state.name");
    assert!(name.starts_with("Leon A_01_"), "{name}");
    assert!(dir.join(format!("{name}.dat")).exists());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    // From P+2 the label types as a new file's does: 5 ticks a character,
    // 9 after a space or `_`.
    let mut next = 0;
    for typed in 1..=name.len() {
        for _ in 0..next {
            let (_, cues) = tick(&mut screen, &dir, UiInput::default());
            assert!(cues.is_empty());
        }
        let (_, cues) = tick(&mut screen, &dir, UiInput::default());
        assert_eq!(sv(&screen)[9], typed as i64);
        let space = matches!(name.as_bytes()[typed - 1], b' ' | b'_');
        assert_eq!(cues, [UiCue::RoomSound(if space { 0x24 } else { 0x22 })]);
        next = if space { 8 } else { 4 };
        assert_eq!(sv(&screen)[7], next);
    }
    for _ in 0..next {
        tick(&mut screen, &dir, UiInput::default());
    }
    // The reveal's end: 0x21 with the timer at 60, 61 ticks of wait, 0x61.
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(
        sv(&screen)[2..],
        [0x21, 0, 1, 0, 3, 60, 0, name.len() as i64, 1]
    );
    for _ in 0..60 {
        tick(&mut screen, &dir, UiInput::default());
        assert_eq!(sv(&screen)[2], 0x21);
    }
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(sv(&screen)[2], 0x61);
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(sv(&screen)[..2], [4, 1]);
}

#[test]
fn a_press_ends_the_overwrites_wait() {
    let dir = folder("overwrite-press");
    saves_in(&dir, 1);
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    to_the_choice(&mut screen, &dir);
    tick(&mut screen, &dir, press(|input| input.start = true));
    assert_eq!(sv(&screen)[2], 0x1F, "START decides too");
    // The write, then 29 characters at 9 ticks each at most.
    let mut ticks = 0;
    while sv(&screen)[2] != 0x21 {
        tick(&mut screen, &dir, UiInput::default());
        ticks += 1;
        assert!(ticks < 300, "the reveal ends");
    }
    let (_, cues) = tick(&mut screen, &dir, press(|input| input.cancel = true));
    assert!(cues.is_empty());
    assert_eq!(sv(&screen)[2], 0x61);
    assert_eq!(sv(&screen)[7], 0);
}

/// The work the original keeps in static data: a screen opens with the rows
/// and save count of the last listing, the name scroll and the question's
/// blink as the last screen left them (`save_200_scroll`'s 1177 and
/// `save_200_ask_twice`'s 1600), and a context that keeps nothing starts
/// each screen over.
#[test]
fn a_screen_finds_the_work_the_last_one_kept() {
    for kept in [true, false] {
        let dir = folder(if kept { "kept" } else { "not-kept" });
        saves_in(&dir, 1);
        let statics = crate::ui::ScreenStatics::default();
        let context_of = || {
            let mut cx = context(&dir);
            if kept {
                cx.statics = Some(&statics);
            }
            cx
        };
        let open_one = || {
            let mut cx = context_of();
            LuaScreen::open_save("ui/save_load.lua", &mut cx, block(0), true).unwrap()
        };
        let step = |screen: &mut LuaScreen, input: UiInput| {
            let cx = context_of();
            screen.update(&cx, input)
        };
        let mut screen = open_one();
        assert_eq!(sv(&screen)[6], 0, "no listing yet");
        for _ in 0..8 {
            step(&mut screen, UiInput::default());
        }
        assert_eq!((sv(&screen)[6], sv(&screen)[10]), (3, 1));
        // The scroll to 8, then the question on the save's row for five
        // ticks.
        step(
            &mut screen,
            UiInput {
                held_right: true,
                ..UiInput::default()
            },
        );
        for _ in 0..3 {
            step(&mut screen, UiInput::default());
        }
        step(&mut screen, held_down());
        for _ in 0..3 {
            step(&mut screen, UiInput::default());
        }
        step(&mut screen, press(|input| input.confirm = true));
        assert_eq!(sv(&screen)[2], 0x1E);
        for _ in 0..4 {
            step(&mut screen, UiInput::default());
        }
        assert_eq!(screen.value("sv_blink"), 5);
        step(&mut screen, press(|input| input.cancel = true));
        step(&mut screen, press(|input| input.cancel = true));
        while step(&mut screen, UiInput::default()) == ScreenResult::Continue {}
        // The next screen, before its own listing.
        let mut screen = open_one();
        let found = (
            sv(&screen)[6],
            sv(&screen)[10],
            screen.value("sv_scroll"),
            screen.value("sv_blink"),
        );
        assert_eq!(found, if kept { (3, 1, 8, 5) } else { (0, 0, 0, 0) });
        for _ in 0..8 {
            step(&mut screen, UiInput::default());
        }
        step(&mut screen, held_down());
        for _ in 0..3 {
            step(&mut screen, UiInput::default());
        }
        step(&mut screen, press(|input| input.confirm = true));
        assert_eq!(
            screen.value("sv_blink"),
            if kept { 6 } else { 1 },
            "the question's blink goes on"
        );
    }
}

/// The choice the question last drew is static too (`Mwork_pc2`): a
/// question left on Cancel starts the next screen's blink over, since that
/// one opens on Overwrite, where a question left on Overwrite lets it go on
/// (`a_screen_finds_the_work_the_last_one_kept`).
#[test]
fn a_question_left_on_cancel_starts_the_next_screens_blink_over() {
    for kept in [true, false] {
        let dir = folder(if kept {
            "kept-choice"
        } else {
            "no-kept-choice"
        });
        saves_in(&dir, 1);
        let statics = crate::ui::ScreenStatics::default();
        let context_of = || {
            let mut cx = context(&dir);
            if kept {
                cx.statics = Some(&statics);
            }
            cx
        };
        let step = |screen: &mut LuaScreen, input: UiInput| {
            let cx = context_of();
            screen.update(&cx, input)
        };
        let to_the_question = |screen: &mut LuaScreen| {
            for _ in 0..8 {
                step(screen, UiInput::default());
            }
            step(screen, held_down());
            for _ in 0..3 {
                step(screen, UiInput::default());
            }
            step(screen, press(|input| input.confirm = true));
            assert_eq!(sv(screen)[2], 0x1E);
        };
        let open_one = || {
            let mut cx = context_of();
            LuaScreen::open_save("ui/save_load.lua", &mut cx, block(0), true).unwrap()
        };
        let mut screen = open_one();
        to_the_question(&mut screen);
        // To Cancel, three more ticks of its blink, and out on it.
        step(&mut screen, press(|input| input.right = true));
        for _ in 0..3 {
            step(&mut screen, UiInput::default());
        }
        assert_eq!((sv(&screen)[8], screen.value("sv_blink")), (1, 3));
        step(&mut screen, press(|input| input.confirm = true));
        step(&mut screen, press(|input| input.cancel = true));
        while step(&mut screen, UiInput::default()) == ScreenResult::Continue {}
        let mut screen = open_one();
        assert_eq!(screen.value("sv_blink"), if kept { 3 } else { 0 });
        to_the_question(&mut screen);
        assert_eq!(sv(&screen)[8], 0, "the question opens on Overwrite");
        assert_eq!(
            screen.value("sv_blink"),
            if kept { 0 } else { 1 },
            "from the start: the last question drew Cancel"
        );
    }
}

/// `api:keep` and `api:kept`: integers and booleans by key, `nil` to forget
/// one, shared by every screen of the context's store, 64 keys at most, and
/// nothing kept by a context without a store.
#[test]
fn the_api_keeps_values_past_a_screen() {
    let dir = folder("keep-api");
    let statics = crate::ui::ScreenStatics::default();
    let mut screen = open(&dir);
    let mut eval = |kept: bool, body: &str| -> Option<i64> {
        let mut cx = context(&dir);
        if kept {
            cx.statics = Some(&statics);
        }
        screen.test_eval_with_game(&cx, None, body)
    };
    assert_eq!(eval(true, "return api:kept('a')"), None);
    assert_eq!(eval(true, "api:keep('a', 7) return api:kept('a')"), Some(7));
    assert_eq!(
        statics.get("ui/save_load.lua", "a"),
        Some(7),
        "the store's, under the script's own scope"
    );
    assert_eq!(statics.get("UI/Save_Load.lua", "a"), Some(7), "in any case");
    assert_eq!(statics.get("ui/title.lua", "a"), None);
    assert_eq!(
        eval(true, "api:keep('b', true) return api:kept('b')"),
        Some(1)
    );
    assert_eq!(eval(true, "api:keep('a', nil) return api:kept('a')"), None);
    assert_eq!(
        eval(true, "return pcall(api.keep, api, 'c', 1.5) and 1 or 0"),
        Some(0),
        "an integer, a boolean or nil"
    );
    // 64 keys: `b` and 63 more, then no new one, though a kept one changes.
    assert_eq!(
        eval(
            true,
            "for i = 1, 63 do api:keep('k' .. i, i) end
            local ok = pcall(api.keep, api, 'one-more', 1)
            api:keep('k63', 99)
            return (ok and 1000 or 0) + api:kept('k63')"
        ),
        Some(99)
    );
    assert_eq!(eval(false, "api:keep('z', 1) return api:kept('z')"), None);
    assert_eq!(statics.get("ui/save_load.lua", "z"), None);
    // Another script's keys don't count against this one's 64.
    for i in 0..64 {
        assert!(statics.set("ui/other.lua", &format!("k{i}"), Some(i)));
    }
    assert!(!statics.set("ui/other.lua", "one-more", Some(0)));
    assert_eq!(
        eval(true, "api:keep('k1', 5) return api:kept('k1')"),
        Some(5)
    );
}

/// The load screen left without a load has `fg_system`'s 0x400 up from its
/// exit's first tick (`title_load_empty`'s 821), for the title to find.
#[test]
fn a_load_screen_left_without_a_load_says_so() {
    let dir = folder("no-load");
    let mut screen = open_load(&dir);
    to_the_list(&mut screen, &dir);
    assert_eq!(sv(&screen)[3], 1, "load mode");
    let cancel = UiInput {
        cancel: true,
        ..UiInput::default()
    };
    tick(&mut screen, &dir, cancel);
    assert_eq!(sv(&screen)[2], 99);
    assert_eq!(screen.value("sv_fg_system"), 0);
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(sv(&screen)[..2], [4, 1]);
    assert_eq!(screen.value("sv_fg_system"), 0x400);
}

/// Classic REbirth's print as a save's label shows it (`title_load_game`):
/// a glyph a pixel closer than its width; the digits, `/` and `-` by their
/// ink and a row up, and `.` and `:` by theirs on the letters' row. The
/// widths are the font's: a letter's 8 here, and the executable's table's
/// for the rest.
#[test]
fn classic_rebirths_print_sets_the_digits_later_and_a_row_up() {
    let dir = folder("cr-print");
    let screen = open(&dir);
    let placed: String = screen.test_eval(
        r#"local print = require("ui/cr_text").print
        local out, api = {}, {}
        local widths = { ["/"] = 15, ["-"] = 14, ["."] = 5, [":"] = 7, ["?"] = 10, n = 11, f = 9, O = 12, Q = 13 }
        function api:text_width(glyph) return widths[glyph] or (glyph:match("%d") and 12) or 8 end
        local cr = require("ui/cr_text")
        out[#out + 1] = tostring(cr.by_table(api)) .. cr.width(api, "f1O") .. ":"
        function api:text(x, y, glyph) out[#out + 1] = glyph .. "@" .. x .. "," .. y end
        print(api, 0, 10, "nA1/-.:9n")
        out[#out + 1] = "|"
        print(api, 50, 10, "0123456789n")
        -- A font with one width of its own isn't the table's, though its
        -- digits are as wide: its places are each glyph's own, as over a
        -- font of ink widths.
        widths.f = 8
        out[#out + 1] = "|" .. tostring(cr.by_table(api)) .. cr.width(api, "f1O") .. ":"
        function api:text_width() return 8 end
        print(api, 0, 10, "nA1/-.:9nfO?")
        return table.concat(out, " ")"#,
    );
    // Every digit by its ink: a cell is drawn a pixel before its place (the
    // table's bearing), so the 1, whose ink starts five columns into its
    // cell and is four wide, is drawn three back and moves on by four.
    assert_eq!(
        placed,
        "true23: n@0,10 A@10,10 1@14,9 /@22,9 -@35,9 .@47,10 :@50,10 9@55,9 n@65,10 | \
         0@51,9 1@58,9 2@65,9 3@74,9 4@85,9 5@96,9 6@107,9 7@116,9 8@126,9 9@137,9 n@147,10 \
         |false29: n@0,10 A@7,10 1@15,9 /@22,9 -@29,9 .@36,10 :@43,10 9@50,9 n@56,10 f@63,10 O@71,10 ?@78,10"
    );
}

/// The load (`title_load_game`'s 800 to 809): the decide's cue and state
/// 10, the read on the tick after (state 0x61, with the save's count), the
/// exit's fade as after a save, and the load on the tick the screen ends.
#[test]
fn a_decide_on_a_save_loads_it_as_the_screen_ends() {
    let dir = folder("load-game");
    saves_in(&dir, 1);
    let mut screen = open_load(&dir);
    to_the_list(&mut screen, &dir);
    assert_eq!(sv(&screen)[2..], [2, 1, 0, 0, 2, 0, 0, 0, 1]);
    let (result, cues) = tick(&mut screen, &dir, press(|input| input.confirm = true));
    assert_eq!(
        (result, cues),
        (ScreenResult::Continue, vec![UiCue::Core(6)])
    );
    assert_eq!((sv(&screen)[2], screen.value("sv_count")), (10, 0), "800");
    let (result, cues) = tick(&mut screen, &dir, UiInput::default());
    assert_eq!((result, cues), (ScreenResult::Continue, vec![]));
    assert_eq!((sv(&screen)[2], screen.value("sv_count")), (0x61, 1), "801");
    // 702 to 708 of the recording's shape: six steps of the fade and the
    // tick it stands full, with nothing for the title to clear.
    for step in [1, 1, 1, 1, 1, 1, 2] {
        let (result, _) = tick(&mut screen, &dir, UiInput::default());
        assert_eq!(result, ScreenResult::Continue);
        assert_eq!(sv(&screen)[..3], [4, step, 0x61]);
        assert_eq!(screen.value("sv_fg_system"), 0);
    }
    let (result, _) = tick(&mut screen, &dir, UiInput::default());
    assert_eq!(
        result,
        ScreenResult::Done(ScreenAction::LoadFile(dir.join("save00.dat"))),
        "809"
    );
}

/// A save that could be read when the list was made and can't when its row is
/// taken (states 10 and 0x62): the screen stays with "Load failed." in green
/// under the list, printed from the tick after the read to the press's, with
/// no footer until the list is back. A decide, a cancel or START goes back to
/// it with the move cue.
#[test]
fn a_save_that_cant_be_read_any_more_stops_with_the_message() {
    let dir = folder("unreadable");
    saves_in(&dir, 1);
    let mut screen = open_load(&dir);
    to_the_list(&mut screen, &dir);
    let font = solid_font();
    // Whether the message's green is on its row, and whether the footer's
    // has anything, past where the two overlap.
    let drawn = |screen: &mut LuaScreen| {
        let mut cx = context(&dir);
        cx.font = Some(&font);
        let mut framebuffer = Framebuffer::new();
        screen.draw(&cx, &mut framebuffer);
        assert!(!screen.failed(), "the draw ran");
        let any = |rows: std::ops::Range<usize>, is: &dyn Fn(&[u8]) -> bool| {
            rows.into_iter().any(|y| {
                (20..300usize).any(|x| {
                    let at = (y * framebuffer.width as usize + x) * 4;
                    is(&framebuffer.rgba[at..at + 3])
                })
            })
        };
        (
            any(0xCF..0xD8, &|pixel| pixel == [0, 0xC8, 0x0A]),
            any(0xDF..0xE4, &|pixel| pixel != [0, 0, 0]),
        )
    };
    let path = dir.join("save00.dat");
    let whole = std::fs::read(&path).unwrap();
    let confirm = press(|input| input.confirm = true);
    let presses = [
        confirm,
        press(|input| input.cancel = true),
        press(|input| input.start = true),
    ];
    for (index, leave) in presses.into_iter().enumerate() {
        // Cut short, gone, or an RE 1 save in its place.
        match index {
            0 => std::fs::write(&path, &whole[..64]).unwrap(),
            1 => std::fs::remove_file(&path).unwrap(),
            _ => write_at(&dir, "save00.dat", &re_block(1, false), 0),
        }
        assert_eq!(drawn(&mut screen), (false, true), "the list's footer");
        tick(&mut screen, &dir, confirm);
        assert_eq!(sv(&screen)[2], 10);
        let (result, cues) = tick(&mut screen, &dir, UiInput::default());
        assert_eq!((result, cues), (ScreenResult::Continue, vec![]));
        assert_eq!(sv(&screen)[2], 0x62, "the read");
        assert_eq!(drawn(&mut screen), (false, false));
        assert_eq!(screen.value("sv_loaded"), 0);
        for _ in 0..3 {
            let (result, cues) = tick(&mut screen, &dir, UiInput::default());
            assert_eq!((result, cues), (ScreenResult::Continue, vec![]));
            assert_eq!(sv(&screen)[2], 0x62);
            assert_eq!(drawn(&mut screen), (true, false));
        }
        assert_eq!(
            tick(&mut screen, &dir, leave),
            (ScreenResult::Continue, vec![UiCue::Core(4)])
        );
        assert_eq!(sv(&screen)[2], 2, "the press");
        assert_eq!(drawn(&mut screen), (true, true));
        tick(&mut screen, &dir, UiInput::default());
        assert_eq!(sv(&screen)[2], 2);
    }
    // Back as it was, the same row loads.
    std::fs::write(&path, &whole).unwrap();
    tick(&mut screen, &dir, confirm);
    tick(&mut screen, &dir, UiInput::default());
    assert_eq!(sv(&screen)[2], 0x61);
}

/// Left and right held step the name scroll by 8 between 0 and 21, each
/// step with the move cue and the cursor's wait, and nothing at either end;
/// a held direction keeps a decide from being taken (`save_200_scroll`'s
/// 600 to 720).
#[test]
fn left_and_right_step_the_name_scroll_between_0_and_21() {
    let dir = folder("name-scroll");
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    let left = UiInput {
        held_left: true,
        ..UiInput::default()
    };
    let right = UiInput {
        held_right: true,
        ..UiInput::default()
    };
    let (_, cues) = tick(&mut screen, &dir, left);
    assert!(cues.is_empty(), "nothing below 0");
    assert_eq!(sv(&screen)[7], 0, "and no wait");
    for (held, expected) in [(right, [8, 16, 21]), (left, [13, 5, 0])] {
        let mut steps = Vec::new();
        for at in 0..20 {
            let (_, cues) = tick(&mut screen, &dir, held);
            if cues.is_empty() {
                continue;
            }
            assert_eq!(cues, [UiCue::Core(4)]);
            assert_eq!(sv(&screen)[7], 3);
            steps.push((at, screen.value("sv_scroll")));
        }
        // A step every fourth tick.
        assert_eq!(steps, [0, 4, 8].map(|at| (at, expected[at / 4])));
        assert_eq!(sv(&screen)[7], 0, "no wait once it stands");
    }
    // The decide on "Create New" would write; with a direction held it
    // isn't read.
    let (_, cues) = tick(
        &mut screen,
        &dir,
        UiInput {
            confirm: true,
            ..left
        },
    );
    assert!(cues.is_empty());
    assert_eq!(sv(&screen)[2], 2);
    // Up and down come first.
    let (_, cues) = tick(
        &mut screen,
        &dir,
        UiInput {
            held_right: true,
            ..held_down()
        },
    );
    assert_eq!(cues, [UiCue::Core(4)]);
    assert_eq!((sv(&screen)[4], screen.value("sv_scroll")), (1, 0));
}

/// A save's row is blue for Leon and red for Claire, white for either on
/// EASY (`0x4315D0`), and the footer's name blue or red on any difficulty.
/// Extreme Battle's are green.
#[test]
fn a_saves_row_and_footer_have_its_players_colour() {
    const BLUE: [u8; 3] = [0x1E, 0x64, 0xFF];
    const RED: [u8; 3] = [0xBA, 0x00, 0x40];
    const GREEN: [u8; 3] = [0x00, 0xC8, 0x0A];
    const WHITE: [u8; 3] = [0xFF; 3];
    let font = solid_font();
    for (character, easy, extreme, row, name) in [
        (0, false, false, BLUE, BLUE),
        (1, false, false, RED, RED),
        (0, true, false, WHITE, BLUE),
        (1, true, false, WHITE, RED),
        (1, false, true, GREEN, GREEN),
    ] {
        let dir = folder(&format!("colours-{character}-{easy}-{extreme}"));
        let mut game = GameState::new(RoomId::parse("2000").unwrap(), &RoomState::default());
        game.is_re2_room = true;
        game.re2.start_new_game(easy, false, false);
        let flag = crate::scd2::host::FG_SYSTEM_EXTREME;
        game.re2.set_flag(0, flag, u8::from(extreme));
        let mut file = SaveFile::from_state(&game);
        file.character = character;
        write_at(&dir, "Save.dat", &file, 0);
        let mut screen = open(&dir);
        to_the_list(&mut screen, &dir);
        // Whether each colour is on the rows from `y`, 14 high.
        let colours = |screen: &mut LuaScreen, y: usize| {
            let mut cx = context(&dir);
            cx.font = Some(&font);
            let mut framebuffer = Framebuffer::new();
            screen.draw(&cx, &mut framebuffer);
            assert!(!screen.failed(), "the draw ran");
            [BLUE, RED, GREEN, WHITE].map(|colour| {
                (y..y + 14).any(|y| {
                    (20..300usize).any(|x| {
                        let at = (y * framebuffer.width as usize + x) * 4;
                        framebuffer.rgba[at..at + 3] == colour
                    })
                })
            })
        };
        let listed = colours(&mut screen, 0x31 + 15);
        assert_eq!(
            listed,
            [BLUE, RED, GREEN, WHITE].map(|colour| colour == row)
        );
        tick(&mut screen, &dir, held_down());
        assert_eq!(sv(&screen)[4], 1, "on the save's row");
        // The count and place after the name are white.
        let footer = colours(&mut screen, 216);
        assert_eq!(footer, [name == BLUE, name == RED, name == GREEN, true]);
    }
}

/// The leave row's footer says what leaving does: "Do not save" here, as
/// the load screen's says "Do not load"; the new file's row has none.
#[test]
fn the_leave_row_has_its_footer_in_save_mode() {
    let dir = folder("leave-footer");
    let font = solid_font();
    let footer_drawn = |screen: &mut LuaScreen| {
        let mut cx = context(&dir);
        cx.font = Some(&font);
        let mut framebuffer = Framebuffer::new();
        screen.draw(&cx, &mut framebuffer);
        assert!(!screen.failed(), "the draw ran");
        (216..230usize).any(|y| {
            (20..300usize).any(|x| {
                let at = (y * framebuffer.width as usize + x) * 4;
                framebuffer.rgba[at..at + 3] != [0, 0, 0]
            })
        })
    };
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    assert!(!footer_drawn(&mut screen), "the new file's row");
    tick(&mut screen, &dir, held_down());
    assert_eq!(sv(&screen)[4], 1, "on the leave row");
    assert!(footer_drawn(&mut screen));
}

#[test]
fn cancel_and_leave_both_exit_without_a_write() {
    let cancel = UiInput {
        cancel: true,
        ..UiInput::default()
    };
    let confirm = UiInput {
        confirm: true,
        ..UiInput::default()
    };
    for leave in [false, true] {
        let dir = folder(if leave { "leave" } else { "cancel" });
        let mut screen = open(&dir);
        to_the_list(&mut screen, &dir);
        if leave {
            tick(&mut screen, &dir, held_down());
            for _ in 0..3 {
                tick(&mut screen, &dir, UiInput::default());
            }
            assert_eq!(sv(&screen)[4], 1, "on the leave row");
        }
        let (_, cues) = tick(&mut screen, &dir, if leave { confirm } else { cancel });
        assert_eq!(cues, [UiCue::Core(5)]);
        assert_eq!(sv(&screen)[2], 99);
        assert_eq!(screen.value("sv_fade3_level"), 0, "fade 3 stands");
        tick(&mut screen, &dir, UiInput::default());
        assert_eq!(sv(&screen)[..2], [4, 1]);
        assert_eq!(screen.value("sv_fade3_level"), -1, "the exit takes it");
        assert_eq!(screen.value("sv_fg_system"), 0, "the bit is load mode's");
        let mut ticks = 0;
        while tick(&mut screen, &dir, UiInput::default()).0 == ScreenResult::Continue {
            ticks += 1;
        }
        assert_eq!(ticks, 6);
        assert!(screen.take_outcome().is_none());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    }
}

#[test]
fn a_failed_write_still_reveals_the_label() {
    // A save folder that can't be written: a file stands in its place.
    let parent = folder("failed");
    let dir = parent.join("not-a-folder");
    std::fs::write(&dir, b"").unwrap();
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    tick(
        &mut screen,
        &dir,
        UiInput {
            confirm: true,
            ..UiInput::default()
        },
    );
    tick(&mut screen, &dir, UiInput::default());
    // `string` is 0 in save mode, so the rollback doesn't run: the label
    // types, and the ribbon and the count go as on a written save.
    assert_eq!(sv(&screen)[2], 0x22);
    assert!(
        screen
            .take_outcome()
            .is_some_and(|outcome| outcome.ink_ribbon)
    );
    let (_, cues) = tick(&mut screen, &dir, UiInput::default());
    assert_eq!(cues, [UiCue::RoomSound(0x22)]);
}

#[test]
fn the_save_list_reads_player_count_and_place() {
    let dir = folder("list");
    saves_in(&dir, 2);
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    // Newest first: the second save (count 2), then the first (count 1),
    // each with its player, count and room for the footer.
    let rows: (u8, u8, u8, u8, u8, u8) = screen.test_eval(
        "local a, b = M.state.saves[1], M.state.saves[2]
         return a.character, a.saves, a.stage, a.room, b.character, b.saves",
    );
    assert_eq!(rows, (0, 2, 2, 0, 0, 1));
}

fn held_up() -> UiInput {
    UiInput {
        up: true,
        held_up: true,
        ..UiInput::default()
    }
}

#[test]
fn more_saves_than_rows_scroll_and_up_wraps_to_the_bottom() {
    let dir = folder("scroll");
    // Eleven saves: the new file, the saves and leave are 13 rows, 10 shown.
    saves_in(&dir, 11);
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    assert_eq!(sv(&screen)[6], 10, "the rows shown");
    // Up from the top wraps to the last row: the cursor on the bottom one
    // shown, the list scrolled to its end.
    tick(&mut screen, &dir, held_up());
    assert_eq!(sv(&screen)[4..6], [9, 3]);
    for _ in 0..3 {
        tick(&mut screen, &dir, UiInput::default());
    }
    // Down from the last row wraps to the top.
    tick(&mut screen, &dir, held_down());
    assert_eq!(sv(&screen)[4..6], [0, 0]);
    for _ in 0..3 {
        tick(&mut screen, &dir, UiInput::default());
    }
    // Down past the bottom one shown scrolls the list a row at a time.
    let mut places = Vec::new();
    for _ in 0..12 {
        tick(&mut screen, &dir, held_down());
        places.push((sv(&screen)[4], sv(&screen)[5]));
        for _ in 0..3 {
            tick(&mut screen, &dir, UiInput::default());
        }
    }
    let expected: Vec<(i64, i64)> = (1..=9)
        .map(|cursor| (cursor, 0))
        .chain([(9, 1), (9, 2), (9, 3)])
        .collect();
    assert_eq!(places, expected);
}

/// Keys newly down on one tick, by their source names (`key:PageUp`).
fn keys(names: &[&str]) -> UiInput {
    let mut input = UiInput::default();
    for name in names {
        crate::ui::push_newly_down(
            &mut input.newly_down,
            crate::controls::Source::parse(name).unwrap(),
        );
    }
    input
}

/// The paging keys (`FUN_00432670`), as `save_200_page` records them over
/// fourteen saves (16 rows, 10 shown): Page Up moves the list down half the
/// rows shown with the cursor on the top one, Page Down up as far with the
/// cursor on the bottom one, each to the list's end and with no cue or
/// wait; Delete does nothing, and of two keys the table's first is read.
#[test]
fn the_paging_keys_move_the_list_by_half_the_rows_shown() {
    let dir = folder("paging");
    saves_in(&dir, 14);
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    let mut press = |names: &[&str]| {
        let (_, cues) = tick(&mut screen, &dir, keys(names));
        let sv = sv(&screen);
        (sv[4], sv[5], sv[7], cues.len())
    };
    // (cursor, top, wait, cues): 7864, 7884, 7904 and 7924.
    assert_eq!(press(&["key:PageUp"]), (0, 5, 0, 0));
    assert_eq!(press(&["key:PageUp"]), (0, 6, 0, 0));
    assert_eq!(press(&["key:PageDown"]), (9, 1, 0, 0));
    assert_eq!(press(&["key:PageDown"]), (9, 0, 0, 0));
    assert_eq!(press(&["key:Delete"]), (9, 0, 0, 0));
    assert_eq!(press(&["key:PageDown", "key:PageUp"]), (0, 5, 0, 0));
}

/// The cursor's wait keeps the paging keys from being read, as it keeps
/// the pad's (`Card_access` reads them while `0x986388` is 0).
#[test]
fn the_paging_keys_wait_for_the_cursor() {
    let dir = folder("paging-wait");
    saves_in(&dir, 14);
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    tick(&mut screen, &dir, held_down());
    tick(&mut screen, &dir, keys(&["key:PageUp"]));
    assert_eq!(sv(&screen)[4..6], [1, 0]);
}

/// End and Home put the name scroll at 25 and 0 on any list, with the move
/// cue and the cursor's wait when it moves (`save_200_page`'s 564 and 579,
/// two rows); right steps it on to 25 on a list of more than two rows
/// (`save_200_page_few`'s 1077 to 1089 with three rows, `save_200_page`'s
/// 7864 to 7876 with 16), where on one of two it stops at 21
/// (`save_200_scroll`, `title_load_game`).
#[test]
fn end_and_home_put_the_name_scroll_at_its_ends() {
    let dir = folder("paging-scroll");
    saves_in(&dir, 0);
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    let (_, cues) = tick(&mut screen, &dir, keys(&["key:End"]));
    assert_eq!(cues, [UiCue::Core(4)]);
    assert_eq!((screen.value("sv_scroll"), sv(&screen)[7]), (25, 3));
    for _ in 0..3 {
        tick(&mut screen, &dir, UiInput::default());
    }
    let (_, cues) = tick(&mut screen, &dir, keys(&["key:End"]));
    assert!(cues.is_empty(), "at its end already");
    let right = UiInput {
        held_right: true,
        ..UiInput::default()
    };
    // Right past End's 25 on a list that stops right at 21 leaves it.
    let (_, cues) = tick(&mut screen, &dir, right);
    assert!(cues.is_empty());
    assert_eq!(screen.value("sv_scroll"), 25);
    let (_, cues) = tick(&mut screen, &dir, keys(&["key:Home"]));
    assert_eq!(cues, [UiCue::Core(4)]);
    assert_eq!(screen.value("sv_scroll"), 0);
    for _ in 0..3 {
        tick(&mut screen, &dir, UiInput::default());
    }
    let steps = |screen: &mut LuaScreen, dir: &Path| {
        let mut steps = Vec::new();
        for _ in 0..16 {
            let (_, cues) = tick(screen, dir, right);
            if !cues.is_empty() {
                steps.push(screen.value("sv_scroll"));
            }
        }
        steps
    };
    assert_eq!(steps(&mut screen, &dir), [8, 16, 21], "two rows");
    for (saves, rows) in [(1, "three rows"), (3, "five rows"), (14, "16 rows")] {
        let dir = folder(&format!("paging-scroll-{saves}"));
        saves_in(&dir, saves);
        let mut screen = open(&dir);
        to_the_list(&mut screen, &dir);
        assert_eq!(steps(&mut screen, &dir), [8, 16, 24, 25], "{rows}");
    }
}

#[test]
fn only_re2_saves_are_listed_and_load_mode_adds_the_autosaves() {
    let dir = folder("kinds");
    saves_in(&dir, 2);
    write_at(&dir, "savedat1.dat", &re_block(4, false), 5);
    write_at(&dir, "autosave1.dat", &block(3), 6);
    write_at(&dir, "autosave2.dat", &block(3), 7);
    let names = |screen: &LuaScreen| -> Vec<String> {
        screen.test_eval(
            "local out = {}
             for i, entry in ipairs(M.state.saves) do out[i] = entry.name end
             return out",
        )
    };
    // Save mode: the original's list, the RE 2 saves alone.
    let mut screen = open(&dir);
    to_the_list(&mut screen, &dir);
    assert_eq!(names(&screen), ["save01.dat", "save00.dat"]);
    assert_eq!(
        sv(&screen)[6..],
        [4, 0, 0, 0, 2],
        "new, 2 saves, leave; cnt0 2"
    );
    // Load mode: the autosaves follow, newest first, before the leave row.
    let mut screen = open_load(&dir);
    to_the_list(&mut screen, &dir);
    assert_eq!(
        names(&screen),
        ["save01.dat", "save00.dat", "autosave1.dat", "autosave2.dat"]
    );
    assert_eq!(sv(&screen)[3], 1, "load mode");
    assert_eq!(
        sv(&screen)[6..],
        [5, 0, 0, 0, 2],
        "4 rows and leave; cnt0 2"
    );
}

/// The footer names the save between two scenarios by its place, the next
/// one's start (`FUN_004b73c0`'s 0x10), and not by its room, which has no
/// typewriter. A typewriter's save and an autosave are named by their room.
#[test]
fn the_save_between_scenarios_is_named_by_its_start() {
    let mut writer = crate::pack::PackWriter::new();
    writer
        .add(
            "language/en-US.txt",
            b"UI_SAVE_PLACE_10 = \"Scenario B\"\nROOM_104_NAME_SAVE = \"Room 104\"\n\
              ROOM_105_NAME_SAVE = \"Scenario B\"\n"
                .to_vec(),
        )
        .unwrap();
    let language = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
    let text = crate::text::Text::load(&language, Some("en-US"));
    let font = solid_font();
    let footer = |room: &str, place: u8, autosave: bool| {
        let dir = folder(&format!("place-{room}-{place}-{autosave}"));
        let mut game = GameState::new(RoomId::parse(room).unwrap(), &RoomState::default());
        game.is_re2_room = true;
        game.re2.save_place = place;
        let file = SaveFile::from_state(&game);
        assert_eq!(
            crate::save::SaveSlotInfo::from_file(&file).place,
            Some(place)
        );
        let name = if autosave { "autosave1" } else { "save00" };
        write_at(&dir, &format!("{name}.dat"), &file, 0);
        let mut screen = open_load(&dir);
        to_the_list(&mut screen, &dir);
        let mut cx = context(&dir);
        cx.font = Some(&font);
        cx.text = Some(&text);
        let mut framebuffer = Framebuffer::new();
        screen.draw(&cx, &mut framebuffer);
        assert!(!screen.failed(), "the draw ran");
        let row = framebuffer.width as usize * 4;
        framebuffer.rgba[216 * row..230 * row].to_vec()
    };
    let start = footer("1050", 1, false);
    let room = footer("1040", 1, false);
    assert_ne!(start, room);
    assert!(footer("1040", 0x10, false) == start, "the scenario's start");
    assert!(footer("1040", 0x10, true) == room, "an autosave");
    // A place the language has no name for has the room's.
    assert!(footer("1040", 0xF, false) == room);
}

/// The save count is `0x98E9BC`'s whole low word: past the 255th save the
/// name (Classic REbirth's last two digits), the footer's new save and the
/// written file go on from 256, not from the low byte's 0.
#[test]
fn two_saves_across_the_256th_count_on() {
    let dir = folder("count-word");
    let mut game = GameState::new(RoomId::parse("2000").unwrap(), &RoomState::default());
    game.is_re2_room = true;
    game.state_bytes[usize::from(crate::game::STATE_BYTE_SAVES)] = 255;
    let confirm = UiInput {
        confirm: true,
        ..UiInput::default()
    };
    for (count, digits) in [(256, "_56_"), (257, "_57_")] {
        let context = || UiContext {
            game: Some(&game),
            ..context(&dir)
        };
        let mut cx = context();
        let mut screen = LuaScreen::open_save(
            "ui/save_load.lua",
            &mut cx,
            SaveFile::from_state(&game),
            true,
        )
        .unwrap();
        for input in std::iter::repeat_n(UiInput::default(), 8).chain([confirm, UiInput::default()])
        {
            screen.update(&context(), input);
        }
        let name: String = screen.test_eval("return M.state.name");
        assert!(name.contains(digits), "save {count}: {name}");
        let saves: i64 = screen.test_eval("return M.state.new.saves");
        assert_eq!(saves, count, "the footer's new save");
        let path = dir.join(format!("{name}.dat"));
        let written = crate::save::load_file(&path).unwrap();
        assert_eq!(
            crate::save::SaveSlotInfo::from_file(&written).saves,
            count as u16,
            "the written file"
        );
        // The engine's write tick, as it applies it live.
        assert!(screen.take_outcome().is_some());
        game.re2_typewriter_write(true);
        assert_eq!(i64::from(game.re2_save_count()), count);
    }
}

/// Extreme Battle's save is named by its player, alone, and its level, as
/// the footer is (Classic REbirth's `0x10081210` and `0x10080FC0`).
#[test]
fn an_extreme_battle_save_is_named_by_its_player_and_level() {
    use crate::scd2::host::{FG_SYSTEM_EXTREME, VAR_EX_LEVEL};
    let confirm = UiInput {
        confirm: true,
        ..UiInput::default()
    };
    for (id, level, start, footer) in [
        (0, 1, "Leon 1_01_", "Leon EX1"),
        (1, 2, "Claire 2_01_", "Claire EX2"),
        (0xB, 3, "Chris 3_01_", "Chris EX3"),
        (0xE, 1, "Ada 1_01_", "Ada EX1"),
    ] {
        let dir = folder(&format!("extreme-{id}"));
        let mut game = GameState::new(RoomId::parse("F120").unwrap(), &RoomState::default());
        game.is_re2_room = true;
        game.state_bytes[usize::from(crate::game::STATE_BYTE_SAVES)] = 0;
        game.re2.set_flag(0, FG_SYSTEM_EXTREME, 1);
        game.re2.pl_id = id;
        game.re2.vars[VAR_EX_LEVEL] = level;
        let context = || UiContext {
            game: Some(&game),
            ..context(&dir)
        };
        let mut cx = context();
        let file = SaveFile::from_state(&game);
        let mut screen =
            LuaScreen::open_save("ui/save_load.lua", &mut cx, file.clone(), true).unwrap();
        for input in std::iter::repeat_n(UiInput::default(), 8).chain([confirm, UiInput::default()])
        {
            screen.update(&context(), input);
        }
        assert!(!screen.failed());
        let name: String = screen.test_eval("return M.state.name");
        assert!(name.starts_with(start), "{name}");
        let written = crate::save::load_file(&dir.join(format!("{name}.dat"))).unwrap();
        let extreme = crate::save::SaveSlotInfo::from_file(&written).extreme;
        assert_eq!(extreme, Some((id, level)));
        let named: String = screen.test_eval("return M.footer_name(M.state.new)");
        assert_eq!(named, footer);
        assert_eq!(
            screen.test_eval::<Option<i64>>("return M.state.new.place"),
            Some(i64::from(game.re2.save_place)),
            "the footer's place"
        );
    }
}

/// At the word's end the count wraps once for the name and the footer:
/// the save after the 65535th is 0, `_00_`, as the original raises the low
/// word before it names the file.
#[test]
fn the_save_after_the_65535th_wraps_to_0() {
    let dir = folder("count-wrap");
    let mut game = GameState::new(RoomId::parse("2000").unwrap(), &RoomState::default());
    game.is_re2_room = true;
    game.state_bytes[usize::from(crate::game::STATE_BYTE_SAVES)] = 255;
    game.re2.saves_high = 255;
    let confirm = UiInput {
        confirm: true,
        ..UiInput::default()
    };
    let context = || UiContext {
        game: Some(&game),
        ..context(&dir)
    };
    let mut cx = context();
    let mut screen = LuaScreen::open_save(
        "ui/save_load.lua",
        &mut cx,
        SaveFile::from_state(&game),
        true,
    )
    .unwrap();
    for input in std::iter::repeat_n(UiInput::default(), 8).chain([confirm, UiInput::default()]) {
        screen.update(&context(), input);
    }
    let name: String = screen.test_eval("return M.state.name");
    assert!(name.contains("_00_"), "{name}");
    let saves: i64 = screen.test_eval("return M.state.new.saves");
    assert_eq!(saves, 0, "the footer's new save");
}
