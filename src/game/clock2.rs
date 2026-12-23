//! RE 2's self-destruct clock, the head of `Game_loop`'s pass (`0x4BFEE5`
//! to `0x4C0248`).
//!
//! Under `fg_status`'s `0x8000000`, which rooms 617, 701 and 703 raise with
//! their scripts (`set(1, 4, 1)`, and variable 35 at 300 or 120 seconds) and
//! no door takes down, each pass draws variable 35 as minutes, seconds and
//! hundredths and counts it down, a second every 30 passes. Only a pass with
//! `Game` 0 and fade 0 over counts: a message, a scene or a held player
//! doesn't stop the clock, while the status screen, a door, a film and the
//! fades in after them do.
//!
//! Below zero it draws `0'00"00` alone and nothing else of the pass runs. As
//! soon as such a pass could count, and task 1 is idle, the bit comes down,
//! `fg_system`'s `0x4` goes up, and from then on `Game_loop` only draws; its
//! sixteenth pass starts `Die`.
//!
//! In the 4th Survivor's and To-fu's game (`fg_system`'s `0x8`) the same
//! code counts variable 35 up instead, for the results, to 5999.

use super::{CountdownHud, GameState};
use crate::scd2::host::{FG_STATUS_CLOCK, FG_SYSTEM_EXTRA, FG_SYSTEM_TIME_UP, STATUS_BANK};

/// `WORD_0098EB2A`, variable 35: the seconds.
const SECONDS: usize = 35;
/// The passes a second takes.
const PASSES: i16 = 30;
/// The passes from the time running out to `Die`.
const PASSES_TO_DIE: i16 = 0x10;
/// The pass `Die` starts on puts its counter here (`0x8AD0`), too far from
/// [`PASSES_TO_DIE`] for a death to bring it back.
const PASS_AFTER_DIE: i16 = -30000;
/// The digit the count down's last place starts each turn on.
const DIGIT_DOWN: i16 = 8;
/// The count up's last place, by its counter mod 9 (`0x52D7E8`).
const DIGITS_UP: [u8; 9] = [0, 3, 6, 1, 4, 7, 2, 5, 9];
/// Where the count up stops: 99 minutes and 59 seconds, on this pass.
const LAST_UP: (i16, i16) = (5999, 0x1B);
/// The 4th Survivor's last room, 11C, whose time doesn't count.
const LAST_ROOM: (u8, u8) = (1, 0x1C);

/// The clock's work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    /// `WORD_006897C4`: the pass inside the second.
    pass: i16,
    /// `WORD_006897DC`: the last place's digit, or the count up's counter.
    digit: i16,
    /// `0x6897F0`'s `0x8000000`: the bit on the last pass that ran whole.
    was_up: bool,
    /// `Game` is 0 and fade 0 is over, so the pass counts. The session's to
    /// say, before each pass.
    pub counts: bool,
    /// Task 1 runs (`Die`, the save screen), which the time's end waits for.
    pub task_busy: bool,
    /// `Task_execute(1, Die)`, for the session to take.
    pub die: bool,
    /// The time is up, and this tick's pass ran nothing but the clock.
    pub stopped: bool,
    /// The room came back from a screen, whose pass (game mode 3) ends as a
    /// door's does.
    pub returned: bool,
    /// The room of the last pass.
    room: Option<(u8, u8)>,
}

impl Default for Clock {
    /// `Game_loop`'s step 1, a game's start.
    fn default() -> Self {
        Self {
            pass: 0,
            digit: DIGIT_DOWN,
            was_up: false,
            counts: false,
            task_busy: false,
            die: false,
            stopped: false,
            returned: false,
            room: None,
        }
    }
}

/// `Prim14`'s `%2d^%d%d=%d%d` at the clock's place: the font's cells for `^`
/// and `=` hold the marks `'` and `"`.
fn hud(seconds: i16, tens: i16, last: i16, red: bool) -> CountdownHud {
    let (minutes, seconds) = (seconds / 60, seconds % 60);
    CountdownHud {
        text: format!("{minutes:2}^{}{}={tens}{last}", seconds / 10, seconds % 10),
        red,
    }
}

