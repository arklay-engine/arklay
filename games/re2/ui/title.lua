-- RE2's title screen, as the original runs it: `Title` (0x5035B0) and the
-- steps it calls, `Title_init` (0x5038B0) and `Title_main` (0x503A20) with the
-- menu (`Title_sel_menu`, 0x504060), the words (`Moji_*`) and the logo
-- (`move_and_display_title_image`, 0x5065C0). Each tick runs what the
-- original's task 0 runs in one: the pad's repeat (`Pad_set`), the step, the
-- draw, and then the fade (`System_trans`).
--
-- The art is the original's (`ui/title/` in the pack): the background
-- `Title_bg.adt` and the three TIMs of `tmoji.bin`, uploaded as textures 0x12
-- (the menu's words), 0x13 and 0x14 (the logo's pieces). The words' places,
-- sizes and sheet rects are the executable's table at 0x5407D0.
--
-- The state keeps the executable's variables under their own numbers, so the
-- oracle's `ti`, `tlogo` and `tfade` fields compare one for one; the engine
-- reads them back with `api:set` (`publish` below).
--
-- What each row leads to: LOAD GAME takes the confirm's white flash and fade
-- and opens the load screen; ORIGINAL MODE and ARRANGE MODE lead to the
-- new-game choice (`ui/char_select.lua`); SPECIAL slides up to the extras
-- config.ini's `SPECIAL` opens (`args.special`, 15 by default), where 4TH
-- and TO-FU fade to their own title (`title_mv_state` 3 and 4, with
-- `title_o.adt`, `title_o2.adt` and the logos `spy_logo.tim` and
-- `tofulogo.tim` as texture 0x15) whose START starts that mode's game and
-- whose EXIT goes back to `Title_init`, EX.BATTLE fades to Extreme
-- Battle's title (`title_mv_state` 5 and 6, with `extitle.adt` and the logo
-- `extitle1.adt` as texture 0x16) with its level page, whose START runs
-- the character's choice (`ui/exbattle.lua`, a task the title sleeps
-- under) and then starts Extreme Battle's game, GALLERY
-- opens its character's choice (page 7), whose confirm fades to the
-- gallery (`ui/gallery.lua`), a task the title sleeps under until its
-- EXIT, with config.ini's `GALLERY0` to `GALLERY4` (`args.gallery0` to
-- `args.gallery4`, everything opened without them); OPTION fades out into the
-- option screen, which runs here as a task of its own ("the option screen"
-- below) and gives the title back at `Title_init`. An idle title fades into
-- the attract demo after 0x708 ticks.
--
-- From the game's boot (`M.on_boot`) the title starts 189 ticks before
-- `Title_init`, with the warning's picture and the title's film ("the
-- boot" below).
--
-- args.folder_saves: a registered save screen lists the whole save folder.
-- args.rnd: `Rnd`'s state as play left it (0x988610), which the gallery's
-- models draw from; the boot's seed without it (from the boot itself, 0
-- until `Init_main` seeds it).

local CrText = require("ui/cr_text")
local Prologue = require("ui/prologue")
local Gallery = require("ui/gallery")
local ExBattle = require("ui/exbattle")
local ExResult = require("ui/ex_result")

local M = {}

-- Raw pad bits (`Pad_set`'s left column) and the mapped keys the title reads.
local PAD_UP, PAD_DOWN, PAD_LEFT, PAD_RIGHT = 0x1000, 0x4000, 0x8000, 0x2000
local PAD_START = 0x0800
local PAD_CONFIRM, PAD_CANCEL = 0x0080, 0x0040
local KEY_CONFIRM, KEY_CANCEL = 0x1000, 0x2000

-- `Snd_se_on`'s core-bank cues: 0x4000000 and 0x4010000 (the confirm's two),
-- 0x4040000 the cursor, 0x4050000 the cancel and 0x4060000 the decide.
local SE_CONFIRM_A, SE_CONFIRM_B, SE_CURSOR, SE_CANCEL, SE_DECIDE = 0, 1, 4, 5, 6

-- The words' table (0x5407D0): x, y, w, h, u, v and the blend, per entry.
local MOJI = {
    [0] = { 81, 123, 160, 15, 48, 29, 1 },
    { 32, 139, 256, 10, 0, 18, 1 },
    { 32, 154, 256, 16, 0, 207, 1 },
    { 32, 171, 170, 13, 0, 97, 1 },
    { 112, 187, 96, 16, 80, 44, 1 },
    { 40, 151, 128, 13, 0, 110, 1 },
    { 168, 151, 128, 13, 128, 110, 1 },
    { 32, 173, 256, 13, 0, 123, 1 },
    { 40, 173, 128, 13, 0, 138, 1 },
    { 40, 151, 128, 28, 0, 164, 1 },
    { 168, 151, 128, 16, 128, 164, 1 },
    { 32, 179, 144, 15, 0, 192, 1 },
    { 176, 179, 112, 15, 144, 192, 1 },
    { 32, 179, 86, 12, 170, 97, 1 },
    { 32, 172, 256, 13, 0, 151, 1 },
    { 32, 192, 256, 13, 0, 123, 1 },
    { 32, 211, 256, 13, 0, 62, 0 },
    { 100, 40, 75, 40, 0, 0, 1 },
    { 25, 80, 128, 56, 0, 40, 1 },
    { 153, 80, 128, 56, 0, 96, 1 },
    { 281, 80, 12, 56, 0, 152, 1 },
    { 150, 20, 128, 200, 128, 0, 1 },
    { 22, 76, 128, 80, 0, 0, 2 },
    { 150, 76, 128, 80, 0, 80, 2 },
    { 278, 76, 23, 80, 0, 160, 2 },
    { 82, 150, 160, 15, 48, 29, 1 },
    { 32, 168, 256, 13, 0, 151, 1 },
    { 32, 184, 256, 16, 0, 221, 1 },
    { 32, 203, 256, 13, 0, 123, 1 },
    { 0, 8, 256, 88, 0, 0, 1 },
    { 184, 8, 256, 88, 0, 88, 1 },
    { 0, 8, 256, 88, 0, 0, 1 },
    { 184, 8, 256, 88, 0, 88, 1 },
    { 96, 172, 32, 16, 64, 239, 1 },
    { 144, 172, 32, 16, 112, 239, 1 },
    { 192, 172, 32, 16, 160, 239, 1 },
    { 32, 195, 256, 13, 0, 123, 1 },
    { 104, 151, 48, 12, 0, 32, 1 },
    { 168, 151, 56, 12, 0, 44, 1 },
    { 123, 132, 74, 12, 170, 96, 1 },
}
local LICENSE = 16
local LOGO = 22

-- The menu's rows (`Title_sel_menu`'s cursor): LOAD GAME, ORIGINAL MODE,
-- ARRANGE MODE, SPECIAL and OPTION.
local ROW_LOAD, ROW_ORIGINAL, ROW_ARRANGE, ROW_SPECIAL, ROW_OPTION = 0, 1, 2, 3, 4

-- Pages of the menu (`0x691B82`): 0 the rows, 1 to 7 the choices below them;
-- 4 is the confirm's way out.
local MENU_ROWS, MENU_OUT, MENU_GALLERY = 0, 4, 7

-- `fg_system`'s bits the title reads or sets.
local FG_REPEAT = 0x80000000
local FG_ARRANGE = 0x40
local FG_FROM_LOGO = 0x2
local FG_EASY = 0x20
local FG_NEW_GAME = 0x20000
-- Up while the load screen has loaded nothing (`Title_main_load`).
local FG_NO_LOAD = 0x400
-- The 4th Survivor's and To-fu's modes (8, and 1 with it for To-fu), and
-- Extreme Battle's.
-- `fg_status`'s Extreme Battle flag (1:17) is `FS_EXTREME`. Extreme
-- Battle's title is `ex` below.
local FG_EXTRA, FG_EXTREME, FS_EXTREME = 0x8, 0x1000000, 0x4000
local ex = {}

local s
local pages

local function u8(v)
    return v & 0xFF
end

local function i16(v)
    v = v & 0xFFFF
    return v >= 0x8000 and v - 0x10000 or v
end

local function new_state()
    return {
        -- Task 0's init step (+8) and sub-step (+9).
        init = 0,
        sub = 0,
        mv = 0,
        disp = 0,
        menu = 0,
        step = 0,
        sel = 0,
        cur = 0,
        pulse = 0,
        pulse_step = 1,
        slide = 0,
        dim = 0,
        b8c = { [0] = 0, 0, 0 },
        slide_flag = 0,
        -- The new-game choice: the character (`fg_status` bit 31), EASY
        -- (`0x691B8E`) and what the cancel puts back (`0x689F1C`), HARD,
        -- and the rows' slide flags (`Flg`, `0x689F18`).
        claire = false,
        easy = 0,
        saved_easy = 0,
        hard_mode = 0,
        char_flag = 0,
        diff_flag = 0,
        -- `SuperHardSwitch`: this install's config has it, so HARD shows.
        super_hard = true,
        -- SPECIAL's last column, for the up key from EXIT (0x5409E8).
        special_column = 2,
        demo = 0,
        kido = 0,
        add = 0,
        flash = 0,
        logo = 0,
        logo_count = 0,
        game_mode = 0,
        fg_system = 0,
        -- `0x99CF6C`: a game's sound is on. `Title_game_init` sets it (but
        -- for a demo) and `Title_init` clears it; while it is clear
        -- `Snd_se_on` plays a core cue at 0x6E, else at its table's volume.
        se_live = 0,
        censorship_off = 0,
        -- `Fade_set`'s four slots (0x98F07C, 0x4C bytes each): the level,
        -- its step and the blend. Slot 3 is drawn behind the sprites.
        fades = {
            [0] = { level = -1, add = 0, mode = 0 },
            { level = -1, add = 0, mode = 0 },
            { level = -1, add = 0, mode = 0 },
            { level = -1, add = 0, mode = 0 },
        },
        -- The fades the frame draws: `System_trans` takes each level before
        -- this tick's step.
        drawn_fades = {},
        -- config.ini's `SPECIAL` (`Special`, 0x524EB8): which extras show.
        special = 15,
        -- Task 0's second sub-step (+0xA), the 4th Survivor's title's.
        sub2 = 0,
        -- `fg_status`'s bits the extras set (flag 1:6, `0x02000000`, and
        -- Extreme Battle's 1:17, `0x4000`).
        fg_status = 0,
        -- Extreme Battle's title: the level page's step (`0x691B84`), the
        -- fade's step (`0x691EF2`), the level chosen (`0x691EF3`), the
        -- levels open (`0x989E91`, which `Title_init` sets to 2: all three)
        -- and the rows' slide flag (`0x689F08`).
        page2 = 0,
        ef2 = 0,
        -- The save work's count of saves made (`0x98E9BC`), which the load
        -- screen shows: `FUN_004B73C0` sets it to 0xFFFF for an extra.
        save_count = 0,
        level = 0,
        levels = 2,
        ex_back = 0,
        -- The frame limiter's choice (`0x98F07A`): 0 the title's, 2 the
        -- game's.
        limiter = 0,
        -- `Pad_set`'s state; `raw` is the held word of the tick before, once
        -- there is one.
        rep_mask = 0,
        rep_delay = 0,
        rep_count = 1,
        -- The words' work (`Moji_set_work`): per entry its colour and y.
        work = {},
        -- What the frame draws, in the original's order.
        sprites = {},
        sleeping = false,
        exit = nil,
        any_saves = false,
    }
end

-- ---------------------------------------------------------------- the pad

-- `Pad_set` for the keys the title reads: the edges and the repeat flag.
local function pad_set(input)
    local raw = 0
    local held = input.held or 0
    if held & 0x10 ~= 0 then
        raw = raw | PAD_UP
    end
    if held & 0x20 ~= 0 then
        raw = raw | PAD_DOWN
    end
    if held & 0x40 ~= 0 then
        raw = raw | PAD_LEFT
    end
    if held & 0x80 ~= 0 then
        raw = raw | PAD_RIGHT
    end
    -- The decide key's level, which only the option screen reads.
    s.held_confirm = held & 1 ~= 0
    -- The keyboard's keys and the pad's buttons newly down this tick, by
    -- their names, which only KEYCONFIG's page reads (`Kb_get_state` and
    -- `FUN_0043bb80`).
    s.keys_down = input.keys or {}
    s.buttons_down = input.buttons or {}
    if input.start then
        raw = raw | PAD_START
    end
    -- The original's pad has run since boot, so a direction held as the
    -- title opens is no edge here.
    s.edge = ((s.raw or raw) ~ raw) & raw
    if input.up then
        s.edge = s.edge | PAD_UP
    end
    if input.down then
        s.edge = s.edge | PAD_DOWN
    end
    if input.left then
        s.edge = s.edge | PAD_LEFT
    end
    if input.right then
        s.edge = s.edge | PAD_RIGHT
    end
    -- The buttons' raw bits, for the idle count's reset.
    if input.confirm then
        s.edge = s.edge | PAD_CONFIRM
    end
    if input.cancel then
        s.edge = s.edge | PAD_CANCEL
    end
    s.raw = raw
    s.key_trg = 0
    if input.confirm then
        s.key_trg = s.key_trg | KEY_CONFIRM
    end
    if input.cancel then
        s.key_trg = s.key_trg | KEY_CANCEL
    end
    s.any = s.edge ~= 0 or s.key_trg ~= 0
    if s.edge & s.rep_mask ~= 0 then
        s.rep_count = s.rep_delay & 0xFF
        s.fg_system = s.fg_system | FG_REPEAT
    elseif s.rep_count == 0 then
        s.rep_count = (s.rep_delay >> 8) & 0xFF
        s.fg_system = s.fg_system | FG_REPEAT
    else
        if raw & s.rep_mask ~= 0 then
            s.rep_count = s.rep_count - 1
        end
        s.fg_system = s.fg_system & ~FG_REPEAT
    end
end

local function repeating()
    return s.fg_system & FG_REPEAT ~= 0
end

local function confirm()
    return s.key_trg & KEY_CONFIRM ~= 0 or s.edge & PAD_START ~= 0
end

-- ---------------------------------------------------------------- the fade

-- `Fade_set(a0, add)`: the slot is `a0`'s low byte, the blend its high one.
local function fade_set(a0, add)
    local fade = s.fades[a0 & 0xFF]
    fade.mode = (a0 >> 8) & 3
    fade.add = i16(add)
    fade.level = add < 0 and i16(add + 0x8000) or 0
end

-- `Fade_adjust(n, level, ...)`: slot `n` (0 when not given) at `level`.
local function fade_adjust(level, n)
    s.fades[n or 0].level = i16(level)
end

-- `Fade_status(n)`: the slot is done (its level negative).
local function fade_done(n)
    return s.fades[n or 0].level < 0
end

local function fade_off(n)
    s.fades[n].level = -1
end

-- The fades as the prologue's task uses them (`ui/prologue.lua`).
local PROLOGUE_FADES = {
    set = fade_set,
    done = fade_done,
    off = fade_off,
    level = function(n, level)
        fade_adjust(level, n)
    end,
    add = function(n, add)
        s.fades[n].add = add
    end,
}

-- `Init_global` (0x4C4D70) as the title sees it: the four fades off,
-- `fg_status` cleared, the character's bit 31 with it, and `fg_system`
-- down to 0x1000899.
local function init_global()
    s.fg_status = 0
    s.claire = false
    s.fg_system = s.fg_system & 0x1000899
    for n = 0, 3 do
        fade_off(n)
    end
end

-- ---------------------------------------------------------------- the words

local function moji_set_work()
    for i = 0, #MOJI do
        local m = MOJI[i]
        s.work[i] = { r = 0x80, x = m[1], y = m[2] }
    end
    -- To-fu's title moves its name (word 21) by (+16, -4).
    if s.fg_system & 1 ~= 0 then
        s.work[21].x = s.work[21].x + 0x10
        s.work[21].y = s.work[21].y - 4
    end
end

local function add_sprt(entry, colour, y, blend)
    local m = MOJI[entry]
    s.sprites[#s.sprites + 1] = {
        page = 0,
        u = m[5],
        v = m[6],
        w = m[3],
        h = m[4],
        x = m[1],
        y = y,
        colour = colour,
        blend = blend,
    }
end

-- A word as the original draws it: once with its blend, and again a line
-- lower with blend 0.
local function draw_word(entry, colour, y)
    add_sprt(entry, colour, y, MOJI[entry][7])
    add_sprt(entry, colour, y + 1, 0)
end

