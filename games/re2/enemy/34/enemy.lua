-- G4, William Birkin's fourth form, `Em_34` (entity id 0x34).
--
-- `Em_34` runs `Routine_0` from `funcs_49B74C` (`0x52a920`): 0 is the init
-- (`FUN_0049b920`) and 1 the move (`FUN_0049be90`), which runs `Type & 0x3f`
-- from `0x52a9cc`. Every type runs the same two tables by `Routine_1`:
-- `funcs_49BEDB` (`0x52a9e0`) before the clip, which chooses what to do
-- next, and `funcs_49BEF2` (`0x52aa28`) after it. Routine 13 (`FUN_0049f330`)
-- is room 617's scene: it waits out of sight above the platform until the
-- room's script raises `Sce_free0`'s bit 0, drops, lands and starts the
-- fight in routine 1 (`FUN_0049c8a0`), the walk.
--
-- Everything that lasts past a tick lives on the entity: `e:flags` is the
-- word at `+0x21a`, which `Em_34` reads too, and `e:var` and `e:set_var`
-- are the fields of the original's work that the engine doesn't read, with
-- the globals routine 1 keeps at `0x689702`.

local REST <const> = 2 -- `+0x21e`: the ticks before it may attack again.
local CNT_21C <const> = 0 -- `+0x21c`: the ticks to the stagger's next step down, from 15.
local STAGGER <const> = 1 -- `+0x21d`: what the hits have added up to, which 12 staggers.
local CNT_232 <const> = 13 -- `+0x232`.
local CNT_233 <const> = 14 -- `+0x233`.
local CNT_23C <const> = 21 -- `+0x23c`.
-- `WORD_00689702` to `WORD_00689706`: the middle of the wall that held the
-- walk, and the ticks it still turns away from it.
local WALL_X <const> = 23
local WALL_Z <const> = 24
local WALL_CNT <const> = 25
-- The first weights of the morphs (`pSa_dat_head`'s word at 0xc): every
-- part's but those of parts 10 and 0x1a, and those two parts' own.
local W_ALL <const> = 26
local W_10 <const> = 27
local W_1A <const> = 28
-- Part 10's second to fifth weights.
local W_10_REST <const> = 29
local LAST <const> = 34
-- Field 20 is `Ground`, which the engine writes (`e:ground`).
local GROUND <const> = 20

-- `+0x21a`'s bits.
local F_STAGGER <const> = 0x1 -- `STAGGER` runs down.
local F_HIT <const> = 0x2 -- The attack under way has struck the player.
local F_LEAP <const> = 0x80 -- A leap is under way, which the death waits for.
local F_DIE <const> = 0x100 -- The move ends in the death.
local F_EYES_STILL <const> = 0x800 -- The eyes stop looking around.
local F_BOX_HELD <const> = 0x1000 -- The body box doesn't grow (the engine's `G4_BOX_HELD`).

-- The init's life: normal, with `fg_system`'s `0x20`, and in hard mode.
local LIFE <const> = 1100
local LIFE_EASY <const> = 1000
local LIFE_HARD <const> = 1300

local PARTS <const> = 0x1B
-- `WORD_0052a8bc`: the eight points it leaps to, four on each side of the
-- platform.
local LEAP_POINTS <const> = {
    [0] = { -18000, -11000 },
    { -18000, -14500 },
    { -18000, -18000 },
    { -18000, -21300 },
    { -9000, -11000 },
    { -9000, -14500 },
    { -9000, -18000 },
    { -9000, -21300 },
}
-- `WORD_0052a8e0`: the sixteen points round the platform, eight for each
-- side.
local ROUND_POINTS <const> = {
    [0] = { -21800, -7400 },
    { -21800, -16200 },
    { -21800, -25100 },
    { -18000, -25200 },
    { -13200, -25200 },
    { -13200, -16100 },
    { -13200, -7300 },
    { -17900, -7300 },
    { -13800, -7300 },
    { -13900, -16200 },
    { -13900, -25400 },
    { -9200, -25400 },
    { -5100, -25400 },
    { -5100, -16700 },
    { -5100, -7200 },
    { -9100, -7200 },
}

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

