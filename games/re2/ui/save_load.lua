-- RE 2's save and load screen: `Mem_card` (0x4C57E0) running `Card_access`
-- (0x4C58A0) a tick at a time, as Classic REbirth draws it.
--
-- The typewriter's Yes opens it in save mode (mode 0) on the hand-off's
-- sixth tick, the title's LOAD GAME in load mode (mode 1). `open` is
-- `Mem_card`'s first call: `Cardaccess_init`'s step 0 sets fade 0 to fade
-- in from black. Every `update` after it is one `Card_access` call:
--
-- | step (`pCtcb+9`) | what it does |
-- |---|---|
-- | 3 | `Cardaccess_init` waits for the fade (0x1800 a tick), then `Task_sleep(2)` skips a tick |
-- | 2 | one state a tick (below), then `Card_Mess_disp` draws |
-- | 4 | `Cardaccess_exit` fades out (0x1800 a tick); the tick after the black the screen ends |
--
-- | state | what it does |
-- |---|---|
-- | 0 | the font and the folder; then 1 |
-- | 1 | the folder's saves counted (`cnt0`), the rows `min(10, cnt0 - mode + 2)`; then 2 |
-- | 2 | the list: the paging keys (`FUN_00432670`) first, then a held direction moves the cursor every 4 ticks with the move cue (`4:4`), wrapping; decide picks the row (`FUN_00431D10`), cancel plays `4:5` and goes to 99 |
-- | 3 | the write: the ribbon and the count (the engine's write tick), the file; then 0x22 |
-- | 0x1E | the overwrite choice, as Classic REbirth patches it: left and right (edges) move it between Overwrite and Cancel with the move cue; decide on Overwrite goes to 0x1F with the decide cue; decide on Cancel, or cancel, plays `4:5` and goes back to 2 |
-- | 0x1F | as 3, the new save taking the row, whose old file is deleted once the new one is written (the original deletes it in 0x1E, before the write); then 0x20 |
-- | 0x22, 0x20 | the label types a character on each tick the timer is 0, then 4 ticks (`2:22`) or 8 after a space or `_` (`2:24`); then 0x24 (0x21 from 0x20) with the timer at 60 |
-- | 0x24, 0x21 | waits: a press, or the timer run out, goes to 0x61 |
-- | 10 | the row's file is read, for the game to start from once the screen is gone; then 0x61, or 0x62 when it can't be read |
-- | 0x62 | "Load failed." under the list until a press, which plays the move cue and goes back to 2 |
-- | 0x61, 99 | the exit |
--
-- The engine reads the work back for the trace's `sv` (`api:set("sv_*")`).
-- Classic REbirth patches the drawing, the names and the overwrite choice
-- (`oracle/re2.md`, "The save screen"): the layout here is measured from
-- the original's frames, and the overwrite is the patched one (the
-- executable's own is a three-way choice with an Update that keeps the
-- name).

local CrText = require("ui/cr_text")

local M = {}

local STATE_FONT, STATE_LIST, STATE_BROWSE, STATE_WRITE, STATE_LOAD = 0, 1, 2, 3, 10
local STATE_REVEAL, STATE_WAIT, STATE_DONE, STATE_CANCEL = 0x22, 0x24, 0x61, 99
local STATE_ASK, STATE_OVERWRITE, STATE_RETYPE, STATE_REWAIT = 0x1E, 0x1F, 0x20, 0x21
local STATE_UNSAVED, STATE_FAILED = 0x60, 0x62

local FADE_STEP, FADE_FULL = 0x1800, 0x8000

