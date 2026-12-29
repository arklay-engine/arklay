-- Room 603's arm out of the pool, `Em_2C` (entity id 0x2C): the tyrant's
-- clawed arm, burning.
--
-- A prop of scenario B's scene there: once room 604's fight has dropped
-- Mr. X into the pool, room 603's script (`main_1B`, `main_1C`) places it far
-- off, fades to cut 15, puts it at the pool's edge and sets its `Sce_free0`,
-- on which the arm comes up and claws at the edge, and takes it away again
-- when the cut is over.
--
-- `Em_2C` (`0x483c90`) runs `Routine_0` 0, the init (`FUN_00483ce0`), and 1,
-- the move (`FUN_00483d40`), and nothing for any other. It doesn't test
-- `fg_stop`, and the engine runs nothing around `update`: no `Root_ck`, no
-- pushes and no walls. The room gives it `Type` 0x4000, which no shot finds.
--
-- The init doesn't set `Life`, `Move_cnt` or `Hokan_flg`: each is what the
-- work's memory held (`Sce_em_set` clears `Move_no` alone). The engine puts
-- them in the first three vars where it knows them, and a run's setup can.

local HELD_LIFE <const> = 0 -- `Life` as the work's memory held it.
local HELD_CNT <const> = 1 -- `Move_cnt`, the same.
local HELD_HOKAN <const> = 2 -- `Hokan_flg`, the same.

-- `Be_flg`: 2 and 8 (`Oba_ck_hit` and `Sca_ck_em` pass it by), 0x40 and
-- 0x400 (no shadow).
local BE_PROP <const> = 0x44A

-- `FUN_00483da0`: three flames (effect kind 5, row 1), each on a part's
-- matrix: the part and the point on it, and the size.
local FLAMES <const> = {
    { 0, 0, 0, 0, 0x1600 },
    { 1, 0, 200, 0, 0x1600 },
    { 2, 0, 0, -100, 0x1200 },
}

-- `FUN_00483ce0`.
local function init(e)
    e:routines(1, 0, 0, 0)
    e:set_life(e:var(HELD_LIFE))
    e:clip(0, e:var(HELD_CNT), e:var(HELD_HOKAN))
    e:joint(0x1000)
    e:set_damage_cnt(0x80)
    e:set_be_flg(e:be_flg() | BE_PROP)
    -- `Kage_work_set` with no size.
    e:set_shadow(0)
    for _, flame in ipairs(FLAMES) do
        e:effect(5, 1, flame[5], 0, flame[1], flame[2], flame[3], flame[4])
    end
end

-- `FUN_00483d40`: it holds its pose until the room's script sets
-- `Sce_free0`, then plays clip 0 from its start, once (`Routine_1` 2 is the
-- end: nothing more). It clears `Mplay_flg` with the clip's start, which
-- nothing of this body reads.
local function move(e)
    local one = e:routine(1)
    if one == 0 then
        if e:sce_free(0) == 0 then
            return
        end
        e:clip(0, 0, 0)
        e:set_routine(1, 1)
    elseif one ~= 1 then
        return
    end
    if e:joint(0x1000) then
        e:set_routine(1, 2)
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