-- A part's first weight with the rest as the model's data has them, and
-- `Sa_parts_allmv` on it.
local function set_weight(e, part, weight)
    local weights = table.pack(e:morph_weights(part))
    if weights.n == 0 then
        return
    end
    weights[1] = weight
    e:morph(part, table.unpack(weights, 1, weights.n))
end

-- `Sa_parts_allmv` on part 10 from its five weights.
local function morph_10(e)
    e:morph(
        10,
        i16(e:var(W_10)),
        i16(e:var(W_10_REST)),
        i16(e:var(W_10_REST + 1)),
        i16(e:var(W_10_REST + 2)),
        i16(e:var(W_10_REST + 3))
    )
end

-- The first weight of every part but 10 and 0x1a.
local function set_weights(e, weight)
    e:set_var(W_ALL, weight)
    for part = 0, PARTS - 1 do
        if part ~= 10 and part ~= 0x1A then
            set_weight(e, part, weight)
        end
    end
end

-- `FUN_0049b920`. Its neck (`Neck_no` 0x1a), the eyes' textures and the
-- `Jh_set` of part 0x1a aren't modelled; its shadow (`Kage_work9_set`, 1500
-- by 1800 on part 0) is hidden until the drop.
local function init(e)
    e:routines(1, 0, 0, 0)
    e:set_damage_flg(0)
    e:set_sce_flg(0)
    e:set_damage_cnt(0)
    for index = 0, LAST do
        if index ~= GROUND then
            e:set_var(index, 0)
        end
    end
    e:set_flags(0)
    e:set_life(e:hard_mode() and LIFE_HARD or e:easy() and LIFE_EASY or LIFE)
    e:set_neck_flags(0)
    e:set_d_life(0x82)
    -- `Atd[0]`: `Ofs_x` 400, `Ofs_y` -2000, `At_w`, `At_d`, `W` and `D` 1100
    -- and `At_h` 2000. `Atd[1]` is the engine's (`G4_HEAD_BOX`).
    e:set_body_box(-2000, 0x44C, 2000, 0x44C)
    e:set_body_ofs_x(400)
    e:set_be_flg((e:be_flg() | 0x1C000000) & ~0x2000 | 4)
    e:clip(0, 0, 0)
    e:joint(0x100)
    if e:kind() == 0 then
        set_weights(e, 0x1000)
        e:set_var(W_10, 0x1000)
        e:set_var(W_1A, 0x1000)
        set_weight(e, 0x1A, 0x1000)
        e:morph_all(0, 0x1000)
        morph_10(e)
        e:set_flags(F_BOX_HELD)
        e:set_routine(1, 0xD)
        e:set_shadow(0)
        e:set_kind(0x4000)
    end
end