-- `Card_Mess_disp`'s places in the 320x240 layout, as Classic REbirth puts
-- them (the original's 640x480 frames halved).
local TITLE_Y = 16
-- The message window (10, 45, 300 by 156, grey 0x21 over black) is part
-- of Classic REbirth's `type00` picture, which the pack carries.
local ROW_Y, ROW_H = 0x31, 15
local BAR_X, BAR_W, BAR_H, BAR_GREY = 0x0A, 0x12C, 0x0E, 0x50
local TEXT_DY = 0
local FOOTER_Y = 0xD8
-- The footer's count has its digits in cells as wide as the widest digit,
-- which the font's own table gives every digit.
local DIGIT_W = 12
-- The text's blue, red and green: the font's own colour rows, or their colours
-- over a font without them.
local BLUE = { colour = "#1E64FF", row = 4 }
local RED = { colour = "#BA0040", row = 2 }
local GREEN = { colour = "#00C80A", row = 1 }
-- Leon's blue and Claire's red, by the save's character. The footer's name
-- (`0x4C6E30`) is always in it; a save's row (`0x4315D0`, `0x4319A0`) is
-- white for a game on EASY. Extreme Battle's are green in both.
local function name_colour(info)
    if info.level then
        return GREEN
    end
    return info.character & 1 == 1 and RED or BLUE
end
local function row_colour(info)
    return (info.level or not info.easy) and name_colour(info) or nil
end
-- The overwrite choice under the window: the question, the two answers a
-- row below it and `Cursor_disp`'s arrowhead left of the lit one.
local ASK_Y, ANSWER_Y = 0xCF, 0xDE
local ANSWER_X = { [0] = 0x38, 0xCC }
local ARROW_DX, ARROW_DY = -7, 4

-- The core bank's cues (`Snd_se_on(0x40n0000)`) and the reveal's keys
-- (`0x2220000`, `0x2240000`).
local CUE_MOVE, CUE_CANCEL, CUE_DECIDE = 4, 5, 6
local KEY, SPACE = 0x22, 0x24

-- `ScreenInput.held`'s directions.
local HELD_UP, HELD_DOWN, HELD_LEFT, HELD_RIGHT = 0x10, 0x20, 0x40, 0x80
-- Where Classic REbirth stops the name scroll: right stops at 21 on a list
-- of two rows (`save_200_scroll`'s save screen with no save,
-- `title_load_game`'s load screen with one) and at 25 on one of more, every
-- row alike (`save_200_page_few`'s three and five rows, `save_200_page`'s
-- 16); End puts it at 25 on any list.
local SCROLL_MAX, SCROLL_LONG_MAX, SCROLL_END = 21, 25, 25
local SCROLL_SHORT_ROWS = 2

local s = {}
M.state = s

local background

local function publish(api)
    api:set("sv_sub", s.sub)
    api:set("sv_step", s.step)
    api:set("sv_state", s.state)
    api:set("sv_mode", s.mode)
    api:set("sv_cursor", s.cursor)
    api:set("sv_top", s.top)
    api:set("sv_rows", s.rows)
    api:set("sv_saves", s.cnt0)
    api:set("sv_timer", s.timer)
    api:set("sv_choice", s.choice)
    api:set("sv_typed", s.typed)
    api:set("sv_scroll", s.scroll)
    api:set("sv_blink", s.blink)
    -- The saves made (`0x98EB20`'s count), which a load takes from the save.
    api:set("sv_count", s.loaded and s.loaded.saves or 0)
    api:set("sv_loaded", s.loaded and 1 or 0)
    -- Fade 0 as the original's slot stands after the tick's step: a step on
    -- from the level drawn, and left where the fade in ended until the
    -- fade out is set.
    local level, add = -0x1000, -FADE_STEP
    if s.sub == 4 and s.step == 1 then
        level, add = (s.level + FADE_STEP + 0x8000) % 0x10000 - 0x8000, FADE_STEP
    elseif s.sub == 4 then
        level, add = 0x7FFF, 0
    elseif s.level > 0 then
        level = s.level - FADE_STEP
    end
    api:set("sv_fade_level", level)
    api:set("sv_fade_add", add)
    -- `Cardaccess_init` sets fade 3 at 0, which the exit takes away, and a
    -- leave of the load screen without a load has `fg_system`'s 0x400 up
    -- from the exit's first tick, for the title's task to find.
    local leaving = s.sub == 4
    api:set("sv_fade3_level", leaving and -1 or 0)
    api:set("sv_fg_system", leaving and s.mode == 1 and s.state == STATE_CANCEL and 0x400 or 0)
    -- `Cardaccess_init` picks the game's limiter (`0x98F07A` at 2): the
    -- screen runs at the game's 30 ticks a second, in load mode too.
    api:set("game_active", true)
end

-- `FUN_00509BE0`: the characters that type with the space's timing.
local function is_space(c)
    return c == " " or c == "_"
end

-- The players of an Extreme Battle save, by `Id`.
local EXTREME = { [0] = "Leon", [1] = "Claire", [0xB] = "Chris", [0xE] = "Ada" }

-- Who a save is: its player and scenario, or in Extreme Battle its player
-- alone.
local function player_name(info)
    if info.level then
        return EXTREME[info.pl_id] or "Leon"
    end
    return (info.character & 1 == 1 and "Claire" or "Leon") .. (info.character & 2 ~= 0 and " B" or " A")
end

-- Classic REbirth's name for a save (`0x10081210`): the player and scenario,
-- the count and the wall clock's date and time
-- (`Leon A_01_2026-11-10 19^59.02`), with Extreme Battle's level after its
-- player (`Ada 2_01_...`).
function M.save_name(info, count, time)
    local name = player_name(info)
    if info.level then
        name = ("%s %d"):format(name, info.level)
    end
    local stamp = "0000-00-00 00^00.00"
    if time then
        stamp = string.format(
            "%04d-%02d-%02d %02d^%02d.%02d",
            time.year, time.month, time.day, time.hour, time.minute, time.second
        )
    end
    return string.format("%s_%02d_%s", name, count % 100, stamp)
end

-- What a row shows: a save's name with `^` back to `:`, and its `_` as
-- the `/` Classic REbirth prints for it.
local function label_of(name)
    return (name:gsub("%^", ":"):gsub("_", "/"))
end

local function newest_first(a, b)
    if a.timestamp ~= b.timestamp then
        return a.timestamp > b.timestamp
    end
    return a.name < b.name
end

-- The folder's RE 2 saves, newest first (`Card_write` sorts by the file's
-- last-write time); an RE 1 block in the same folder isn't listed. In load
-- mode the RE 2 autosaves (port-only) follow as extra rows, newest first,
-- as RE 1's load screen lists them; `cnt0` counts the saves alone.
local function list_saves(api, load)
    local saves, autosaves = {}, {}
    for _, entry in ipairs(api:saves()) do
        if entry.loadable and entry.re2 then
            if not entry.autosave then
                saves[#saves + 1] = entry
            elseif load then
                autosaves[#autosaves + 1] = entry
            end
        end
    end
    table.sort(saves, newest_first)
    table.sort(autosaves, function(a, b)
        return a.autosave < b.autosave
    end)
    local cnt0 = #saves
    for _, entry in ipairs(autosaves) do
        saves[#saves + 1] = entry
    end
    return saves, cnt0
end

-- The list's rows past the folder's own: the new file in save mode, the
-- saves (and the autosaves in load mode), the leave row.
local function total_rows()
    return s.count - s.mode + 2
end

local function start_exit()
    s.sub = 4
    s.step = 1
    s.level = 0
end

-- `FUN_00431D10`: the row under the cursor. 0 the new file, 1 a save, 4
-- the leave row, 99 nothing.
local function picked()
    local i = s.cursor + s.top
    if i == -s.mode then
        return 0
    elseif i < s.count - s.mode + 1 then
        return 1
    elseif i == s.count - s.mode + 1 then
        return 4
    end
    return 99
end

-- `FUN_00432670`'s keys, its table (`0x522074`) in order: of those newly
-- down, the first in the table is the one read.
local PAGE_UP, PAGE_DOWN, END, HOME = 1, 2, 3, 4
local PAGE_KEYS = { "key:PageUp", "key:PageDown", "key:End", "key:Home", "key:Delete" }

local function page_key(input)
    local down = {}
    for _, name in ipairs(input.keys or {}) do
        down[name] = true
    end
    for key, name in ipairs(PAGE_KEYS) do
        if down[name] then
            return key
        end
    end
end

-- The name scroll to `scroll`: kept for the next screen and, when it moves,
-- the move cue and the cursor's wait, as Classic REbirth has it.
local function scroll_to(api, scroll)
    if scroll ~= s.scroll then
        s.scroll = scroll
        api:keep("card_scroll", scroll)
        s.timer = 3
        api:core_sound(CUE_MOVE)
    end
end

-- State 2's paging keys (`FUN_00432670`), read before the pad: Page Up
-- moves the list down by half the rows shown, to its end, with the cursor
-- on the top row; Page Down up by as much, to its start, with the cursor
-- on the bottom one; neither plays a cue or waits. End and Home put the
-- name scroll at its end and at 0. Delete, the table's fifth, does nothing.
-- True when a key was taken.
local function page(api, input)
    local key = page_key(input)
    if key == PAGE_UP then
        s.top = s.top + s.rows // 2
        if total_rows() - s.rows <= s.top then
            s.top = total_rows() - s.rows
        end
        s.cursor = 0
    elseif key == PAGE_DOWN then
        s.top = s.top - s.rows // 2
        if s.top < 0 then
            s.top = 0
        end
        s.cursor = s.rows - 1
    elseif key == END then
        scroll_to(api, SCROLL_END)
    elseif key == HOME then
        scroll_to(api, 0)
    else
        return false
    end
    return true
end

local function browse(api, input)
    if s.timer ~= 0 then
        s.timer = s.timer - 1
        return
    end
    if page(api, input) then
        return
    end
    local held = input.held or 0
    if held & HELD_DOWN ~= 0 then
        s.cursor = s.cursor + 1
        if s.cursor >= s.rows then
            s.cursor = s.rows - 1
            s.top = s.top + 1
            if total_rows() - s.rows < s.top then
                s.cursor = 0
                s.top = 0
            elseif s.top < 0 then
                s.top = 0
            end
        end
        s.timer = 3
        api:core_sound(CUE_MOVE)
    elseif held & HELD_UP ~= 0 then
        s.cursor = s.cursor - 1
        if s.cursor < 0 then
            s.cursor = 0
            s.top = s.top - 1
            if s.top < 0 then
                s.cursor = s.rows - 1
                s.top = total_rows() - s.rows
            end
        end
        s.timer = 3
        api:core_sound(CUE_MOVE)
    elseif held & (HELD_LEFT | HELD_RIGHT) ~= 0 then
        -- The name scroll (`0x986384`), which a held direction keeps from a
        -- decide: 8 a step, right before left. Classic REbirth keeps it
        -- within 0 and the row's end and, when a step moves it, plays the
        -- move cue and waits as a cursor's move does; it draws nothing by
        -- it on the rows the recordings show.
        local scroll = s.scroll + (held & HELD_RIGHT ~= 0 and 8 or -8)
        -- A step right never takes the scroll back from where End left it.
        local last = total_rows() > SCROLL_SHORT_ROWS and SCROLL_LONG_MAX or SCROLL_MAX
        if last < s.scroll then
            last = s.scroll
        end
        if scroll > last then
            scroll = last
        end
        if scroll < 0 then
            scroll = 0
        end
        scroll_to(api, scroll)
        return
    elseif input.confirm or input.start then
        local row = picked()
        if row == 0 then
            s.state = STATE_WRITE
            api:core_sound(CUE_DECIDE)
        elseif row == 4 then
            api:core_sound(CUE_CANCEL)
            s.state = STATE_CANCEL
        elseif row == 1 and s.mode == 0 then
            s.choice = 0
            s.picked = s.cursor + s.top
            s.state = STATE_ASK
            api:core_sound(CUE_DECIDE)
        elseif row == 1 and s.mode == 1 then
            s.picked = s.mode + s.cursor - 1 + s.top + 1
            s.state = STATE_LOAD
            api:core_sound(CUE_DECIDE)
        end
    elseif input.cancel then
        api:core_sound(CUE_CANCEL)
        s.state = STATE_CANCEL
    end
end

-- State 0x1E: the overwrite choice, the directions' edges first.
local function ask(api, input)
    if input.left or input.right then
        -- Left wraps from 0 to 1 and right from 1 to 0: either moves it.
        s.choice = 1 - s.choice
        api:core_sound(CUE_MOVE)
    elseif (input.confirm or input.start) and s.choice == 0 then
        -- The original deletes the row's file here (`RemoveSave`), a tick
        -- before it writes the new one; `write` deletes it once the new
        -- one is written, so a write that fails loses no save.
        s.state = STATE_OVERWRITE
        api:core_sound(CUE_DECIDE)
    elseif input.confirm or input.start or input.cancel then
        api:core_sound(CUE_CANCEL)
        s.state = STATE_BROWSE
    end
end

-- State 0x60, the results' question when their save screen is left
-- without a save: left and right (edges) move between Yes (0) and No (1)
-- with the move cue; decide on Yes plays the cancel cue and leaves at once
-- (the exit's first step on this tick); decide on No, or cancel, plays the
-- decide cue and goes back to the list.
local function unsaved(api, input)
    if input.left or input.right then
        s.choice = 1 - s.choice
        api:core_sound(CUE_MOVE)
    end
    if input.confirm or input.start then
        if s.choice == 0 then
            api:core_sound(CUE_CANCEL)
            start_exit()
            return
        end
        api:core_sound(CUE_DECIDE)
        s.state = STATE_BROWSE
    end
    if input.cancel then
        api:core_sound(CUE_DECIDE)
        s.state = STATE_BROWSE
    end
end

-- Whether the save `old` is a file of its own beside the new `file`. Two
-- names that differ only in case are one file where the folder folds case,
-- and that one must stay.
local function another_file(api, old, file)
    if old:lower() ~= file:lower() then
        return true
    end
    local found = 0
    for _, entry in ipairs(api:saves()) do
        if entry.name:lower() == file:lower() then
            found = found + 1
        end
    end
    return found > 1
end

-- States 3 and 0x1F: the write. The engine takes the ribbon and raises
-- the count on the same tick; a failed write goes on as a written one, as
-- the original's does (its rollback runs only while `string` is set,
-- which the save mode's 99 and 0x61 clear). `reveal` is the state that
-- types the label: 0x22 for a new file, 0x20 for a row's, whose old file
-- (`replaced`) goes once the new one is written.
local function write(api, reveal, replaced)
    local pending = api:pending() or { character = 0, saves = 0 }
    local character = api:character()
    -- `0x98E9BC`'s low word, raised before the name is made.
    local count = (pending.saves + 1) & 0xFFFF
    s.new = {
        character = character,
        saves = count,
        stage = pending.stage,
        room = pending.room,
        easy = pending.easy,
        place = pending.place,
        pl_id = pending.pl_id,
        level = pending.level,
    }
    s.name = M.save_name(s.new, count, api:local_time())
    s.label = label_of(s.name)
    local file = s.name .. ".dat"
    local ok, err = api:save(file, true)
    if not ok then
        api:log("warning: the save was not written: " .. tostring(err))
    elseif replaced and another_file(api, replaced.name, file) then
        local removed, why = api:remove(replaced.name)
        if not removed then
            api:log("warning: the old save was not removed: " .. tostring(why))
        end
    end
    s.timer = 0
    s.typed = 0
    s.state = reveal
end

-- States 0x22 and 0x20, which Classic REbirth gives 0x22's timers; `wait`
-- is the state that follows.
local function reveal(api, wait)
    if s.timer ~= 0 then
        s.timer = s.timer - 1
        return
    end
    if s.typed < #s.name then
        s.typed = s.typed + 1
        if is_space(s.name:sub(s.typed, s.typed)) then
            s.timer = 8
            api:room_sound(SPACE)
        else
            s.timer = 4
            api:room_sound(KEY)
        end
    else
        s.state = wait
        s.timer = 0x3C
    end
end

-- State 0x62: a press goes back to the list. `SavePrintTbl` prints the
-- message on every tick the state runs, the press's too, and not on the
-- tick the read failed.
local function failed(api, input)
    if input.confirm or input.cancel or input.start then
        api:core_sound(CUE_MOVE)
        s.state = STATE_BROWSE
    end
    s.failed = true
end

local function wait(input)
    if input.confirm or input.cancel or input.start then
        s.timer = 0
        s.state = STATE_DONE
    elseif s.timer < 1 then
        s.state = STATE_DONE
    else
        s.timer = s.timer - 1
    end
end

-- One `Card_access` state.
local function step(api, input)
    local state = s.state
    s.failed = false
    if state == STATE_FONT then
        s.state = STATE_LIST
    elseif state == STATE_LIST then
        s.saves, s.cnt0 = list_saves(api, s.mode == 1)
        s.count = #s.saves
        s.rows = total_rows() < 10 and total_rows() or 10
        api:keep("card_rows", s.rows)
        api:keep("card_saves", s.cnt0)
        s.state = STATE_BROWSE
    elseif state == STATE_BROWSE then
        browse(api, input)
    elseif state == STATE_LOAD then
        -- State 10 reads the row's file into the game's work (`Load_pop`)
        -- and is done: the screen leaves as after a save, and the game
        -- starts once it is gone. Here the file is only checked, and read
        -- when the screen ends. One that can't be read any more, or isn't
        -- RE 2's now (the list holds only such files), stops in 0x62.
        local entry = s.saves[s.picked]
        local info = entry and api:save_info(entry.name)
        if info and info.re2 then
            s.loaded = entry
            s.state = STATE_DONE
        else
            s.state = STATE_FAILED
        end
    elseif state == STATE_WRITE then
        write(api, STATE_REVEAL)
    elseif state == STATE_REVEAL then
        reveal(api, STATE_WAIT)
    elseif state == STATE_WAIT or state == STATE_REWAIT then
        wait(input)
    elseif state == STATE_ASK then
        ask(api, input)
    elseif state == STATE_OVERWRITE then
        write(api, STATE_RETYPE, s.saves[s.picked])
    elseif state == STATE_RETYPE then
        reveal(api, STATE_REWAIT)
    elseif state == STATE_CANCEL and s.mode == 0 and s.ending then
        -- 99 under the results (`fg_system`'s 0x200000) asks first, No lit.
        s.state = STATE_UNSAVED
        s.choice = 1
    elseif state == STATE_UNSAVED then
        unsaved(api, input)
    elseif state == STATE_FAILED then
        failed(api, input)
    elseif state == STATE_DONE or state == STATE_CANCEL then
        start_exit()
    end
end

function M.open(api, args)
    local err
    background, err = api:picture("ui/type00")
    if not background then
        api:log("warning: no save screen background: " .. tostring(err))
    end
    for key in pairs(s) do
        s[key] = nil
    end
    s.mode = api:mode() == "load" and 1 or 0
    -- The main game's results' save for the next scenario.
    s.ending = args and args.ending or false
    s.state = STATE_FONT
    s.cursor, s.top, s.timer, s.choice, s.typed, s.count = 0, 0, 0, 0, 0, 0
    -- Static in the original, so the last screen's until this one sets
    -- them: the answers' blink and the choice it last drew, the rows shown
    -- (`0x986394`) and the folder's saves (`cnt0`), which state 1 lists,
    -- and the name scroll (`0x986384`).
    s.blink, s.blink_choice = api:kept("card_blink") or 0, api:kept("card_blink_choice") or 0
    s.rows, s.cnt0 = api:kept("card_rows") or 0, api:kept("card_saves") or 0
    s.scroll = api:kept("card_scroll") or 0
    s.saves = {}
    -- `Cardaccess_init`'s step 0: fade 0 from black, a step already taken
    -- on this tick's draw.
    s.sub, s.step = 3, 1
    s.level = FADE_FULL - FADE_STEP
    s.skip = false
    publish(api)
    api:fade(s.level >> 7)
end

function M.update(api, input)
    if s.sub == 3 then
        if s.step == 1 then
            s.level = s.level - FADE_STEP
            if s.level <= 0 then
                s.level = 0
                s.step = 2
                s.skip = true
            end
        elseif s.skip then
            -- `Task_sleep(2)`: the task sleeps through this tick.
            s.skip = false
        else
            s.sub, s.step = 2, 0
            step(api, input)
        end
    elseif s.sub == 2 then
        step(api, input)
        if s.sub == 2 and (s.state == STATE_ASK or s.state == STATE_UNSAVED) then
            -- `Card_Mess_disp` steps the answers' blink (the state word's
            -- third byte) as it draws them: 32 ticks, the first 15 lit,
            -- from the start again when the choice isn't the one it last
            -- drew (`Mwork_pc2`). Both are static, and kept for the next
            -- screen's question (`save_200_ask_twice`).
            if s.blink_choice ~= s.choice then
                s.blink_choice = s.choice
                s.blink = 0x1F
            end
            s.blink = (s.blink + 1) & 0x1F
            api:keep("card_blink", s.blink)
            api:keep("card_blink_choice", s.blink_choice)
        end
    elseif s.sub == 4 then
        if s.step == 1 then
            s.level = s.level + FADE_STEP
            if s.level >= FADE_FULL then
                s.level = FADE_FULL
                s.step = 2
            end
        else
            -- `Cardaccess_exit`'s step 2 returns without a sleep: `Mem_card`
            -- ends on this tick.
            if s.loaded then
                local ok, err = api:load(s.loaded.name)
                if ok then
                    return
                end
                api:log("warning: failed to load " .. s.loaded.name .. ": " .. tostring(err))
            end
            api:exit(s.mode == 1 and "title" or "resume")
            return
        end
    end
    publish(api)
    api:fade(s.level >= FADE_FULL and 255 or s.level >> 7)
end

-- ---------------------------------------------------------------- drawing

-- `SavePrint`, Classic REbirth's print for this screen (`ui/cr_text.lua`).
local save_width, save_print = CrText.width, CrText.print

local function centred(api, y, text, opts)
    -- A line is centred as two pixels wider than it prints.
    save_print(api, 159 - (save_width(api, text) + 1) // 2, y, text, opts)
end

-- The footer's place, by the save place (`0x98E9A7`): a typewriter's room has
-- its name, and the save between two scenarios is at its next one's start
-- (`FUN_004b73c0`'s 0xF and 0x10), which has a name of its own. An autosave
-- (port-only) is named by its room whatever place the game was at.
local function place_of(api, info)
    local start = not info.autosave and info.place and api:ui_bytes(("UI_SAVE_PLACE_%02X"):format(info.place)) or ""
    return start ~= "" and start or api:location_bytes(info.stage, info.room) or ""
end

-- Classic REbirth's name for a save in the footer (`0x10080FC0`): the
-- player and scenario, or Extreme Battle's player and level.
function M.footer_name(info)
    local name = player_name(info)
    return info.level and ("%s EX%d"):format(name, info.level) or name
end

local function draw_footer(api, info)
    if not info then
        return
    end
    local name = M.footer_name(info)
    local place = place_of(api, info)
    local slash = api:text_width("/")
    local w1 = api:text_width(name)
    local w2 = 2 * slash + 2 * DIGIT_W + api:glyphs_width(place)
    local x = (320 - w1 - w2) // 2
    api:text(x, FOOTER_Y, name, name_colour(info))
    x = x + w1
    api:text(x, FOOTER_Y, "/")
    x = x + slash
    -- The count's two digits, each centred in a cell.
    for digit in string.format("%02d", info.saves % 100):gmatch(".") do
        api:text(x + (DIGIT_W - api:text_width(digit) + 1) // 2, FOOTER_Y, digit)
        x = x + DIGIT_W
    end
    api:text(x, FOOTER_Y, "/")
    api:glyphs(x + slash, FOOTER_Y, place)
end

-- `Cursor_disp`: the debug print's `&`, a 6 by 9 arrowhead in three
-- greys, as the frames have it.
local function draw_arrow(api, x, y)
    for row = 0, 8 do
        local n = row < 5 and row or 8 - row
        api:fill_rect(x, y + row, n + 2, 1, 57, 49, 74)
        if n > 0 then
            api:fill_rect(x + 1, y + row, n - 1, 1, 206, 206, 189)
            api:fill_rect(x + n, y + row, 1, 1, 115, 115, 107)
        end
    end
end

local function draw_ask(api)
    centred(api, ASK_Y, "Proceed to overwrite this save file?")
    save_print(api, ANSWER_X[0], ANSWER_Y, "Overwrite", s.choice == 0 and GREEN or nil)
    save_print(api, ANSWER_X[1], ANSWER_Y, "Cancel", s.choice == 1 and GREEN or nil)
    if s.blink < 0xF then
        draw_arrow(api, ANSWER_X[s.choice] + ARROW_DX, ANSWER_Y + ARROW_DY)
    end
end

-- State 0x60's question, its answers placed as the frames have them
-- (`result_claire_b_bonus`).
local UNSAVED_X = { [0] = 93, 177 }

local function draw_unsaved(api)
    centred(api, ASK_Y, "Leave without saving?")
    save_print(api, UNSAVED_X[0], ANSWER_Y, "Yes", s.choice == 0 and GREEN or nil)
    save_print(api, UNSAVED_X[1], ANSWER_Y, "No", s.choice == 1 and GREEN or nil)
    if s.blink < 0xF then
        draw_arrow(api, UNSAVED_X[s.choice] + ARROW_DX, ANSWER_Y + ARROW_DY)
    end
end

-- `SavePrintTbl(2)`: the executable's third message, "failed to load" in
-- Japanese. Classic REbirth's table has its English third and fourth the
-- other way round, so its screen says "Save failed." here; the words are
-- its fourth's, which are what the executable means.
local function draw_failed(api)
    centred(api, ASK_Y, "Load failed.", GREEN)
end

function M.draw(api)
    api:clear()
    if background then
        api:draw_background(background, 0, 0, 255, 255, 255)
    end
    -- `Card_Mess_disp` draws after each state but the exit; states 0, 1,
    -- 0x61 and 99 draw nothing over the window.
    local state = s.state
    if s.sub ~= 2 or state == STATE_FONT or state == STATE_LIST or state == STATE_DONE or state == STATE_CANCEL then
        return
    end
    centred(api, TITLE_Y, s.mode == 1 and "Load" or "Save")
    -- A new file's label types in the first row with no bar; an
    -- overwritten row's types in its own row, under the bar.
    local typing = state == STATE_WRITE or state == STATE_REVEAL or state == STATE_WAIT
    local retyping = state == STATE_RETYPE or state == STATE_REWAIT
    for row = 0, s.rows - 1 do
        local i = row + s.top
        local y = ROW_Y + row * ROW_H + TEXT_DY
        if i == 0 and s.mode == 0 then
            if typing then
                if s.label then
                    centred(api, y, s.label:sub(1, s.typed), row_colour(s.new))
                end
            else
                centred(api, y, "Create New")
            end
        elseif i <= s.count - s.mode then
            local entry = s.saves[i + s.mode]
            if retyping and i == s.picked then
                centred(api, y, s.label:sub(1, s.typed), row_colour(s.new))
            elseif entry then
                centred(api, y, label_of(entry.base), row_colour(entry))
            end
        else
            centred(api, y, "Exit")
        end
    end
    if not typing then
        -- The bar is added over its row's text.
        api:fade_tile(1, BAR_GREY, BAR_X, ROW_Y + s.cursor * ROW_H, BAR_W, BAR_H)
    end
    if s.failed then
        draw_failed(api)
    end
    if typing then
        if state ~= STATE_WRITE then
            draw_footer(api, s.new)
        end
    elseif retyping then
        draw_footer(api, s.new)
    elseif state == STATE_ASK then
        draw_ask(api)
    elseif state == STATE_UNSAVED then
        draw_unsaved(api)
    elseif state ~= STATE_OVERWRITE and state ~= STATE_FAILED then
        local i = s.cursor + s.top
        if i > -s.mode and i <= s.count - s.mode then
            draw_footer(api, s.saves[i + s.mode])
        elseif i == s.count - s.mode + 1 then
            centred(api, FOOTER_Y, s.mode == 1 and "Do not load" or "Do not save")
        end
    end
end

return M
