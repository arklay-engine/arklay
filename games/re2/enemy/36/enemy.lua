-- G5, William Birkin's last form, `Em_36` (entity id 0x36): the body, which
-- room 704 puts in its first work. Its four tentacles are `Em_37`
-- (`enemy/37/enemy.lua`), in the works after it.
--
-- `Em_36` (`0x4a4560`) runs `Routine_0` from `0x52acc0`: 0 is the init
-- (`Em36_Init`, `0x4a4760`) and 1 the move (`Em36_Move`, `0x4a4b50`), which
-- runs `Routine_1` from `0x52ad54` after its choice from `0x52ad40`. The
-- init leaves it in routine 2 (`Em36_mv02_br`, `0x4a5230`), the room's
-- scene, which waits for the room's script to raise `Sce_free0`'s bit 0.
-- The room places it with `Type` 0x8000, so after the init it doesn't run
-- until the scene clears that. Around the routine, each tick runs the eyes
-- (two `Rnd`s on frames 0 and 7 of every 16 of its clip), the quake
-- (`Em36_mv_quake`, `0x4a82e0`: `fg_status`'s 8 and 4) and the core on its
-- part 2 (`Em37_K`, `0x4a7340`, by `+0x218` from `0x52b1b8`).
--
-- Ported so far: the init; the scene (routine 2), which brings the body in
-- and starts each step of the tentacles' entrances; the idle (routine 0,
-- `Em36_mv00_br`, `0x4a4c60`), which sends a tentacle to attack every 16th
-- tick; the volley (routine 1, `Em36_mv01_br`, `0x4a4f20`), which walks
-- forward lashing all four; the quake; and three of the core's modes: the
-- sway (`Em37_K_mv00`, `0x4a7380`), the lunge and bite (`Em37_K_mv01`,
-- `0x4a75e0`) and the scene's (`Em37_K_mv03`, `0x4a7b00`). Routines 3 and 4
-- (the charge and the kill of a player with no life left, which the idle's
-- choice and the sway start), the hit, the death and the core's other
-- modes aren't ported. Its drawing isn't modelled either: the parts 2 to 6
-- the init hangs on parts 0 and 2 (the lunge's blood starts on part 4, so
-- here at the body's place), the core's shape (`pSa_dat_head` of part 2,
-- kept here in `CORE_*`) and the eyes' textures (`Em36_core_me_mv`,
-- `0x4a83b0`).
--
-- `e:flags` is the word at `+0x226`, and `e:var` and `e:set_var` are the
-- other fields of the original's work from `+0x218` on.

local K_MODE <const> = 0 -- `+0x218`: the core's mode.
local K_STEP <const> = 1 -- `+0x219`: the step of that mode.
local K_TOP <const> = 2 -- `+0x21b`: the sway is at its full speed; the ticks a bite still bleeds.
local K_WAIT <const> = 3 -- `+0x21c`: the lunge's speed.
local K_SPEED <const> = 4 -- `+0x21e`: the sway's speed; the ticks the bite shakes.
local STAGGER_CNT <const> = 5 -- `+0x221`: the ticks to the stagger's next step down.
local STAGGER <const> = 6 -- `+0x222`: what the hits have added up to.
local QUAKE <const> = 7 -- `+0x223`: bit 0 its own small quake, the bits above it the tentacles'.
local QUAKE_BIG <const> = 8 -- `+0x224`
local QUAKE_CNT <const> = 9 -- `+0x225`: the ticks a hit's quake lasts.
local BUSY <const> = 10 -- `+0x228`: the tentacles that are out.
local BITE_WAIT <const> = 11 -- `+0x229`: the ticks before the core may lunge again.
-- The four words of part 2's `pSa_dat_head` the core moves, from `+0xc`.
local CORE_OUT <const> = 12
local CORE_10 <const> = 13
local CORE_14 <const> = 14
local CORE_18 <const> = 15
local K_INDEX <const> = 16 -- `+0x220`: where the scene's sway is in `SCENE_SWAY`.
local ROOT_REF <const> = 17 -- `WORD_0068971c`: the root's height as the scene began.
local LAST <const> = 17
-- The core's box, `Atd[1]`: its `Ofs_x` (`+0xb4`), and the `X` and `Z`
-- (`+0xa4`, `+0xac`) the engine's `Oba_set_ofs` left it as the last tick
-- ended.
local CORE_OFS <const> = 21
local CORE_X <const> = 22
local CORE_Z <const> = 23