impl GameState {
    /// The clock's part of a `Game_loop` pass, before the hooks, `Cut_check`
    /// and the scripts. Returns whether the time is up, when the pass runs
    /// nothing more: no script, no one's moves and no effects, only the draw.
    pub fn tick_re2_clock(&mut self) -> bool {
        let room = (self.id.stage, self.id.room);
        let last_room = room == LAST_ROOM;
        let re2 = &mut self.re2;
        let returned = std::mem::take(&mut re2.clock.returned);
        let arrived = re2.clock.room.replace(room) != Some(room) || returned;
        if re2.flag(0, FG_SYSTEM_TIME_UP) {
            re2.clock.pass = re2.clock.pass.wrapping_add(1);
            if re2.clock.pass == PASSES_TO_DIE {
                re2.clock.die = true;
                re2.clock.pass = PASS_AFTER_DIE;
                self.cancel_message();
            }
            return true;
        }
        let extra = re2.flag(0, FG_SYSTEM_EXTRA);
        let up = re2.flag(STATUS_BANK, FG_STATUS_CLOCK);
        let mut seconds = re2.vars[SECONDS] as i16;
        let clock = &mut re2.clock;
        if extra && last_room && arrived {
            // The pass that ends a door or a screen takes back what the last
            // one counted (`0x4C00D5`).
            if clock.pass == 0 {
                clock.pass = PASSES - 1;
                seconds = seconds.wrapping_sub(1);
            } else {
                clock.pass -= 1;
            }
            clock.digit = clock.pass;
        }
        let was_up = std::mem::replace(&mut clock.was_up, up);
        if up {
            if clock.pass >= PASSES || !was_up {
                clock.pass = 0;
                clock.digit = if extra { 0 } else { DIGIT_DOWN };
                seconds = seconds.wrapping_add(if extra { 1 } else { -1 });
            }
            let third = clock.pass / 3;
            if extra {
                let last = DIGITS_UP[clock.digit.rem_euclid(9) as usize];
                self.countdown_hud = Some(hud(seconds, third, last.into(), false));
                if (seconds, clock.pass) == LAST_UP {
                    clock.digit = DIGIT_DOWN;
                } else if clock.counts && !last_room {
                    clock.pass += 1;
                    clock.digit = clock.pass;
                }
            } else if seconds >= 0 {
                self.countdown_hud = Some(hud(seconds, 9 - third, clock.digit, seconds < 60));
                if clock.counts {
                    clock.pass += 1;
                    clock.digit -= 3;
                    if clock.digit < 1 {
                        clock.digit = DIGIT_DOWN;
                    }
                }
            } else {
                self.countdown_hud = Some(CountdownHud {
                    text: " 0^00=00".to_string(),
                    red: true,
                });
                // The pass stops before `0x6897F0` is written.
                clock.was_up = was_up;
                if clock.counts && !clock.task_busy {
                    clock.pass = 0;
                    clock.digit = 0;
                    re2.set_flag(STATUS_BANK, FG_STATUS_CLOCK, 0);
                    re2.set_flag(0, FG_SYSTEM_TIME_UP, 1);
                }
                re2.vars[SECONDS] = seconds as u16;
                return true;
            }
        }
        re2.vars[SECONDS] = seconds as u16;
        false
    }

    /// A setup's clock work, for a start in a room the clock already runs
    /// in: the pass in the second and the last place's digit as a recording
    /// has them on the tick before the start. The first pass then neither
    /// starts the second again, as the bit's first pass does, nor takes one
    /// back, as an arrival in the 4th Survivor's last room does: the
    /// original did both before the recording's start.
    pub fn set_re2_clock(&mut self, pass: i16, digit: i16) {
        let room = (self.id.stage, self.id.room);
        let clock = &mut self.re2.clock;
        clock.pass = pass;
        clock.digit = digit;
        clock.was_up = true;
        clock.room = Some(room);
    }

