-- The machine in the middle of rooms 608 and 611, `Em_3F` (entity id 0x3F):
-- the power unit that takes the main fuse.
--
-- A prop the rooms' scripts drive. `main_05`, once the fuse is used in the
-- machine's area, sets its `Routine_0` to 1, and it draws the fuse in and
-- shuts its four clamps; on a later visit `main_06` sets its `Sce_free0` to
-- 1 and it stands shut at once.
--
-- `Em_3F` (`0x4b13d0`) does nothing under `fg_stop`'s 0x20000000. Otherwise
-- it runs `Routine_0` from `0x52bfe0`: 0 is the init (`FUN_004b1410`), 1 the
-- shutting (`FUN_004b1480`), 2 `nullsub` and 3 the shut pose
-- (`FUN_004b15e0`);
-- then a `Sce_free0` of 1 sends it to `Routine_0` 3 and is cleared. The
-- engine runs nothing around `update`: no `Root_ck`, no pushes and no walls.
--
-- The init doesn't set `Life`: it is what the work's memory held. The engine
-- puts it in var 0 where it knows it, and a run's setup can.

local HELD_LIFE <const> = 0 -- `Life` as the work's memory held it.

-- `Type`'s bit that no shot finds (`Weapon_at_ck`).
local TYPE_PROP <const> = 0x4000
-- `Be_flg`: 2 and 8 (`Oba_ck_hit` and `Sca_ck_em` pass it by).
local BE_PROP <const> = 0xA

-- The four clamps, which shut last.
local CLAMPS <const> = { 4, 6, 8, 10 }

-- `FUN_004b1480`: what each frame of the shutting adds to its parts' `Pos_y`
-- under their parents (down is positive), by `Move_cnt` before the frame is
-- posed: the first and the last frame of each step, its parts and the step.
-- Part 1, the fuse's seat, goes down 343, part 2 up 103 and the clamps down
-- 150; frame 47 moves both part 2 and the clamps.
local SHUT <const> = {
    { 0, 9, { 1 }, 11 },
    { 10, 22, { 1 }, 12 },
    { 23, 29, { 1 }, 11 },
    { 40, 40, { 2 }, -12 },
    { 41, 47, { 2 }, -13 },
    { 47, 53, CLAMPS, 12 },
    { 54, 59, CLAMPS, 11 },
}

-- `FUN_004b15e0`: where the shutting leaves them.
local SHUT_Y <const> = { { 1, 0x5E }, { 2, -103 }, { 4, 0x70 }, { 6, 0x70 }, { 8, 0x70 }, { 10, 0x70 } }

local function add_y(e, part, by)
    local x, y, z = e:part_offset(part)
    e:set_part_offset(part, x, y + by, z)
end

-- `FUN_004b1410`.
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
end

-- `FUN_004b1480`: clip 0 from its start, moving the parts frame by frame,
-- and back to `Routine_0` 2 at its end.
local function shut(e)
    local one = e:routine(1)
    if one == 0 then
        e:clip(0, 0, 0)
        e:set_routine(1, 1)
    elseif one ~= 1 then
        return
    end
    local count = e:move_cnt()
    for _, step in ipairs(SHUT) do
        if count >= step[1] and count <= step[2] then
            for _, part in ipairs(step[3]) do
                add_y(e, part, step[4])
            end
        end
    end
    if e:joint(0) then
        e:routines(2, 0, 0, 0)
    end
end

-- `FUN_004b15e0`: the parts where the shutting leaves them and the clip's
-- last frame.
local function stand_shut(e)
    local one = e:routine(1)
    if one == 0 then
        e:clip(0, 0x3B, 0)
        for _, at in ipairs(SHUT_Y) do
            local x, _, z = e:part_offset(at[1])
            e:set_part_offset(at[1], x, at[2], z)
        end
        e:set_routine(1, 1)
    elseif one ~= 1 then
        return
    end
    if e:joint(0) then
        e:routines(2, 0, 0, 0)
    end
end

function update(e)
    local zero = e:routine(0)
    if zero == 0 then
        init(e)
    elseif zero == 1 then
        shut(e)
    elseif zero == 3 then
        stand_shut(e)
    end
    if e:sce_free(0) == 1 then
        e:routines(3, 0, 0, 0)
        e:set_sce_free(0, 0)
    end
end