-- The tentacles' fields (`enemy/37/enemy.lua`) the body writes.
local ARM_LEN <const> = 4

-- `+0x226`'s bits.
local F_STAGGER <const> = 0x1 -- `STAGGER` runs down.
local F_BUSY <const> = 0x2 -- In a routine a hit doesn't break.
local F_DYING <const> = 0x4 -- Out of life: the core doesn't lunge.
local F_EYES_STILL <const> = 0x8 -- The eyes stop looking around.

local LIFE <const> = 600
local LIFE_EASY <const> = 400
local LIFE_HARD <const> = 1000

local function i16(value)
    value = value & 0xFFFF
    return value >= 0x8000 and value - 0x10000 or value
end

local function count_down(e, index)
    local value = e:var(index)
    if value ~= 0 then
        e:set_var(index, value - 1)
    end
end

-- `Em36_Init`. It leaves `+0x21e` to `+0x222` and `+0x226` as they were,
-- which is taken as 0 here. Its second box (`Atd[1]`, the core's: 1300 wide
-- and deep, 1500 high, at 2200, -1500, 0) is the engine's, by `CORE_OFS`.
-- Its neck on part 1 and the player's side (`Pldamage_Em136` and
-- `Pldie_Em136`) aren't modelled yet.
local function init(e)
    e:routines(1, 0, 0, 0)
    e:set_damage_flg(0)
    e:set_sce_flg(0)
    e:set_damage_cnt(0)
    local life = LIFE
    if e:easy() then
        life = LIFE_EASY
    end
    if e:hard_mode() then
        life = LIFE_HARD
    end
    e:set_life(life)
    e:set_d_life(0x82)
    e:set_angle(0)
    e:set_neck_flags(1)
    for index = 0, LAST do
        e:set_var(index, 0)
    end
    -- `Atd[0]`: `Ofs_x` -2000, `Ofs_y` -1500, `At_w`, `At_d`, `W` and `D`
    -- 6000 and `At_h` 1500.
    e:set_body_box(-1500, 6000, 1500, 6000)
    e:set_body_ofs_x(-2000)
    e:set_var(CORE_OFS, 0x898)
    e:set_oba_count(2)
    e:set_be_flg(e:be_flg() | 0xC00000A)
    e:clip(0, 0, 0)
    e:joint(0x100)
    e:set_be_flg(e:be_flg() | 4)
    e:set_shadow(4000, 4000)
    e:set_unseen_parts(e:unseen_parts() | 1)
    e:set_routine(1, 2)
end

-- `Routine_2` of all four tentacles.
local function arms_step(e, step)
    for slot = 1, 4 do
        e:set_slot_routine(slot, 2, step)
    end
end

-- A tentacle's entrance starts, from nothing out.
local function arm_rise(e, slot)
    e:set_slot_routine(slot, 2, 1)
    e:set_slot_var(slot, ARM_LEN, 0)
end

-- The ticks of the scene's steps 5 and 10 on which a tentacle starts its
-- whip (routine 9) and its hang (routine 10).
local WHIP_AT <const> = { [0x14] = 1, [0x28] = 2, [0x2D] = 3, [0x38] = 4 }
local HANG_AT <const> = { [0x14] = 1, [0x23] = 3, [0x28] = 2, [0x32] = 4 }

-- The core's `+0x10` word follows the root's height through a clip.
local function core_follows_root(e)
    local rise = e:root_y() - i16(e:var(ROOT_REF))
    e:set_var(CORE_10, i16((rise * 0x227E) >> 12))
end