-- `FUN_004a4400`, which `Em_34` runs before the routine: two `Rnd`s choose
-- a side of the platform, unless it stands beyond `-15000` or `-11800`.
-- `near` lists that side's leap points it faces within 0x270 (the other
-- side's while `+0x21a`'s 0x20), and `round` is the nearest to the player
-- of that side's eight points round the platform.
local function look_round(e)
    local shift = e:rnd() & 3
    local side = (e:rnd() >> shift) & 1
    local x = e:pos()
    if x < -15000 then
        side = 0
    end
    if x > -0x2E18 then
        side = 1
    end
    local leap_side = side
    if e:flags() & 0x20 ~= 0 then
        leap_side = ~side & 1
    end
    local near = {}
    for index = 0, 3 do
        local point = LEAP_POINTS[leap_side * 4 + index]
        if e:goto_ck(point[1], point[2], 0x270) == 0 then
            near[#near + 1] = leap_side * 4 + index
        end
    end
    local px, _, pz = e:player_pos()
    local round, best = 0, 0x7FFFFFFF
    for index = 0, 7 do
        local point = ROUND_POINTS[side * 8 + index]
        local far = e:hypot(px - point[1], pz - point[2])
        if far < best then
            round = side * 8 + index
            best = far
        end
    end
    return { near = near, round = round }
end

-- `FUN_0049c7e0`, before routine 1's clip: a player it faces within 0x200
-- and 4000 starts the swipe (routine 2) once `REST` has run out, one within
-- 0x400 and 2000 routine 8, and below 700 life it changes (routine 0).
local function walk_choice(e)
    local far = e:distance()
    local px, _, pz = e:player_pos()
    if e:goto_ck(px, pz, 0x200) == 0 and far < 4000 and e:var(REST) == 0 then
        e:routines(1, 2, 0, 0)
    end
    if e:goto_ck(px, pz, 0x400) == 0 and far < 2000 then
        e:routines(1, 8, 0, 0)
    end
    if e:life() < 700 then
        e:routines(1, 0, 0, 0)
        e:set_damage_cnt(e:damage_cnt() | 0x80)
    end
end

-- The walk's and the run's way round a wall that has held it for more than
-- 90 ticks (`Sca_info`'s bit 0, counted in `Timer0`): the middle of the
-- first record within 0x6a4 of its box, which it turns away from for
-- `ticks` ticks.
local function held_by_wall(e, ticks)
    if e:sca_info() & 1 == 0 then
        e:set_timer(0, 0)
        return
    end
    local held = i16(e:timer(0) + 1)
    e:set_timer(0, held)
    if held <= 0x5A then
        return
    end
    local x, z = e:box_pos()
    local _, records = e:sca_ck_info(x, z, 0, 0x500, 0x6A4)
    if records[1] then
        local rx, rz, width, depth = e:sca_rect(records[1])
        e:set_var(WALL_X, i16((width >> 1) + rx))
        e:set_var(WALL_Z, i16((depth >> 1) + rz))
        e:set_var(WALL_CNT, ticks)
    end
end

-- Routine 1 (`FUN_0049c8a0`): the walk on clip 2 toward `Root_ck`'s `Dest`,
-- turning by 0x10 a tick, and by 0x20 more when it is more than 0x338 off.
local function walk(e)
    local two = e:routine(2)
    if two == 0 then
        e:clip(2, 0, 0x1F)
        e:set_routine(2, 1)
        e:set_timer(0, 0)
        e:set_var(WALL_CNT, 0)
        e:sound(0)
    elseif two ~= 1 then
        return
    end
    local wall = e:var(WALL_CNT)
    if wall == 0 then
        local x, z = e:dest()
        e:goto_dest(0x10)
        if e:goto_ck(x, z, 0x338) ~= 0 then
            e:goto_dest(0x20)
        end
    else
        e:set_var(WALL_CNT, wall - 1)
        e:goto_point(i16(e:var(WALL_X)), i16(e:var(WALL_Z)), -0x10)
    end
    e:spd()
    e:set_speed_x(e:speed_x() + 10)
    held_by_wall(e, 8)
    e:joint(0x80)
    e:add_speed_xz()
end

-- Routine 13 (`FUN_0049f330`), room 617's scene. It holds clip 0x17's
-- first frame out of sight until the script raises `Sce_free0`'s bit 0
-- (0), plays the clip (1) and falls faster each tick (1, 2) to the floor,
-- lands on clip 0x19 (3), stands up on clip 9 (4, 5), and starts the fight
-- in routine 1 with 30 ticks before its first attack (6).
local function drop(e)
    local two = e:routine(2)
    if two == 0 then
        e:clip(0x17, 0, 0)
        e:joint(0x100)
        if e:sce_free(0) & 1 ~= 0 then
            e:set_routine(2, 1)
            e:set_shadow(0x5DC, 0x708)
            e:set_kind(e:kind() & ~0x4000)
        end
        e:set_speed(0, 0, 0)
        e:set_timer(0, 0)
        e:set_floor(0)
    elseif two == 1 or two == 2 then
        if two == 1 then
            e:step(e:joint(0x100))
        end
        local sx, sy, sz = e:speed()
        local timer = e:timer(0)
        sy = i16(sy + 0x1E - timer)
        e:set_speed(sx, sy, sz)
        e:set_timer(0, timer - 1)
        local _, y = e:pos()
        y = y + sy
        local ground = e:ground()
        if ground < y then
            y = ground
            e:set_routine(2, 3)
            e:clip(0x19, 5, 3)
            e:set_pos_y(y)
            e:spd()
            return
        end
        e:set_pos_y(y)
    elseif two == 3 then
        e:spd()
        e:step(e:joint(0x400))
        e:add_speed_xz()
    elseif two == 4 or two == 5 then
        if two == 4 then
            e:clip(9, 0, 7)
            e:set_routine(2, 5)
        end
        e:spd()
        e:step(e:joint(0x200))
        e:add_speed_xz()
    elseif two == 6 then
        e:routines(1, 1, 0, 0)
        e:set_var(REST, 0x1E)
    end
end

-- `BYTE_0052aab0`: by the swipe's first arm, the frame at which it may swing
-- the other, and the frame that swing starts from.
local SWIPE_AGAIN <const> = { [0] = { 0x1E, 7 }, { 0x13, 0x14 } }

-- Whether the player's facing is in the half turn before the direction from
-- G4 to them (`Direction_ck`): what picks the side they are knocked to.
local function player_turned(e)
    return ((e:player_angle() - e:direction_to_player() + 0x800) & 0xFFF) < 0x800
end

-- `FUN_004a32a0` and `FUN_004a3330`: a point on the swiping arm's last part
-- as this tick's frame poses it, part 18 for arm 0 and part 13 for arm 1.
local function arm_point(e, arm, x, y, z)
    return e:part_point(18 - arm * 5, x, y, z)
end

-- `L_pos_ckXZM`: whether the player stands within `reach` of a point on the
-- arm, on the floor.
local function arm_reaches(e, arm, reach, y)
    local x, _, z = arm_point(e, arm, 0, y, 0)
    if not x then
        return false
    end
    local px, _, pz = e:player_pos()
    return e:hypot(z - pz, x - px) < reach
end

-- The swipe's blood for the six ticks after a hit (`Timer3`): on the hand
-- of the arm that struck (`Timer0`), whose `Workm` it first writes over with
-- the arm's matrix as this tick poses it, and at the player's parts 0 and
-- 8. Ten `Rnd`s a tick.
local function swipe_blood(e)
    local left = e:timer(3)
    if left == 0 then
        return
    end
    e:set_timer(3, left - 1)
    local arm = e:timer(0) ~= 0 and 1 or 0
    local x = i16(e:rnd() * -2 + 0x100)
    local y = i16(e:rnd() * -2 + 0x4E8)
    local z = i16(e:rnd() * -2 + 0x100)
    e:effect_posed(0, 0, e:rnd() * 4 + 0x1000, e:angle(), 19 - arm * 5, 18 - arm * 5, x, y, z)
    x = i16(e:rnd() * -2 + 0x100)
    z = i16(e:rnd() * -2 + 0x100)
    e:player_part_effect(0, 0, e:rnd() * 4 + 0x1000, 0, 0, x, -200, z)
    x = i16(e:rnd() * -2 + 0x100)
    z = i16(e:rnd() * -2 + 0x100)
    e:player_part_effect(0, 0, e:rnd() * 4 + 0x1000, 0, 8, x, 0, z)
end

-- The swipe's hit frame (`pNow_seq`'s 0x10000). A player within 0x6a4 of
-- the arm's end, or 0x5dc of the point 600 along it, who isn't already hit
-- loses 15 life (25 in hard mode) and is knocked to one side
-- (`Pl_damage`'s `Routine_1` 2 or 3, by the arm and the way they face), or
-- dies in that arm (`em_die_table[0x34]`, their `Routine_1` the arm). The
-- stain the hit leaves on the hand (`FUN_0049ff90`) isn't modelled. Then,
-- where the point 500 back along the arm is in a wall, sparks at the hand
-- and sound 4, which `CNT_232` holds back: 7, run down twice a tick, so at
-- most every fourth tick.
local function swipe_strike(e, arm)
    e:goto_player(0x80)
    if (arm_reaches(e, arm, 0x6A4, 0) or arm_reaches(e, arm, 0x5DC, 600)) and e:pl_damage_cnt() == 0 then
        local side = player_turned(e) and 1 or 0
        if arm ~= 0 then
            side = side ~ 1
        end
        if e:pl_life_down(e:hard_mode() and 0x19 or 0xF, false) == 2 then
            e:pl_set_routine(6, arm, 0, 0)
            e:set_damage_cnt(e:damage_cnt() | 0x80)
            e:pl_held_kill()
        else
            e:pl_set_routine(2, 2 + side, 0, 0)
        end
        e:pl_hold()
        e:pl_set_damage_cnt(e:pl_damage_cnt() | 0x80)
        e:set_timer(3, 6)
        e:set_timer(0, arm)
        e:sound(3)
        e:set_flags(e:flags() | F_HIT)
    end
    local x, y, z = arm_point(e, arm, 0, -500, 0)
    if x and e:sca_struck(x, y, z, 600, 0x8000) then
        local hand = 19 - arm * 5
        local dir = e:angle()
        local sx, sy, sz = 0, -500, 0
        e:effect(1, 6, 0x1FA0, dir, hand, sx, sy, sz)
        sx = i16(sx + 0x40 - (e:rnd() & 0x7F))
        e:effect(1, 6, 0x1FA0, dir, hand, sx, sy, sz)
        sy = i16(sy + 0x80 - e:rnd())
        e:effect(1, 6, 0x1FA0, dir, hand, sx, sy, sz)
        sz = i16(sz + 0x40 - (e:rnd() & 0x7F))
        e:effect(1, 6, 0x1FA0, dir, hand, sx, sy, sz)
        if e:var(CNT_232) == 0 then
            e:sound(4)
            e:set_var(CNT_232, 7)
        end
    end
end

-- Routine 2 (`FUN_0049ca30`): the swipe. Two `Rnd`s choose the arm, clip 3
-- or 4 (always 4 within 0x9c4), and at one frame of it a player it still
-- faces within 0x200 and 4000 gets the other arm's swing too. Afterwards a
-- swipe that struck, or a dead player, has it stand up on clip 9
-- (`Routine_2` 2 and 3), from which it walks again once the player is out
-- of its way; over a dead player it stays (4).
local function swipe(e)
    local two = e:routine(2)
    if two == 0 or two == 1 then
        if two == 0 then
            local shift = e:rnd() & 7
            local arm = (e:rnd() >> shift) & 1
            if e:distance() < 0x9C4 then
                arm = 1
            end
            e:set_timer(2, arm)
            e:set_timer(3, 0)
            e:clip(3 + arm, 0, 0xF)
            e:set_routine(2, 1)
            e:goto_player(0x20)
            e:set_flags(e:flags() & ~F_HIT)
            e:set_timer(1, 0)
            e:set_timer(0, 0)
            e:set_var(CNT_232, 0)
            e:sound(0)
        end
        e:spd()
        if e:joint(0x100) then
            if e:flags() & F_HIT ~= 0 or e:player_life() < 0 then
                e:set_routine(2, 2)
                return
            end
            e:routines(1, 1, 0, 0)
            e:set_var(REST, 10)
        end
        local arm = e:timer(2)
        local px, _, pz = e:player_pos()
        if
            e:timer(1) == 0
            and e:distance() < 4000
            and e:goto_ck(px, pz, 0x200) == 0
            and e:move_cnt() == SWIPE_AGAIN[arm][1]
            and e:player_life() >= 0
        then
            local from = SWIPE_AGAIN[arm][2]
            arm = ~arm & 1
            e:set_timer(2, arm)
            e:set_timer(1, 1)
            e:clip(3 + arm, from, 0xF)
            e:spd()
            e:spd()
            e:goto_player(0x20)
            e:pl_set_damage_cnt(e:pl_damage_cnt() & 0x7F)
        end
        if e:now_seq() & 0x10000 ~= 0 then
            swipe_strike(e, arm)
        end
        count_down(e, CNT_232)
        swipe_blood(e)
        e:add_speed_xz()
    elseif two == 2 or two == 3 then
        if two == 2 then
            e:clip(9, 0, 0xF)
            e:set_routine(2, 3)
        end
        if e:hokan() ~= 0 then
            e:goto_player(0x20)
        end
        local px, _, pz = e:player_pos()
        if e:move_cnt() > 0x19 and (e:goto_ck(px, pz, 0x338) ~= 0 or e:distance() > 5000) then
            if e:player_life() < 0 then
                e:set_routine(2, 4)
                return
            end
            e:routines(1, 1, 0, 0)
            e:set_var(REST, 5)
        end
        e:spd()
        if e:joint(0x100) then
            if e:player_life() < 0 then
                e:set_routine(2, 4)
                return
            end
            e:routines(1, 1, 0, 0)
            e:set_var(REST, 10)
        end
        e:add_speed_xz()
    end
end

-- `FUN_0049ea50`, before routine 8's clip: the swipe for a player it faces
-- within 0x200, between 0x9c4 and 4000 away, once `REST` has run out, and
-- the change below 700 life.
local function back_choice(e)
    local far = e:distance()
    local px, _, pz = e:player_pos()
    if e:goto_ck(px, pz, 0x200) == 0 and far > 0x9C4 and far < 4000 and e:var(REST) == 0 then
        e:routines(1, 2, 0, 0)
    end
    if e:life() < 700 then
        e:routines(1, 0, 0, 0)
        e:set_damage_cnt(e:damage_cnt() | 0x80)
    end
end

-- Routine 8 (`FUN_0049eb00`): 41 ticks of the walk's clip played backwards
-- at half pace, away from a player too close to swipe, turning toward
-- `Dest` by 0x20 a tick, and by 0x20 more when it is more than 0x338 off.
local function back(e)
    local two = e:routine(2)
    if two == 0 then
        e:clip(2, 0, 0x1F)
        e:set_routine(2, 1)
        e:set_timer(0, 0x28)
    elseif two ~= 1 then
        return
    end
    local x, z = e:dest()
    e:goto_dest(0x20)
    if e:goto_ck(x, z, 0x338) ~= 0 then
        e:goto_dest(0x20)
    end
    e:spd_reversed()
    if e:hokan() > 0x14 then
        e:set_speed_x(e:speed_x() // 2)
    end
    e:joint(0x10080)
    e:add_speed_xz()
    local left = e:timer(0)
    e:set_timer(0, left - 1)
    if left == 0 then
        e:routines(1, 1, 0, 0)
    end
end

-- `funcs_49BEDB` and `funcs_49BEF2`.
local CHOICE <const> = { [1] = walk_choice, [8] = back_choice }
local ROUTINE <const> = { [1] = walk, [2] = swipe, [8] = back, [0xD] = drop }

-- `FUN_0049be90`: the routine's choice, then the routine the choice left,
-- and the death once a leap that was under way has ended.
local function move(e, seen)
    local choice = CHOICE[e:routine(1)]
    if choice then
        choice(e, seen)
    end
    local routine = ROUTINE[e:routine(1)]
    if routine then
        routine(e, seen)
    end
    local flags = e:flags()
    if flags & F_DIE ~= 0 and flags & F_LEAP == 0 then
        e:routines(3, 0, 0, 0)
    end
end

-- `Em_34`'s eyes: every 32 frames of the clip, unless `+0x21a`'s 0x800,
-- six `Rnd`s give its three eyes somewhere to look (`FUN_004a40d0`).
-- `Em34_eye` then moves each eye's texture there, which isn't drawn.
local function eyes(e)
    if e:move_cnt() & 0x1F ~= 0 or e:flags() & F_EYES_STILL ~= 0 then
        return
    end
    for _ = 1, 6 do
        e:rnd()
    end
end

function update(e)
    -- The stagger runs down a step every 16 ticks, and ends at 0.
    if e:flags() & F_STAGGER ~= 0 then
        local count = e:var(CNT_21C)
        e:set_var(CNT_21C, (count - 1) & 0xFF)
        if count == 0 then
            count_down(e, STAGGER)
            e:set_var(CNT_21C, 0xF)
            if e:var(STAGGER) == 0 then
                e:set_flags(e:flags() & ~F_STAGGER)
            end
        end
    end
    count_down(e, REST)
    count_down(e, CNT_232)
    count_down(e, CNT_233)
    count_down(e, CNT_23C)
    local seen = look_round(e)
    local zero = e:routine(0)
    if zero == 0 then
        init(e)
    elseif zero == 1 then
        move(e, seen)
    end
    eyes(e)
    e:seq_sound()
end
