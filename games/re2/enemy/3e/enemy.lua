-- The arm of room 60D's fuse machine, `Em_3E` (entity id 0x3E).
--
-- A prop the room's script drives: with the fuse case used in the machine's
-- area, `main_06` brings the arm in from where it is parked (32000, 0, 32000),
-- moves and turns it itself (`pos_set`, `add_speed`) and has it play a clip at
-- each stop by setting `Routine_0` to 1 with the clip in `Routine_1`, waiting
-- each time until `Routine_0` is 2 again.
--
-- `Em_3E` (`0x4b1210`) does nothing under `fg_stop`'s 0x20000000. Otherwise
-- it runs `Routine_0` from `0x52bfd0`: 0 is the init (`FUN_004b1240`), 1 the
-- move (`FUN_004b12e0`), 2 and 3 `nullsub`. The engine runs nothing around
-- `update`: no `Root_ck`, no pushes and no walls.
--
-- The move reads `Routine_1` as what to play. 10 is clip 0 and then clip 1,
-- 11 the same pair backwards (clip 1 from its end, then clip 0), and any other
-- value one clip: `Routine_1 >> 1`, backwards when its bit 0 is set. The room
-- asks for 10, 8 (clip 4), 11 and 5 (clip 2 backwards). While it plays,
-- `Routine_1` is 12 (the first of a pair) and then 13.
--
-- The init doesn't set `Life`: it is what the work's memory held. The engine
-- puts it in var 0 where it knows it, and a run's setup can.

local HELD_LIFE <const> = 0 -- `Life` as the work's memory held it.
local REVERSE <const> = 1 -- `+0x218`: 1 plays the clip from its end.
local NEXT <const> = 2 -- `+0x21c`: the clip that follows the first of a pair.
-- `+0x220` to `+0x23c`, which the init clears and nothing reads.
local LAST_CLEARED <const> = 10

-- `Type`'s bit that no shot finds (`Weapon_at_ck`).
local TYPE_PROP <const> = 0x4000
-- `Be_flg`: 2 and 8 (`Oba_ck_hit` and `Sca_ck_em` pass it by).
local BE_PROP <const> = 0xA

local PAIR <const> = 10 -- clip 0, then clip 1
local PAIR_BACK <const> = 11 -- clip 1 backwards, then clip 0 backwards
local FIRST <const> = 12 -- the first clip of a pair plays
local LAST <const> = 13 -- the last clip plays

-- Every clip starts blending in over 7 frames (`Hokan_flg`).
local HOKAN <const> = 7

-- `FUN_004b1240`.
local function init(e)
    e:routines(2, 0, 0, 0)
    e:set_life(e:var(HELD_LIFE))
    e:clip(0, 0, 0)
    e:joint(0)
    e:set_oba_count(0)
    -- `Kage_work_set` with no size, and its `Be_flg` down.
    e:set_shadow_off()
    e:set_kind(e:kind() | TYPE_PROP)
    e:set_be_flg(e:be_flg() | BE_PROP)
    for index = REVERSE, LAST_CLEARED do
        e:set_var(index, 0)
    end
end

-- `Joint_move` with a blend of 0x200, from the clip's end for `+0x218`.
local function play(e)
    return e:joint(0x200, e:var(REVERSE) ~= 0)
end

-- `FUN_004b12e0`. The first clip of a pair ends into the last one's first
-- frame on the same tick, and the last clip's end gives `Routine_0` 2, with
-- `Routine_1` left at 13.
local function move(e)
    local one = e:routine(1)
    if one == PAIR or one == PAIR_BACK then
        local back = one == PAIR_BACK
        e:set_var(REVERSE, back and 1 or 0)
        e:set_var(NEXT, back and 0 or 1)
        e:clip(back and 1 or 0, 0, HOKAN)
        one = FIRST
        e:set_routine(1, FIRST)
    end
    if one == FIRST then
        if not play(e) then
            return
        end
        e:clip(e:var(NEXT), 0, HOKAN)
        e:set_routine(1, LAST)
    elseif one ~= LAST then
        e:set_var(REVERSE, one & 1)
        e:clip(one >> 1, 0, HOKAN)
        e:set_routine(1, LAST)
    end
    if play(e) then
        e:set_routine(0, 2)
    end
end

function update(e)
    local zero = e:routine(0)
    if zero == 0 then
        init(e)
    elseif zero == 1 then
        move(e)
    end
end