    /// The trace's `clk`: variable 35, the pass in the second and the last
    /// place's digit.
    pub fn re2_clock_trace(&self) -> String {
        let clock = &self.re2.clock;
        format!(
            "{},{},{}",
            self.re2.vars[SECONDS] as i16, clock.pass, clock.digit
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{RoomId, RoomState};

    fn game(room: &str, seconds: u16) -> GameState {
        let mut game = GameState::new(RoomId::parse(room).unwrap(), &RoomState::default());
        game.is_re2_room = true;
        game.re2.vars[SECONDS] = seconds;
        game.re2.clock.counts = true;
        game.re2.set_flag(STATUS_BANK, FG_STATUS_CLOCK, 1);
        game
    }

    /// One pass, and what it drew.
    fn pass(game: &mut GameState) -> (bool, Option<CountdownHud>) {
        game.countdown_hud = None;
        let stopped = game.tick_re2_clock();
        (stopped, game.countdown_hud.take())
    }

    fn text(game: &mut GameState) -> String {
        let (stopped, hud) = pass(game);
        assert!(!stopped);
        hud.expect("the clock shows").text
    }

    #[test]
    fn a_second_is_thirty_passes_and_the_last_minute_is_red() {
        let mut game = game("7010", 300);
        assert_eq!(text(&mut game), " 4^59=98", "the first pass takes one off");
        assert_eq!(game.re2_clock_trace(), "299,1,5");
        let texts: Vec<_> = (1..30).map(|_| text(&mut game)).collect();
        assert_eq!(texts[..4], [" 4^59=95", " 4^59=92", " 4^59=88", " 4^59=85"]);
        assert_eq!(texts[28], " 4^59=02");
        assert_eq!(text(&mut game), " 4^58=98");

        let red = |seconds| {
            let mut game = self::game("7010", seconds);
            pass(&mut game).1.unwrap().red
        };
        assert!(!red(61), "a minute left");
        assert!(red(60), "59 seconds left");
    }

    #[test]
    fn it_shows_but_stands_still_under_a_fade_or_a_mode() {
        let mut game = game("7010", 120);
        for _ in 0..30 {
            pass(&mut game);
        }
        // The thirtieth pass counted: the next takes the second off,
        // whatever it does itself.
        game.re2.clock.counts = false;
        for _ in 0..50 {
            assert_eq!(text(&mut game), " 1^58=98");
        }
        assert_eq!(game.re2_clock_trace(), "118,0,8");
        game.re2.set_flag(STATUS_BANK, FG_STATUS_CLOCK, 0);
        assert_eq!(pass(&mut game), (false, None), "no bit, no clock");
        // Raised again, it starts a second anew.
        game.re2.set_flag(STATUS_BANK, FG_STATUS_CLOCK, 1);
        assert_eq!(text(&mut game), " 1^57=98");
    }

    #[test]
    fn the_end_stops_the_passes_and_starts_die_on_the_sixteenth() {
        let mut game = game("7010", 1);
        for _ in 0..30 {
            assert!(!pass(&mut game).0);
        }
        // Under a mode or a running task it shows zero and holds the room.
        game.re2.clock.counts = false;
        let zero = CountdownHud {
            text: " 0^00=00".to_string(),
            red: true,
        };
        assert_eq!(pass(&mut game), (true, Some(zero.clone())));
        game.re2.clock.counts = true;
        game.re2.clock.task_busy = true;
        assert_eq!(pass(&mut game), (true, Some(zero.clone())));
        assert!(!game.re2.flag(0, FG_SYSTEM_TIME_UP));
        game.re2.clock.task_busy = false;
        assert_eq!(pass(&mut game), (true, Some(zero)));
        assert!(game.re2.flag(0, FG_SYSTEM_TIME_UP));
        assert!(!game.re2.flag(STATUS_BANK, FG_STATUS_CLOCK));
        assert_eq!(game.re2_clock_trace(), "-1,0,0");
        for left in (0..16).rev() {
            assert!(!game.re2.clock.die);
            assert_eq!(pass(&mut game), (true, None), "only the draw");
            assert_eq!(game.re2.clock.die, left == 0);
        }
        game.re2.clock.die = false;
        for _ in 0..1000 {
            assert_eq!(pass(&mut game), (true, None));
        }
        assert!(!game.re2.clock.die, "once");
    }

    /// The pass below zero ends before `0x6897F0` is written, so a bit
    /// raised with the time already up takes a second off on each.
    #[test]
    fn a_bit_raised_below_zero_counts_on_until_the_pass_may_end_it() {
        let mut game = game("7010", 0);
        game.re2.clock.counts = false;
        for seconds in [-1, -2, -3] {
            assert!(pass(&mut game).0);
            assert_eq!(game.re2_clock_trace(), format!("{seconds},0,8"));
        }
    }

    #[test]
    fn an_extra_modes_clock_counts_up() {
        let mut game = game("3040", 0);
        game.re2.set_flag(0, FG_SYSTEM_EXTRA, 1);
        assert_eq!(text(&mut game), " 0^01=00");
        assert_eq!(text(&mut game), " 0^01=03");
        assert_eq!(text(&mut game), " 0^01=06");
        assert_eq!(text(&mut game), " 0^01=11");
        for _ in 4..30 {
            pass(&mut game);
        }
        assert_eq!(text(&mut game), " 0^02=00");
        assert_eq!(game.re2_clock_trace(), "2,1,1");
        // 11C, where the game ends, takes the door's pass back and stands.
        game.id = RoomId::parse("11C0").unwrap();
        assert_eq!(text(&mut game), " 0^02=00");
        assert_eq!(text(&mut game), " 0^02=00");
        assert_eq!(game.re2_clock_trace(), "2,0,0");
        // So does a screen's, into the second before.
        game.re2.clock.returned = true;
        assert_eq!(text(&mut game), " 0^01=96");
        assert_eq!(text(&mut game), " 0^01=96");
        assert_eq!(game.re2_clock_trace(), "1,29,29");
        // The longest time it shows.
        game.id = RoomId::parse("3040").unwrap();
        game.re2.vars[SECONDS] = 5999;
        game.re2.clock.pass = 0;
        for _ in 0..200 {
            pass(&mut game);
        }
        assert_eq!(text(&mut game), "99^59=99");
    }

    /// A setup's clock goes on from the pass it names: its first pass
    /// doesn't start the second again, and a start in room 11C doesn't take
    /// a pass back as an arrival there does.
    #[test]
    fn a_setups_clock_goes_on_from_its_pass() {
        let mut game = game("3020", 66);
        game.re2.set_flag(0, FG_SYSTEM_EXTRA, 1);
        game.set_re2_clock(28, 28);
        assert_eq!(text(&mut game), " 1^06=93");
        assert_eq!(game.re2_clock_trace(), "66,29,29");
        pass(&mut game);
        assert_eq!(game.re2_clock_trace(), "66,30,30");
        assert_eq!(text(&mut game), " 1^07=00");
        assert_eq!(game.re2_clock_trace(), "67,1,1");

        let mut game = self::game("11C0", 390);
        game.re2.set_flag(0, FG_SYSTEM_EXTRA, 1);
        game.set_re2_clock(29, 29);
        assert_eq!(text(&mut game), " 6^30=96");
        assert_eq!(game.re2_clock_trace(), "390,29,29");
        // Without it the start is an arrival, and the bit's first pass.
        let mut game = self::game("11C0", 390);
        game.re2.set_flag(0, FG_SYSTEM_EXTRA, 1);
        pass(&mut game);
        assert_eq!(game.re2_clock_trace(), "390,0,0");
    }
}
