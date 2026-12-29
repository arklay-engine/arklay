---@meta arklay.script

-- Driver scripts: the programs `arklay script FILE` runs.
--
-- This file is the source of the "Driver scripts" page of the
-- documentation, and a LuaLS definition file for linting and completion in
-- an editor. `arklay mod lua-types --out DIR` writes every definition file
-- the engine ships; add DIR to your editor's `workspace.library`.
--
-- Doc comments (`---`) are the documentation. A `-- #` line starts a group
-- on the page; plain comments like this one are not published.

---A driver script is a Lua program that runs the engine step by step: it
---opens a game pack, boots a session, holds buttons, advances ticks and reads
---or writes the game state between them. It is the way to automate arklay,
---for tests and for agents, without a command-line flag for every case.
---
---```sh
---arklay script check.lua            # with a window showing every tick
---arklay script --headless check.lua # no window: CI, SSH, agents
---arklay script --headless - < check.lua
---arklay script --headless check.lua 106 30   # arg[1], arg[2]
---```
---
---```lua
---load_game_pack("re1")
---load_room(arg[1] or "106")
---hold("forward")
---tick(30)
---release()
---local x, y, z = game:player_pos()
---print(json({ room = game:room(), pos = { x, y, z }, health = game:health() }))
---capture("after.png")
---```
---
---## How a run behaves
---
---- **The script is the program.** Nothing happens until the script calls
---  for it, and the run ends when the script returns.
---- **One tick is one app update**: a fixed 30 Hz tick while a room
---  plays, a 16 ms step on a UI screen.
---- **Deterministic.** The game options of the user's `arklay.toml` are
---  ignored, and the run options are the oracle runs' unless the script sets
---  them in [`load_game_pack`](#load_game_pack). A `--headless` run also
---  ignores the installed mods; a windowed run layers them (an HD pack, say)
---  as a normal launch does, unless `user_mods = false`. No
---  audio device opens and no film plays. In-game saves go to a scratch
---  directory that is removed at the end of the run, unless `save_dir` names
---  one.
---- **Window or headless.** By default a window shows every tick at the
---  game's own pace. It opens as a normal launch's does, with the renderer
---  and window options of `arklay.toml` (the frame keeps the 4:3 shape traces
---  and captures compare against), and the host keys work: F2/F3 the game
---  speed, F4 the render mode, F6 the debug overlay, F8 and Alt+Enter the
---  window, F12 a screenshot. Escape opens the in-game menu (its options
---  included), F1 the debug menu and F9 the return-to-title prompt; while one
---  is up the script's [`tick`](#tick) waits, a running bot is suspended, and
---  the player drives it. The window's other keys and pads are ignored, so a
---  run nobody opens a menu in plays the ticks a `--headless` run plays.
---  The window's own warnings (a renderer falling back to software, an
---  option not saved) are printed but never fail a strict run. Closing the
---  window, or Quit in the in-game menu, ends the run as `exit(0)` does.
---  Where no window can open, the run fails
---  and says to pass `--headless`.
---- **Output.** Only [`print`](#print) writes to stdout. Engine messages and
---  warnings go to stderr.
---- **Errors are strict.** A Lua error, a failed engine call (a missing pack,
---  a bad room id) or an engine warning raised during a call fails the run
---  with exit status 1 and the error on stderr. [`strict(false)`](#strict)
---  lets warnings through; [`exit`](#exit) ends the run with a status of its
---  own. `--timeout SECONDS` fails a run that takes too long.
---- **Sandbox.** The base, `string`, `table`, `math` and `utf8` libraries
---  load; `io`, `os`, `package` and `debug` do not, and `dofile`, `loadfile`,
---  `load` and `collectgarbage` are removed. The engine calls below are the
---  only file access. The state may allocate up to 256 MiB.

-- # Globals

---### `arg`
---
---The script's arguments: `arg[0]` is the script's path (or `stdin`), and
---`arg[1]`, `arg[2]`, ... are the arguments after it on the command line.
---
---### `game`
---
---The running session's game state: the [hook API](hooks.md#HookApi) the
---mod hooks get as `api`, called the same way (`game:flag_get(0, 5)`,
---`game:give_item(0x0F)`, `game:player_pos()`).
---
---Call it with a colon: `game.flag_get(0, 5)` is an error. Calling it with
---no session running is an error too.
---
---Calls change the live state, and the player follows a position or angle
---a call wrote. Between a boot and the first tick, edits author the booted
---state: the first `tick` (or a `save_game` or
---`capture` before it) reruns the room's init scripts once if the edits
---changed the RE 2 flags or random stream. The getters (`room`,
---`player_pos`, `flag_get`, ...) do not count as edits.

---@type string[]
arg = {}

---@type HookApi
game = {}

-- # Booting

---Open a game pack, replacing any open one. A session starts with a boot
---call after it.
---A converted pack that this build would convert differently (its
---conversion revision or the fingerprint of the scripts and texts it packs
---isn't this build's, or is missing), as the launcher marks it stale, prints
---a warning, not counted for `strict`: it plays its own scripts.
---
---```lua
---load_game_pack("re2.akpak", { difficulty = "hard", mods = { "mods/hd.akpak" } })
---```
---@param path string The game pack: the id of an installed pack (`"re1"`, `"re2"`), found under the data roots' `games/` folders as the launcher finds it, or a path to an `.akpak`.
---@param options? { mods?: string[], user_mods?: boolean, language?: string, save_dir?: string, quick_turn?: boolean, tactical_reload?: boolean, authentic?: boolean, auto_aim?: boolean, blood?: boolean, difficulty?: "normal"|"easy"|"hard", arrange?: boolean, title_special?: integer, title_gallery?: integer[], title_extreme?: integer[], title_seed?: integer, title_keys?: { keys: string, pad: string } } `mods` are the mod layers to apply in order (none by default); `user_mods` also layers the user's installed mods under them, as `arklay.toml` selects them for a normal launch (default: on with a window, off with `--headless`); `language` the pack language to use; `save_dir` where in-game saves go (default: a scratch directory removed at exit). The rest are the run options: all off by default except `auto_aim` and `blood`, and `difficulty` defaults to `normal`. `title_special` is RE 2's config.ini `SPECIAL`, which picks the extras the title's SPECIAL shows (0 EXIT alone, 1 GALLERY, 2 or 3 EX.BATTLE, 4 to 7 the 4th Survivor, anything else all of them, To-fu too; default 15). `title_gallery` is its `GALLERY0` to `GALLERY4`, five 32-bit words of what play has opened in the gallery (default: all of it). `title_extreme` is Extreme Battle's records, its `ExFlag` and `ExTime00` to `ExTime22`: ten 32-bit words, the characters and the levels that have a record, then each level's three times in seconds (default: none). `title_seed` is the first value, of 32 bits, of the generator RE 2's title picks Leon or Claire with for its film and its attract demo: Claire when the value's top bit is set, and each later pick from `value * 5 + 0x19573BA7` (default: from the clock, as the original's). `title_keys` is its `KeyDef` and `JoyDef_Emulated`, the keys and the pad's buttons the option screen's KEYCONFIG page lists: each line's value as config.ini has it, 32 and 128 bytes in hex (default: the executable's own defaults). An unknown key is an error.
function load_game_pack(path, options) end

---Boot a room directly, like `arklay --game PACK --room ROOM`: a fresh game state
---with the player at the room's entry.
---@param room string Three hex digits: the stage digit plus the room, e.g. `"106"`; RE 2's letter stages are A-G, e.g. `"G01"`.
---@param options? { player?: integer, mansion2?: boolean } `player` is the digit (`0`-`9`) that selects the RDT variant (default 0); `mansion2` boots a mansion room on its second visit.
function load_room(room, options) end

---Start a new game through the session flow, like `--ui game`: the
---new-game items, flags and health, and the start room or `room`.
---@param options? { character?: integer, room?: string, player?: integer, mansion2?: boolean, interactive?: boolean } `character` is `0` Chris/Leon or `1` Jill/Claire (RE 2: `2`/`3` for scenario B); `room` boots straight into that room instead of the start room, with `player` (default: the character) and `mansion2` as in `load_room`. By default the boot is the traced one, as the original's record has it: the room-set event pass and the entry fade run on the first tick. `interactive` boots as the game window's new game does instead, with the player placed at the room's spawn straight away.
function new_game(options) end

---Continue from a save block (`savedatN.dat`), like `--load FILE`.
---@param path string
function load_save(path) end

---Settle the booted state on the first tick as an authored one, though no
---`game` call edited it: the player is set from the game state and, in an
---RE 2 room, the head is placed where the idle's first frame puts it, as the
---original's `--warp` start has it. For a setup that leaves the boot as it is
---but must start like one that edits it. Only between a boot and its first
---tick (or a `save_game` or `capture` before it).
function mark_authored() end

---Open the title screen, as the game shows it after its logos, with no
---films. A game the title starts is a session like any other; `game` calls
---need one.
---@param options? { boot: boolean? } `boot`: open it as the game's boot does: a title that runs the boot itself shows what the game shows before its title (RE 2's warning).
function open_title(options) end