-- `Em36_mv02_br`, the room's scene. Step 0 holds clip 1's first frame and
-- the core's shape at rest until the room's script raises `Sce_free0`'s
-- bit 0; then the body stands at -9000, -23400, in the pushes again, with
-- the core in its scene's mode. Step 1 starts the entrances of the first,
-- third and fourth tentacles on its ticks 10, 30 and 40 and every
-- tentacle's step 6 on 90; clip 1 then carries the body forward by its own
-- speed (step 2); clip 3 (steps 3 and 4) starts their step 8 on its tick
-- 30 and lasts 90; step 5 starts the four whips over 110 ticks and their
-- step 7; clip 4 carries it forward again (6); clip 2 (7 and 8) starts
-- their step 9; clip 0 (9 and 10) starts the four hangs over 110 ticks;
-- clip 2 again (11 and 12) sends the first and third into the hang's
-- step 4; and clip 0 (13 and 14) calls them all back (routine 6), puts the
-- core back in its sway and, 61 ticks on, starts routine 1.
local function scene(e)
    local two = e:routine(2)
    if two == 0 then
        e:clip(1, 0, 0x1F)
        e:set_neck_flags(e:neck_flags() & 0xFD)
        e:set_var(CORE_OUT, 0)
        e:set_var(CORE_10, 0)
        e:set_var(CORE_14, 0)
        e:set_var(CORE_18, 0)
        if e:sce_free(0) & 1 ~= 0 then
            e:set_routine(2, 1)
            e:set_be_flg(e:be_flg() & ~2)
            local _, y = e:pos()
            e:set_pos(-9000, y, -23400)
            e:set_timer(0, 0)
            e:set_var(ROOT_REF, e:root_y())
            e:set_var(K_MODE, 3)
            e:set_var(K_STEP, 0)
            e:sound(10)
        end
        return
    end
    if two == 1 then
        local ticks = (e:timer(0) + 1) & 0xFFFF
        e:set_timer(0, ticks)
        if ticks == 10 then
            arm_rise(e, 1)
        end
        if ticks == 0x1E then
            arm_rise(e, 3)
        end
        if ticks == 0x28 then
            arm_rise(e, 4)
            e:sound(9)
        end
        if ticks == 0x5A then
            e:set_routine(2, 2)
            arms_step(e, 6)
            e:sound(0xB)
            e:sound(10)
        end
        return
    end
    if two == 2 or two == 6 then
        e:spd()
        if e:joint(0x80) then
            e:set_routine(2, two + 1)
        end
        e:add_speed_xz()
        core_follows_root(e)
        return
    end
    if two == 3 then
        e:set_timer(0, 0)
        e:set_routine(2, 4)
        e:clip(3, 0, 0x1F)
        e:sound(9)
        two = 4
    end
    if two == 4 then
        e:joint(0x80)
        local ticks = e:timer(0)
        if ticks == 0x1E then
            arms_step(e, 8)
            e:sound(0)
        end
        ticks = (ticks + 1) & 0xFFFF
        e:set_timer(0, ticks)
        if ticks == 0x5A then
            e:set_routine(2, 5)
            e:set_timer(0, 0)
            e:sound(10)
        end
        return
    end
    if two == 5 then
        e:joint(0x80)
        local ticks = e:timer(0)
        local slot = WHIP_AT[ticks]
        if slot then
            e:set_slot_routines(slot, 1, 9, 0, 0)
            e:sound(0)
        end
        ticks = (ticks + 1) & 0xFFFF
        e:set_timer(0, ticks)
        if ticks == 0x6E then
            e:set_routine(2, 6)
            e:set_timer(0, 0)
            e:clip(4, 0, 0x1F)
            arms_step(e, 7)
            e:sound(0xB)
        end
        return
    end
    if two == 7 then
        e:set_var(CORE_10, 0)
        e:clip(2, 0, 0x1F)
        e:set_routine(2, 8)
        arms_step(e, 9)
        e:sound(10)
        two = 8
    elseif two == 0xB then
        e:clip(2, 0, 0x1F)
        e:set_routine(2, 0xC)
        e:set_slot_routines(1, 1, 0xA, 4, 0)
        e:set_slot_routines(3, 1, 0xA, 4, 0)
        e:sound(10)
        two = 0xC
    end
    if two == 8 or two == 0xC then
        if e:joint(0x80) then
            e:set_routine(2, two + 1)
        end
        return
    end
    if two == 9 then
        e:clip(0, 0, 0x1F)
        e:set_routine(2, 10)
        e:set_timer(0, 0)
        e:sound(9)
        two = 10
    end
    if two == 10 then
        e:joint(0x80)
        local ticks = e:timer(0)
        local slot = HANG_AT[ticks]
        if slot then
            e:set_slot_routines(slot, 1, 0xA, 0, 0)
            e:sound(0)
        end
        ticks = (ticks + 1) & 0xFFFF
        e:set_timer(0, ticks)
        if ticks == 0x6E then
            e:set_routine(2, 0xB)
        end
        return
    end
    if two == 0xD then
        e:clip(0, 0, 0x1F)
        e:set_routine(2, 0xE)
        e:set_var(K_MODE, 0)
        e:set_var(K_STEP, 0)
        e:set_timer(0, 0x3C)
        e:sound(9)
        for slot = 1, 4 do
            e:set_slot_routines(slot, 1, 6, 0, 0)
        end
        two = 0xE
    end
    if two == 0xE then
        e:joint(0x80)
        local ticks = e:timer(0)
        e:set_timer(0, (ticks - 1) & 0xFFFF)
        if ticks == 0 then
            e:routines(1, 1, 0, 0)
            e:set_neck_flags(0)
            e:sound(10)
            e:sound(9)
        end
    end