-- A word at a place of its own (the choices' rows).
local function draw_word_at(entry, colour, x, y)
    local m = MOJI[entry]
    for k, blend in ipairs({ m[7], 0 }) do
        s.sprites[#s.sprites + 1] = {
            page = 0, u = m[5], v = m[6], w = m[3], h = m[4],
            x = x, y = y + k - 1, colour = colour, blend = blend,
        }
    end
end

-- `Moji_License` (0x506580): the copyright line, opaque (it clears the
-- sprite's code, and with it the blend).
local function moji_license()
    add_sprt(LICENSE, 0x60, MOJI[LICENSE][2], nil)
end

-- `Moji_SelectMode` (0x505D40): the five rows, `mode` the lit one, `no` the
-- one that slides by `dis` while the others fade.
local function moji_select_mode(mode, no, dis, flg)
    local n = flg == 0 and 8 - s.slide or s.slide
    for row = 0, 4 do
        local colour = 0x20
        local y = MOJI[row][2]
        if s.slide ~= 0 then
            if row == no then
                local k = n * n * n * n
                if flg == 0 then
                    y = ((k * dis) >> 12) - dis + y
                else
                    y = y - ((k * dis) >> 12)
                end
            else
                local d = 0x80 - s.dim
                colour = u8(0x20 - ((d + ((d >> 31) & 3)) >> 2))
            end
        end
        if row == mode and s.slide ~= 8 then
            colour = u8(s.pulse + 0x20)
        end
        if colour ~= 0 then
            draw_word(row, colour, y)
        end
    end
end

local draw_difficulty

-- `Moji_Sel` (0x504000): the rows, or once a new game is chosen the
-- difficulty's.
local function moji_sel()
    moji_license()
    if s.sel ~= 1 then
        moji_select_mode(s.cur, s.cur, 0, 0)
        return
    end
    draw_difficulty(s.cur)
    if s.game_mode == 0 then
        moji_select_mode(1, 1, 6, 0)
    else
        moji_select_mode(2, 2, 0x16, 0)
    end
end

local function pulse()
    s.pulse = u8(s.pulse + s.pulse_step)
    if s.pulse == 0 or s.pulse > 0x30 then
        s.pulse_step = -s.pulse_step
    end
end

-- ---------------------------------------------------------------- the logo

-- `move_and_display_title_image` (0x5065C0).
local function title_image()
    if s.flash ~= 0 then
        s.flash = s.flash - 2
    end
    if s.logo_count >= 0 then
        s.logo_count = s.logo_count - 1
        local n = s.logo_count
        s.logo = i16((n * n * 0x2E) // 0x1E4 - 0x2E)
    end
    local y = s.logo + 0x4C
    local x = MOJI[LOGO][1]
    local list = s.sprites
    list[#list + 1] = { page = 1, u = 0, v = 0, w = 0x80, h = 0x50, x = x, y = y, logo = true }
    list[#list + 1] = { page = 1, u = 0, v = 0x50, w = 0x80, h = 0x30, x = 0x96, y = y, logo = true }
    list[#list + 1] = { page = 2, u = 0, v = 0, w = 0x80, h = 0x20, x = 0x96, y = y + 0x30, logo = true }
    list[#list + 1] = { page = 2, u = 0, v = 0x20, w = 0x80, h = 0x50, x = 0x116, y = y, logo = true }
end

-- ---------------------------------------------------------------- the menu

-- `Title_sel_menu` (0x504060): the rows.
local function sel_menu()
    if s.step == 0 then
        s.slide = 0
        s.pulse_step = 2
        s.pulse = 0
        s.step = 1
    elseif s.step ~= 1 then
        return
    end
    if repeating() then
        if s.edge & PAD_DOWN ~= 0 and s.cur < 4 then
            s.cur = s.cur + 1
            s.cue(SE_CURSOR)
        end
        if s.edge & PAD_UP ~= 0 and s.cur ~= 0 then
            s.cur = s.cur - 1
            s.cue(SE_CURSOR)
        end
    end
    pulse()
    moji_select_mode(s.cur, 0, 0, 0)
    if not confirm() then
        return
    end
    if s.cur == ROW_LOAD then
        s.sel = 0
        s.step = 0
        s.menu = MENU_OUT
        return
    elseif s.cur == ROW_ORIGINAL then
        s.cue(SE_DECIDE)
        s.menu = 5
        s.game_mode = 0
    elseif s.cur == ROW_ARRANGE then
        s.cue(SE_DECIDE)
        s.fg_system = s.fg_system | FG_ARRANGE
        s.cur = 0
        s.b8c[1] = 0
        s.step = 0
        s.menu = 6
        s.game_mode = 1
        s.censorship_off = 1
        return
    elseif s.cur == ROW_SPECIAL then
        s.cue(SE_DECIDE)
        s.menu = 3
    else
        s.sel = 2
        s.menu = MENU_OUT
        s.step = 0
        return
    end
    s.fg_system = s.fg_system & ~FG_ARRANGE
    s.cur = 0
    s.b8c[1] = 0
    s.censorship_off = 0
    s.step = 0
end

-- A choice's slide in under its row (steps 0 and 1 of `0x504240`,
-- `0x5044D0` and `0x504900`): the other rows fade over 8 ticks.
local function slide_in()
    s.dim = u8(s.dim - 0x10)
    s.b8c[0] = u8(s.b8c[0] + 0x10)
    s.slide = s.slide + 1
    if s.slide == 8 then
        s.dim = 0
        s.step = s.step + 1
        s.b8c[0] = 0x80
    end
end

local function slide_start()
    s.slide = 0
    s.dim = 0x80
    s.b8c[0] = 0
    s.pulse = 0
    s.pulse_step = 2
    s.slide_flag = 0
    s.step = 1
end

-- The slide back out (the choices' step 3): `true` once it's over.
local function slide_out()
    s.dim = u8(s.dim + 0x10)
    s.b8c[0] = u8(s.b8c[0] - 0x10)
    s.slide = s.slide - 1
    s.slide_flag = 1
    s.pulse = 0
    if s.slide == 0 then
        s.dim = 0x80
        s.b8c[0] = 0
        return true
    end
    return false
end

-- SPECIAL's choices (`0x505FC0`'s case 4): words 9 to 13 (4TH, TO-FU,
-- EX.BATTLE, EXIT and GALLERY), each at its own place.
local SPECIAL_ROWS = {
    [0] = { 9, 40, 147 },
    { 10, 168, 147 },
    { 11, 8, 173 },
    { 12, 120, 190 },
    { 13, 184, 173 },
}
local SPECIAL_EXIT = 3

-- `0x504900`'s draw case for `Special` (read signed): 0 EXIT alone, 1 with
-- GALLERY, 2 and 3 with EX.BATTLE, 4 to 7 with 4TH, and anything else
-- (this install's 15) every extra.
local function special_case()
    local v = s.special
    if v == 0 or v == 1 then
        return v
    elseif v == 2 or v == 3 then
        return 2
    elseif v >= 4 and v <= 7 then
        return 3
    end
    return 4
end

-- Step 0's cursor for each case.
local SPECIAL_OPEN = { [0] = 3, 4, 2, 0, 0 }

-- `0x505FC0`'s cases 0 to 3: the rows each shows, as { row, word, x, y }.
local SPECIAL_LAYOUTS = {
    [0] = { { 3, 12, 120, 160 } },
    { { 4, 13, 126, 156 }, { 3, 12, 120, 179 } },
    { { 2, 11, 8, 156 }, { 3, 12, 120, 179 }, { 4, 13, 184, 156 } },
    { { 0, 9, 32, 147 }, { 2, 11, 128, 152 }, { 3, 12, 120, 190 }, { 4, 13, 124, 173 } },
}

local function special_draw(case)
    if case == 4 then
        for row = 0, 4 do
            local r = SPECIAL_ROWS[row]
            draw_word_at(r[1], row == s.cur and u8(s.pulse + 0x20) or 0x20, r[2], r[3])
        end
        return
    end
    for _, r in ipairs(SPECIAL_LAYOUTS[case]) do
        local lit = r[1] == s.cur
        if case == 0 then
            lit = true
        elseif case == 1 then
            -- GALLERY is lit unless EXIT is chosen.
            lit = (r[1] == 4) == (s.cur ~= 3)
        end
        draw_word_at(r[2], lit and u8(s.pulse + 0x20) or 0x20, r[3], r[4])
    end
end

-- Step 2's moves for the cases other than 4, each with the cursor cue.
local function special_moves(case)
    local down, up = s.edge & PAD_DOWN ~= 0, s.edge & PAD_UP ~= 0
    local left, right = s.edge & PAD_LEFT ~= 0, s.edge & PAD_RIGHT ~= 0
    local function go(to)
        s.cur = to
        s.cue(SE_CURSOR)
    end
    if case == 0 then
        s.cur = SPECIAL_EXIT
    elseif case == 1 then
        if down and s.cur == 4 then
            go(3)
        elseif up and s.cur == 3 then
            go(4)
        end
    elseif case == 2 then
        if down and s.cur ~= 3 then
            go(3)
        elseif up and s.cur == 3 then
            go(2)
        end
        if left and s.cur == 4 then
            go(2)
        elseif right and s.cur == 2 then
            go(4)
        end
    else
        if down and s.cur == 4 then
            go(3)
        elseif down and (s.cur == 0 or s.cur == 2) then
            go(4)
        end
        if up and s.cur == 3 then
            go(4)
        elseif up and s.cur == 4 then
            go(0)
        end
        if left and s.cur == 2 then
            go(0)
        elseif right and s.cur == 0 then
            go(2)
        end
    end
end

-- `Special` 15's moves (the default case).
local function special_moves_all()
    if s.edge & PAD_DOWN ~= 0 then
        local to = ({ [0] = 2, 4, 3, nil, 3 })[s.cur]
        if to then
            s.cur = to
            s.cue(SE_CURSOR)
        end
    elseif s.edge & PAD_UP ~= 0 then
        local to
        if s.cur == 2 then
            to = 0
        elseif s.cur == SPECIAL_EXIT then
            to = s.special_column ~= 2 and 4 or 2
        elseif s.cur == 4 then
            to = 1
        end
        if to then
            s.cur = to
            s.cue(SE_CURSOR)
        end
    end
    local left, right = s.edge & PAD_LEFT ~= 0, s.edge & PAD_RIGHT ~= 0
    if left and s.cur == 4 then
        s.cur = 2
        s.cue(SE_CURSOR)
    end
    if right and s.cur == 2 then
        s.cur = 4
        s.cue(SE_CURSOR)
    end
    if left and s.cur == 1 then
        s.cur = 0
        s.cue(SE_CURSOR)
    end
    if right and s.cur == 0 then
        s.cur = 1
        s.cue(SE_CURSOR)
    end
    if s.cur == 2 or s.cur == 4 then
        s.special_column = s.cur
    end
end

-- SPECIAL (`0x504900`): its row slides up by 37 over the others' fade, and
-- the choices `Special` opens show below it and take the directions. EXIT
-- and the cancel slide back to the rows. A confirm on 4TH, TO-FU or
-- EX.BATTLE fades slot 2 to black (steps 4 and 5) and, on the tick it is
-- done, starts that mode's title (`title_mv_state` 3, or 5 for EX.BATTLE).
-- GALLERY's confirm opens its character's choice (page 7) on the next
-- tick.
local function special()
    local stepped = s.step
    local case = special_case()
    if s.step == 0 then
        s.cur = SPECIAL_OPEN[case]
        slide_start()
        slide_in()
    elseif s.step == 1 then
        slide_in()
    elseif s.step == 2 then
        if case == 4 then
            special_moves_all()
        else
            special_moves(case)
        end
        pulse()
        if s.key_trg & KEY_CANCEL ~= 0 then
            s.cur = SPECIAL_EXIT
            s.cue(SE_CANCEL)
            s.step = 3
        elseif confirm() then
            if s.cur == SPECIAL_EXIT then
                s.cue(SE_CANCEL)
                s.step = 3
            elseif s.cur <= 2 then
                s.cue(SE_DECIDE)
                s.step = 4
            elseif s.cur == 4 then
                s.cue(SE_DECIDE)
                s.menu = MENU_GALLERY
                s.step = 0
            end
        end
    elseif s.step == 3 then
        if slide_out() then
            s.cur = SPECIAL_EXIT
            s.menu = MENU_ROWS
            s.step = 0
        end
    elseif s.step == 4 or s.step == 5 then
        if s.step == 4 then
            fade_set(0x202, 0x800)
            fade_adjust(0x200, 2)
            s.step = 5
        end
        if fade_done(2) then
            fade_set(0x202, 0)
            fade_adjust(0x7FFF, 2)
            if s.cur == 2 then
                -- EX.BATTLE: `FUN_004B73C0` keeps the flag it raises (1:17),
                -- and the step draws the title's logo itself, as
                -- `title_mv_state` 5 has no draw of it after the step.
                s.fg_system = s.fg_system | FG_EXTREME
                -- Flag 1:6 too while a mode's 8 or 1 stands (an EXIT from
                -- EX.BATTLE's rows in the 4th Survivor's title keeps them).
                s.fg_status = FS_EXTREME | (s.fg_system & 9 ~= 0 and 0x02000000 or 0)
                s.save_count = 0xFFFF
                s.mv = 5
                title_image()
                s.menu = 0
                s.step = 0
                return
            end
            if s.cur == 0 then
                s.fg_system = (s.fg_system & ~1) | 8
            else
                s.fg_system = s.fg_system | 9
            end
            -- `FUN_004B73C0`: the new game's work, with flag 1:6.
            s.fg_status = 0x02000000
            s.save_count = 0xFFFF
            s.mv = 3
            s.menu = 0
            s.step = 0
            return
        end
    end
    if stepped == 2 or stepped >= 4 then
        special_draw(case)
    else
        -- While sliding, the draw's case is a register the caller left (ECX,
        -- which `Fade_status(0)` leaves 0): case 0, EXIT alone at 120, 160.
        draw_word_at(12, u8(s.pulse + 0x20), 120, 160)
    end
    moji_select_mode(3, 3, 0x25, s.slide_flag)
end

-- The new-game choice's rows slide from ORIGINAL MODE (row 1, by 6) or
-- ARRANGE MODE (row 2, by 0x16), as `0x689F25` says.
local function game_rows(flag)
    if s.game_mode == 0 then
        moji_select_mode(1, 1, 6, flag)
    else
        moji_select_mode(2, 2, 0x16, flag)
    end
end

-- `0x505C00`: the character row, LEON and CLAIRE (words 37 and 38), then
-- EXIT (word 7), the lit one the character's or EXIT.
local function draw_characters()
    local lit = s.cur == 0 and (s.claire and 2 or 1) or 3
    for k, entry in ipairs({ 37, 38, 7 }) do
        local m = MOJI[entry]
        draw_word_at(entry, k == lit and u8(s.pulse + 0x20) or 0x20, m[1], m[2])
    end
end

-- `Moji_Game_mode` (0x505EA0): NORMAL and EASY (words 5 and 6), EXIT (7)
-- and, with `SuperHardSwitch`, HARD (8), EXIT moving beside it.
draw_difficulty = function(cur)
    local lit
    local rows = { 5, 6, 7 }
    local exit_at = { MOJI[7][1], MOJI[7][3], MOJI[7][5], MOJI[7][6] }
    if s.super_hard then
        rows[4] = 8
        exit_at = { 0xA8, 0x80, 0x80, 0x8A }
        lit = cur + 1
        if lit == 1 and s.easy == 0 then
            lit = 0
        end
    else
        exit_at = { 0x20, 0x100, 0, 0x7B }
        lit = cur == 0 and (s.easy == 1 and 1 or 0) or 2
    end
    for k, entry in ipairs(rows) do
        local m = MOJI[entry]
        local colour = k - 1 == lit and u8(s.pulse + 0x20) or 0x20
        local x, w, u, v = m[1], m[3], m[5], m[6]
        if entry == 7 then
            x, w, u, v = exit_at[1], exit_at[2], exit_at[3], exit_at[4]
        end
        for j, blend in ipairs({ m[7], 0 }) do
            s.sprites[#s.sprites + 1] = {
                page = 0, u = u, v = v, w = w, h = m[4],
                x = x, y = m[2] + j - 1, colour = colour, blend = blend,
            }
        end
    end
end

-- The character's choice (`0x504240`, pages 5 and 6): LEON or CLAIRE with
-- the directions, or EXIT below them. The confirm on the character goes on
-- to the difficulty (page 1 or 2) with no slide; EXIT and the cancel slide
-- back to the rows.
local function character_menu()
    if s.step == 0 then
        slide_start()
        s.char_flag = 0
        s.claire = false
        slide_in()
    elseif s.step == 1 then
        slide_in()
    elseif s.step == 2 then
        if s.edge & PAD_DOWN ~= 0 and s.cur == 0 then
            s.cur = 1
            s.cue(SE_CURSOR)
        elseif s.edge & PAD_UP ~= 0 and s.cur ~= 0 then
            s.cur = s.cur - 1
            s.cue(SE_CURSOR)
        elseif s.cur == 0 then
            if s.edge & PAD_LEFT ~= 0 and s.claire then
                s.claire = false
                s.cue(SE_CURSOR)
            end
            if s.edge & PAD_RIGHT ~= 0 and not s.claire then
                s.claire = true
                s.cue(SE_CURSOR)
            end
        end
        pulse()
        if s.key_trg & KEY_CANCEL ~= 0 then
            s.cue(SE_CANCEL)
            s.step = 3
        elseif confirm() then
            if s.cur == 1 then
                s.cue(SE_CANCEL)
                s.step = 3
            else
                s.cue(SE_DECIDE)
                s.menu = s.menu - 4
            end
        end
    elseif s.step == 3 then
        s.char_flag = 1
        if slide_out() then
            s.cur = 1
            s.menu = MENU_ROWS
            s.step = 0
        end
    end
    draw_characters()
    game_rows(s.char_flag)
end

-- The difficulty (`0x5044D0`, pages 1 and 2): NORMAL or EASY with the
-- directions, HARD below NORMAL with `SuperHardSwitch`, and EXIT. The
-- confirm on a difficulty starts the game through the confirm's flash and
-- fade (page 4, `Ti_Sel_mode` 1); EXIT and the cancel slide back to the rows.
local function difficulty_menu()
    if s.step == 0 then
        slide_start()
        s.saved_easy = s.easy
        s.diff_flag = 0
        slide_in()
    elseif s.step == 1 then
        slide_in()
    elseif s.step == 2 then
        local left, right = s.edge & PAD_LEFT ~= 0, s.edge & PAD_RIGHT ~= 0
        local down, up = s.edge & PAD_DOWN ~= 0, s.edge & PAD_UP ~= 0
        if s.super_hard then
            if down then
                if s.cur == 0 and s.easy == 0 then
                    s.cur = 2
                    s.cue(SE_CURSOR)
                end
                if s.cur == 0 and s.easy == 1 then
                    s.cur = 1
                    s.cue(SE_CURSOR)
                end
            end
            if up then
                if s.cur == 1 then
                    s.cur = 0
                    s.easy = 1
                    s.cue(SE_CURSOR)
                end
                if s.cur == 2 then
                    s.cur = 0
                    s.easy = 0
                    s.cue(SE_CURSOR)
                end
            end
        else
            if down and s.cur == 0 then
                s.cur = 1
                s.cue(SE_CURSOR)
            end
            if up and s.cur ~= 0 then
                s.cur = s.cur - 1
                s.cue(SE_CURSOR)
            end
        end
        if s.cur == 0 then
            if left and s.easy == 1 then
                s.easy = 0
                s.cue(SE_CURSOR)
            end
            if right and s.easy == 0 then
                s.easy = 1
                s.cue(SE_CURSOR)
            end
        elseif s.super_hard then
            if left and s.cur == 1 then
                s.cur = 2
                s.cue(SE_CURSOR)
            end
            if right and s.cur == 2 then
                s.cur = 1
                s.cue(SE_CURSOR)
            end
        end
        pulse()
        if s.key_trg & KEY_CANCEL ~= 0 then
            s.cue(SE_CANCEL)
            s.step = 3
            s.easy = s.saved_easy
        end
        if confirm() then
            if s.cur == 1 then
                s.cue(SE_CANCEL)
                s.step = 3
                s.easy = 0
            else
                if s.super_hard and s.cur == 2 then
                    s.hard_mode = 1
                elseif s.easy == 1 then
                    s.fg_system = s.fg_system | FG_EASY
                end
                s.fg_system = s.fg_system | FG_NEW_GAME
                s.sel = 1
                s.menu = MENU_OUT
            end
        end
    elseif s.step == 3 then
        s.diff_flag = 1
        if slide_out() then
            s.cur = (s.menu == 2) and 2 or 1
            s.menu = MENU_ROWS
            s.step = 0
        end
    end
    draw_difficulty(s.cur)
    game_rows(s.diff_flag)
end

-- GALLERY's word (the table's last entry, `p` at 0x691EC4).
local GALLERY_WORD = 39

-- GALLERY's character (`0x505020`, page 7): the word GALLERY over LEON and
-- CLAIRE with the directions, and EXIT below them; the rows aren't drawn
-- under it. It counts the slide's 8 ticks in and out as the other choices
-- do, though nothing it draws moves or fades with them. EXIT and the
-- cancel go back to the rows with the cursor on ORIGINAL MODE. The confirm
-- on a character fades slot 2 to black (steps 4 and 5) and, on the tick it
-- is done, puts the page back at step 2 and starts the gallery's task with
-- that character (`fg_status` bit 31), under which the title's sleeps
-- until the gallery's EXIT.
local function gallery()
    if s.step == 0 then
        slide_start()
        s.claire = false
        s.cur = 0
        slide_in()
    elseif s.step == 1 then
        slide_in()
    elseif s.step == 2 then
        if s.edge & PAD_DOWN ~= 0 and s.cur == 0 then
            s.cur = 1
            s.cue(SE_CURSOR)
        elseif s.edge & PAD_UP ~= 0 and s.cur ~= 0 then
            s.cur = s.cur - 1
            s.cue(SE_CURSOR)
        elseif s.cur == 0 then
            if s.edge & PAD_LEFT ~= 0 and s.claire then
                s.claire = false
                s.cue(SE_CURSOR)
            elseif s.edge & PAD_RIGHT ~= 0 and not s.claire then
                s.claire = true
                s.cue(SE_CURSOR)
            end
        end
        pulse()
        if s.key_trg & KEY_CANCEL ~= 0 then
            s.cue(SE_CANCEL)
            s.step = 3
        elseif confirm() then
            if s.cur == 1 then
                s.cue(SE_CANCEL)
                s.step = 3
            else
                s.cue(SE_DECIDE)
                s.step = 4
            end
        end
    elseif s.step == 3 then
        if slide_out() then
            s.cur = 1
            s.menu = MENU_ROWS
            s.step = 0
        end
    elseif s.step == 4 or s.step == 5 then
        if s.step == 4 then
            fade_set(0x202, 0x800)
            fade_adjust(0x200, 2)
            s.step = 5
        end
        if fade_done(2) then
            fade_set(0x202, 0)
            fade_adjust(0x7FFF, 2)
            s.step = 2
            fade_off(2)
            -- `Task_execute(1, Gallery)`: the task's first step runs on
            -- this tick, and its menu from the next.
            s.gal = Gallery.new(s.claire, s.gallery, {
                rnd = s.rnd,
                easy = s.fg_system & FG_EASY ~= 0,
                censorship_off = s.censorship_off ~= 0,
                hard_mode = s.hard_mode ~= 0,
            })
            -- `Movie_set(1)`: this frame isn't presented, so the screen
            -- keeps the fade's last one.
            s.frame = "held"
        end
    end
    draw_characters()
    draw_word(GALLERY_WORD, 0x20, MOJI[GALLERY_WORD][2])
end

-- The choices below the rows.
local function sub_menu(api)
    if s.menu == 5 or s.menu == 6 then
        character_menu()
    elseif s.menu == 1 or s.menu == 2 then
        difficulty_menu()
    elseif s.menu == 3 then
        special()
    elseif s.menu == MENU_GALLERY then
        gallery()
    end
end

-- ---------------------------------------------------------------- the steps

-- `Title_init` (0x5038B0). The boot reaches it with `fg_system` bit 2 set
-- (the warning screen's `Capcom_logo` sets it), so it takes that branch and
-- clears the bit: the screen white (fade slot 0 added at 0x7F80), the logo
-- off the screen, and step 5 next. Any later entry (back from OPTION) fades
-- in from black over 31 ticks (`Ti_kido` from 0x7C00 down by 0x400).
-- The title's generator (`0x50B910`), which picks Leon or Claire for its
-- film and its attract demo: `x * 5 + 0x19573BA7`, a pick being the high
-- half of `x * n`. Its first value is the clock's (`timeGetTime`'s bits,
-- reversed), or a run's own (`load_game_pack`'s `title_seed`). The value is
-- one of the executable's statics (`0x689FB0`), kept past this script.
local function title_rnd(api, n)
    local x = api:kept("rnd")
    if x then
        x = (x * 5 + 0x19573BA7) & 0xFFFFFFFF
    elseif s.seed then
        x = s.seed & 0xFFFFFFFF
    else
        local time = api:local_time()
        local ms = time and ((time.hour * 60 + time.minute) * 60 + time.second) * 1000 + time.millisecond or 0
        local reversed = 0
        for bit = 0, 31 do
            reversed = reversed | ((ms >> bit) & 1) << (31 - bit)
        end
        x = (reversed * 5 + 0x19573BA7) & 0xFFFFFFFF
    end
    api:keep("rnd", x)
    return (x * n) >> 32
end

-- What the title's statics hold as it hands over to a game or to its
-- attract demo, for the title that starts after it to find (`api:keep`):
-- `Init_global` leaves them, and `Title_init` sets them again 122 ticks on.
local HANDED = {
    "mv", "disp", "menu", "step", "sel", "cur", "pulse", "slide", "demo", "flash", "logo", "logo_count", "kido",
    "add", "dim", "page2", "ef2", "level",
}

-- The hand-over: those, the new-game page's slide count (`0x689B8C`) and
-- the modes of fades 2 and 3 (an extra's confirm's, the prologue's), which
-- `Title_init` and `Fade_off` leave too.
local function hand_over(api)
    for _, name in ipairs(HANDED) do
        api:keep("handed_" .. name, s[name])
    end
    api:keep("handed_b8c", s.b8c[0])
    api:keep("handed_fade2", s.fades[2].mode)
    api:keep("handed_fade3", s.fades[3].mode)
end

-- The hand-over's statics, taken: they are one return's alone, so a game no
-- title handed over (the script host's) comes back to a new title's.
local function take_handed(api)
    local handed = {
        b8c = api:kept("handed_b8c"),
        fade2 = api:kept("handed_fade2"),
        fade3 = api:kept("handed_fade3"),
    }
    api:keep("handed_b8c", nil)
    api:keep("handed_fade2", nil)
    api:keep("handed_fade3", nil)
    for _, name in ipairs(HANDED) do
        handed[name] = api:kept("handed_" .. name)
        api:keep("handed_" .. name, nil)
    end
    return handed
end

local function title_init()
    s.se_live = 0
    -- `Title_bg_reload` (0x503880), on both branches: the option screen
    -- leaves its own picture behind.
    s.background = s.title_background
    s.limiter = 0
    s.fg_system = s.fg_system & 0xFFF7FFBF
    s.hard_mode = 0
    s.censorship_off = 0
    s.sel = 0
    s.cur = 0
    s.pulse = 0
    s.pulse_step = 1
    s.disp = 0
    s.menu = 0
    s.step = 0
    s.demo = 0
    s.b8c[1] = 0
    s.b8c[2] = 0
    s.easy = 0
    s.levels = 2
    s.logo = i16(0xFFD2)
    s.flash = 0
    s.logo_count = -1
    if s.fg_system & FG_FROM_LOGO == 0 then
        fade_set(0x200, 0)
        fade_adjust(0x7C00)
        s.add = 0xFC00
        s.kido = 0x7C00
        s.disp = 1
    else
        s.fg_system = s.fg_system & ~FG_FROM_LOGO
        fade_set(0x100, 0)
        fade_adjust(0x7F80)
        s.logo = 0xF0
        s.disp = 5
    end
    moji_set_work()
    s.mv = s.mv + 1
    if s.open_choice then
        -- As ORIGINAL MODE's confirm leaves it (`Title_sel_menu`).
        s.open_choice = nil
        s.menu = 5
        s.game_mode = 0
        s.cur = 0
        s.b8c[1] = 0
        s.censorship_off = 0
        s.step = 0
    end
end

-- ------------------------------------------------------- the option screen

-- OPTION's screen: task 1 (`0x44A040`), which runs while the title's task
-- sleeps. Its step 0 is `Config_set_data` (0x44AD40), step 1 `Config_main`
-- (0x44A0B0) with its draw (0x44B180), and step 2 the exit (0x44AED0).
-- `Config_main`'s states: 0 the fade in, 1 the menu, 3 and 7 MONITOR
-- TUNING's picture, 4 the SOUND page and 8 the wait after a change there, 6,
-- 0x16 and 0x17 the way out, and 2 and 9 to 0xF KEYCONFIG's page (below).
--
-- The sheets are textures 0x1B (`moji1.tim`, the words) and 0x1A
-- (`parts.tim`, the arrows); the volumes' digits are the message font's.
-- Classic REbirth sets the sound page's rows with its own print in place
-- of the sheet's words, each value ending where the volumes' right arrow
-- starts: the recordings are where its words and their places come from.
local OPT_WORDS, OPT_PARTS = 4, 5
local OPT_GREY, OPT_GREEN = { 0x80, 0x80, 0x80 }, { 0x00, 0xA0, 0x20 }
-- The cursor's row in Classic REbirth's print, and in the digits, which
-- take the sheets' green at the font's level.
local OPT_TEXT_GREEN, OPT_DIGIT_GREEN = { colour = "#00C80A", row = 1 }, "#00FF40"
-- A changed key's letter on KEYCONFIG's page: the sheets' red (0x80, 0x10,
-- 0x10) at the font's level, as the digits take the green.
local OPT_KEY_RED = "#FF2020"

-- The sound settings, which outlast a visit: the speaker mode (1 monaural, 2
-- stereo), the quality (`Config_get_squal`: 0 is 44.1 kHz at 16 bits) and
-- the two volumes. All four are the run's, which the engine gives
-- (`M.on_volumes`): arklay's settings in the interactive game, and the
-- volumes a load took from its save (`Load_pop`); oracle/re2-deviations.md,
-- "The title".
local sound = { speaker = 2, quality = 0, bgm = 100, se = 100 }

-- Whether the engine gave the volumes, which are then published for it
-- to take a change from (`music_volume`, `effects_volume`, `speaker_mode`,
-- `sound_quality`).
local volumes_given = false

-- A volume as the page holds it: 1 to 100.
local function option_volume_range(value)
    if value < 1 then
        return 1
    end
    return value > 100 and 100 or value
end

-- The screen's work, which is static in the original and so outlasts a
-- visit too: a second one opens with the cursor's row until `Config_main`
-- clears it, and with the blink counts where the first left them.
local option_work = {
    step = 0,
    state = 0,
    cursor = 0,
    type = 0,
    wait = 0,
    -- The arrows' blink counts: the mode's, the quality's, the two
    -- volumes' and EXIT's.
    blink = { mode = 0, quality = 0, bgm = 0, se = 0, exit = 0 },
}

-- The work and the sound values are the executable's statics, which last as
-- long as the process: they are kept past this script (`api:keep`), for the
-- title's next opening to find.
local OPT_KEPT = {
    { option_work, "cursor", "opt_cursor" },
    { option_work, "type", "opt_type" },
    { option_work, "wait", "opt_wait" },
    { option_work.blink, "mode", "opt_blink_mode" },
    { option_work.blink, "quality", "opt_blink_quality" },
    { option_work.blink, "bgm", "opt_blink_bgm" },
    { option_work.blink, "se", "opt_blink_se" },
    { option_work.blink, "exit", "opt_blink_exit" },
    { sound, "speaker", "snd_speaker" },
    { sound, "quality", "snd_quality" },
    { sound, "bgm", "snd_bgm" },
    { sound, "se", "snd_se" },
}

local function option_restore(api)
    for _, kept in ipairs(OPT_KEPT) do
        local value = api:kept(kept[3])
        if value then
            kept[1][kept[2]] = value
        end
    end
end

local function option_keep(api)
    for _, kept in ipairs(OPT_KEPT) do
        api:keep(kept[3], kept[1][kept[2]])
    end
end

local function option_new()
    option_work.step, option_work.state = 0, 0
    return option_work
end

local function option_sprt(page, x, y, u, v, w, rgb)
    s.sprites[#s.sprites + 1] = { page = page, u = u, v = v, w = w, h = 14, x = x, y = y, rgb = rgb }
end

local function option_colour(on)
    return on and OPT_GREEN or OPT_GREY
end

-- A row's blink: its arrows show the count's first 20 ticks while the row
-- is the cursor's, and the count stands while it isn't. The original's
-- period is 31 ticks, which EXIT's keeps; Classic REbirth's rows have 30.
local function option_blink(count)
    local o = s.opt
    local shown = o.blink[count] < 0x14
    o.blink[count] = o.blink[count] + 1
    if o.blink[count] > (count == "exit" and 0x1E or 0x1D) then
        o.blink[count] = 0
    end
    return shown
end

local function option_arrow(x, y, right)
    option_sprt(OPT_PARTS, x, y, right and 0xDF or 0xD1, 199, 14, OPT_GREEN)
end

-- `Config_draw_sexit` (0x44BEA0): EXIT, with the arrows on the sound page.
local function option_exit(x, y, on)
    local o = s.opt
    option_sprt(OPT_WORDS, x, y, 0, 0xD2, 0x35, option_colour(on))
    if on and (o.state == 4 or o.state == 8) and option_blink("exit") then
        option_arrow(x - 14, y, false)
        option_arrow(x + 0x35, y, true)
    end
end

-- Where the sound page's values end, and the volumes' digit cells.
local OPT_VALUE_END = 0x10E
local OPT_DIGITS = { 0xE4, 0xF2, 0x100 }

-- A row of the sound page: its name from x 0x32, and its value's word up
-- to `OPT_VALUE_END` with the arrows about it while the blink shows them.
local function option_row(count, y, name, value, on)
    local texts = s.opt_texts
    texts[#texts + 1] = { x = 0x32, y = y, text = name, on = on }
    texts[#texts + 1] = { y = y, text = value, on = on, arrows = on and option_blink(count) }
end

-- `Config_draw_bgmvol` (0x44C050) and `Config_draw_sevol` (0x44C2E0): the
-- name, the value's digits in their cells in the row's colour, and the
-- arrows towards what the volume can still reach.
local function option_volume(count, y, name, value, on)
    local texts = s.opt_texts
    texts[#texts + 1] = { x = 0x32, y = y, text = name, on = on }
    if value // 100 ~= 0 then
        texts[#texts + 1] = { cell = OPT_DIGITS[1], y = y, text = "1", on = on }
    end
    if value // 10 ~= 0 then
        texts[#texts + 1] = { cell = OPT_DIGITS[2], y = y, text = tostring(value // 10 % 10), on = on }
    end
    texts[#texts + 1] = { cell = OPT_DIGITS[3], y = y, text = tostring(value % 10), on = on }
    if on and option_blink(count) then
        if value > 1 then
            option_arrow(0xD6, y, false)
        end
        if value < 100 then
            option_arrow(OPT_VALUE_END, y, true)
        end
    end
end

-- Where the print puts a digit for the original's cell: the original's
-- sprite is the font's whole cell, and the print draws a digit's cell a
-- pixel before its place, the bearing the executable's table gives every
-- digit (`by_table`, `CrText.by_table`). A font without the table (Classic
-- REbirth's Western sheet, in a pack converted without `font0.tim`) trims a
-- glyph to its ink: by half of what its width leaves of the cell, but the
-- 6's, a pixel less.
function M.option_digit_x(cell, digit, width, by_table)
    if by_table then
        return cell + 1
    end
    return cell + (15 - width) // 2 - (digit == "6" and 1 or 0)
end

-- Where the print puts a key's letter on KEYCONFIG's page:
-- `Config_draw_key` draws the font's whole 14-pixel cell at `cell`, and the
-- print draws a glyph's cell its indent (`api:text_indent`) left of where
-- it is asked to.
function M.option_key_x(cell, indent)
    return cell + indent
end

local OPT_SPEAKERS = { "MONO", "STEREO" }
local OPT_QUALITIES = { [0] = "HIGH", "MEDIUM", "LOW" }

-- ------------------------------------------------------- KEYCONFIG's page
--
-- `Config_main`'s states 2 and 9 to 0xF: 2 opens the page (a tick), 9 is
-- the model's walk in (30 ticks, or the decide key), 10 the list's rows
-- coming one every five ticks (54 ticks, or the decide key), 0xB the list
-- with its cursor, 0xD the five ticks back to the menu, 0xE Default's
-- tables, 0xC the key or pad button pressed on a row bound to it (a key
-- from the keyboard itself, `input.key`, and the pad's, `input.button`),
-- and 0xF the question when Exit finds the keys changed. In the interactive
-- game the rows are arklay's actions (`M.on_bindings`).
--
-- The list is Classic REbirth's draw of the original's (`DrawConfigTim`,
-- 0x44C5D0, which it replaces): the same places, with its own print for the
-- words and its own pad glyphs in `parts.tim`, so the recordings are where
-- the words and the pad's glyphs come from. The rows are the keyboard's own
-- arrows and the joypad's directions in the original (`0x99CF64`'s fixed
-- keys, not the keys the page binds); here they are the directions.

-- The rows: the key table's entry each binds (`Config_main`'s state 0xC),
-- the pad's word for it, its place (0x44C5D0's `y0`s), its name, and the
-- arklay action it stands for when the page lists the player's bindings
-- (`M.on_bindings`). The original's Fire/Confirm and Run/Cancel bind the
-- menus' decide and cancel too, so a change there is also `also`'s.
local KEY_ROWS = {
    [0] = { key = 0, pad = 0x1000, y = 0x20, name = "Forward", action = "up" },
    { key = 1, pad = 0x4000, y = 0x30, name = "Backward", action = "down" },
    { key = 2, pad = 0x8000, y = 0x40, name = "Turn left", action = "left" },
    { key = 3, pad = 0x2000, y = 0x50, name = "Turn right", action = "right" },
    { key = 10, pad = 0x08, y = 0x64, name = "Get Ready", action = "aim" },
    { key = 11, pad = 0x80, y = 0x75, name = "Fire/Confirm", action = "fire", also = "confirm" },
    { key = 5, pad = 0x44, y = 0x86, name = "Run/Cancel", action = "run", also = "cancel" },
    { key = 13, pad = 0x800, y = 0x97, name = "Status", action = "start" },
    { key = 12, pad = 0x100, y = 0xAC, name = "Configure", action = "option" },
    { key = 7, pad = 0x10, y = 0xBC, name = "Map", action = "map" },
}

-- `Kb_get_state`'s table (0x5227E8): the virtual keys a row can bind, which
-- the keyboard's own arrows, Enter, the space bar and Escape aren't.
local KB_KEYS = {}
for _, range in ipairs({ { 0x08, 0x11 }, { 0x30, 0x39 }, { 0x41, 0x5A }, { 0x60, 0x6B }, { 0x6D, 0x6F }, { 0xBA, 0xC0 }, { 0xDB, 0xDE }, { 0xE2, 0xE2 } }) do
    for vk = range[1], range[2] do
        KB_KEYS[vk] = true
    end
end
for vk = 0x0A, 0x0F do
    KB_KEYS[vk] = nil
end

-- arklay's keys by name (`key:<SDL's name>`) as the virtual keys the
-- original's tables hold: the letters, the digits, the number pad, Shift,
-- Ctrl, Tab, Backspace and the punctuation keys, and the fixed keys.
local KEY_VK = {
    ["key:Backspace"] = 0x08,
    ["key:Tab"] = 0x09,
    ["key:Left Shift"] = 0x10,
    ["key:Right Shift"] = 0x10,
    ["key:Left Ctrl"] = 0x11,
    ["key:Right Ctrl"] = 0x11,
    ["key:Return"] = 0x0D,
    ["key:Escape"] = 0x1B,
    ["key:Space"] = 0x20,
    ["key:Left"] = 0x25,
    ["key:Up"] = 0x26,
    ["key:Right"] = 0x27,
    ["key:Down"] = 0x28,
    ["key:Keypad *"] = 0x6A,
    ["key:Keypad +"] = 0x6B,
    ["key:Keypad -"] = 0x6D,
    ["key:Keypad ."] = 0x6E,
    ["key:Keypad /"] = 0x6F,
    ["key:;"] = 0xBA,
    ["key:="] = 0xBB,
    ["key:,"] = 0xBC,
    ["key:-"] = 0xBD,
    ["key:."] = 0xBE,
    ["key:/"] = 0xBF,
    ["key:`"] = 0xC0,
    ["key:["] = 0xDB,
    ["key:\\"] = 0xDC,
    ["key:]"] = 0xDD,
    ["key:'"] = 0xDE,
    -- The key beside the left Shift on a European keyboard, which SDL
    -- doesn't name.
    ["key:#100"] = 0xE2,
}
for vk = 0x30, 0x39 do
    KEY_VK["key:" .. string.char(vk)] = vk
    KEY_VK["key:Keypad " .. string.char(vk)] = vk + 0x30
end
for vk = 0x41, 0x5A do
    KEY_VK["key:" .. string.char(vk)] = vk
end

-- The keys the page moves and answers with, the original's fixed entries
-- (the arrows, Enter, the space bar and Escape), which no row binds: with
-- the player's bindings a row's key is its first other key, and a change
-- keeps these.
local KEY_FIXED_NAMES = {
    ["key:Up"] = true,
    ["key:Down"] = true,
    ["key:Left"] = true,
    ["key:Right"] = true,
    ["key:Return"] = true,
    ["key:Space"] = true,
    ["key:Escape"] = true,
}

-- The joypad's buttons by arklay's names, in the order of Classic REbirth's
-- table: the directions, then A, B, X and Y from 8, the view and the menu
-- buttons, the sticks' buttons, the left and right triggers, and the rest
-- with no glyph. The left stick's directions are directions too (below 8,
-- which `Config_main` doesn't bind).
local PAD_BUTTONS = {
    [0] = "pad:dpup",
    "pad:dpdown",
    "pad:dpleft",
    "pad:dpright",
    "axis:lefty-",
    "axis:lefty+",
    "axis:leftx-",
    "axis:leftx+",
    "pad:a",
    "pad:b",
    "pad:x",
    "pad:y",
    "pad:back",
    "pad:start",
    "pad:leftstick",
    "pad:rightstick",
    "axis:lefttrigger+",
    "axis:righttrigger+",
    "pad:leftshoulder",
    "pad:rightshoulder",
    "pad:guide",
    "pad:misc1",
    "pad:right_paddle1",
    "pad:left_paddle1",
    "pad:right_paddle2",
    "pad:left_paddle2",
    "pad:touchpad",
}
local PAD_INDEX = {}
for index = 0, #PAD_BUTTONS do
    PAD_INDEX[PAD_BUTTONS[index]] = index
end
-- What the page writes for a pad source with no glyph.
local PAD_LABELS = { ["pad:leftshoulder"] = "LB", ["pad:rightshoulder"] = "RB" }
-- The last row: Exit and Default, or under the question Change and Leave.
local KEY_EXIT_ROW = 10
local KEY_LAST_Y = 0xD1

-- The key table's fixed entries (the input class's keys 25 to 31): the
-- arrows, Enter, the space bar and Escape, which no row binds.
local KEY_FIXED = { [25] = 0x26, [26] = 0x28, [27] = 0x25, [28] = 0x27, [29] = 0x0D, [30] = 0x20, [31] = 0x1B }

-- Default's tables (`FUN_0044da40` and `FUN_0044dab0`): the number pad's
-- 8, 2, 4 and 6, then X, C, V, Z, Ctrl and A; and the pad's buttons.
local function key_defaults(fixed)
    local keys = {}
    for i = 0, 31 do
        keys[i] = i >= 25 and fixed[i] or 0
    end
    keys[0], keys[1], keys[2], keys[3] = 0x68, 0x62, 0x64, 0x66
    keys[10], keys[11], keys[5], keys[13], keys[12], keys[7] = 0x58, 0x43, 0x56, 0x5A, 0x11, 0x41
    return keys
end

local function pad_defaults()
    local pad = {}
    for i = 0, 31 do
        pad[i] = 0
    end
    pad[0], pad[1], pad[2], pad[3] = 0x1000, 0x4000, 0x8000, 0x2000
    pad[8], pad[9], pad[10], pad[11], pad[12], pad[13], pad[14] = 0x80, 0x44, 0x08, 0x800, 0x10, 0x100, 0x02
    return pad
end

-- The page's statics. `keys` and `pad` are the settings (`Data`, 0x524DE8,
-- a virtual key for each of the input class's 32 keys, and `Joypad_data`,
-- 0x524D68, a pad word for each of the joypad's 32 buttons), which
-- config.ini's `KeyDef` and `JoyDef` fill at the boot (`M.open`'s `key_def`
-- and `joy_def`); `edit` and `edit_pad` are the copies the page changes
-- (0x99CF40 and 0x99CF80), which hold Default's tables until the page first
-- opens. `count` is state 9's (0x99CF60), `slide` the panel's offset
-- (0x99CF34) and `choice` the last row's or the question's (0x6893C8).
-- `held` is the directions the list last saw (0x6893D0), which state 10
-- clears, so a direction held as the list comes is a press on its first
-- tick.
local key_work = {
    count = 0,
    held = 0,
    slide = 0,
    choice = 0,
    keys = key_defaults(KEY_FIXED),
    pad = pad_defaults(),
    edit = key_defaults(KEY_FIXED),
    edit_pad = pad_defaults(),
}

-- For the tests: the page's work.
M.key_work = key_work

local function copy_table(from, to)
    for i = 0, 31 do
        to[i] = from[i]
    end
end

local function same_table(a, b)
    for i = 0, 31 do
        if a[i] ~= b[i] then
            return false
        end
    end
    return true
end

-- A table of 32 values of `bits` bits as integers of 64 bits, which
-- `api:keep` holds, and back.
local function pack_table(values, bits)
    local per = 64 // bits
    local out = {}
    for i = 0, 31 do
        local n = i // per + 1
        out[n] = (out[n] or 0) | (values[i] << (i % per * bits))
    end
    return out
end

local function unpack_table(words, bits, into)
    local per = 64 // bits
    for i = 0, 31 do
        into[i] = (words[i // per + 1] >> (i % per * bits)) & ((1 << bits) - 1)
    end
end

-- The tables as `api:keep`'s keys: their names and their values' bits.
-- The pad's words are 32 bits, as the original compares them. The edited
-- pad table isn't kept: state 2 fills it before anything reads it. The
-- edited keys are, as the trace shows them before the page first opens.
local KEY_KEPT = { { "keys", "key_data", 8 }, { "edit", "key_edit", 8 }, { "pad", "key_pad", 32 } }

-- The count, the offset and the choice aren't kept: the page always leaves
-- the first two at 0 (state 0xB sets the count, nothing but 0 is written to
-- the offset), and `Config_set_data` clears the choice on every visit.
local function key_restore(api)
    for _, kept in ipairs(KEY_KEPT) do
        local words, count = {}, 32 * kept[3] // 64
        for n = 1, count do
            words[n] = api:kept(kept[2] .. n)
        end
        if #words == count then
            unpack_table(words, kept[3], key_work[kept[1]])
        end
    end
end

local function key_keep(api)
    for _, kept in ipairs(KEY_KEPT) do
        for n, word in ipairs(pack_table(key_work[kept[1]], kept[3])) do
            api:keep(kept[2] .. n, word)
        end
    end
end

-- config.ini's `KeyDef` or `JoyDef` (`M.open`'s `key_def` and `joy_def`):
-- bytes in hex, 32 keys or 32 words of four bytes, low byte first.
local function key_definition(text, size, into)
    local bytes = {}
    for byte in text:gmatch("%x%x") do
        bytes[#bytes + 1] = tonumber(byte, 16)
    end
    if #bytes ~= 32 * size then
        return false
    end
    for i = 0, 31 do
        local value = 0
        for b = size, 1, -1 do
            value = value << 8 | bytes[i * size + b]
        end
        into[i] = value
    end
    return true
end

-- The player's bindings as the page lists them (`M.on_bindings`): each
-- row's key in the key table, the action's first key that isn't one of the
-- page's fixed keys, and each row's word in the pad table, at the button
-- of the action's first pad source the table has and no earlier row took
-- (a button holds one word). 0 is none.
local function key_row_key(list)
    for _, name in ipairs(list.keys) do
        if not KEY_FIXED_NAMES[name] then
            return name
        end
    end
    return 0
end

local function key_row_pad(list, taken)
    for _, name in ipairs(list.pads) do
        if PAD_INDEX[name] and not (taken and taken[name]) then
            return name
        end
    end
end

local function key_bound_tables(lists, keys, pad)
    for i = 0, 31 do
        keys[i] = 0
        pad[i] = 0
    end
    local taken = {}
    for row = 0, KEY_EXIT_ROW - 1 do
        local entry = KEY_ROWS[row]
        local list = lists[entry.action]
        keys[entry.key] = key_row_key(list)
        local button = key_row_pad(list, taken)
        if button then
            taken[button] = true
            pad[PAD_INDEX[button]] = entry.pad
        end
    end
end

-- The pad source a row's word is on in `pad`: the first button from 8, as
-- state 0xC looks for it, or nil.
local function key_word_button(pad, word)
    for i = 8, 31 do
        if pad[i] == word then
            return PAD_BUTTONS[i]
        end
    end
end

local function key_without(list, name)
    local out = {}
    for _, other in ipairs(list) do
        if other ~= name then
            out[#out + 1] = other
        end
    end
    return out
end

-- A row's new list on one device for one of its actions: unchanged, the
-- shipped list when the row is back to the shipped binding, the list
-- without the row's old binding when the row has none now, or else the
-- row's binding first and, of the keyboard's, the page's fixed keys kept.
local function key_row_list(changed, shown, old, base, shipped_first, shipped, fixed)
    if not changed then
        return base
    elseif shown and shown == shipped_first then
        return shipped
    elseif not shown then
        return key_without(base, old)
    end
    local list = { shown }
    if fixed then
        for _, name in ipairs(base) do
            if KEY_FIXED_NAMES[name] and name ~= shown then
                list[#list + 1] = name
            end
        end
    end
    return list
end

local function key_same_list(a, b)
    if #a ~= #b then
        return false
    end
    for i, name in ipairs(a) do
        if b[i] ~= name then
            return false
        end
    end
    return true
end

-- The question's Change with the player's bindings: each row's actions
-- (`KEY_ROWS`' `action` and `also`) get the key and the pad button the
-- page shows for the row, which replace their others on that device; a
-- key or button the page moved to another row comes off them, unless the
-- page still shows it on theirs. After the
-- page's Default every action starts from arklay's shipped lists, keys the
-- page has no place for included. Rows 0 to 3's pad buttons are the
-- directions, which the page doesn't bind.
local function key_send_bindings(api)
    local k = key_work
    local now_lists, shipped_lists = k.bound.now, k.bound.defaults
    local shown_key, shown_pad, old_key, old_pad, taken = {}, {}, {}, {}, {}
    for row = 0, KEY_EXIT_ROW - 1 do
        local entry = KEY_ROWS[row]
        local key = k.edit[entry.key]
        shown_key[row] = key ~= 0 and key or nil
        shown_pad[row] = row >= 4 and key_word_button(k.edit_pad, entry.pad) or nil
        if k.defaulted then
            local first = shipped_lists[entry.action]
            local first_key = key_row_key(first)
            old_key[row] = first_key ~= 0 and first_key or nil
            old_pad[row] = row >= 4 and key_row_pad(first) or nil
        else
            old_key[row] = k.keys[entry.key] ~= 0 and k.keys[entry.key] or nil
            old_pad[row] = row >= 4 and key_word_button(k.pad, entry.pad) or nil
        end
        if shown_key[row] and shown_key[row] ~= old_key[row] then
            taken[shown_key[row]] = row
        end
        if shown_pad[row] and shown_pad[row] ~= old_pad[row] then
            taken[shown_pad[row]] = row
        end
    end
    local function keep(list, row)
        local out = {}
        for _, name in ipairs(list) do
            if taken[name] == nil or taken[name] == row or name == shown_key[row] or name == shown_pad[row] then
                out[#out + 1] = name
            end
        end
        return out
    end
    local changes, any = {}, false
    for row = 0, KEY_EXIT_ROW - 1 do
        local entry = KEY_ROWS[row]
        local key_changed = shown_key[row] ~= old_key[row]
        local pad_changed = shown_pad[row] ~= old_pad[row]
        for _, action in ipairs({ entry.action, entry.also }) do
            local now, shipped = now_lists[action], shipped_lists[action]
            local base = k.defaulted and shipped or now
            local shipped_key = key_row_key(shipped)
            local keys = key_row_list(key_changed, shown_key[row], old_key[row], base.keys,
                shipped_key ~= 0 and shipped_key or nil, shipped.keys, true)
            local pads = key_row_list(pad_changed, shown_pad[row], old_pad[row], base.pads,
                key_row_pad(shipped), shipped.pads, false)
            keys, pads = keep(keys, row), keep(pads, row)
            local change = {}
            if not key_same_list(keys, now.keys) then
                change.keys = keys
            end
            if not key_same_list(pads, now.pads) then
                change.pads = pads
            end
            if change.keys or change.pads then
                changes[action] = change
                any = true
            end
        end
    end
    if any then
        api:set_bindings(changes)
    end
end

-- Whether the page's Default has left the player's bindings other than
-- arklay's shipped ones, though the tables show none of it.
local function key_default_changes()
    local k = key_work
    if not (k.bound and k.defaulted) then
        return false
    end
    for row = 0, KEY_EXIT_ROW - 1 do
        local entry = KEY_ROWS[row]
        for _, action in ipairs({ entry.action, entry.also }) do
            local now, shipped = k.bound.now[action], k.bound.defaults[action]
            if not key_same_list(now.keys, shipped.keys) or not key_same_list(now.pads, shipped.pads) then
                return true
            end
        end
    end
    return false
end

-- The key the page's tables take of those newly down: with the player's
-- bindings its name, unless it is one of the page's fixed keys; otherwise
-- its virtual key when `Kb_get_state`'s table has it. Of several, the
-- lowest virtual key, as `Kb_get_state` looks through its table in order.
-- And the pad's button as the joypad's (`FUN_0043bb80`'s bit), when it is
-- one from 8 (the directions below aren't read), the lowest of several.
-- Nil for none.
local function key_pressed(keys)
    local best, best_rank
    for n, name in ipairs(keys) do
        local vk = KEY_VK[name]
        local pick, rank
        if key_work.bound then
            if not KEY_FIXED_NAMES[name] then
                pick, rank = name, vk or 0x100 + n
            end
        elseif vk and KB_KEYS[vk] then
            pick, rank = vk, vk
        end
        if pick and (not best_rank or rank < best_rank) then
            best, best_rank = pick, rank
        end
    end
    return best
end

local function key_button_pressed(buttons)
    local best
    for _, name in ipairs(buttons) do
        local index = PAD_INDEX[name]
        if index and index >= 8 and (not best or index < best) then
            best = index
        end
    end
    return best
end

-- The page's fixed keys newly down this tick as the pad's edges: the
-- arrows the directions, Enter and the space bar the decide, Escape the
-- cancel. They move and answer the page whatever the player has bound.
local KEY_FIXED_EDGES = {
    ["key:Up"] = PAD_UP,
    ["key:Down"] = PAD_DOWN,
    ["key:Left"] = PAD_LEFT,
    ["key:Right"] = PAD_RIGHT,
    ["key:Return"] = PAD_CONFIRM,
    ["key:Space"] = PAD_CONFIRM,
    ["key:Escape"] = PAD_CANCEL,
}

local function key_fixed_edges()
    local edges = 0
    for _, name in ipairs(s.keys_down) do
        edges = edges | (KEY_FIXED_EDGES[name] or 0)
    end
    return edges
end

-- The trace's `kc`: the count, the panel's offset and the choice, then the
-- table being edited (a key of the player's bindings as its virtual key,
-- or 0 for one the original has none for).
local function key_trace()
    local bytes = {}
    for i = 0, 31 do
        local key = key_work.edit[i]
        if type(key) == "string" then
            key = KEY_VK[key] or 0
        end
        bytes[#bytes + 1] = string.format("%02x", key)
    end
    return string.format("%d,%d,%d/%s", key_work.count, key_work.slide, key_work.choice, table.concat(bytes))
end

-- `parts.tim`'s glyphs, 14 by 14, of the pad's buttons as Classic REbirth
-- has them for this layout (its table in `ddraw.dll`, by the joypad's
-- button: the directions, then A, B, X, Y, the menu and the view buttons
-- from 8, the sticks' and the left trigger from 14, the right trigger at
-- 17): as they stand, lit under the cursor, and red when the page has
-- changed them. Buttons 4 to 7 are zeros in the table, which Classic
-- REbirth draws as they are: the sheet's tile at 0, 0.
local KEY_PAD_GLYPHS = {
    [0] = { { 188, 72 }, { 223, 227 }, { 188, 155 } },
    [1] = { { 146, 30 }, { 188, 183 }, { 146, 114 } },
    [2] = { { 174, 72 }, { 209, 227 }, { 172, 155 } },
    [3] = { { 202, 72 }, { 237, 227 }, { 202, 155 } },
    [4] = { { 0, 0 }, { 0, 0 }, { 0, 0 } },
    [5] = { { 0, 0 }, { 0, 0 }, { 0, 0 } },
    [6] = { { 0, 0 }, { 0, 0 }, { 0, 0 } },
    [7] = { { 0, 0 }, { 0, 0 }, { 0, 0 } },
    [8] = { { 160, 30 }, { 13, 241 }, { 160, 114 } },
    [9] = { { 174, 30 }, { 27, 241 }, { 174, 114 } },
    [10] = { { 188, 30 }, { 41, 241 }, { 188, 114 } },
    [11] = { { 202, 30 }, { 55, 241 }, { 202, 114 } },
    [12] = { { 216, 30 }, { 69, 241 }, { 216, 114 } },
    [13] = { { 230, 30 }, { 83, 241 }, { 230, 114 } },
    [14] = { { 160, 58 }, { 97, 241 }, { 160, 141 } },
    [15] = { { 174, 58 }, { 111, 241 }, { 174, 141 } },
    [16] = { { 188, 58 }, { 125, 241 }, { 188, 141 } },
    [17] = { { 146, 183 }, { 160, 183 }, { 174, 183 } },
}

-- `Config_draw_key` (0x44CD40): the sheet's glyph for a virtual key that
-- has one, `{u, v, w}`. The number pad's keys are the underlined digits
-- and signs; a letter or a digit is the font's own cell.
local KEY_GLYPHS = {
    [0x08] = { 0x35, 0xB0, 15 },
    [0x09] = { 0x17, 0xB0, 15 },
    [0x10] = { 0x26, 0xB0, 15 },
    [0x11] = { 0x08, 0xB0, 15 },
    [0xF0] = { 0x44, 0xB0, 15 },
    [0x6A] = { 0xD8, 0x56, 14 },
    [0x6B] = { 0xD8, 0x48, 14 },
    [0x6D] = { 0xE6, 0x48, 14 },
    [0x6E] = { 0xA0, 0x48, 14 },
    [0x6F] = { 0xE6, 0x56, 14 },
    [0xBA] = { 0xE6, 0x3A, 14 },
    [0xBB] = { 0x92, 0x2C, 14 },
    [0xBC] = { 0x92, 0x56, 14 },
    [0xBE] = { 0xA0, 0x56, 14 },
    [0xC0] = { 0xAE, 0x56, 14 },
    [0xDC] = { 0xBC, 0x56, 14 },
    [0xDE] = { 0xCA, 0x56, 14 },
    [0xE2] = { 0xD8, 0x3A, 14 },
}
for digit = 0, 9 do
    local row = digit == 9 and 2 or digit < 3 and 0 or 1
    KEY_GLYPHS[0x60 + digit] = { 0x92 + (digit + 4 + (digit > 2 and 1 or 0)) * 14 % 0x62, 0x10 + row * 28, 14 }
end
-- The arrow keys: the sheet's thin arrows.
for key = 0x25, 0x28 do
    KEY_GLYPHS[key] = { (key * 14 + 0x80) & 0xFF, 0x10, 14 }
end

-- The keys `Config_draw_key` draws from the font's own sheet (texture 8):
-- a letter or a digit is its own cell, and four of the punctuation keys
-- are the cells of `[`, `]`, `_` and `\`.
local KEY_FONT_CELLS = { [0xDB] = "[", [0xDD] = "]", [0xBD] = "_", [0xBF] = "\\" }

-- A changed key's colour, which the cursor's doesn't replace.
local KEY_RED = { 0x80, 0x10, 0x10 }

-- The pad's button whose word is `word` in the table being edited.
local function key_pad_button(word)
    for i = 0, 31 do
        if key_work.edit_pad[i] == word then
            return i
        end
    end
end

-- The list (0x44C5D0): the rows the count has reached, `type / 5` rows short
-- of them all, the cursor's lit, and a changed key or button red.
local function key_draw_list(rows_short, cursor)
    local o = s.opt
    option_sprt(OPT_WORDS, 0x8C, 0x14, 0xE2, 0, 0x1E, OPT_GREY)
    s.sprites[#s.sprites].h = 12
    for row = 0, 10 - rows_short do
        local on = row == cursor
        if row == KEY_EXIT_ROW then
            local question = o.state == 0xF
            s.opt_texts[#s.opt_texts + 1] = {
                x = question and 0x98 or 0x8E,
                y = KEY_LAST_Y,
                text = question and "Change" or "Exit",
                on = on and key_work.choice == 0,
            }
            s.opt_texts[#s.opt_texts + 1] = {
                x = question and 0xE5 or 0xD4,
                y = KEY_LAST_Y,
                text = question and "Leave" or "Default",
                on = on and key_work.choice == 1,
            }
        else
            local entry = KEY_ROWS[row]
            s.opt_texts[#s.opt_texts + 1] = { x = 0xAE, y = entry.y, text = entry.name, on = on }
            local button = key_pad_button(entry.pad)
            -- With the player's bindings a button Classic REbirth's table
            -- has no glyph for is written by its name.
            local glyph = button and KEY_PAD_GLYPHS[button]
            if key_work.bound and button and button >= 4 and button < 8 then
                glyph = nil
            end
            local changed = button and key_work.pad[button] ~= key_work.edit_pad[button]
            if glyph then
                local at = glyph[changed and 3 or on and 2 or 1]
                option_sprt(OPT_PARTS, 0x8C, entry.y, at[1], at[2], 14, OPT_GREY)
            elseif button and key_work.bound then
                local name = PAD_BUTTONS[button]
                s.opt_texts[#s.opt_texts + 1] = {
                    key = 0x8C,
                    y = entry.y,
                    text = PAD_LABELS[name] or name:match(":(.*)"),
                    on = on,
                    red = changed,
                }
            end
            local key = key_work.edit[entry.key]
            local changed = key ~= key_work.keys[entry.key]
            -- A key of the player's bindings is drawn as its virtual key,
            -- or, when the original has no glyph for it, written by its
            -- name with the page's font.
            local name
            if type(key) == "string" then
                name = key
                key = KEY_VK[key] or -1
            end
            local sheet = KEY_GLYPHS[key]
            if sheet then
                local colour = changed and KEY_RED or option_colour(on)
                option_sprt(OPT_PARTS, 0xA2 - (sheet[3] == 15 and 7 or 6), entry.y, sheet[1], sheet[2], sheet[3], colour)
            elseif key >= 0x30 and key <= 0x39 or key >= 0x41 and key <= 0x5A or KEY_FONT_CELLS[key] then
                local text = KEY_FONT_CELLS[key] or string.char(key)
                s.opt_texts[#s.opt_texts + 1] = { key = 0x9C, y = entry.y, text = text, on = on, red = changed }
            elseif name then
                s.opt_texts[#s.opt_texts + 1] = { key = 0x9C, y = entry.y, text = name:match(":(.*)"), on = on, red = changed }
            end
        end
    end
end

-- The page's draw (0x44B180's cases 9 to 0xF): the panel (`FUN_0044c570`,
-- a tile added at 0x19 a channel), the list from state 10, and the
-- player's model: its walk in (`FUN_0044d990(1)`), its turn to face the
-- viewer, then the row under the cursor acted out (`FUN_0044b3c0`).
local function key_draw(api)
    local o = s.opt
    s.key_panel = { x = key_work.slide + 0x88, y = 0x11, w = 0xB1, h = 0xD1 }
    s.key_model = true
    if o.state == 9 then
        api:option_model("walk")
    elseif o.state == 10 then
        key_draw_list(o.type // 5, -1)
        api:option_model("face")
    else
        key_draw_list(0, o.type)
        api:option_model("row", o.type)
    end
end

-- State 0xC (`Config_main`): the key state 0xB took becomes the row's, and
-- the row's old key goes to whichever entry of the table held the new one
-- (the last); the pad's button takes the row's word, and the button that
-- had the word takes the new button's old one (the first from 8). The
-- directions' rows take no pad button. Either way the list is back on the
-- next tick.
local function key_bind(row)
    local o, k = s.opt, key_work
    local entry = KEY_ROWS[row]
    if k.key_down then
        local found
        for i = 0, 31 do
            if k.edit[i] == k.key_down then
                found = i
            end
        end
        if found then
            k.edit[found] = k.edit[entry.key]
        end
        k.edit[entry.key] = k.key_down
        o.state = 0xB
    end
    if not k.button_down then
        return
    end
    o.state = 0xB
    if row < 4 then
        return
    end
    for i = 8, 31 do
        if k.edit_pad[i] == entry.pad then
            k.edit_pad[i] = k.edit_pad[k.button_down]
            break
        end
    end
    k.edit_pad[k.button_down] = entry.pad
end

-- A move onto the back step's or the aim's row turns the model back to
-- face the viewer before it acts the row out (`0x6893CC`).
local function key_turn_back(api)
    if s.opt.type == 1 or s.opt.type == 4 then
        api:option_model("turn_back")
    end
end

-- The page's ticks (`Config_main`'s cases 2 and 9 to 0xF).
local function key_main(api)
    local o = s.opt
    local k = key_work
    local trg = s.edge
    if o.state == 2 then
        copy_table(k.keys, k.edit)
        copy_table(k.pad, k.edit_pad)
        k.defaulted = false
        k.count = 0x1E
        s.cue(8)
        o.state = 9
        k.choice = 0
        -- `FUN_0044d990(0)`: the model starts off to the left.
        api:option_model("start")
    elseif o.state == 9 then
        k.count = k.count - 1
        if k.count < 0 or trg & PAD_CONFIRM ~= 0 then
            o.state = 10
            k.slide = 0
            o.type = 0x36
        end
        -- The decide puts the model in its place at once; and every tick
        -- its routine is the walk's.
        if trg & PAD_CONFIRM ~= 0 then
            api:option_model("place")
        end
        api:option_model("walk_on")
    elseif o.state == 10 then
        k.held = 0
        o.type = o.type - 1
        if o.type == 0 or trg & PAD_CONFIRM ~= 0 then
            o.type = 4
            o.state = 0xB
            k.count = 0
        end
    elseif o.state == 0xB then
        -- The rows move on the page's own edges of the directions (the
        -- joypad's and the keyboard's arrows, `0x99CF70`), not the title's.
        -- A press that was let go within the tick reaches the screen with
        -- no held bit, and is a press here as well.
        local dirs = PAD_UP | PAD_DOWN | PAD_LEFT | PAD_RIGHT
        local held = s.raw & dirs
        trg = (held & ~k.held) | (s.edge & ~s.raw & dirs)
        k.held = held
        -- The fixed keys are what they are, whatever else they are bound
        -- to: on their tick nothing bound moves the page.
        local fixed = key_fixed_edges()
        local decide = s.key_trg & KEY_CONFIRM ~= 0
        if fixed ~= 0 then
            trg, decide = fixed & dirs, fixed & PAD_CONFIRM ~= 0
        end
        -- A key or a pad button newly down (`0x689388`, `0x68939c`), which
        -- state 0xC binds to the row on the next tick; on the last row it
        -- is the decide key.
        k.key_down = key_pressed(s.keys_down)
        k.button_down = key_button_pressed(s.buttons_down)
        if k.key_down or k.button_down or o.type == KEY_EXIT_ROW and decide then
            s.cue(SE_DECIDE)
            if o.type ~= KEY_EXIT_ROW then
                o.state = 0xC
            elseif k.choice ~= 0 then
                o.state = 0xE
            elseif same_table(k.keys, k.edit) and same_table(k.pad, k.edit_pad) and not key_default_changes() then
                o.state = 0xD
                o.wait = 5
            else
                o.state = 0xF
            end
        elseif trg & PAD_UP ~= 0 then
            s.cue(SE_CURSOR)
            o.type = o.type - 1
            if o.type < 0 then
                o.type = KEY_EXIT_ROW
            end
            key_turn_back(api)
        elseif trg & PAD_DOWN ~= 0 then
            s.cue(SE_CURSOR)
            o.type = o.type + 1
            if o.type > KEY_EXIT_ROW then
                o.type = 0
            end
            key_turn_back(api)
        elseif trg & (PAD_LEFT | PAD_RIGHT) ~= 0 and o.type == KEY_EXIT_ROW then
            s.cue(SE_CURSOR)
            k.choice = k.choice ~ 1
        end
    elseif o.state == 0xC then
        key_bind(o.type)
    elseif o.state == 0xD then
        o.wait = o.wait - 1
        if o.wait == 0 then
            o.state = 1
            o.type = 0
            o.cursor = 0
        end
    elseif o.state == 0xE then
        if k.bound then
            -- arklay's own defaults for the rows' actions.
            key_bound_tables(k.bound.defaults, k.edit, k.edit_pad)
            k.defaulted = true
        else
            copy_table(key_defaults(k.keys), k.edit)
            copy_table(pad_defaults(), k.edit_pad)
        end
        o.state = 0xB
    elseif o.state == 0xF then
        -- Any key or pad button answers too, as the decide key does.
        local fixed = key_fixed_edges()
        if fixed ~= 0 then
            trg = fixed
        end
        if trg & (PAD_LEFT | PAD_RIGHT) ~= 0 and fixed & (PAD_CONFIRM | PAD_CANCEL) == 0 then
            s.cue(SE_CURSOR)
            k.choice = k.choice ~ 1
        elseif trg & (PAD_CONFIRM | PAD_CANCEL) ~= 0 or key_pressed(s.keys_down) or key_button_pressed(s.buttons_down) then
            s.cue(SE_DECIDE)
            if k.choice == 0 then
                -- With the player's bindings the change is theirs: applied
                -- at once and saved.
                if k.bound then
                    key_send_bindings(api)
                end
                copy_table(k.edit, k.keys)
                copy_table(k.edit_pad, k.pad)
            end
            o.state = 0xD
            o.wait = 5
        end
    end
end

-- The draw (0x44B180), by the state `Config_main` left.
local function option_draw(api)
    local o = s.opt
    local state = o.state
    if state == 1 or state == 3 then
        option_sprt(OPT_WORDS, 0x61, 0x4B, 0x3A, 0, 0x7E, option_colour(o.cursor == 0))
        option_sprt(OPT_WORDS, 0x41, 0x63, 0x3A, 0x0E, 0xBD, option_colour(o.cursor == 1))
        option_sprt(OPT_WORDS, 0x40, 0x7B, 0x36, 0xD2, 0x46, option_colour(o.cursor == 2))
        -- The mode beside SOUND (`Config_draw_monoraul`, 0x44BD80, and
        -- `Config_draw_stereo`, 0x44BE10), in Classic REbirth's print too.
        s.opt_texts[#s.opt_texts + 1] = { y = 0x7B, text = OPT_SPEAKERS[sound.speaker], on = o.cursor == 2 }
        option_exit(0x85, 0x93, o.cursor == 3)
    elseif state == 4 or state == 8 then
        option_sprt(OPT_WORDS, 0x7D, 0x32, 0x36, 0xD2, 0x46, OPT_GREEN)
        -- `Config_draw_sound` (0x44BFE0): the mode, the quality, the two
        -- volumes and EXIT.
        option_row("mode", 0x50, "MODE", OPT_SPEAKERS[sound.speaker], o.type == 0)
        option_row("quality", 0x63, "QUALITY", OPT_QUALITIES[sound.quality], o.type == 1)
        option_volume("bgm", 0x76, "BGM VOLUME", sound.bgm, o.type == 2)
        option_volume("se", 0x89, "SE.VOLUME", sound.se, o.type == 3)
        option_exit(0x84, 0x9C, o.type == 4)
    elseif state == 7 then
        option_exit(0xF5, 0xCA, true)
    elseif state >= 9 and state ~= 0xD and state <= 0xF then
        key_draw(api)
    end
end

-- A volume a step down or up: one, or ten with the decide key held, kept
-- within 1 to 100.
local function option_step(value, way)
    value = value + way * (s.held_confirm and 10 or 1)
    if value < 1 then
        return 1
    end
    return value > 100 and 100 or value
end

-- The SOUND page (state 4): the rows on the edges, the values on the raw
-- pad's left and right, each change followed by state 8's five ticks.
local function option_sound()
    local o = s.opt
    local trg = s.edge
    if trg & PAD_UP ~= 0 then
        if o.type == 0 then
            return
        end
        s.cue(SE_CURSOR)
        o.type = o.type - 1
    end
    if trg & PAD_DOWN ~= 0 then
        if o.type == 4 then
            return
        end
        s.cue(SE_CURSOR)
        o.type = o.type + 1
    end
    if trg & PAD_CANCEL ~= 0 then
        s.cue(SE_CANCEL)
        o.state = 1
        o.type = 0
    end
    if trg & PAD_CONFIRM ~= 0 and o.type == 4 then
        s.cue(SE_DECIDE)
        o.state = 1
        o.type = 0
    end
    local function changed()
        o.state = 8
        o.wait = 5
    end
    if s.raw & PAD_LEFT ~= 0 then
        if o.type == 0 then
            s.cue(SE_CURSOR)
            sound.speaker = sound.speaker == 2 and 1 or 2
            changed()
        elseif o.type == 1 then
            sound.quality = ({ [0] = 2, 0, 1 })[sound.quality]
            s.cue(SE_CURSOR)
            changed()
        elseif o.type == 2 and sound.bgm > 1 then
            s.cue(SE_CURSOR)
            sound.bgm = option_step(sound.bgm, -1)
            changed()
        elseif o.type == 3 and sound.se > 1 then
            s.cue(SE_CURSOR)
            sound.se = option_step(sound.se, -1)
            changed()
        end
    end
    if s.raw & PAD_RIGHT ~= 0 then
        if o.type == 0 then
            s.cue(SE_CURSOR)
            sound.speaker = sound.speaker == 1 and 2 or 1
            changed()
        elseif o.type == 1 then
            sound.quality = ({ [0] = 1, 2, 0 })[sound.quality]
            s.cue(SE_CURSOR)
            changed()
        elseif o.type == 2 and sound.bgm < 100 then
            s.cue(SE_CURSOR)
            sound.bgm = option_step(sound.bgm, 1)
            changed()
        elseif o.type == 3 and sound.se < 100 then
            s.cue(SE_CURSOR)
            sound.se = option_step(sound.se, 1)
            changed()
        end
    end
end

-- The way out: slot 0 fades to black by 0x400 a tick.
local function option_leave()
    s.opt.state = 0x16
    fade_set(0x200, 0x400)
end

-- `Config_main`: one state a tick, then the draw of the state it left.
local function option_main(api)
    local o = s.opt
    local trg = s.edge
    if o.state == 0 then
        if fade_done(0) then
            o.state = 1
        end
        o.cursor = 0
    elseif o.state == 1 then
        o.type = 0
        if trg & PAD_START ~= 0 then
            s.cue(SE_CANCEL)
            option_leave()
        end
        if trg & PAD_UP ~= 0 and o.cursor > 0 then
            s.cue(SE_CURSOR)
            o.cursor = o.cursor - 1
        end
        if trg & PAD_DOWN ~= 0 and o.cursor < 3 then
            s.cue(SE_CURSOR)
            o.cursor = o.cursor + 1
        end
        -- The decide adds the row to the state as it stands, which after a
        -- START on the same tick is a state the original has no case for;
        -- here START's way out stands.
        if trg & PAD_CONFIRM ~= 0 and o.state == 1 then
            if o.cursor == 3 then
                s.cue(SE_CANCEL)
                o.state = 6
            else
                s.cue(SE_DECIDE)
                o.state = o.cursor + 2
            end
        end
        if trg & PAD_CANCEL ~= 0 then
            s.cue(SE_CANCEL)
            option_leave()
        end
    elseif o.state == 2 or o.state >= 9 and o.state <= 0xF then
        key_main(api)
    elseif o.state == 3 then
        s.background = api:picture("ui/option/color2")
        o.state = 7
    elseif o.state == 4 then
        option_sound()
    elseif o.state == 6 then
        option_leave()
    elseif o.state == 7 then
        if trg & (PAD_CONFIRM | PAD_CANCEL) ~= 0 then
            s.cue(trg & PAD_CONFIRM ~= 0 and SE_DECIDE or SE_CANCEL)
            o.state = 1
            s.background = api:picture("ui/option/room")
        end
    elseif o.state == 8 then
        o.wait = o.wait - 1
        if o.wait == 0 then
            o.state = 4
        end
    elseif o.state == 0x16 then
        -- `Movie_set(2)`: this frame and the next aren't presented, so the
        -- screen keeps the fade's last one.
        if fade_done(0) then
            o.state = 0x17
            s.frame = "held"
        end
    elseif o.state == 0x17 then
        o.state = 0
        o.step = 2
        s.frame = "held"
        return
    end
    option_draw(api)
end

-- One tick of the option task.
local function option_task(api)
    local o = s.opt
    if o.step == 0 then
        -- `Config_set_data`: black on both buffers, the room's picture and
        -- the fade in by 0x1800 a tick. The pad's repeat is the status
        -- screen's mask with its own delays, which the title keeps after.
        s.rep_mask, s.rep_delay = 0xF01C, 0x40C
        s.limiter = 2
        key_work.choice = 0
        if o.player then
            -- From play `FUN_0044af00` runs in its place: the page's model
            -- is the player as play has them, given the handgun it names.
            api:option_model("make", o.player.id, o.player.weapon, o.player.disc)
        else
            -- `FUN_0044b100`, before it: the player KEYCONFIG's page shows
            -- is Leon or Claire by the title's generator, a pick every
            -- visit, so the title's later picks (its film, its demo) are
            -- one further on.
            o.model = title_rnd(api, 2)
            -- The model is the character's, holding their handgun (`Type`
            -- `Id + 2`), from the files of the disc `fg_status` bit 31
            -- names (Claire's after her new game or gallery); the page's
            -- statics outlive it.
            api:option_model("make", o.model, o.model + 2, s.claire and 1 or 0)
        end
        s.background = api:picture("ui/option/room")
        fade_set(0x200, -0x1800)
        o.step = 1
        -- The picture is the draw's (`Bg_draw`), which this tick hasn't.
        s.frame = "black"
    elseif o.step == 1 then
        option_main(api)
        option_keep(api)
        -- The player's bindings are the settings', not the page's to keep.
        if not key_work.bound then
            key_keep(api)
        end
    else
        -- The exit: the task ends, and the title's wakes on the next tick;
        -- from play, `FUN_0044b020` puts the player back and `Game_loop`
        -- wakes instead.
        if o.player then
            s.exit = "resume"
        end
        s.opt = nil
        s.frame = "black"
    end
end

-- `Title_main`'s step 5 (0x503B20): the logo's slide from the top and the
-- white tiles' level, then the menu.
local function title_enter()
    if s.menu == 0 then
        s.flash = 0x36
        s.logo_count = 0x16
        s.logo = 0
    end
    s.disp = 1
    s.menu = 0
    -- The tiles (0x540790 and 0x5407B0): two bands taken away at the white's
    -- level, drawn on this tick only, in front of the fade.
    if s.flash > 0 then
        s.bands = s.flash
    end
end

-- `Title_main`'s step 1, the menu (`Title_main_select`): the fade in, the
-- demo's count, the rows, and the confirm's flash and fade out.
local function title_select(api)
    local sub = s.sub
    if sub == 1 or sub == 2 or sub == 5 then
        if not fade_done() then
            moji_sel()
            title_image()
            s.sleeping = true
            return
        end
        if sub == 1 then
            fade_set(0x200, 0x80)
            fade_adjust(0x200)
            s.sub = 2
            -- The original carries on into step 2's check on the same tick.
            if not fade_done() then
                moji_sel()
                title_image()
                s.sleeping = true
                return
            end
        end
        fade_set(0x200, 0)
        fade_adjust(0x7FFF)
        s.sub = sub == 5 and 6 or 3
        s.sleeping = true
        return
    end
    if sub == 3 or sub == 6 then
        s.disp = s.sel + 2
        moji_license()
        s.sub = 0
        return
    end
    -- The rows.
    s.kido = (s.kido + s.add) & 0xFFFF
    fade_set(0x200, 0)
    fade_adjust(s.kido)
    if fade_done() then
        s.add = 0
        s.kido = 0xFFFF
    end
    s.demo = s.demo + 1
    if s.demo > 0x707 then
        if s.demo == 0x708 then
            s.add = 0x100
            s.kido = 0
        elseif fade_done() then
            -- The demo's pad file is loaded and step 3 starts it: Leon's
            -- or Claire's (`pl<n>\pld\pdemo<n><cycle>.dat`), of the three
            -- the title plays in turn (`0x989E7F`). The pack has them as
            -- `demo/<cycle * 2 + n>.dat`.
            fade_set(0x200, 0)
            fade_adjust(0x7FFF)
            local cycle = api:kept("demo_cycle") or 0
            -- The pick is `fg_status`'s bit 31 too (`FUN_00509CB0`).
            local pick = title_rnd(api, 2)
            s.claire = pick == 1
            s.reel = cycle * 2 + pick
            api:keep("demo_cycle", (cycle + 1) % 3)
            s.attract = true
            s.disp = 3
        end
        if s.edge & 0x9FF ~= 0 then
            s.cue(SE_CANCEL)
            s.demo = 0
            s.add = 0xF000
            s.step = 0
        end
        moji_license()
        s.sub = 0
        return
    end
    if s.edge ~= 0 then
        s.demo = 0
    end
    if s.menu == MENU_ROWS then
        sel_menu()
        moji_license()
        s.sub = 0
        return
    elseif s.menu ~= MENU_OUT then
        sub_menu(api)
        moji_license()
        s.sub = 0
        return
    end
    if s.sel == 2 then
        -- OPTION: the decide cue and a fade to black.
        s.cue(SE_DECIDE)
        fade_set(0x200, 0x1800)
        fade_adjust(0x200)
        s.sub = 5
        if not fade_done() then
            title_image()
            moji_sel()
            s.sleeping = true
            return
        end
        return
    end
    s.cue(SE_CONFIRM_A)
    s.cue(SE_CONFIRM_B)
    fade_set(0x100, -0x800)
    s.sub = 1
    if not fade_done() then
        moji_sel()
        title_image()
        s.sleeping = true
    end
end

local function title_main(api)
    if s.disp == 1 then
        title_select(api)
    elseif s.disp == 5 then
        title_enter()
    elseif s.disp == 2 then
        -- `Title_main_load` (0x505320): its first tick starts `Mem_card`
        -- (the load screen) and sleeps under it; the tick after that task
        -- ends without a load it reloads the picture and starts the title
        -- again from `Title_init`. A load doesn't come back here.
        if s.sub == 0 then
            s.sub = 1
            s.limiter = 2
            s.exit = "save_load"
        elseif s.loaded then
            -- A save was read (`fg_system`'s 0x400 down): step 3 is the
            -- hand-over to the game, on the next tick.
            s.fg_system = s.fg_system & ~FG_NEW_GAME
            s.disp = 3
            s.sub = 0
        else
            -- Without a load: the extra's title the load came from (the
            -- 4th Survivor's under `fg_system`'s 8, Extreme Battle's under
            -- 0x1000000), loaded again, or the title's.
            s.fg_system = s.fg_system & ~FG_NO_LOAD
            if s.fg_system & FG_EXTRA ~= 0 then
                s.mv = 3
            elseif s.fg_system & FG_EXTREME ~= 0 then
                s.mv = 5
            else
                s.background = s.title_background
                s.mv = 1
            end
            s.sub = 0
        end
    elseif s.disp == 3 and s.loaded then
        -- `Title_game_init` starts the prologue's task for a load too, and
        -- `Prologue_load` ends it at once unless the save's place is a
        -- scenario's start (0xF or 0x10, the save a main game's results
        -- write), whose sequence then runs before the game starts.
        local mv = s.load and Prologue.sequence(s.load.status, s.load.place)
        if mv and s.prologue_art[mv] then
            s.game_init = 0
            s.pro_mv = mv
        else
            s.exit = "continue"
        end
    elseif s.disp == 3 and s.fg_system & FG_EXTREME ~= 0 then
        -- Extreme Battle's game: `Title_game_init`'s step 1 starts the
        -- character's choice (`ExBattle`, 0x4EA320, task 1) under
        -- `fg_system`'s 0x1000000, whatever its 8, and its step 2, once
        -- the choice has woken the title's task, the game in room 612.
        s.game_init = 0
        s.exb_start = true
    elseif s.disp == 3 and s.fg_system & 8 ~= 0 then
        -- The 4th Survivor's or To-fu's game (`Title_game_init`'s extras
        -- branch, 0x506750): no prologue, HUNK (0xC) or, with
        -- `fg_system`'s 1, TOFU (0xD) in room 304.
        s.exit = "new_game"
        s.character = s.claire and 1 or 0
        s.choice = { extra_player = s.fg_system & 1 ~= 0 and 0xD or 0xC }
    elseif s.disp == 3 then
        s.exit = s.attract and "attract" or "new_game"
        if not s.attract and s.prologue_art[s.claire and 1 or 0] then
            -- `Title_game_init`'s step 2 starts the prologue's task on the
            -- next tick (0x506750) and the game waits for it to end. A new
            -- game is always a first scenario's.
            s.exit = nil
            s.game_init = 0
            s.pro_mv = s.claire and 1 or 0
        end
        s.character = s.claire and 1 or 0
        -- What the game starts with besides the character: the difficulty
        -- confirm's EASY bit and `hard_mode`, and ARRANGE MODE's
        -- `censorship_off`, which the new game's setup keeps in its saved work.
        s.choice = {
            easy = s.fg_system & FG_EASY ~= 0,
            hard_mode = s.hard_mode ~= 0,
            censorship_off = s.censorship_off ~= 0,
        }
    elseif s.disp == 4 then
        -- OPTION (`Title_main_option`, 0x505400): step 4 starts the option
        -- task, which runs from this tick while the title's sleeps, and
        -- leaves the title to start again from `Title_init` once it ends.
        s.disp = 1
        s.mv = 1
        s.opt = option_new()
    end
end

-- `Title_game_init` (0x506750) from the tick after the hand-over, for a
-- new game or the load of a scenario's start: its step 2 starts the
-- prologue's task (`Prologue`, 0x4CEFF0), which runs from the next tick,
-- and its step 3 waits for that task's end, the tick the game is started
-- on.
local function game_init(api, input)
    s.game_init = s.game_init + 1
    if s.exb_start then
        ex.choice(api, input)
        return
    end
    if s.game_init == 1 then
        s.init, s.sub = 0, 2
        fade_off(0)
        s.background = nil
        s.pro = Prologue.new(PROLOGUE_FADES, s.pro_mv)
        return
    end
    s.sub = 3
    -- `Prologue_load`, a load's title still on the game's (0x4CF2C1).
    s.limiter = 0
    Prologue.tick(s.pro, input)
    -- The narration is the sequence's character's: bit 31 of the entry.
    Prologue.sound(api, s.pro, s.pro_mv & 1)
    if s.pro.done then
        s.exit = s.loaded and "continue_prologue" or "new_game"
    elseif s.pro.film then
        -- The title sleeps while the film plays (`M.on_film`).
        s.exit = "film"
    end
end

-- ------------------------------------------- the 4th Survivor's title

-- `FUN_005064E0(c, c21, semi)`: the logo's four pieces (words 17 to 20, on
-- texture 0x15, depth 11) at `c` when it isn't 0, then the name (word 21,
-- depth 12) at `c21`. Their code has no semi-transparent bit, so both are
-- opaque, `semi` or not.
local function survivor_logo(c, c21)
    local function add(entry, colour, depth)
        local m = MOJI[entry]
        local w = s.work[entry]
        s.sprites[#s.sprites + 1] = {
            page = 3, u = m[5], v = m[6], w = m[3], h = m[4],
            x = w.x, y = w.y, colour = colour, depth = depth,
        }
    end
    if c ~= 0 then
        for entry = 17, 20 do
            add(entry, c, 11)
        end
    end
    add(21, c21, 12)
end

-- `FUN_00506440`: START and EXIT (words 14 and 15), the chosen one lit.
local function survivor_rows()
    for row = 0, 1 do
        local entry = 14 + row
        draw_word(entry, row == s.cur and u8(s.pulse + 0x20) or 0x20, s.work[entry].y)
    end
end

-- `Load_title_survivor` (0x505460, `title_mv_state` 3), all in one tick:
-- the mode's core bank (0x12, or To-fu's 0x13), its logo's sheet as
-- texture 0x15, slot 3 at 0x7C00 over its background (`title_o.adt`, or
-- `title_o2.adt`), and the counts for the logo's build-up.
local function survivor_load(api)
    local tofu = s.fg_system & 1 ~= 0
    s.limiter = 0
    api:core_bank(tofu and 0x13 or 0x12)
    pages[3] = api:indexed_page(tofu and "ui/title/tofulogo" or "ui/title/spy_logo")
    fade_off(0)
    fade_off(1)
    fade_off(2)
    fade_set(0x203, 0)
    fade_adjust(0x7C00, 3)
    s.background = api:picture(tofu and "ui/title/title_o2" or "ui/title/title_o")
    moji_set_work()
    s.mv = 4
    s.cur = 0
    s.add = 0
    s.kido = 0
    s.pulse = 0
    s.pulse_step = 2
    s.disp = 0
    s.menu = 0
    s.step = 0
    s.dim = 0
    s.b8c[0] = 0
    s.logo = 0xF0
    s.flash = 0
    s.logo_count = -1
    fade_off(0)
    s.sub = 0
end

-- `FUN_00505670`'s `Ti_Disp_add` 0: the name fades in over 64 ticks (page
-- 0), the logo over 128 (page 1), then slot 3 lifts off the background
-- (page 2) and the decide cue plays. A button skips it all.
local function survivor_build()
    fade_adjust(0x7C00, 3)
    if s.menu == 0 then
        s.dim = u8(s.dim + 2)
        survivor_logo(0, s.dim)
        if s.dim >= 0x80 then
            s.dim = 0x80
            s.menu = s.menu + 1
        end
    elseif s.menu == 1 then
        s.b8c[0] = u8(s.b8c[0] + 1)
        survivor_logo(s.b8c[0], 0x80)
        if s.b8c[0] >= 0x80 then
            s.b8c[0] = 0x80
            s.add = 0xFF00
            s.kido = 0x5A00
            s.menu = s.menu + 1
        end
    elseif s.menu == 2 then
        survivor_logo(0x80, 0x80)
        s.kido = (s.kido + s.add) & 0xFFFF
        fade_adjust(s.kido, 3)
        if fade_done(3) then
            s.cue(SE_DECIDE)
            s.add = 0
            s.kido = 0xFFFF
            s.disp = 1
        end
    end
    if s.edge & 0x9FF ~= 0 then
        s.cue(SE_DECIDE)
        s.disp = s.disp + 1
        s.add = 0xF000
        if s.kido == 0 then
            s.kido = 0x5A00
        end
    end
end

-- `FUN_00505670`'s `Ti_Disp_add` 1, by task 0's +0xA: the rows (0, then
-- 5), START's flash and fade (1, 2) and EXIT's fade (2), then the hand-off
-- (3, 4): START to the new game, EXIT back to `Title_init`.
local function survivor_menu(api)
    local sub = s.sub2
    if sub == 3 or sub == 4 then
        if sub == 3 and s.cur ~= 0 then
            s.sub2 = 4
            api:core_bank(0x10)
        end
        -- `Title_bg_reload`.
        s.background = api:picture("ui/title/title_bg")
        if s.cur == 0 then
            s.mv = 2
            s.disp = 3
        else
            s.mv = 1
        end
        s.sub2 = 0
        return
    end
    if sub ~= 1 and sub ~= 2 and sub ~= 5 then
        s.kido = (s.kido + s.add) & 0xFFFF
        fade_adjust(s.kido, 3)
        if fade_done(3) then
            s.add = 0
            s.kido = 0xFFFF
        end
        if confirm() then
            if not fade_done(3) then
                s.add = 0xF000
                sub = 5
            elseif s.cur == 0 then
                s.fg_system = s.fg_system | FG_NEW_GAME
                s.cue(SE_CONFIRM_A)
                s.cue(SE_CONFIRM_B)
                fade_set(0x100, -0x800)
                s.sub2 = 1
                sub = 1
            else
                s.cue(SE_CANCEL)
                s.fg_system = s.fg_system & 0xFFFFFFF6
                init_global()
                fade_set(0x200, 0x1800)
                fade_adjust(0x200)
                s.sub2 = 2
                sub = 2
            end
        else
            sub = 5
        end
    end
    if sub == 5 then
        pulse()
        if s.edge & PAD_UP ~= 0 and s.cur == 1 then
            s.cue(SE_CURSOR)
            s.cur = 0
        end
        if s.edge & PAD_DOWN ~= 0 and s.cur == 0 then
            s.cue(SE_CURSOR)
            s.cur = 1
        end
        s.dim = s.dim + 0x10 >= 0x80 and 0x80 or s.dim + 0x10
        s.b8c[0] = s.b8c[0] + 0x10 >= 0x80 and 0x80 or s.b8c[0] + 0x10
        survivor_logo(s.b8c[0], s.dim)
        survivor_rows()
        s.sub2 = 0
        return
    end
    if sub == 1 then
        if not fade_done(0) then
            survivor_logo(0x80, 0x80)
            survivor_rows()
            s.sleeping = true
            return
        end
        fade_set(0x200, 0x80)
        fade_adjust(0x200)
        s.sub2 = 2
    end
    -- Sub-step 2.
    if not fade_done(0) then
        survivor_logo(0x80, 0x80)
        survivor_rows()
        s.sleeping = true
        return
    end
    fade_set(0x200, 0)
    fade_adjust(0x7FFF)
    s.sub2 = 3
    s.sleeping = true
end

-- `FUN_00505670` (`title_mv_state` 4). A skip on the logo's last tick
-- leaves `Ti_Disp_add` at 2, past the end of the original's two-entry
-- table (`0x5409EC`), whose next words are EX.BATTLE's (`0x5409F4`): its
-- fade in (0x507110) then runs, which steps `Ti_Disp_add` to 3, and its
-- rows (0x5071C0), all in `title_mv_state` 4, over the 4th Survivor's
-- background, without EX.BATTLE's logo's texture, and with its
-- `fg_system`'s 8 still up, so that START there starts the 4th Survivor's
-- game.
local function survivor_main(api)
    if s.disp == 0 then
        survivor_build()
    elseif s.disp == 1 then
        survivor_menu(api)
    elseif s.disp == 2 then
        ex.fade_in()
    elseif s.disp == 3 then
        ex.menu(api)
    end
end

-- ---------------------------------------------- Extreme Battle's title

-- Texture 0x16, the logo's sheet (`extitle1.adt`).
ex.PAGE = 6

function ex.i32(v)
    v = v & 0xFFFFFFFF
    return v >= 0x80000000 and v - 0x100000000 or v
end

-- C's division by 1024, toward zero.
function ex.div1024(v)
    return v >= 0 and v // 1024 or -((-v) // 1024)
end

-- A word of the work as `AddSprt` draws it, at the work's place and colour,
-- once with the table's blend.
function ex.add_work(entry, page)
    local m = MOJI[entry]
    local w = s.work[entry]
    s.sprites[#s.sprites + 1] = {
        page = page, u = m[5], v = m[6], w = m[3], h = m[4],
        x = w.x, y = w.y, colour = w.r, blend = m[7], depth = 10,
    }
end

-- `FUN_00507770(row, parts, dis, flg)`: with `parts`' 1 the logo, words 29
-- to 32, which slide in from both sides while `demo_countdown` counts down
-- and then fade the second copy of its right half (words 32 and 33, by 8
-- a tick); with its 2 once the count is out the rows, words 25 to 28
-- (LOAD GAME, START, RESULT and EXIT), drawn as `Moji_SelectMode` draws
-- the title's.
function ex.draw(row, parts, dis, flg)
    local work = s.work
    if parts & 1 ~= 0 then
        if s.demo == 0 then
            if work[32].r ~= 0 then
                work[32].r = u8(work[32].r - 8)
                work[33].r = u8(work[33].r - 8)
            end
        else
            s.demo = (s.demo - 1) & 0xFFFF
            local n = s.demo
            if n ~= 0 then
                local square = ex.i32(n * n)
                local left = ex.div1024(ex.i32(square * -0x80))
                local right = ex.div1024(ex.i32(square * 0x80))
                work[29].x = i16(left)
                work[31].x = i16(right)
                work[30].x = i16(0xBC - right)
                work[32].x = i16(right + 0xBC)
            end
            for entry = 29, 32 do
                work[entry].r = 0x80
            end
        end
        for entry = 29, 32 do
            ex.add_work(entry, ex.PAGE)
        end
    end
    if s.demo == 0 and parts & 2 ~= 0 then
        local n = flg == 0 and 8 - s.slide or s.slide
        for k = 0, 3 do
            local entry = 25 + k
            local colour = 0x20
            local y = MOJI[entry][2]
            if s.slide ~= 0 then
                if k == row then
                    local q = (n * n * n * n * dis) >> 12
                    if flg == 0 then
                        y = i16(q - dis + y)
                    else
                        y = i16(y - q)
                    end
                else
                    local d = 0x80 - s.dim
                    colour = u8(0x20 - ((d + ((d >> 31) & 3)) >> 2))
                end
            end
            if k == row and s.slide ~= 8 then
                colour = u8(s.pulse + 0x20)
            end
            work[entry].r = colour
            work[entry].y = y
            if colour ~= 0 then
                draw_word_at(entry, colour, work[entry].x, y)
            end
        end
    end
end

-- `FUN_005079E0(cur, level)`: the level's digits (words 33 to 35) and EXIT
-- (36), dimmed by the slide's `0x691B8C`, the lit one EXIT when `cur` is 1
-- or else the level's digit.
function ex.levels_draw(cur, level)
    for k = 0, 3 do
        local entry = 33 + k
        local w = s.work[entry]
        local d = 0x80 - s.b8c[0]
        local colour = u8(0x20 - ((d + ((d >> 31) & 3)) >> 2))
        if (cur == 1 and k == 3) or (cur == 0 and k == level) then
            colour = u8(s.pulse + 0x20)
        end
        w.r = colour
        draw_word_at(entry, colour, w.x, w.y)
    end
end

-- `FUN_00507AF0(black)`, a step of the way out, by `0x691EF2`: `true` once
-- the screen is black. With `black` a fade to black; without, the
-- confirm's two cues and white flash, then a fade from 0x1000.
function ex.fade_out(black)
    if black then
        if s.ef2 == 0 then
            fade_set(0x200, 0x1800)
            fade_adjust(0x200)
            s.ef2 = 1
        elseif s.ef2 ~= 1 then
            return false
        end
    else
        if s.ef2 == 0 then
            s.cue(SE_CONFIRM_A)
            s.cue(SE_CONFIRM_B)
            fade_set(0x100, -0x800)
            s.ef2 = 1
        end
        if s.ef2 == 1 then
            if fade_done(0) then
                s.ef2 = 2
            end
            return false
        end
        if s.ef2 == 2 then
            fade_set(0x200, 0x80)
            fade_adjust(0x1000)
            s.ef2 = 3
        elseif s.ef2 ~= 3 then
            return false
        end
    end
    if fade_done(0) then
        fade_set(0x200, 0)
        fade_adjust(0x7FFF)
        return true
    end
    return false
end

-- `Load_title_extreme` (0x506F90, `title_mv_state` 5), in one tick: the
-- mode's flags, its core bank (0x14), the logo's sheet as texture 0x16,
-- slot 3 at 0x7C00 over its background, and the counts for its fade in.
function ex.load(api)
    s.fg_system = s.fg_system | FG_EXTREME
    s.fg_status = s.fg_status | FS_EXTREME
    s.limiter = 0
    api:core_bank(0x14)
    if api:has_image("ui/title/extitle1") then
        pages[ex.PAGE] = api:indexed_page("ui/title/extitle1")
    end
    fade_set(0x203, 0)
    fade_adjust(0x7C00, 3)
    if api:has_image("ui/title/extitle") then
        s.background = api:picture("ui/title/extitle")
    end
    moji_set_work()
    s.mv = s.mv + 1
    s.cur = 0
    s.add = 0
    s.kido = 0xF8
    s.pulse = 0
    s.pulse_step = 2
    s.disp = 0
    s.menu = 0
    s.step = 0
    s.page2 = 0
    s.dim = 0x80
    s.b8c[0] = 0
    s.logo = 0xF0
    s.flash = 0
    s.logo_count = -1
    s.slide = 0
    fade_off(0)
    fade_off(1)
    fade_off(2)
    fade_set(0x203, 0)
    fade_adjust(0x7C00, 3)
end

-- `FUN_00507100`'s `Ti_Disp_add` 0 (0x507110): slot 3 lifts off the
-- background over 62 ticks, or 8 once a button shows the logo; then the
-- logo's slide (`demo_countdown` 0x20) and the rows.
function ex.fade_in()
    fade_adjust(i16(s.kido) << 7, 3)
    if s.edge & 0x9FF ~= 0 then
        s.demo = 0x20
        s.menu = 1
    end
    s.kido = (s.kido + (s.menu == 0 and -4 or -0x20)) & 0xFFFF
    if i16(s.kido) <= 0 then
        if s.menu == 0 then
            s.demo = 0x20
        end
        s.disp = s.disp + 1
        s.kido = 0
        s.menu = 0
        fade_off(3)
    end
    ex.draw(0, s.menu, 0, 0)
end

-- The level page (`FUN_00507100`'s rows, step 2, by `0x691B84`): the
-- digits slide in over the rows (but START's), the sideways keys choose
-- the level up to `0x989E91`, and the confirm on it fades to the new game.
-- EXIT and the cancel slide back to the rows, on START.
function ex.level_page()
    local page = s.page2
    if page == 0 or page == 1 then
        if page == 0 then
            s.ef2 = 0
            s.dim = 0x80
            s.b8c[0] = 0
            s.pulse = 0
            s.pulse_step = 2
            s.cur = 0
            s.level = 0
            s.ex_back = 0
            s.page2 = 1
            local x = s.levels > 1 and { 0x60, 0x90, 0xC0 } or { 0x78, 0xA8, 0x140 }
            for k = 1, 3 do
                s.work[32 + k].x = x[k]
            end
            s.slide = 0
        end
        s.dim = u8(s.dim - 0x10)
        s.b8c[0] = u8(s.b8c[0] + 0x10)
        s.slide = u8(s.slide + 1)
        if s.slide == 8 then
            s.dim = 0
            s.b8c[0] = 0x80
            s.page2 = s.page2 + 1
        end
    elseif page == 2 then
        if s.cur == 0 then
            if s.edge & PAD_LEFT ~= 0 and s.level > 0 then
                s.cue(SE_CURSOR)
                s.level = s.level - 1
            end
            if s.edge & PAD_RIGHT ~= 0 and s.level < s.levels then
                s.cue(SE_CURSOR)
                s.level = s.level + 1
            end
        end
        if s.edge & PAD_UP ~= 0 and s.cur > 0 then
            s.cue(SE_CURSOR)
            s.cur = s.cur - 1
        end
        if s.edge & PAD_DOWN ~= 0 and s.cur < 1 then
            s.cue(SE_CURSOR)
            s.cur = s.cur + 1
        end
        if confirm() then
            if s.cur == 0 then
                s.page2 = 4
            else
                s.cue(SE_CANCEL)
                s.page2 = 3
            end
        else
            if s.key_trg & KEY_CANCEL ~= 0 then
                s.cue(SE_CANCEL)
                s.page2 = 3
            end
            pulse()
        end
    elseif page == 3 then
        s.dim = u8(s.dim + 0x10)
        s.b8c[0] = u8(s.b8c[0] - 0x10)
        s.slide = u8(s.slide - 1)
        s.ex_back = 1
        s.pulse = 0
        s.pulse_step = 2
        if s.slide == 0 then
            s.dim = 0x80
            s.b8c[0] = 0
            s.cur = 1
            s.step = 1
            s.page2 = 0
        end
    elseif page == 4 then
        if ex.fade_out(false) then
            s.page2 = 5
        end
    elseif page == 5 then
        -- The new game's hand-off (`Title_main`'s step 3).
        s.mv = 2
        s.fg_system = s.fg_system | FG_NEW_GAME
        s.disp = 3
    end
    ex.levels_draw(s.cur, s.level)
    ex.draw(1, 3, 0x18, s.ex_back)
end

-- The rows (0x5071D0, page 0): once the logo is in, the cursor on the
-- repeat; LOAD GAME, RESULT and EXIT leave by page 1, and START opens the
-- level page (step 2) while a level is open.
function ex.rows()
    if s.step == 0 then
        if s.demo == 0 then
            s.step = 1
        end
        ex.draw(s.cur, 3, 0, 0)
        return
    elseif s.step == 2 then
        ex.level_page()
        return
    elseif s.step ~= 1 then
        return
    end
    if repeating() then
        if s.edge & PAD_UP ~= 0 and s.cur > 0 then
            s.cue(SE_CURSOR)
            s.cur = s.cur - 1
        end
        if s.edge & PAD_DOWN ~= 0 and s.cur < 3 then
            s.cue(SE_CURSOR)
            s.cur = s.cur + 1
        end
    end
    if confirm() then
        if s.cur == 1 then
            if s.levels < 1 then
                s.level = 0
                s.menu = 1
                s.step = 0
            else
                s.cue(SE_DECIDE)
                s.step = 2
            end
        else
            if s.cur == 2 then
                s.cue(SE_DECIDE)
            elseif s.cur == 3 then
                s.cue(SE_CANCEL)
            end
            s.menu = 1
            s.step = 0
        end
    end
    pulse()
    ex.draw(s.cur, 3, 0, 0)
end

-- The way out (0x507620, page 1): LOAD GAME and START through the
-- confirm's flash and fade, RESULT and EXIT through a fade to black, then
-- on the next tick LOAD GAME's load screen (`Ti_Disp_add` 2), START's new
-- game, RESULT's records (`title_mv_state` 7) or EXIT's title, from black.
function ex.leave_page(api)
    if s.step == 0 then
        s.ef2 = 0
        s.step = 1
    end
    if s.step == 1 then
        if ex.fade_out(s.cur ~= 0 and s.cur ~= 1) then
            s.step = 2
        end
    elseif s.step == 2 then
        if s.cur == 0 then
            s.mv = 2
            s.disp = 2
        elseif s.cur == 1 then
            s.mv = 2
            s.fg_system = s.fg_system | FG_NEW_GAME
            s.disp = 3
        elseif s.cur == 2 then
            s.mv = 7
        elseif s.cur == 3 then
            ex.leave(api)
        end
    end
    ex.draw(s.cur, 3, 0, 0)
end

-- EXIT's way back to the title (`FUN_00507100`'s page 1, step 2, with
-- `Ti_Cur` 3): `fg_status` cleared, `Init_global`, the mode's flags down,
-- the title's core bank and picture, and `Title_init` on the next tick
-- under slot 0 at 0x7C00.
function ex.leave(api)
    s.fg_status = 0
    init_global()
    s.fg_system = s.fg_system & ~FG_EXTREME
    api:core_bank(0x10)
    s.background = s.title_background
    fade_set(0x200, 0)
    fade_adjust(0x7C00)
    s.mv = 1
end

-- `FUN_00507100`'s `Ti_Disp_add` 1 (0x5071C0), by the page. A page past 1
-- is past the end of its table in the original.
function ex.menu(api)
    if s.menu == 0 then
        ex.rows()
    elseif s.menu == 1 then
        ex.leave_page(api)
    end
end

-- `FUN_00507100` (`title_mv_state` 6).
function ex.main(api)
    if s.disp == 0 then
        ex.fade_in()
    elseif s.disp == 1 then
        ex.menu(api)
    end
end

-- The choice's view of the title: its fades and its cue.
ex.FX = {
    set = fade_set,
    adjust = function(level, n)
        fade_adjust(level, n)
    end,
    done = fade_done,
    cue = function(slot)
        s.cue(slot)
    end,
}

-- `Title_game_init` from the tick after Extreme Battle's hand-over: its
-- default step and step 1 (`Fade_off(0)`, then `Task_execute(1,
-- ExBattle)`, which runs from this tick), the choice's ticks while the
-- title's task sleeps, and on the tick after the choice ends steps 2 and
-- 3, where the game's start is the engine's: the player the choice names
-- (`0x989EF8`), the level (`0x691EF3`) and the levels open (`0x989E91`).
function ex.choice(api, input)
    if s.game_init == 1 then
        s.init, s.sub = 0, 2
        fade_off(0)
        s.background = nil
        s.exb = ExBattle.new(ex.FX, s.claire and 1 or 0)
        pages[ExBattle.PAGE_W] = api:has_image("ui/exbattle/select_w") and api:indexed_page("ui/exbattle/select_w") or nil
        pages[ExBattle.PAGE_I] = api:has_image("ui/exbattle/select_i") and api:indexed_page("ui/exbattle/select_i") or nil
        if api:has_image("ui/exbattle/select_b") then
            s.exb_background = api:picture("ui/exbattle/select_b")
        end
    end
    local c = s.exb
    if c.ended then
        -- Steps 2 and 3: no prologue under 0x1000000; the game starts,
        -- and step 3 leaves step 4 next.
        s.sub = 4
        s.se_live = 1
        s.exb_start = nil
        s.exb = nil
        s.exit = "new_game"
        s.character = s.claire and 1 or 0
        local bits
        bits, s.rnd = ExBattle.placement(s.rnd)
        s.choice = {
            exbattle = c.player,
            exbattle_level = s.level + 1,
            exbattle_levels = s.levels,
            exbattle_bits = bits,
        }
        return
    end
    ExBattle.tick(api, c, { confirm = confirm(), raw = s.raw or 0 })
    if c.limiter then
        s.limiter = c.limiter
    end
    if c.music == "fade" then
        api:music_fade()
    elseif c.music then
        api:music(c.music)
    end
    s.background = not c.ended and s.exb_background or nil
    for _, sp in ipairs(c.sprites) do
        s.sprites[#s.sprites + 1] = sp
    end
    s.sleeping = true
end

-- The records' fades, as `ui/ex_result.lua` asks for them.
local EX_RESULT_FADES = {
    set = fade_set,
    done = fade_done,
    level = function(n, level)
        fade_adjust(level, n)
    end,
}

-- The records `FUN_004DE720` reads (0x689F60): arklay keeps none past the
-- title's screen, so each level shows its dashes, as a game without Extreme
-- Battle's records does, until an after-game page writes one
-- (`FUN_004DE690`), which this title keeps.
local function ex_records()
    local records = {}
    for level = 1, 3 do
        records[level] = { character = 0, kept = false, times = { 0, 0, 0 } }
    end
    return records
end

-- `FUN_00507AB0` (`title_mv_state` 7): on its first tick it starts RESULT's
-- records (`ui/ex_result.lua`) as task 2, which runs on that tick and
-- suspends the title's task; on the tick after the records wake it, the
-- title goes on to Extreme Battle's title loaded again (`title_mv_state`
-- 5).
function ex.result(api)
    local c = s.exr
    if c and c.ended then
        -- `UnloadTexturePage(0x17)` and the background with it.
        s.exr = nil
        pages[ExResult.PAGE] = nil
        s.exr_background = nil
        s.sub = 0
        s.mv = 5
        s.flash = 0
        s.logo_count = 0
        return
    end
    if not c then
        -- The title's task's +9: the records are running.
        s.sub = 1
        s.ex_records = s.ex_records or ex_records()
        c = ExResult.new(EX_RESULT_FADES, s.ex_records, s.levels, s.ex_after)
        s.ex_after = nil
        s.exr = c
    end
    ExResult.tick(c, { edge = s.edge })
    -- The after-game page opens a level (`BYTE_00989E91`).
    s.levels = c.levels
    if c.music == "fade" then
        api:music_fade()
    elseif c.music == "stop" then
        api:music(nil)
    end
    c.music = nil
    for _, load in ipairs(c.loads) do
        if load == "background" and api:has_image("ui/exbattle/result") then
            s.exr_background = api:picture("ui/exbattle/result")
        elseif load == "sheet" and api:has_image("ui/exbattle/res_moji") then
            pages[ExResult.PAGE] = api:indexed_page("ui/exbattle/res_moji")
        end
    end
    c.loads = {}
    s.background = c.background and s.exr_background or nil
    for _, sp in ipairs(c.sprites) do
        s.sprites[#s.sprites + 1] = sp
    end
    s.sleeping = true
end

-- ---------------------------------------------------------------- the screen

-- ---------------------------------------------------------------- the boot

-- The boot before the title. `Init_main` (0x4C4000) starts task 1 on
-- `Load_disclaimer` (0x4C4FF0), which shows the warning's picture
-- (`gw2.adt`) under a fade in and says so (`0x98F1B9` at 1); the main task
-- then goes on to `Capcom_logo` (0x503680), which loads the core bank,
-- sleeps 0x78 ticks and asks the warning to go (2); it fades out and ends
-- (0), and `Capcom_logo` plays the title's film and hands over to
-- `Title_init`: 189 ticks in all.
local BOOT_HOLD = 0x78

-- Task 1, `Load_disclaimer`, a tick: each step falls into the next.
local function boot_warning()
    local b = s.boot
    if b.task == 0 then
        -- `BYTE_0098F1B7`: the picture is drawn from this tick on.
        s.background = s.warning
        fade_set(0x200, -0x400)
        b.task = 4
    end
    if b.task == 4 then
        if not fade_done(0) then
            return
        end
        b.flag = 1
        b.task = 5
    end
    if b.task == 5 then
        if b.flag ~= 2 then
            return
        end
        fade_set(0x200, 0x400)
        b.task = 6
    end
    if b.task == 6 and fade_done(0) then
        s.background = nil
        b.flag = 0
        b.task = nil
    end
end

-- The title's film (`Init_movie_work(0)`): Leon's or Claire's, by the
-- title's generator. `FUN_00509CB0` keeps the pick as `fg_status`'s bit 31,
-- the character, which a game started with no character page (SPECIAL's
-- extras) keeps: To-fu's room 304 is disc 1's after Claire's film. OPTION's
-- model reads that disc's files after it.
local function boot_film(api)
    s.claire = title_rnd(api, 2) == 1
    return { id = 0, claire = s.claire }
end

-- `Capcom_logo`'s end: the title's task starts at `Title_init` on the
-- next tick. `Title_bg_reload`'s picture is first drawn then.
local function boot_end()
    s.frame = "black"
    s.mv = 1
    s.sub = 0
    s.boot = nil
end

-- Task 0 through the boot, a tick: `Init_main`'s steps, then
-- `Capcom_logo`'s (`s.sub`), with `Task_sleep` as `b.sleep`.
local function boot_main(api)
    local b = s.boot
    b.sleep = b.sleep - 1
    if b.sleep > 0 then
        return
    end
    b.sleep = 1
    if b.step == 0 then
        s.init = 1
        b.step = 1
    elseif b.step == 1 or b.step == 2 then
        if b.step == 1 then
            b.flag = 0
            b.task = 0
            s.init = 2
            b.step = 2
        end
        if b.flag ~= 0 then
            -- The rest of `Init_main`: the fonts and the effects' sheets,
            -- and the main task is the title's from the next tick, come
            -- from the logo. `Rnd`'s state is seeded as it ends, as a new
            -- game's `Player_set` seeds it.
            s.fg_system = s.fg_system | FG_FROM_LOGO
            s.rnd = Gallery.RND_BOOT
            b.step = 3
        end
    elseif b.step == 3 then
        -- The title's task's first tick: `Title`'s step 0 sets the pad's
        -- repeat (`Pad_rep_set`), after this tick's pad. Then
        -- `Capcom_logo`'s steps 0 and 4.
        s.rep_mask, s.rep_delay = 0x5000, 0x20A
        api:core_bank(0x10)
        s.mv = 0
        s.init = 1
        s.sub = 5
        b.step = 5
        b.sleep = BOOT_HOLD
    elseif b.step == 5 then
        b.flag = 2
        s.sub = 6
        b.step = 6
    elseif b.step == 8 then
        -- The film played: the task's first tick after it.
        boot_end()
    elseif b.step == 6 and s.fg_system & FG_FROM_LOGO == 0 then
        -- Step 9, not from the logo (after a game, or a demo a key
        -- ended): the title's picture, and no film. Under `fg_system`'s 8
        -- (an extra mode's game) `title_mv_state` is 3, that mode's title,
        -- whose load runs on the next tick; the title's image is drawn on
        -- this one, as for any `title_mv_state` 3.
        boot_end()
        if s.fg_system & FG_EXTREME ~= 0 then
            s.mv = 5
        elseif s.fg_system & 8 ~= 0 then
            s.mv = 3
        end
    else
        s.sub = 7
        b.step = 7
        if b.flag == 0 then
            -- The film plays on the boot and then after every sixth demo
            -- played to its end (`0x689F24` counts them).
            local films = api:kept("films") or 0
            api:keep("films", (films + 1) % 6)
            if films ~= 0 then
                boot_end()
                return
            end
            -- Step 8 waits for the film (`fg_system`'s 0x200), which is
            -- over on this tick in a run that plays none (`M.on_film`).
            s.film = boot_film(api)
            s.exit = "film"
            s.frame = "black"
            s.sub = 8
            b.step = 8
        end
    end
end

local function boot(api)
    boot_main(api)
    local b = s.boot
    if b and b.task then
        boot_warning()
    elseif b and b.acks and b.flag == 2 then
        -- Task 1 after a demo (`0x4C0820`) only answers the logo's wait.
        b.flag = 0
    end
end

-- The title after a game or its attract demo (`Game_loop`'s `0x4BFE5D`):
-- the title's task starts from `Capcom_logo` again, with its statics as the
-- hand-over left them. A demo played to its end comes back as from the logo
-- (`fg_system`'s 2: the film on its turn, and the title's entry); a game,
-- and a demo a key ended (`0x98F1BB`), to the title's picture. `fg_system`
-- is the game's, of which `Init_global` keeps `0x1000899`: an extra mode's
-- game comes back to that mode's title (`Capcom_logo`'s step 9).
local function game_return(api, demo, fade_add, fg_system, task_step, task_sub, limiter)
    local handed = take_handed(api)
    for _, name in ipairs(HANDED) do
        s[name] = handed[name] or s[name]
    end
    s.b8c[0] = handed.b8c or s.b8c[0]
    s.fades[2].mode = handed.fade2 or s.fades[2].mode
    s.fades[3].mode = handed.fade3 or s.fades[3].mode
    -- `Title_game_init` chose the game's limiter (`0x98F07A`), which
    -- stands until `Title_init`: the logo's wait runs at the game's pace.
    -- The results' `Result_init` chose the title's (0) before they ran.
    s.limiter = limiter or 2
    -- Fade 0 is the game's, done: its step is what the game last set.
    s.fades[0].mode = 2
    s.fades[0].add = fade_add or 0
    s.background = nil
    -- The task's steps as the game left them: `Game_loop` puts its step to 0
    -- as it chains the title, `Result_exit` leaves the results' (3 and 5).
    s.init, s.sub = task_step or 0, task_sub or 0
    s.fg_system = ((fg_system or 0) & 0x1000899) | (demo and FG_FROM_LOGO or 0)
    -- A game's `Title_game_init` left `0x99CF6C` set, a demo's (`fg_system`'s
    -- 0x2000) clear: the mode's title an extra goes back to plays its cues
    -- at their own volume, as no `Title_init` runs before it.
    s.se_live = (not demo and (fg_system or 0) & 0x2000 == 0) and 1 or 0
    s.boot = { step = 3, sleep = 1, flag = 0, acks = demo }
end

-- After Extreme Battle's end (`Result_exit`'s `BYTE_00989E90`): `Title`'s
-- step 0 goes straight to `title_mv_state` 7, the records, with the
-- title's core bank (`Snd_load_core(0x10)`) and its picture loaded, and
-- the records run their after-game page for `level` and `character` with
-- the run's three stage `times` (0x989EC4.., which `Ex_trans_mv00` kept as
-- each stage ended). The levels open are `FUN_004B73C0`'s 2, which nothing
-- in play changes.
local function ex_end_return(api, level, character, times)
    s.boot = nil
    s.init, s.sub = 1, 0
    s.mv = 7
    s.levels = 2
    api:core_bank(0x10)
    s.ex_after = { level = level, character = character, times = times }
end

local function publish(api)
    Prologue.publish(api, s.pro)
    Gallery.publish(api, s.gal)
    -- The trace's `rng`.
    api:set("ti_rnd", s.rnd)
    if volumes_given then
        api:set("music_volume", sound.bgm)
        api:set("effects_volume", sound.se)
        api:set("speaker_mode", sound.speaker)
        api:set("sound_quality", sound.quality)
    end
    api:set("ti_mv", s.mv)
    api:set("ti_disp", s.disp)
    api:set("ti_init", s.init)
    api:set("ti_sub", s.sub)
    api:set("ti_menu", s.menu)
    api:set("ti_step", s.step)
    api:set("ti_sel", s.sel)
    api:set("ti_cur", s.cur)
    api:set("ti_pulse", s.pulse)
    api:set("ti_slide", s.slide)
    api:set("ti_demo", s.demo)
    api:set("ti_flash", s.flash)
    api:set("ti_logo", s.logo)
    api:set("ti_logo_count", s.logo_count)
    api:set("ti_fade_level", s.fades[0].level)
    api:set("ti_fade_add", s.fades[0].add)
    api:set("ti_fade_mode", s.fades[0].mode)
    for _, n in ipairs({ 2, 3 }) do
        api:set("ti_fade" .. n .. "_level", s.fades[n].level)
        api:set("ti_fade" .. n .. "_add", s.fades[n].add)
        api:set("ti_fade" .. n .. "_mode", s.fades[n].mode)
    end
    -- The trace's `tx`: task 0's +0xA, the page bytes, the slide's two
    -- counts, EX.BATTLE's level page and `fg_status`'s bits.
    api:set("ti_sub2", s.sub2)
    api:set("ti_page2", s.page2)
    api:set("ti_dim", s.dim)
    api:set("ti_b8c", s.b8c[0])
    api:set("ti_ef2", s.ef2)
    api:set("ti_ef3", s.level)
    -- The levels EX.BATTLE opens (`0x989E91`), which the boot leaves at 2.
    api:set("ti_level", s.levels)
    api:set("ti_fgstatus", s.fg_status)
    api:set("ti_save_count", s.save_count)
    -- `fg_status` bit 31, which the trace's `tx` leaves out.
    api:set("ti_claire", s.claire and 1 or 0)
    api:set("ti_kido", s.kido)
    api:set("ti_add", s.add)
    api:set("ti_fgsys", s.fg_system)
    api:set("ti_se_live", s.se_live)
    -- The frame limiter (`0x98F07A`): the title's own 60 ticks a second, or
    -- the game's 30 under Extreme Battle's choice, the option screen and the
    -- load screen, until `Title_init` runs again.
    api:set("game_active", s.limiter >= 2)
    -- 4 or 5 of a game an enemy's end slowed: frames twice as long.
    api:set("slow_frames", s.limiter > 2)
    api:set("ti_hard_mode", s.hard_mode)
    api:set("ti_censorship_off", s.censorship_off)
    -- The trace's `opt`, while the option task runs.
    local o = s.opt
    api:set("opt_on", o and 1 or 0)
    if o then
        api:set("opt_step", o.step)
        api:set("opt_state", o.state)
        api:set("opt_cursor", o.cursor)
        api:set("opt_type", o.type)
        api:set("opt_wait", o.wait)
        api:set("opt_speaker", sound.speaker)
        api:set("opt_quality", sound.quality)
        api:set("opt_bgm", sound.bgm)
        api:set("opt_se", sound.se)
        api:set("opt_blink_mode", o.blink.mode)
        api:set("opt_blink_quality", o.blink.quality)
        api:set("opt_blink_bgm", o.blink.bgm)
        api:set("opt_blink_se", o.blink.se)
        api:set("opt_blink_exit", o.blink.exit)
    end
    -- The trace's `kc`, KEYCONFIG's page, while the option task runs.
    s.kc = o and key_trace() or nil
    -- The trace's `kcm`, the page's model, while the option task runs.
    s.kcm = o and api:option_model("trace") or nil
    -- The trace's `exb` and `exbm`, while Extreme Battle's choice runs.
    s.exb_trace, s.exbm_trace = ExBattle.trace(api, s.exb)
end

local function any_saves(api, args)
    for _, entry in ipairs(api:saves()) do
        if entry.loadable and (args.folder_saves or entry.autosave) then
            return true
        end
    end
    if not args.folder_saves then
        for _, present in ipairs(api:save_slots()) do
            if present then
                return true
            end
        end
    end
    return false
end

function M.open(api, args)
    s = new_state()
    M.state = s
    option_restore(api)
    -- The keys config.ini gives the boot, until the page has kept its own.
    if args and args.key_def and not api:kept("key_data1") then
        key_definition(args.key_def, 1, key_work.keys)
        copy_table(key_defaults(key_work.keys), key_work.edit)
    end
    if args and args.joy_def and not api:kept("key_pad1") then
        key_definition(args.joy_def, 4, key_work.pad)
    end
    key_restore(api)
    s.any_saves = any_saves(api, args or {})
    pages = {
        [0] = api:indexed_page("ui/title/tmoji_0"),
        api:indexed_page("ui/title/tmoji_1"),
        api:indexed_page("ui/title/tmoji_2"),
        [OPT_WORDS] = api:indexed_page("ui/option/moji1"),
        [OPT_PARTS] = api:indexed_page("ui/option/parts"),
    }
    s.title_background = api:picture("ui/title/title_bg")
    s.background = s.title_background
    Prologue.reset()
    Gallery.reset()
    s.prologue_art = {}
    for mv = 0, 3 do
        s.prologue_art[mv] = Prologue.has_art(api, mv)
    end
    -- The title starts at `Title_init`, or, from the boot, 189 ticks before
    -- it with the warning (`M.on_boot`).
    s.mv = 1
    s.init = 1
    -- From the boot, the white branch of `Title_init`; the new-game choice's
    -- entry (`ui/char_select.lua`) fades in and opens on ORIGINAL MODE's.
    s.fg_system = args and args.choice and 0 or FG_FROM_LOGO
    s.open_choice = args and args.choice
    s.rep_mask, s.rep_delay = 0x5000, 0x20A
    s.seed = args and args.seed
    s.rnd = (args and args.rnd or Gallery.RND_BOOT) & 0xFFFF
    -- After a game (`"game"`) or a demo played to its end (`"demo"`).
    if args and args.after then
        game_return(api, args.after == "demo", args.fade_add, args.fg_system, args.task_step, args.task_sub, args.limiter)
        if args.ex_end then
            local times = { args.ex_time_1 or 0, args.ex_time_2 or 0, args.ex_time_3 or 0 }
            ex_end_return(api, args.ex_level or 1, args.ex_character or 0, times)
        end
    end
    -- config.ini's SPECIAL, read as the signed byte it is.
    local special = args and args.special or 15
    s.special = special >= 0x80 and special - 0x100 or special
    -- config.ini's GALLERY0 to GALLERY4, what play has opened of the
    -- gallery: all of it without them.
    if args and args.gallery0 then
        s.gallery = {}
        for n = 0, 4 do
            s.gallery[n + 1] = args["gallery" .. n] or 0
        end
    end
    -- The same screen entered from play (`Config`, 0x449FD0), which
    -- `Game_loop` starts on the option key with no title running:
    -- `args.config` holds the player as `FUN_0044af00` leaves them, their
    -- `id`, the handgun's `weapon` it gives them and the `disc` their files
    -- come from. The screen runs from its step 0 on the first tick, and its
    -- exit leaves for play (`"resume"`).
    if args and args.config then
        s.mv, s.init, s.fg_system = 0, 0, 0
        s.background = nil
        s.opt = option_new()
        s.opt.player = { id = args.id or 0, weapon = args.weapon or 0, disc = args.disc or 0 }
        -- The engine runs the screen from play only on a title that says
        -- it took `config`: an older pack's title would start itself.
        api:set("opt_config", 1)
    end
    moji_set_work()
    publish(api)
end

function M.update(api, input)
    local cues = {}
    s.cue = function(slot)
        cues[#cues + 1] = slot
    end
    s.sprites = {}
    s.bands = nil
    s.sleeping = false
    s.opt_texts = {}
    s.key_panel = nil
    s.key_model = nil
    -- What the frame shows besides the tick's draw: "black" on a tick with
    -- no draw at all, "held" while the last presented frame stays up.
    s.frame = nil
    local shown = {}
    for n = 0, 3 do
        shown[n] = s.drawn_fades[n]
    end
    pad_set(input)
    if s.boot then
        boot(api)
    elseif s.game_init then
        game_init(api, input)
    elseif s.opt then
        -- The option task's ticks: the title's task sleeps.
        option_task(api)
    elseif s.gal then
        -- The gallery's ticks: the title's task sleeps, through the tick
        -- the gallery closes on, which shows the title's picture alone.
        Gallery.tick(api, s.gal, s.edge, s.raw, s.cue)
        s.rnd = s.gal.rnd
        s.sleeping = true
        if s.gal.film then
            -- A movie's film: the gallery runs on once it is over.
            s.film = { id = s.gal.film, claire = s.claire, gallery = true }
            s.exit = "film"
        end
        if s.gal.task == 0 then
            s.gal = nil
        end
    elseif s.mv == 1 then
        title_init()
    elseif s.mv == 2 then
        title_main(api)
    elseif s.mv == 3 then
        survivor_load(api)
    elseif s.mv == 4 then
        survivor_main(api)
    elseif s.mv == 5 then
        ex.load(api)
    elseif s.mv == 6 then
        ex.main(api)
    elseif s.mv == 7 then
        ex.result(api)
    end
    if not s.sleeping and (s.mv == 2 or s.mv == 3) then
        title_image()
    end
    -- OPTION's confirm starts the option task on its own tick.
    if s.opt and s.opt.step == 0 then
        option_task(api)
    end
    -- `System_trans`: each fade is drawn at its level, then steps.
    for n = 0, 3 do
        local fade = s.fades[n]
        if fade.level >= 0 then
            s.drawn_fades[n] = { level = fade.level, mode = fade.mode }
            fade.level = i16(fade.level + fade.add)
        else
            s.drawn_fades[n] = nil
        end
    end
    if s.frame == "held" then
        for n = 0, 3 do
            s.drawn_fades[n] = shown[n]
        end
    end
    for _, slot in ipairs(cues) do
        api:core_sound(slot)
    end
    publish(api)
    if s.exit then
        local exit = s.exit
        s.exit = nil
        if exit == "new_game" or exit == "attract" or exit == "continue" or exit == "continue_prologue" then
            hand_over(api)
        end
        if exit == "continue_prologue" then
            -- The game the save holds starts after the prologue, as a new
            -- game's does.
            api:exit("continue", 1)
        elseif exit == "new_game" then
            api:exit("new_game", s.character or 0, s.choice)
        elseif exit == "attract" then
            api:exit("attract", s.reel)
        elseif exit == "film" then
            -- The boot's film, the gallery's, or the one the prologue asks
            -- for.
            local film = s.film or { id = s.pro.film, claire = s.pro_mv & 1 == 1 }
            s.film = nil
            Gallery.open_film(s.gallery, film.claire, film.id)
            api:exit("film", film.id, { claire = film.claire, gallery = film.gallery })
        else
            api:exit(exit)
        end
    end
end

-- The load screen came back: the title's task, asleep under it as it
-- stood, wakes on its next tick (`Title_main_load`'s second step). The
-- screen leaves fade 3 off in the mode `Cardaccess_init` set it to, and,
-- without a load, `fg_system`'s 0x400 up for that step to find and clear.
local function resume(api, loaded, place, status)
    local fade = s.fades[3]
    fade.level, fade.add, fade.mode = -1, 0, 1
    s.loaded = loaded
    -- What the save holds of the game's start: its place and `fg_status`.
    s.load = loaded and place and { place = place, status = status or 0 } or nil
    if not loaded then
        s.fg_system = s.fg_system | FG_NO_LOAD
    else
        -- `Card_access` takes the mode from the save it read: a game's save
        -- (arklay makes no other) clears Extreme Battle's `fg_system` bit,
        -- and `fg_status` is the save's, without its flag.
        s.fg_system = s.fg_system & ~FG_EXTREME
        s.fg_status = s.fg_status & ~FS_EXTREME
    end
    publish(api)
end

function M.on_resume(api)
    resume(api, false)
end

-- A save was chosen: `place` and `status` are its save place and
-- `fg_status`, when the engine knows them.
function M.on_loaded(api, place, status)
    resume(api, true, place, status)
end

-- The run's music and effects volumes, in percent, as the title opens,
-- whenever the settings change and when a load takes them from its save
-- (`Load_pop`): the SOUND page's two volumes are these,
-- held to the page's 1 to 100, and the engine takes a change of the page's
-- from what is published.
function M.on_volumes(api, music, effects, speaker, quality)
    volumes_given = true
    sound.bgm = option_volume_range(music)
    sound.se = option_volume_range(effects)
    if speaker == 1 or speaker == 2 then
        sound.speaker = speaker
    end
    if quality and quality >= 0 and quality <= 2 then
        sound.quality = quality
    end
    api:set("music_volume", sound.bgm)
    api:set("effects_volume", sound.se)
    api:set("speaker_mode", sound.speaker)
    api:set("sound_quality", sound.quality)
end

-- The player's bindings, as the title opens and whenever they change, in
-- the interactive game (a headless run is told none): KEYCONFIG's rows are
-- then arklay's actions (`KEY_ROWS`), each listing its first key and pad
-- button, Default sets them back to `defaults`, and the question's Change
-- asks for the page's (`api:set_bindings`). Each table holds every action
-- by its `[bindings]` name, as `{ keys = {...}, pads = {...} }`.
function M.on_bindings(api, bindings, defaults)
    local k = key_work
    k.bound = { now = bindings, defaults = defaults }
    key_bound_tables(bindings, k.keys, k.pad)
    -- The page's edit holds what it last listed until the page opens.
    if not s.opt then
        key_bound_tables(defaults, k.edit, k.edit_pad)
    end
end

-- The title is the boot's first: it starts with `Init_main`, before the
-- warning ("the boot").
function M.on_boot(api)
    s.warning = api:has_image("ui/title/warning") and api:picture("ui/title/warning") or nil
    s.background = nil
    s.mv = 0
    s.init = 0
    s.fg_system = 0
    -- No key repeats until the title's task sets its own.
    s.rep_mask, s.rep_delay = 0, 0
    s.boot = { step = 0, sleep = 1, flag = 0 }
    -- `Rnd`'s state is 0 until `Init_main` seeds it.
    s.rnd = 0
    -- The process starts: the generator has no value yet, the film plays
    -- and the demos start from their first.
    api:keep("rnd", nil)
    api:keep("films", nil)
    api:keep("demo_cycle", nil)
    take_handed(api)
    publish(api)
end

-- The film the title left for is over, or never played. The prologue's
-- sequence finds that on its next tick. The boot's `Capcom_logo` ends on
-- the tick it asked when the film never played, and on its next tick
-- after one that did.
function M.on_film(api, skipped, played)
    if played then
        -- `Pad_set` ran through the film: a direction pressed under it
        -- and still held is no edge on the tick the title wakes.
        s.raw = nil
    end
    if s.boot then
        if not played then
            boot_end()
            publish(api)
        end
    elseif s.pro then
        Prologue.film_over(s.pro, skipped)
    end
end

-- A palette channel as the original's renderer expands the sheets' 5-bit
-- colours: 8v + 7 (arklay's decoder gives v * 255 / 31).
local function expand(c)
    local v = (c * 31 + 127) // 255
    return v == 0 and 0 or 8 * v + 7
end

-- A sheet rect through the page's palette at the sprite's colour: one
-- level for the three channels, or the option screen's own three.
local function lut_for(page, colour, tint)
    local cr, cg, cb = colour, colour, colour
    if tint then
        -- A channel past 0x80 is the sheet's own colour, no brighter.
        local function level(c)
            return c > 0x80 and 0x80 or c
        end
        cr, cg, cb = level(tint[1]), level(tint[2]), level(tint[3])
    end
    local key = (cr << 16) | (cg << 8) | cb
    page.luts = page.luts or {}
    local lut = page.luts[key]
    if lut then
        return lut
    end
    lut = {}
    -- The option screen's tints round to the nearest level (its lit words'
    -- blue is a level over the truncated product in the recordings).
    local half = tint and 64 or 0
    for index = 1, 255 do
        local rgb = page.palette[index]
        if rgb and rgb ~= 0 then
            local r = (expand((rgb >> 16) & 0xFF) * cr + half) >> 7
            local g = (expand((rgb >> 8) & 0xFF) * cg + half) >> 7
            local b = (expand(rgb & 0xFF) * cb + half) >> 7
            r = r > 255 and 255 or r
            g = g > 255 and 255 or g
            b = b > 255 and 255 or b
            lut[index] = (r << 16) | (g << 8) | b
        end
    end
    page.luts[key] = lut
    return lut
end

local BLENDS = { [0] = "half", "add", "sub", "quarter" }

function M.draw(api)
    api:fill_rect(0, 0, api:width(), api:height(), 0, 0, 0)
    local ox, oy = api:width() // 2 - 160, api:height() // 2 - 120
    if s.frame == "black" then
        return
    end
    if s.gal and s.gal.ticked then
        Gallery.draw(api, s.gal, ox, oy)
        return
    end
    -- `draw_background` centres the picture on a band itself: the origin
    -- is the picture's, not the band's.
    if s.background then
        api:draw_background(s.background, 0, 0)
    end
    -- KEYCONFIG's model (`FUN_0044db30`), its reflection and the picture's
    -- patch between them (`FUN_00440950`: the strip at the mirror's left
    -- edge drawn again at its slot, from the picture as it was just drawn),
    -- behind the panel and the list.
    if s.key_model then
        -- With no room picture (a pack without it) there is no patch.
        if s.background then
            api:option_model("draw", s.background, 0, 0)
        else
            api:option_model("draw")
        end
    end
    -- Extreme Battle's four players (`ExPl_move`'s sort), over the stage's
    -- picture and under the frame's sprites.
    if s.exb and not s.exb.ended then
        api:ex_models("draw")
    end
    local function fade(n)
        local f = s.drawn_fades[n]
        if f then
            local level = (f.level >> 7) & 0xFF
            if level ~= 0 then
                api:fade_tile(f.mode, level)
            end
        end
    end
    if s.pro and not s.pro.done then
        Prologue.draw(api, s.pro, ox, oy, fade)
        return
    end
    -- Slot 3 goes on the back list (`AddTile`'s `is_back`): over the
    -- background, under every sprite.
    fade(3)
    local cache = M.cache or {}
    M.cache = cache
    for k = 0, ExResult.PAGE do
        if pages[k] and (not cache[k] or cache[k].page ~= pages[k]) then
            cache[k] = { page = pages[k], palette = api:page_palette(pages[k], 0) or {} }
        end
    end
    -- KEYCONFIG's panel: a tile behind the sprites (depth 0xF), added.
    if s.key_panel then
        local p = s.key_panel
        api:fade_tile(1, 0x19, ox + p.x, oy + p.y, p.w, p.h)
    end
    -- By depth, the farthest first: the 4th Survivor's name (12) and logo
    -- (11), the words (10), then the title's logo (6). A depth's sprites go
    -- last-added first, as `AddPrimitiveFront` lists them.
    local depths = {}
    for _, sp in ipairs(s.sprites) do
        depths[sp.depth or (sp.logo and 6 or 10)] = true
    end
    local order = {}
    for depth in pairs(depths) do
        order[#order + 1] = depth
    end
    table.sort(order, function(a, b)
        return a > b
    end)
    for _, depth in ipairs(order) do
        for i = #s.sprites, 1, -1 do
            local sp = s.sprites[i]
            if (sp.depth or (sp.logo and 6 or 10)) == depth and pages[sp.page] then
                local colour = sp.colour or 0x80
                local lut = lut_for(cache[sp.page], colour, sp.rgb)
                local options = nil
                if sp.blend then
                    options = { blend = BLENDS[sp.blend] }
                end
                api:page_lut(pages[sp.page], sp.u, sp.v, sp.w, sp.h, ox + sp.x, oy + sp.y, lut, false, options)
            end
        end
    end
    -- The option screen's sound page: the names and the values' words in
    -- Classic REbirth's print, the digits in their cells, and the arrows
    -- about a word.
    for _, t in ipairs(s.opt_texts or {}) do
        local parts = cache[OPT_PARTS]
        if t.key then
            local x = M.option_key_x(t.key, api:text_indent(t.text))
            api:text(ox + x, oy + t.y, t.text, { colour = t.red and OPT_KEY_RED or t.on and OPT_DIGIT_GREEN or nil })
        elseif t.cell then
            local x = M.option_digit_x(t.cell, t.text, api:text_width(t.text), CrText.by_table(api))
            api:text(ox + x, oy + t.y, t.text, { colour = t.on and OPT_DIGIT_GREEN or nil })
        else
            -- The print starts a pixel before the sheet's word did.
            local x = t.x or OPT_VALUE_END - CrText.width(api, t.text)
            CrText.print(api, ox + x - 1, oy + t.y, t.text, t.on and OPT_TEXT_GREEN or nil)
            if t.arrows and parts then
                local lut = lut_for(parts, 0x80, OPT_GREEN)
                api:page_lut(parts.page, 0xD1, 199, 14, 14, ox + x - 14, oy + t.y, lut, false)
                api:page_lut(parts.page, 0xDF, 199, 14, 14, ox + OPT_VALUE_END, oy + t.y, lut, false)
            end
        end
    end
    -- Slots 0 to 2 in front, slot 0 on top.
    fade(2)
    fade(1)
    fade(0)
    if s.bands then
        api:fade_tile(2, s.bands, ox, oy, 320, 40)
        api:fade_tile(2, s.bands, ox, oy + 200, 320, 40)
    end
end

return M