---Open ending `id`'s RESULT screen, as the game shows it after the ending
---films, with no films: a no-save first run with a zero clear time, like the
---reference's `--test-ending` boot. The sequence then runs as the game's does,
---through the epilogue (endings 6 and 7) to the next-cycle save. RE 1 only.
---@param id integer The ending, 1-7.
---@param options? { character?: integer } `character` is `0` Chris (the default) or `1` Jill.
function open_ending(id, options) end

-- # Input

---The buttons are `up` (or `forward`), `down` (or `backward`), `left`, `right`, `confirm` (or `action`, `cross`), `cancel`
---(`circle`), `run`, `aim` (`square`), `fire`, `start` (`inventory`),
---`page_left` (`l1`), `page_right` (`r1`), `f9` (`return_title`) and `lock`
---(the pad's bit 4, which no binding raises: RE 2 switches target on it while aiming), plus
---`back` for `down`, and every other action by its `[bindings]` name (`quick_turn`, `reload`, `map`, `weapon_next`,
---...). An unknown name is an error.

---Hold buttons from the next tick on, until they are released.
---
---```lua
---hold("forward", "run")
---tick(40)
---release()
---```
---@param ... string
function hold(...) end

---Release held buttons; with no names, release them all.
---@param ... string
function release(...) end

---Hold buttons for the next tick only. A button pressed on two ticks in a
---row is one long press: tick once between two presses of the same button.
---@param ... string
function press(...) end

---Press a physical key or gamepad source for the next tick only, by its
---`[bindings]` source name (`key:Q`, `pad:y`), as a screen that binds keys
---reads it ([`input.keys` and `input.buttons`](screen.md#ScreenInput)): RE 2's
---KEYCONFIG page binds it to the row under its cursor. It drives no action,
---whatever the key is bound to. A reserved input (F1, F9) or a mouse button
---is an error.
---@param name string
function press_key(name) end

---Replace the held buttons with a raw key word (the engine's key bits).
---@param word? integer The new held word; nil leaves it.
---@return integer previous The held word before the call.
function pad(word) end

-- # Time

---Advance the game: one app update per tick, with the buttons held now.
---@param count? integer Ticks to run (default 1).
function tick(count) end

---Tick until `condition` returns true, checking it before each tick. It is
---an error if the condition still fails after `max` ticks.
---
---```lua
---tick_until(function() return game:room() == "107" end, 300)
---```
---@param condition fun(): boolean
---@param max integer
---@return integer ticks The ticks it took (0 when the condition already held).
function tick_until(condition, max) end

---The app's current screen: `play` while a game session runs, else
---`title`, `select`, `load`, `save`, `movie`, `ending`, `epilogue`, or
---`none` before a pack is open or a session or screen booted.
---@return string
function mode() end

-- # The bot

---A pack's bot is the `bot/**.lua` route of one of its mod layers (the
---checked-in one is `mods/bot`): it plays the game through the pad, as a
---player does. A driver script attaches it to a booted session and lets it
---play; `mods/bot/routes/` holds one script per route through the game.
---
---```lua
---load_game_pack("re1.akpak", { mods = { "mods/bot" }, quick_turn = true })
---new_game({ character = 1 })
---local run = bot_run({ params = { richard = "leave" }, max_ticks = 400000 })
---print(json(run.score))
---```
---
---While a bot is attached and still playing, it owns the pad: `hold` and
---`press` do nothing until it ends its run. A scene it skips runs to its
---end in one tick, so the run is the same with a window and without. A
---headless run draws no frames while the bot is attached (`capture` still
---draws the one it writes). The bot's log (`[bot] tick ...`) goes to stderr.
---The bot is the default-on `bot` build feature: in a build without it,
---every `bot_*` call fails.

---Attach the pack's bot to the running session. It plays from the next
---`tick` on, until it ends its run (see [`bot_finished`](#bot_finished)).
---@param options? { params?: table<string, string>, risk?: number, seed?: integer, goal_room?: string, invincible?: boolean, log?: boolean, memory?: string, remember?: table<string, string> } `params` are the story decisions to take, by name (the pack's `params/<game>.xml` declares them; an unknown name or value is an error); `risk` is how much danger the planner accepts, `0..=1` (default 0.25); `seed` varies the game's random stream, the same in every run with that seed (default: the game's own stream); `goal_room` ends the run on entering that room (e.g. `"20D"`); `invincible` turns on the INVINCIBLE cheat, to time a route without deaths; `log = false` drops the bot's log; `memory` is a file an earlier run wrote with [`bot_memory`](#bot_memory): the bot starts where that run stood, with what it had learned and planned (use it with [`load_save`](#load_save) of a save written at the same moment, to play on from the middle of a game); `remember` are notes to put in the bot's memory before its first tick, as its own `bot:remember` does (the checked-in bot reads `head_for`, a room to walk to first). An unknown key is an error.
function bot_start(options) end

---Whether the attached bot's run has ended: the bot finished (the game is
---completed, its goal room is entered, or it is stuck) or the player died
---with no save to load.
---@return boolean finished
---@return string? reason The bot's own reason, when the run has ended.
function bot_finished() end

---The attached bot's report so far, as `bot_run`'s `stats` writes it. `score`
---holds what a playthrough is judged by: `completed` and the `ending` (the
---game's rows 1 to 7, once the escape completed the game), `ticks`,
---`game_time` (the game's clear time, `h:mm:ss`), `hits` (health drops of
---more than 2), `deaths`, `room_loads`, and `compute`, the bot's cost per
---tick in microseconds (`min_us`, `avg_us`, `p99_us`, `max_us`, and
---`over_ms`, the ticks over 1, 4, 8, 16 and 33 ms). The rest is the detail:
---`outcome`, `finish_reason`, `room_path`, `health`, `combat`, `movement`,
---`menu`, `activity`, `room_hits` and more.
---@return table report
function bot_stats() end

---Write where the attached bot stands to a file, for `bot_start`'s
---`memory`: what it has learned (the rooms, doors and items it has seen,
---what it took and pressed, the notes it keeps) and what it has planned
---(the route's own state, as data: a job running at that moment loses its
---callbacks, so write it where no job spans the moment, such as a room
---change). With a [`save_game`](#save_game) at the same moment it is a
---point a later run can play on from.
---@param path string
function bot_memory(path) end

---Whether a story flag became set at any tick of the attached bot's run,
---whatever cleared it later: the scenes the run reached. The report lists
---them all as `story.scenario` and `story.common`.
---@param bank integer `0` scenario or `1` common.
---@param bit integer
---@return boolean
function bot_story(bank, bit) end

---Attach the bot as [`bot_start`](#bot_start) does and tick until its run
---ends or `max_ticks` ticks have run.
---@param options? { params?: table<string, string>, risk?: number, seed?: integer, goal_room?: string, invincible?: boolean, log?: boolean, memory?: string, remember?: table<string, string>, max_ticks?: integer, stats?: string } `bot_start`'s options, and: `max_ticks`, the tick budget (default 100000; a whole game takes about 200000); `stats`, a file to write the report to as JSON.
---@return table report The report of [`bot_stats`](#bot_stats); its `outcome` is `finished`, `death` (dead with no save) or `max_ticks`.
function bot_run(options) end

-- # Output

---Write the arguments to stdout, separated by tabs, with a newline: the
---base library's `print`, on the only stream the script owns.
---@param ... any
function print(...) end

---Encode a value as JSON. A table with only the keys `1..n` is an array,
---any other an object with sorted keys; an empty table is `[]`. Functions
---and userdata have no JSON form.
---@param value any
---@return string
function json(value) end

---Write the current frame as a PNG, or a BMP when `path` ends in `.bmp`.
---Returns whether the picture is whole. It isn't when `draw_ticks(false)` was
---on for the last tick, or for the tick whose frame this one still shows (the
---ticks after a camera cut can hold the frame before it).
---@param path string
---@return boolean
function capture(path) end

---Draw each tick's frame while a trace runs (the default), or leave out the
---drawing of the ticks that follow, which is most of their time. The game and
---the trace are the same either way, but for the trace's frame hash (`f`),
---which is 0 on a tick that isn't drawn. Turn it on again before a tick whose
---frame `capture` is to write.
---@param on? boolean Default `true`.
function draw_ticks(on) end

---Write the session's state as a save block (`savedatN.dat`), which
---`load_save` and `--load` read back.
---@param path string
function save_game(path) end

---The original RE 2's save image of the session's state: the 2048 bytes
---its save screen writes to a `.BIOHAZARD2` file on a save's write tick
---(`Save_push` and the save work at `0x98E79C`), built over the scenario's
---record of the pack's `INIT_TBL.DAT`, as a new game starts it (an
---error when the pack has no such record, or the session isn't RE 2). With
---`reference`, the path of such a file, it also compares the two under the
---image's mask (the regions arklay doesn't hold, such as the play clock)
---and returns the unmasked regions that differ.
---
---```lua
---local image, differ = re2_save_image("Leon A_01_....BIOHAZARD2")
---local count = image:byte(0x221) | image:byte(0x222) << 8 -- the save count
---for _, d in ipairs(differ) do print(d.region, d.offset, d.ours, d.theirs) end
---```
---@param reference? string
---@return string image The 2048 bytes.
---@return { region: string, offset: integer, ours: string, theirs: string }[]? differ With `reference`: each region that differs, by name, with the offset of its first differing byte and both images' bytes from there to its last, in hex; empty when the two match.
function re2_save_image(reference) end

---The session's save folder read back with the engine's own reader, a row a
---file in name order. A row is `{ name, count }` for an RE 2 save whose RE 2
---trailer parses and applies (a supported older layout does), with `count`
---its save count; `{ name, error }` for any other file. `references` maps a
---save count to an original's `.BIOHAZARD2` file: a save of that count also
---gets `differ`, the regions where the image of the game it holds (as a load
---applies it) differs from that file under the image's mask, as
---[`re2_save_image`](#re2_save_image) returns them.
---@param references? table<integer, string>
---@return { name: string, count?: integer, error?: string, differ?: { region: string, offset: integer, ours: string, theirs: string }[] }[]
function re2_saves(references) end

---Start writing the oracle trace (`oracle/trace-v1.md`) to `path`: one line
---per gameplay tick from the next tick on. A trace already running is closed first.
---
---A trace started on a screen outside play (after [`open_title`](#open_title))
---is a screen trace instead: a line every tick, in the screen format (the
---title's state and its sounds) while a screen is up and in the game's
---format once the title starts a game.
---@param path string
---@param options? { all_frames?: boolean, sound?: boolean, voice_ticks?: integer[], sound_wav?: string, film_pads?: integer[], mono?: boolean } `all_frames` also traces the frames of a door transition and the death screen. `sound` runs the session as the game plays with a sound device, to compare with recordings of the original made with sound: an RE 2 door holds the next room's load for the music. `voice_ticks` holds each RE 2 voice line for the ticks the list gives, one number a line in the order the lines play, instead of the line's own length: with sound the original ends a line by DirectSound's clock, so its length in ticks follows the recording's pace. `sound_wav` captures the session's mix to a stereo WAV at 22050 Hz at this path, written when the trace closes: each tick mixes the time it takes when played (33 ms, a door's frame 16 ms; in RE 2 only the frames of the door's own animation, and none of Extreme Battle's door), and `<path minus extension>.ticks` gets a line per traced tick, the tick and the capture's length in seconds after it, to line the WAV up with the original's capture; the capture is the session's the trace starts on, kept through its hand-over to RESULT or the title, and a later session adds nothing to it. `film_pads` turns RE 2's room films on, for a recording of the original made with the films on: each film, in the order they play, ends in no traced tick without being decoded, over the list's next count of the film's own `Pad_set`s, which step the pad's repeat with nothing held (the recorder's `ref.log` says how many each film took); they begin with the trace, which no room's init asks a film of. `mono` puts the option screen's speaker mode on MONO (`false`: on STEREO) before the trace starts, for a recording of the original made with config.ini's `SoundChannels` at 1; the run keeps it. `sound_wav` and `film_pads` need a game session and apply to it. `sound` and `voice_ticks` apply to the game session, or, given while a screen is up (RE 2's title), to the game that screen starts next: a new game, a load, a demo or an extra mode's game, `voice_ticks` from its first line. They go with the trace (but a sound device, once a game has it, stays with that game, as one given in play does): the lines it hasn't reached when it stops (or another trace starts) play their own lengths, and a game the script starts itself (`new_game`, `load_room`, `load_save`), or a screen it opens, takes none a screen's trace held. Without `sound` or `sound_wav`, and with no mixer from an earlier `sound_wav` trace, an RE 1 voice line holds no script wait while the trace runs, as in the reference's oracle runs, whose sound is silenced: a scene paced by its line then plays as there (10A's upstairs radio call leaves Chris in its scripted animation), and `sound = true` keeps the pacing. With no trace a headless line holds the wait for its own length.
function trace_start(path, options) end

---The lines the running trace has written: the gameplay ticks traced so
---far. A tick that runs a door transition's frames or the death screen
---writes none unless the trace has `all_frames`.
---
---```lua
---trace_start("room.trace")
---while trace_ticks() < 600 do tick() end
---```
---@return integer? ticks `nil` when no trace is running.
function trace_ticks() end

---Close the running trace. The run closes it at the end too.
function trace_stop() end

-- # Control

---Fail the run on engine warnings (the default), or let them through. A
---warning fails the engine call that raised it, with the first warning's
---text.
---@param on? boolean Default `true`.
function strict(on) end

---End the run now with an exit status. A `pcall` around it cannot catch it.
---@param code? integer `0..=255`; default 0.
function exit(code) end