end

-- `Em36_set_em37_1set`: the routines of tentacle `k`, and of all four.
local function arm_set(e, k, one, two)
    e:set_slot_routines(k + 1, 1, one, two, 0)
end

local function arms_set(e, one, two)
    for k = 0, 3 do
        arm_set(e, k, one, two)
    end
end

-- The tentacles with neither of their bits in `BUSY`.
local function free_arms(e)
    local busy = e:var(BUSY)
    local list = {}
    for k = 0, 3 do
        if busy & (0x11 << k) == 0 then
            list[#list + 1] = k
        end
    end
    return list
end

-- `0x52ad68`: the routine a tentacle is sent into (3 the strike, 13 the
-- stab), two for each of the eight moods `Timer2` holds.
local ATTACK <const> = { [0] = 3, 3, 0xD, 0xD, 3, 3, 0xD, 3, 0xD, 3, 0xD, 0xD, 0xD, 0xD, 3, 0xD }

-- `Em36_mv00_br`, the idle on clip 0 for 120 to 151 ticks. Back of 8000 or
-- with the player more than 11000 off it starts the volley at once if all
-- four tentacles are free, and otherwise sends none for 10 ticks. Each
-- 16th tick it sends a free tentacle, chosen by a `Rnd`, to strike or stab
-- by two more and its mood (always mood 0 within 7000). When its time is
-- up and no tentacle is still out it starts the charge (routine 3, not
-- ported) or the volley, by where it stands, how far the player is and one
-- or two `Rnd`s.
local function idle(e)
    local two = e:routine(2)
    local x = e:pos()
    if two == 0 then
        e:clip(0, 0, 0x1F)
        e:set_routine(2, 1)
        e:set_timer(0, (e:rnd() & 0x1F) + 0x78)
        e:set_timer(3, 0)
        if x < 8000 or e:distance() > 11000 then
            if #free_arms(e) == 4 then
                e:routines(1, 1, 0, 0)
                return
            end
            e:set_timer(3, 1)
            e:set_timer(0, 10)
        end
        local shift = e:rnd() & 3
        e:set_timer(2, (e:rnd() >> shift) & 7)
        if e:distance() < 7000 then
            e:set_timer(2, 0)
        end
    elseif two ~= 1 then
        return
    end
    if e:joint(0x80) and e:rnd() & 3 ~= 0 then
        e:sound(9)
    end
    if e:timer(0) & 0xF == 0 and e:timer(3) & 1 == 0 then
        local list = free_arms(e)
        if #list ~= 0 then
            if e:distance() < 7000 then
                e:set_timer(2, 0)
            end
            local shift = e:rnd() & 3
            local attack = ATTACK[((e:rnd() >> shift) & 1) + e:timer(2) * 2]
            arm_set(e, list[e:rnd() % #list + 1], attack, 0)
        end
    end
    local left = e:timer(0)
    if left ~= 0 then
        left = left - 1
        e:set_timer(0, left)
    end
    if left ~= 0 then
        return
    end
    e:set_timer(3, e:timer(3) | 1)
    local busy = e:var(BUSY)
    for k = 0, 3 do
        if busy & (1 << k) == 0 and busy & (0x10 << k) ~= 0 then
            return
        end
    end
    local one = 3
    if e:rnd() & 3 ~= 0 and x < 10000 then
        one = 1
    end
    if e:distance() > 10000 then
        one = 1
    end
    if x > 9000 and e:rnd() & 1 == 0 then
        one = 3
    end
    if x < 7000 and e:rnd() & 1 == 0 then
        one = 1
    end
    e:routines(1, one, 0, 0)
end

-- The four orders the volley sends the tentacles out in.
local VOLLEY <const> = { [0] = { 0, 2, 1, 3 }, { 1, 2, 3, 0 }, { 3, 0, 2, 1 }, { 3, 1, 2, 0 } }

-- `Em36_mv01_br`, the volley. On clip 5, at half as fast again as the
-- clip's own speed and no further than 12000, it starts every tentacle's
-- lash (their routine 11) and then each one's again on frames 0, 7, 10 and
-- 15, in one of four orders by two `Rnd`s; frames 55 and 61 send them, two
-- by two, into the lash's step 7. On clip 2 its frames 15 and 25 send them
-- into step 9, and frame 85 ends it in the idle.
local function volley(e)
    e:set_flags(e:flags() | F_BUSY)
    local two = e:routine(2)
    if two == 0 then
        e:clip(5, 0, 0x1F)
        e:set_routine(2, 1)
        arms_set(e, 0xB, 0)
        e:sound(10)
        local shift = e:rnd() & 3
        e:set_timer(3, (e:rnd() >> shift) & 3)
        two = 1
    end
    local order = VOLLEY[e:timer(3) & 3]
    if two == 1 then
        local frame = e:move_cnt()
        if frame == 0 then
            arm_set(e, order[1], 0xB, 0)
        end
        if frame == 7 then
            arm_set(e, order[2], 0xB, 0)
        end
        if frame == 10 then
            arm_set(e, order[3], 0xB, 0)
        end
        if frame == 0xF then
            arm_set(e, order[4], 0xB, 0)
        end
        if frame == 0x37 then
            arm_set(e, order[1], 0xB, 7)
            arm_set(e, order[3], 0xB, 7)
            e:sound(9)
        end
        if frame == 0x3D then
            arm_set(e, order[2], 0xB, 7)
            arm_set(e, order[4], 0xB, 7)
        end
        if frame == 0x5A then
            e:sound(0xB)
        end
        e:spd()
        local speed = e:speed_x()
        e:set_speed_x(speed + speed // 2)
        if e:joint(0x80) then
            e:set_routine(2, 2)
        end
        local x = e:pos()
        if x < 12000 then
            e:add_speed_xz()
        end
        return
    end
    if two == 2 then
        e:clip(2, 0, 0x1F)
        e:set_routine(2, 3)
        e:sound(10)
        two = 3
    end
    if two == 3 then
        e:joint(0x80)
        local frame = e:move_cnt()
        if frame == 0x55 then
            e:set_flags(e:flags() & ~F_BUSY)
            e:routines(1, 0, 0, 0)
        end
        if frame == 0x19 then
            arm_set(e, order[1], 0xB, 9)
            arm_set(e, order[3], 0xB, 9)
            e:sound(9)
        end
        if frame == 0xF then
            arm_set(e, order[2], 0xB, 9)
            arm_set(e, order[4], 0xB, 9)
        end
    end
end

local ROUTINE <const> = { [0] = idle, [1] = volley, [2] = scene }

-- `Em36_Move`, for `Type & 0x3f` 0: `Routine_1`'s routine after its choice
-- (`0x52ad40`, routine 0's alone: `Em36_Move_type00`, `0x4a4bc0`, which
-- starts the kill of a player with no life left and isn't ported).
local function move(e)
    local routine = ROUTINE[e:routine(1)]
    if routine then
        routine(e)
    end
end

-- `Em36_mv_quake`: the room shakes (`fg_status`'s 8) while a hit's quake
-- runs, while a tentacle asks for it and while the body moves faster than
-- 20, and harder (4) past 120.
local function quake(e)
    local small = e:var(QUAKE) & 0xFE
    local big = e:var(QUAKE_BIG) & 0xFE
    local ticks = e:var(QUAKE_CNT)
    if ticks ~= 0 then
        e:set_var(QUAKE_CNT, ticks - 1)
        small = small | 1
    end
    local speed = e:speed_x()
    if speed > 0x78 then
        big = big | 1
    end
    if speed > 0x14 then
        small = small | 1
    end
    e:set_var(QUAKE, small)
    e:set_var(QUAKE_BIG, big)
    if small == 0 then
        e:clear_status(8)
    else
        e:set_status(8)
    end
    if big == 0 then
        e:clear_status(4)
    else
        e:set_status(4)
    end
end

-- `Em37_K_mv00`, the core's sway: out by a speed that grows by 6 a tick to
-- 0xa2 and, past 8000, falls again until it turns; back by one that grows
-- by 8 to 0xc0 and falls past -0x224. Its first tick draws a `Rnd` for a
-- wait. Within 6000 of a player it faces, who isn't being struck, with the
-- lunge's wait over, it lunges (mode 1); at a player with no life left it
-- would start the kill instead, which isn't ported.
local function sway(e)
    local step = e:var(K_STEP)
    if step == 0 then
        e:set_var(K_STEP, 1)
        e:set_var(K_WAIT, (e:rnd() & 0x1F) + 0xB4)
        e:set_var(K_SPEED, 6)
        e:set_var(K_TOP, 0)
        step = 1
    end
    local out = i16(e:var(CORE_OUT))
    local speed = i16(e:var(K_SPEED))
    if step == 1 then
        local rest = i16(e:var(CORE_18))
        if rest ~= 0 then
            e:set_var(CORE_18, rest // 2)
        end
        out = i16(out + speed)
        if speed < 0xA2 and e:var(K_TOP) == 0 then
            speed = speed + 6
            if speed > 0xA1 then
                e:set_var(K_TOP, 1)
                speed = 0xA2
            end
        end
        if out > 8000 then
            speed = speed - 6
            if speed < 0 then
                e:set_var(K_STEP, 2)
                speed = 8
                e:set_var(K_TOP, 0)
            end
        end
    elseif step == 2 then
        out = i16(out - speed)
        if speed < 0xC0 and e:var(K_TOP) == 0 then
            speed = speed + 8
            if speed > 0xBF then
                e:set_var(K_TOP, 1)
                speed = 0xC0
            end
        end
        if out < -0x224 then
            speed = speed - 8
            if speed < 0 then
                e:set_var(K_STEP, 1)
                speed = 6
                e:set_var(K_TOP, 0)
            end
        end
    else
        return
    end
    e:set_var(CORE_OUT, out)
    e:set_var(K_SPEED, speed)
    if e:distance() < 6000 and e:var(BITE_WAIT) == 0 and e:flags() & F_DYING == 0 then
        local px, _, pz = e:player_pos()
        if e:goto_ck(px, pz, 0x80) == 0 and e:pl_damage_cnt() == 0 then
            e:set_var(K_STEP, 0)
            e:set_var(K_MODE, 1)
        end
    end
end

-- The bite's blood, on each of the ten ticks after it: two drops on the
-- body's part 4 and one on the player's part 0, with four `Rnd`s each.
local function bite_blood(e)
    local dir = e:angle()
    for _, x in ipairs({ 0x4B0, 0x578 }) do
        local y = e:rnd() * 2 + 0x38
        local z = e:rnd() + 0x80
        local size = e:rnd() * 4 + 0x2770
        e:effect(0, e:rnd() & 1, size, dir, 4, x, y, z)
    end
    local x = 0x100 - 2 * e:rnd()
    local z = 0x100 - 2 * e:rnd()
    local size = e:rnd() * 4 + 0x17D0
    e:player_part_effect(0, e:rnd() & 1, size, 0, 0, x, 0, z)
end

-- Whether the player is within `reach` of the point 900 ahead of the core's
-- box, where the last tick's `Oba_set_ofs` left it.
local function core_reaches(e, reach)
    local px, _, pz = e:player_pos()
    return e:point_within(e:var(CORE_X) + 900, e:var(CORE_Z), px, pz, reach)
end

-- `Em37_K_mv01`, the core's lunge. It draws back, faster by 0x20 a tick, to
-- -0xfd0 (step 1); then it shoots out, faster by 0x100 a tick, its box
-- with it (500 a tick to 0xe74) and the body an eighth as fast, to no
-- further than 12000, shaking the room past a speed of 0x50. A player
-- within 1500 of the point 900 ahead of its box, who isn't being struck
-- (or is in a tentacle's first two throws, alive, with no bite bleeding),
-- is struck for 40, 60 in hard mode (which `Pl_life_down` makes half as
-- much again above 120 life), and staggers (`Pl_damage`'s `Routine_1` 2),
-- and the bite bleeds for ten ticks, whatever step they fall in. Out past
-- 0x15c4 it shakes for 16 ticks (step 3) and draws in again, faster while
-- the player is within 3000, its box back by 15 a tick (step 4), to the
-- sway with 5 ticks before the next lunge.
local function lunge(e)
    local step = e:var(K_STEP)
    if step == 0 then
        e:set_var(K_STEP, 1)
        e:set_var(K_WAIT, 0)
        e:set_var(K_SPEED, 0)
        e:set_var(K_TOP, 0)
        step = 1
    end
    local out = i16(e:var(CORE_OUT))
    local rest = i16(e:var(CORE_18))
    local speed = i16(e:var(K_WAIT))
    if step == 1 then
        if rest ~= 0 then
            rest = rest // 2
        end
        out = i16(out - speed)
        if out < -0xFD0 then
            e:set_var(K_STEP, 2)
        end
        rest = i16(rest + speed // 2)
        speed = i16(speed + 0x20)
    elseif step == 2 then
        out = i16(out + speed)
        if out > 0 then
            out = 0
        end
        rest = i16(rest + speed)
        if rest > 0x15C4 then
            e:set_var(K_STEP, 3)
            e:set_var(K_SPEED, 0xF)
            e:sound(6)
        end
        local by = speed // 8
        local x, y, z = e:pos()
        if x + by <= 12000 then
            e:set_pos(x + by, y, z)
        end
        if i16(speed & 0xFFF8) > 0x50 then
            e:set_var(QUAKE_CNT, 4)
        end
        local ofs = i16(e:var(CORE_OFS)) + 500
        e:set_var(CORE_OFS, ofs > 0xE74 and 0xE74 or ofs)
        if core_reaches(e, 0x5DC) then
            local struck = e:pl_damage_cnt() ~= 0
            local thrown = e:var(K_TOP) == 0
                and e:player_life() > -1
                and e:pl_routine(0) == 5
                and e:pl_routine(1) < 2
            if not struck or thrown then
                e:pl_life_down(e:hard_mode() and 0x3C or 0x28, true)
                e:pl_set_damage_cnt(e:pl_damage_cnt() | 0x80)
                e:pl_set_routine(2, 2, 0, 0)
                e:pl_hold()
                e:set_var(K_TOP, 10)
                e:sound(0xE)
            end
        end
        speed = i16(speed + 0x100)
    elseif step == 3 then
        local left = i16(e:var(K_SPEED))
        e:set_var(K_SPEED, i16(left - 1))
        if left == 0 then
            e:set_var(K_STEP, 4)
        end
        rest = i16(rest + 0x40 - (((left - 1) & 1) << 8))
    elseif step == 4 then
        rest = i16(rest - 0x40)
        if core_reaches(e, 3000) then
            rest = i16(rest - 0x20)
        end
        if rest < 0 then
            rest = 0
            e:set_var(K_MODE, 0)
            e:set_var(K_STEP, 0)
            e:set_var(BITE_WAIT, 5)
        end
        local ofs = i16(e:var(CORE_OFS)) - 0xF
        e:set_var(CORE_OFS, ofs < 0x898 and 0x898 or ofs)
    end
    e:set_var(CORE_OUT, out)
    e:set_var(CORE_18, rest)
    e:set_var(K_WAIT, speed)
    local bleeds = e:var(K_TOP)
    if bleeds ~= 0 then
        e:set_var(K_TOP, bleeds - 1)
        bite_blood(e)
    end
end

-- `0x52b1d0`: how far in the core is on each tick of the scene's slow sway.
local SCENE_SWAY <const> = {
    [0] = -15, -30, -50, -70, -60, -30, 0, 31, 64, 99,
    136, 175, 215, 257, 301, 341, 384, 414, 440, 460,
    467, 473, 478, 482, 478, 490, 483, 497, 488, 503,
    492, 506, 493, 508, 493, 509, 494, 511, 496, 512,
    497, 511, 497, 511, 496, 510, 495, 510, 495, 509,
    494, 508, 493, 507, 492, 506, 491, 505, 490, 504,
    489, 503, 488, 502, 487, 500, 485, 473, 461, 449,
    437, 425, 410, 400, 390, 380, 370, 358, 344, 330,
    315, 300, 285, 270, 256, 240, 222, 202, 183, 168,
    150, 135, 110, 95, 80, 65, 50, 38, 20, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
}

-- `Em37_K_mv03`, the core's mode through the scene: the sway's first swing
-- out, to 0x2134, and back; once it is between 0 and 0x800 on the way back
-- it follows `SCENE_SWAY` over and over. Its first tick draws a `Rnd`.
-- Steps 3 to 5, a shudder that nothing starts, aren't ported.
local function scene_sway(e)
    local step = e:var(K_STEP)
    if step == 0 then
        e:set_var(K_STEP, 1)
        e:set_var(K_WAIT, (e:rnd() & 0x1F) + 0x1E)
        e:set_var(K_SPEED, 6)
        e:set_var(K_TOP, 0)
        step = 1
    end
    local out = i16(e:var(CORE_OUT))
    local speed = i16(e:var(K_SPEED))
    if step == 1 then
        local rest = i16(e:var(CORE_18))
        if rest ~= 0 then
            e:set_var(CORE_18, rest // 2)
        end
        out = i16(out + speed)
        if speed < 0xA2 and e:var(K_TOP) == 0 then
            speed = speed + 6
            if speed > 0xA1 then
                e:set_var(K_TOP, 1)
                speed = 0xA2
            end
        end
        if out > 0x2134 then
            speed = speed - 6
            if speed < 0 then
                e:set_var(K_STEP, 2)
                speed = 8
                e:set_var(K_TOP, 0)
            end
        end
    elseif step == 2 then
        out = i16(out - speed)
        if speed < 0xC0 and e:var(K_TOP) == 0 then
            speed = speed + 8
            if speed > 0xBF then
                e:set_var(K_TOP, 1)
                speed = 0xC0
            end
        end
        if out < -0x418 then
            speed = speed - 8
            if speed < 0 then
                e:set_var(K_STEP, 1)
                speed = 6
                e:set_var(K_TOP, 0)
            end
        end
        if out > 0 and out < 0x800 then
            e:set_var(K_STEP, 6)
        end
        count_down(e, K_WAIT)
    elseif step == 6 or step == 7 then
        local index = step == 6 and 0 or e:var(K_INDEX)
        e:set_var(K_STEP, 7)
        out = i16(SCENE_SWAY[index] * -0x18 + 8000)
        index = index + 1
        e:set_var(K_INDEX, index)
        if index == 110 then
            e:set_var(K_STEP, 6)
        end
    else
        return
    end
    e:set_var(CORE_OUT, out)
    e:set_var(K_SPEED, speed)
end

local CORE <const> = { [0] = sway, [1] = lunge, [3] = scene_sway }

-- `Em37_K`: the core's mode. `FUN_004e01c0`, which shapes part 2 from the
-- words the modes move, isn't modelled.
local function core(e)
    local mode = CORE[e:var(K_MODE)]
    if mode then
        mode(e)
    end
end

function update(e)
    -- The stagger runs down a step every 16 ticks, and ends at 0.
    if e:flags() & F_STAGGER ~= 0 then
        local count = e:var(STAGGER_CNT)
        e:set_var(STAGGER_CNT, (count - 1) & 0xFF)
        if count == 0 then
            count_down(e, STAGGER)
            e:set_var(STAGGER_CNT, 0xF)
            if e:var(STAGGER) == 0 then
                e:set_flags(e:flags() & ~F_STAGGER)
            end
        end
    end
    local zero = e:routine(0)
    -- The hit (`Em36_Damage`, `0x4a5ca0`) and the death (`Em36_die00`,
    -- `0x4a6860`) aren't ported: a shot that lands is shrugged off as the
    -- original shrugs off one that doesn't stagger it, the routines it
    -- found (`+0x1fc`) put back and the move run.
    if zero == 2 or zero == 3 then
        e:restore_routine()
        zero = e:routine(0)
    end
    if zero == 0 then
        init(e)
    elseif zero == 1 then
        move(e)
    end
    count_down(e, BITE_WAIT)
    -- Each eye looks somewhere new, by two `Rnd`s (`Em36_core_set_dest`).
    if e:flags() & F_EYES_STILL == 0 then
        local frame = e:move_cnt() & 0xF
        if frame == 0 or frame == 7 then
            e:rnd()
            e:rnd()
        end
    end
    quake(e)
    e:seq_sound()
    core(e)
end
