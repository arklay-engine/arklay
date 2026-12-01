-- G4, William Birkin's fourth form, `Em_34` (entity id 0x34).
--
-- `Em_34` runs `Routine_0` from `funcs_49B74C` (`0x52a920`): 0 is the init
-- (`FUN_0049b920`) and 1 the move (`FUN_0049be90`), which runs `Type & 0x3f`
-- from `0x52a9cc`. Every type runs the same two tables by `Routine_1`:
-- `funcs_49BEDB` (`0x52a9e0`) before the clip, which chooses what to do
-- next, and `funcs_49BEF2` (`0x52aa28`) after it. Routine 13 (`FUN_0049f330`)
-- is room 617's scene: it waits out of sight above the platform until the
-- room's script raises `Sce_free0`'s bit 0, drops, lands and starts the
-- fight in routine 1 (`FUN_0049c8a0`), the walk. `Routine_0` 2 is the hit
-- (`FUN_004a0640`). Below 700 life the walk goes to routine 0
-- (`FUN_0049bf30`), the change into the second form (`Type`'s bit 0), which
-- the room's script frames (`Sce_free0`'s bits 1, 3 and 4).
--
-- Everything that lasts past a tick lives on the entity: `e:flags` is the
-- word at `+0x21a`, which `Em_34` reads too, and `e:var` and `e:set_var`
-- are the fields of the original's work that the engine doesn't read, with
-- the globals routine 1 keeps at `0x689702`.

local spurt = require("/lib/spurt")

local REST <const> = 2 -- `+0x21e`: the ticks before it may attack again.
local CNT_21C <const> = 0 -- `+0x21c`: the ticks to the stagger's next step down, from 15.
local STAGGER <const> = 1 -- `+0x21d`: what the hits have added up to, which 12 staggers.
local CNT_232 <const> = 13 -- `+0x232`.
local CNT_233 <const> = 14 -- `+0x233`.
local CNT_23C <const> = 21 -- `+0x23c`.
-- `+0x220` to `+0x222`: a magnum's spurt (`lib/spurt.lua`), its drops so
-- far and where the player was when it began.
local SPURT <const> = 3
local SPURT_N <const> = 4
local SPURT_DIR <const> = 5
local LEAP <const> = 6 -- `+0x226`: which leap routine 11 makes.
-- `+0x227` to `+0x235`: part 10's wave (`FUN_004a33b0`). `WAVE` is its place
-- in `WAVE_BY`, `WAVE_MODE` which of `funcs_4A33CD` runs and `WAVE_STEP` its
-- step; `WAVE_A` and `WAVE_B` are a rate and a level (`+0x22a`, `+0x22c`),
-- `WAVE_N` a count (`+0x22e`), `WAVE_TURN` whether the rate has turned
-- (`+0x22f`), and `WAVE_UP` and `WAVE_DOWN` the two weights a wave moves
-- (`+0x234`, `+0x235`: 5 and 6, the third and fourth).
local WAVE <const> = 7
local WAVE_MODE <const> = 8
local WAVE_STEP <const> = 9
local WAVE_A <const> = 10
local WAVE_B <const> = 11
local WAVE_N <const> = 12
local WAVE_TURN <const> = 15
local WAVE_UP <const> = 16
local WAVE_DOWN <const> = 17
local HURT <const> = 18 -- `+0x238`: 20 more for each hit on the second form.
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
-- Part 15's own first weight, which the change's blood jolts.
local W_F <const> = 33
-- `pKage_work`'s `Half_x` and `Half_z`.
local SHADOW_X <const> = 35
local SHADOW_Z <const> = 36
local LAST <const> = 39
-- Field 20 is `Ground`, which the engine writes (`e:ground`).
local GROUND <const> = 20

-- `+0x21a`'s bits.
local F_STAGGER <const> = 0x1 -- `STAGGER` runs down.
local F_HIT <const> = 0x2 -- The attack under way has struck the player.
local F_NO_DODGE <const> = 0x4 -- A hit doesn't make the second form leap away.
local F_LEAP <const> = 0x80 -- A leap is under way, which the death waits for.
local F_DIE <const> = 0x100 -- The move ends in the death.
local F_HURT <const> = 0x200 -- The move runs from the second form's hit.
local F_FLINCH <const> = 0x400 -- The first form's flinch plays.
local F_EYES_STILL <const> = 0x800 -- The eyes stop looking around.
local F_BOX_HELD <const> = 0x1000 -- The body box doesn't grow (the engine's `G4_BOX_HELD`).

-- The init's life: normal, with `fg_system`'s `0x20`, and in hard mode.
local LIFE <const> = 1100
local LIFE_EASY <const> = 1000
local LIFE_HARD <const> = 1300
-- The life the change leaves it with.
local SECOND_LIFE <const> = 700
local SECOND_LIFE_EASY <const> = 500
local SECOND_LIFE_HARD <const> = 1100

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

-- C's division, toward 0.
local function tdiv(value, by)
    if value < 0 then
        return -(-value // by)
    end
    return value // by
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

-- The first weight of every part but 10 and 0x1a, part 15's being its own.
local function set_weights(e, weight, weight_f)
    e:set_var(W_ALL, weight)
    e:set_var(W_F, weight_f)
    for part = 0, PARTS - 1 do
        if part ~= 10 and part ~= 0x1A then
            set_weight(e, part, part == 0xF and weight_f or weight)
        end
    end
end

-- The shadow's half sizes (`pKage_work`'s `Half_x` and `Half_z`).
local function set_shadow(e, half_x, half_z)
    e:set_var(SHADOW_X, half_x)
    e:set_var(SHADOW_Z, half_z)
    e:set_shadow(half_x, half_z)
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
        set_weights(e, 0x1000, 0x1000)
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
            set_shadow(e, 0x5DC, 0x708)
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

-- `BYTE_0052aa70`: the swell part 10's and part 0x1a's weights ride on.
local WAVE_BY <const> = {
    [0] = 12,
    23, 35, 43, 51, 60, 66, 71, 75, 79, 82, 86, 89, 92, 94, 96,
    97, 98, 99, 100, 99, 98, 97, 96, 94, 92, 89, 87, 85, 83, 80, 78,
    75, 72, 68, 65, 62, 58, 54, 49, 44, 39, 34, 29, 24, 19, 13, 7,
    0, -6, -15, -11, -26, -30, -32, -34, -35, -35, -34, -31, -25, -20, -10, 0,
}

-- Blood from a part's middle as it changes: three `Rnd`s, for its
-- direction, its row and its size.
local function burst(e, part, size)
    local dir = e:rnd() << 4
    local row = e:rnd() & 1
    e:effect(0, row, e:rnd() * 4 + size, dir, part, 0, 0, 0)
end

-- Routine 0 (`FUN_0049bf30`): the change into the second form. It takes
-- the form's life, can't be hurt, and raises `Sce_free0`'s bit 1 for the
-- room's scene, then rears up on clip 11 (`Routine_2` 0 and 1). For 151
-- ticks parts 10 and 0x1a swell on `WAVE_BY` while blood bursts from parts
-- 11 and 15 (2 and 3); clip 12 folds it down, every part's first weight
-- running out, until part 10's is spent and `Type` takes its bit 0 (4 and
-- 5); clip 10 at 0x200 with the second form's `Type` raises bit 3 (6 and
-- 7); and it roars on clip 5 until the script's bit 4, which starts the run
-- (routine 3) with 90 ticks before its first attack (8 and 9).
local function change(e)
    local two = e:routine(2)
    if two == 0 then
        e:clip(0xB, 0, 0xF)
        e:set_routine(2, 1)
        e:set_neck_flags(e:neck_flags() | 2)
        e:set_damage_cnt(e:damage_cnt() | 0x80)
        e:set_life(e:hard_mode() and SECOND_LIFE_HARD or e:easy() and SECOND_LIFE_EASY or SECOND_LIFE)
        e:set_sce_free(0, e:sce_free(0) | 2)
        return
    elseif two == 1 then
        e:spd()
        e:step(e:joint(0x100))
        e:add_speed_xz()
        return
    end
    if two == 2 then
        e:set_timer(0, 0x96)
        e:set_routine(2, 3)
        e:set_timer(1, 0x1000)
        two = 3
    end
    if two == 3 then
        local left = i16(e:timer(0))
        local level = e:timer(1)
        local at = e:var(WAVE)
        local way = 1 - 2 * (left & 1)
        local w10 = i16(WAVE_BY[at] * 3 + level)
        -- The last jolt is part 10's, or part 15's on a tick its blood ran.
        local bled = false
        if left < 0x50 then
            w10 = i16(w10 + (e:rnd() & 0x3F) * way)
            if left & 1 == 0 then
                burst(e, 0xB, 0x830)
                burst(e, 0xF, 0x830)
                bled = true
            end
        end
        if left < 0x1E and left & 1 == 0 then
            burst(e, 0xB, 0x1000)
            burst(e, 0xF, 0x1000)
            bled = true
        end
        if left < 0x1E then
            local jolt = (e:rnd() & 0x3F) * way
            if bled then
                e:set_var(W_F, i16(e:var(W_F) + jolt))
            else
                w10 = i16(w10 + jolt)
            end
            at = (at + 1) & 0x3F
            e:set_var(W_1A, i16(WAVE_BY[at] * 3 + level))
            set_weight(e, 0x1A, e:var(W_1A))
            e:set_timer(1, level - 0x30)
        end
        e:set_var(W_10, w10)
        e:set_timer(0, left - 1)
        if left == 0 then
            e:set_routine(2, 4)
        end
        e:set_var(WAVE, (at + 1) & 0x3F)
        morph_10(e)
        return
    end
    if two == 4 then
        e:clip(0xC, 0, 0xF)
        e:set_routine(2, 5)
        -- `Atd[0]` and `Atd[1]`: `Ofs_y` -1500 and `At_h` 1500.
        local _, at_w, _, w = e:body_box()
        e:set_body_box(-1500, at_w, 0x5DC, w)
        e:set_timer(1, 0)
        two = 5
    end
    if two == 5 then
        local half_x = e:var(SHADOW_X) + 100
        local half_z = e:var(SHADOW_Z) - 10
        set_shadow(e, half_x > 0x8FC and 0x8FC or half_x, half_z < 0x514 and 0x514 or half_z)
        e:step(e:joint(0x100))
        local rest, rest_f = e:var(W_ALL) - 0x40, e:var(W_F) - 0x40
        set_weights(e, rest < 0 and 0 or rest, rest_f < 0 and 0 or rest_f)
        local frame = e:move_cnt()
        local rate = e:timer(1)
        local way = 1 - 2 * (e:timer(0) & 1)
        if frame ~= 0 and e:kind() & 1 == 0 then
            local w10 = i16(e:var(W_10) - rate)
            w10 = i16(w10 + e:rnd() * way)
            if w10 < 0 then
                w10 = 0
                e:set_kind(e:kind() | 1)
                e:set_var(WAVE_MODE, 4)
                e:set_var(WAVE_STEP, 0)
            end
            e:set_var(W_10, w10)
            local w1a = i16(e:var(W_1A) - rate)
            e:set_var(W_1A, w1a < 0 and 0 or w1a)
            set_weight(e, 0x1A, e:var(W_1A))
        end
        e:set_timer(1, rate + 2)
        local jolt = (e:rnd() & 0x3F) * way
        e:set_var(W_10, i16(e:var(W_10) + jolt))
        morph_10(e)
        e:set_var(W_1A, i16(e:var(W_1A) + jolt))
        set_weight(e, 0x1A, e:var(W_1A))
        e:set_timer(0, e:timer(0) + 1)
        if frame == 0x78 then
            e:set_var(WAVE_MODE, 3)
            e:set_var(WAVE_STEP, 0)
        end
        if frame == 0x8C then
            e:set_var(WAVE_MODE, 4)
            e:set_var(WAVE_STEP, 0)
            e:set_be_flg(e:be_flg() | 0x2000)
        end
        if frame & 1 ~= 0 and frame < 0x2D then
            burst(e, 0xB, 0x1000)
            burst(e, 0xF, 0xC18)
            burst(e, 0x10, 0x1000)
        end
        return
    end
    if two == 6 then
        e:clip(10, 0, 7)
        e:set_routine(2, 7)
        e:set_kind(1)
        e:set_be_flg(e:be_flg() & ~0x10000000)
        e:set_var(W_1A, 0)
        e:set_var(W_10, 0)
        two = 7
    end
    if two == 7 then
        e:spd()
        if e:joint(0x200) then
            e:set_sce_free(0, e:sce_free(0) | 8)
            e:set_routine(2, 8)
        end
    elseif two == 8 or two == 9 then
        if two == 8 then
            e:clip(5, 0, 0xF)
            e:set_routine(2, 9)
            e:set_timer(0, 0)
            e:set_timer(2, (e:rnd() & 0xF) + 1)
            e:set_var(WALL_CNT, 0)
            e:sound(0)
        end
        e:spd()
        if e:joint(0x100) then
            e:sound(0xB)
        end
        if e:sce_free(0) & 0x10 ~= 0 then
            e:set_flags(e:flags() & ~F_BOX_HELD)
            e:set_var(REST, 0x5A)
            e:set_var(CNT_23C, 0x5A)
            local ofs_y, at_w, at_h, w = e:body_box()
            e:set_body_box(ofs_y, at_w - 0x32, at_h, w - 0x32)
            e:routines(1, 3, 0, 0)
            e:set_neck_flags(e:neck_flags() & ~2)
            e:set_var(WAVE_MODE, 5)
            e:set_var(WAVE_STEP, 0)
            e:set_damage_cnt(e:damage_cnt() & 0x7F)
            e:set_var(CNT_232, 0)
            e:set_speed(0, 0, 0)
        end
    else
        return
    end
    e:add_speed_xz()
end

-- `funcs_49BEDB` and `funcs_49BEF2`.
local CHOICE <const> = { [1] = walk_choice, [8] = back_choice }
local ROUTINE <const> = { [0] = change, [1] = walk, [2] = swipe, [8] = back, [0xD] = drop }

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

-- `BYTE_0052aabb`: what a hit by each weapon adds to `STAGGER`.
local STAGGER_BY <const> = { [0] = 8, 1, 3, 3, 3, 10, 15, 5, 8, 10, 8, 8, 3, 2, 20, 2, 2, 20, 4, 0 }

-- The blood of weapons 9, 10, 11 and 0x11 (`FUN_004a0c90`, `FUN_004a09f0`,
-- `FUN_004a0b40`, `FUN_004a0e40`): an effect at each part's middle, as
-- `{ part, kind, row, size }`, with a `Rnd` in its size.
local ROUND_BLOOD <const> = {
    [9] = {
        { 10, 5, 4, 0x17D0 },
        { 0, 5, 4, 0x1BB8 },
        { 15, 5, 4, 0x1000 },
        { 5, 5, 4, 0x1000 },
        { 2, 4, 0xF, 0x1000 },
        { 0, 4, 0xF, 0x830 },
        { 15, 4, 0xF, 0x448 },
        { 4, 4, 0xF, 0x448 },
    },
    [10] = {
        { 10, 5, 4, 0x17D0 },
        { 0, 5, 4, 0x1FA0 },
        { 5, 5, 4, 0x1000 },
        { 1, 5, 4, 0x1000 },
        { 15, 5, 4, 0x1000 },
        { 12, 5, 4, 0x1000 },
    },
    [11] = {
        { 10, 4, 0xF, 0x17D0 },
        { 0, 4, 0xF, 0x1FA0 },
        { 5, 4, 0xF, 0x1000 },
        { 26, 4, 0xF, 0x1000 },
        { 16, 4, 0xF, 0x1000 },
        { 1, 4, 0xF, 0x1000 },
    },
    [0x11] = {
        { 10, 5, 4, 0x46B0 },
        { 0, 5, 4, 0x3AF8 },
        { 15, 5, 4, 0x2388 },
        { 5, 5, 4, 0x2770 },
        { 1, 5, 4, 0x2770 },
        { 11, 5, 4, 0x2770 },
        { 26, 5, 4, 0x3AF8 },
        { 23, 5, 4, 0x2770 },
        { 20, 5, 4, 0x2770 },
        { 2, 4, 0xF, 0x1FA0 },
        { 0, 4, 0xF, 0x1FA0 },
        { 15, 4, 0xF, 0x1FA0 },
        { 4, 4, 0xF, 0x1FA0 },
        { 26, 4, 0xF, 0x1FA0 },
    },
}
-- Weapon 0xe's (`FUN_004a1130`): nine of kind 6 at a point three `Rnd`s
-- place near each part (`{ part, size }`, the first one above part 26), then
-- three of kind 4 at the parts' middles.
local SPARK_BLOOD <const> = {
    { 26, 0x17D0 },
    { 26, 0x17D0 },
    { 0, 0x1BB8 },
    { 1, 0x1BB8 },
    { 12, 0x13E8 },
    { 13, 0x13E8 },
    { 10, 0x13E8 },
    { 4, 0x13E8 },
    { 16, 0x13E8 },
}
local SPARK_ENDS <const> = { 1, 12, 4 }

-- What a hit adds by its weapon (`FUN_004a0640`'s middle): the magnums
-- start the spurt, and weapons 9 to 11 and 0x11 (when `Damage_no` is below
-- 3) and 0xe bleed from their parts.
local function weapon_blood(e, weapon)
    if weapon == 5 or weapon == 6 then
        e:set_var(SPURT, 1)
    end
    local dir = e:angle()
    local round = e:damage_no() < 3 and ROUND_BLOOD[weapon]
    if round then
        for _, blood in ipairs(round) do
            e:effect(blood[2], blood[3], e:rnd() * 4 + blood[4], dir, blood[1], 0, 0, 0)
        end
    end
    if weapon == 0xE then
        for index, blood in ipairs(SPARK_BLOOD) do
            local x = 0x80 - e:rnd()
            local y = index == 1 and -e:rnd() - 0x1D8 or 0x80 - e:rnd()
            local z = 0x80 - e:rnd()
            e:effect(6, 0, e:rnd() * 8 + blood[2], dir, blood[1], x, y, z)
        end
        for _, part in ipairs(SPARK_ENDS) do
            e:effect(4, 0xF, e:rnd() * 4 + 0x1000, dir, part, 0, 0, 0)
        end
    end
end

-- A hit's own blood (`FUN_004a0640`'s start): four drops toward the
-- player, two at a point 200 out and two further by its speed, from part
-- 9's place (the first form) or part 10's (the second), higher or lower by
-- `Damage_no`'s third. Six `Rnd`s; none for weapons 0xc and 0x10. Sound 2,
-- or 13 for the second form, unless the knife's.
local function hit_blood(e, weapon, second)
    local dir = e:direction_to_player()
    local third = e:damage_no() % 3
    local speed = e:speed_x()
    local near_x, near_y = 200, -200
    local far_x, far_y = second and i16((speed + 0x4B) * 4) or i16(speed * 4 + 300), 0
    if third == 0 then
        far_x = second and i16((speed + 0x4B) * 2) or i16(speed * 2 + 0x96)
        near_x, near_y, far_y = 0x96, 800, 700
    end
    if third == 2 and not second then
        far_x = i16(speed * 2 + 200)
        near_x, near_y, far_y = 200, -700, -700
    end
    local bx, by, bz = e:drawn_part_point(second and 10 or 9, 0, 0, 0)
    bx, by, bz = bx or 0, by or 0, bz or 0
    local nx, ny, nz = e:rot_apply(0, dir, 0, near_x, near_y, 0)
    nx, ny, nz = i16(nx + bx), i16(ny + by), i16(nz + bz)
    local fx, fy, fz = e:rot_apply(0, dir, 0, far_x, far_y, 0)
    fx, fy, fz = i16(fx + bx), i16(fy + by), i16(fz + bz)
    if weapon == 0x10 or weapon == 0xC then
        return
    end
    e:call_effect(0, 1, e:rnd() * 8 + 0x17D0, dir, nx, ny, nz)
    ny = i16(ny + 0x40 - (e:rnd() & 0x3F))
    e:call_effect(0, 0, e:rnd() * 8 + 0x17D0, dir, nx, ny, nz)
    e:call_effect(0, 0, e:rnd() * 8 + 0x17D0, dir, fx, fy, fz)
    e:rnd()
    e:call_effect(0, 0, e:rnd() * 8 + 0x17D0, dir, fx, fy, fz)
    if weapon ~= 1 then
        e:sound(second and 0xD or 2)
    end
end

-- `FUN_004a1630`: the first form's flinch, clip 8 from its frame 5 at
-- 0x200, back to the walk.
local function flinch(e)
    local two = e:routine(2)
    if two == 0 then
        e:set_flags(e:flags() | F_FLINCH)
        e:clip(8, 5, 7)
        e:set_routine(2, 1)
    elseif two ~= 1 then
        return
    end
    if e:joint(0x200) then
        e:routines(1, 1, 0, 0)
        e:set_flags(e:flags() & ~F_FLINCH)
        e:set_damage_cnt(e:damage_cnt() & 0x7F)
    end
end

-- `Routine_0` 2 (`FUN_004a0640`): a hit, whose `Routine_1` is the weapon.
-- It bleeds, and the weapon's share goes on `STAGGER`, which runs down by
-- one every 16 ticks. The first form flinches at 12 (and plays the flinch
-- out through further hits); below that it goes on with the routine the
-- shot found it in. The second form always goes on, but one hit in four on
-- the floor, once `CNT_233` has run out, makes it hop away (routine 11), or
-- one in four of those pounce (routine 5).
local function hurt(e, seen)
    local second = e:kind() & 1 ~= 0
    if e:routine(2) ~= 0 then
        if not second then
            flinch(e)
        end
        return
    end
    local weapon = e:routine(1)
    hit_blood(e, weapon, second)
    weapon_blood(e, weapon)
    local flags = e:flags()
    if not second and flags & F_FLINCH ~= 0 then
        e:restore_routine()
        flinch(e)
        return
    end
    e:set_var(STAGGER, (e:var(STAGGER) + (STAGGER_BY[weapon] or 0)) & 0xFF)
    if flags & F_STAGGER == 0 then
        e:set_var(CNT_21C, 0xF)
        e:set_flags(flags | F_STAGGER)
    end
    if second then
        e:set_var(HURT, (e:var(HURT) + 0x14) & 0xFFFF)
        e:restore_routine()
        local _, y = e:pos()
        if e:var(CNT_233) == 0 and y == 0 and e:rnd() & 3 == 0 and e:flags() & F_NO_DODGE == 0 then
            e:routines(1, 0xB, 0, 0)
            e:set_var(LEAP, 1)
            if e:rnd() & 3 == 0 then
                e:set_var(LEAP, 4)
            end
            if e:rnd() & 3 == 0 then
                e:routines(1, 5, 0, 0)
            end
        end
        e:set_flags(e:flags() | F_HURT)
        move(e, seen)
        e:set_flags(e:flags() & ~F_HURT)
        return
    end
    if e:var(STAGGER) < 0xC then
        e:restore_routine()
        move(e, seen)
        return
    end
    e:set_flags(e:flags() & ~F_STAGGER)
    e:set_var(STAGGER, 0)
    e:set_var(CNT_21C, 0)
    flinch(e)
end

-- Part 10's second to fourth weights (1 to 3), which its waves move. A
-- wave that falls or ebbs before any has risen names none.
local function wave_weight(e, index)
    if index < 1 then
        return 0
    end
    return e:var(W_10_REST + index - 1)
end

local function set_wave_weight(e, index, weight)
    if index >= 1 then
        e:set_var(W_10_REST + index - 1, i16(weight))
    end
end

local function wave_mode(e, mode)
    e:set_var(WAVE_MODE, mode)
    e:set_var(WAVE_STEP, 0)
end

-- `0x4a33f0`, wave 0, at rest: the second and third weights die away while
-- the fourth rides `WAVE_BY` once, then the second and the third ride it in
-- turn.
local function wave_rest(e)
    local step = e:var(WAVE_STEP)
    local at = e:var(WAVE)
    if step == 0 then
        at = 0
        e:set_var(WAVE_STEP, 1)
        e:set_var(WAVE_A, 0x78)
        step = 1
    end
    if step >= 1 and step <= 3 and at == 0x3F then
        e:set_var(WAVE_STEP, step % 3 + 1)
    end
    if step == 1 then
        set_wave_weight(e, 1, wave_weight(e, 1) // 2)
        set_wave_weight(e, 2, wave_weight(e, 2) // 2)
        set_wave_weight(e, 3, WAVE_BY[at] << 4)
    elseif step == 2 then
        set_wave_weight(e, 1, WAVE_BY[at] << 4)
    elseif step == 3 then
        set_wave_weight(e, 2, WAVE_BY[at] << 4)
    end
    e:set_var(WAVE, (at + 1) & 0x3F)
end

-- `0x4a3510`, wave 1: the second weight swells to 0xc00 and gives way to
-- the third at 0x1000 (steps 1 and 2), which then trades with the fourth
-- back and forth ten times, each level a `Rnd` off the last (3 and 4), and
-- both run out (5) to wave 0.
local function wave_swell(e)
    local step = e:var(WAVE_STEP)
    local rate = e:var(WAVE_A)
    local level = e:var(WAVE_B)
    local w1, w2, w3 = wave_weight(e, 1), wave_weight(e, 2), wave_weight(e, 3)
    if step == 0 then
        step, rate = 1, 0
    end
    if step == 1 then
        w1 = i16(w1 + rate)
        w2 = i16(w2 + tdiv(rate, 4))
        rate = i16(rate + 4)
        w3 = w3 // 2
        if w2 > 0x400 then
            w2 = 0x400
        end
        if w1 > 0xC00 then
            w1 = 0xC00
            step = 2
        end
    elseif step == 2 then
        w1 = i16(w1 - rate)
        w2 = i16(w2 + rate)
        rate = i16(rate + 8)
        if w2 > 0x1000 then
            w2 = 0x1000
            step, rate = 3, 0
            e:set_var(WAVE_N, 10)
            local first, second, third = e:rnd(), e:rnd(), e:rnd()
            level = i16(second + 0x400 + first * 2 + third)
        end
    elseif step == 3 then
        w1 = w1 // 2
        w2 = i16(w2 - rate)
        w3 = i16(w3 + rate)
        rate = i16(rate + 0x20)
        if rate > 0x100 then
            rate = 0x100
        end
        if level < w3 then
            w3 = level
            w2 = i16(0x1000 - level)
            step, rate = 4, 0
            level = i16(level - 0x264 - e:rnd())
            local left = e:var(WAVE_N)
            e:set_var(WAVE_N, (left - 1) & 0xFF)
            if left == 0 then
                step = 5
            end
        end
    elseif step == 4 then
        w2 = i16(w2 + rate)
        w3 = i16(w3 - rate)
        rate = i16(rate + 8)
        if rate > 0x40 then
            rate = 0x40
        end
        if w3 < level then
            w2 = i16(0x1000 - level)
            w3 = level
            step, rate = 3, 0
            level = i16(level + e:rnd() + 0x2C8)
        end
    elseif step == 5 then
        w2 = w2 - 0x20
        w3 = w3 - 0x20
        if w3 < 0 then
            w3 = 0
        end
        if w2 < 0 then
            w2 = 0
        end
    end
    set_wave_weight(e, 1, w1)
    set_wave_weight(e, 2, w2)
    set_wave_weight(e, 3, w3)
    e:set_var(WAVE_STEP, step)
    e:set_var(WAVE_A, rate)
    e:set_var(WAVE_B, level)
    if step == 5 and w2 == 0 and w3 == 0 then
        wave_mode(e, 0)
    end
end

-- `WORD_0052ab10`: the levels waves 2 and 4 rise to, less 0x800.
local WAVE_LEVELS <const> = {
    [0] = 812,
    1900, 63, 900, 1500, 963, 100, 697, 1320, 1597, 32, 530, 1435, 349, 130, 59,
    456, 1912, 756, 692, 1287, 1592, 896, 1400, 30, 478, 597, 960, 687, 1364, 974, 43,
}

-- `0x4a3830` and `0x4a3ac0`, waves 2 and 4: two `Rnd`s choose which of the
-- third and fourth weights rises, and a third the level it rises to, by a
-- rate that grows by `by` a tick, the other following at a third of the
-- rate; at the level, wave 6.
local function wave_rise(e, by)
    local step = e:var(WAVE_STEP)
    if step == 0 then
        e:set_var(WAVE_STEP, 1)
        e:set_var(WAVE_A, 0)
        local shift = e:rnd() & 3
        local up = ((e:rnd() >> shift) & 1) + 5
        e:set_var(WAVE_UP, up)
        e:set_var(WAVE_DOWN, 11 - up)
        e:set_var(WAVE_B, WAVE_LEVELS[e:rnd() & 0x1F] + 0x800)
    elseif step ~= 1 then
        return
    end
    local up, down = e:var(WAVE_UP) - 3, e:var(WAVE_DOWN) - 3
    local rate = e:var(WAVE_A)
    local level = e:var(WAVE_B)
    set_wave_weight(e, up, wave_weight(e, up) + rate)
    rate = i16(rate + by)
    e:set_var(WAVE_A, rate)
    set_wave_weight(e, down, wave_weight(e, down) + tdiv(rate, 3))
    if 0x1000 - level < wave_weight(e, down) then
        set_wave_weight(e, down, 0x1000 - level)
    end
    set_wave_weight(e, 1, wave_weight(e, 1) // 2)
    if level < wave_weight(e, up) then
        set_wave_weight(e, up, level)
        wave_mode(e, 6)
    end
end

-- `0x4a3960`, wave 3: both weights fall, twice as fast each tick, the
-- risen one to -0x338, from where it comes back up to 0 and wave 0.
local function wave_fall(e)
    local step = e:var(WAVE_STEP)
    local up, down = e:var(WAVE_UP) - 3, e:var(WAVE_DOWN) - 3
    local rate = e:var(WAVE_A)
    if step == 0 then
        step, rate = 1, 8
        e:set_var(WAVE_STEP, 1)
    end
    if step == 1 then
        local risen = i16(wave_weight(e, up) - rate)
        local other = i16(wave_weight(e, down) - rate)
        if other < 0 then
            other = 0
        end
        rate = i16(rate * 2)
        set_wave_weight(e, 1, wave_weight(e, 1) // 2)
        if risen < -0x338 then
            risen = -0x338
        end
        set_wave_weight(e, up, risen)
        set_wave_weight(e, down, other)
        if risen == -0x338 and other == 0 then
            e:set_var(WAVE_STEP, 2)
            rate = 0
        end
    elseif step == 2 then
        local risen = i16(wave_weight(e, up) + rate)
        rate = i16(rate + 1)
        if risen > 0 then
            risen = 0
            e:set_var(WAVE_STEP, 3)
        end
        set_wave_weight(e, up, risen)
    elseif step == 3 then
        wave_mode(e, 0)
        return
    end
    e:set_var(WAVE_A, rate)
end

-- `0x4a3bf0`, wave 5: both weights run out, faster each tick, to wave 0.
local function wave_ebb(e)
    local step = e:var(WAVE_STEP)
    local rate = e:var(WAVE_A)
    if step == 0 then
        e:set_var(WAVE_STEP, 1)
        rate = 0
    elseif step ~= 1 then
        return
    end
    local up, down = e:var(WAVE_UP) - 3, e:var(WAVE_DOWN) - 3
    local risen = i16(wave_weight(e, up) - rate)
    local other = i16(wave_weight(e, down) - rate)
    if other < 0 then
        other = 0
    end
    if risen < 0 then
        risen = 0
    end
    set_wave_weight(e, up, risen)
    set_wave_weight(e, down, other)
    e:set_var(WAVE_A, i16(rate + 2))
    set_wave_weight(e, 1, wave_weight(e, 1) // 2)
    if risen == 0 and other == 0 then
        wave_mode(e, 0)
    end
end

-- `0x4a3cd0`, wave 6, its breath: the risen weight gives to the other and
-- takes back, the rate growing until the other passes a level and then
-- dying away, each level a `Rnd` past the last turn.
local function wave_breathe(e)
    local step = e:var(WAVE_STEP)
    local up, down = e:var(WAVE_UP) - 3, e:var(WAVE_DOWN) - 3
    local rate = e:var(WAVE_A)
    local at = e:var(WAVE)
    if step == 0 then
        at, step, rate = 0, 1, 0
        e:set_var(WAVE_STEP, 1)
        e:set_var(WAVE_N, 0x78)
        e:set_var(WAVE_B, (e:rnd() >> 1) + 0x80)
        e:set_var(WAVE_TURN, 0)
    end
    if step == 1 or step == 2 then
        local out = step == 1
        if out then
            set_wave_weight(e, 1, wave_weight(e, 1) // 2)
        end
        local way = out and 1 or -1
        set_wave_weight(e, up, wave_weight(e, up) - rate * way)
        set_wave_weight(e, down, wave_weight(e, down) + rate * way)
        local other = wave_weight(e, down)
        local turned = e:var(WAVE_TURN) ~= 0
        local passed
        if not turned then
            rate = rate + (out and 4 or 2)
            if rate > 0x100 then
                rate = 0x100
            end
        else
            rate = rate - (out and 8 or 4)
            if rate < 0 then
                e:set_var(WAVE_STEP, out and 2 or 1)
                e:set_var(WAVE_A, 0)
                local draw = e:rnd() >> 1
                e:set_var(WAVE_TURN, 0)
                e:set_var(WAVE_B, i16(out and other - draw - 0x138 or draw + other + 0x178))
                e:set_var(WAVE, (at + 1) & 0x3F)
                return
            end
        end
        if out then
            passed = other > e:var(WAVE_B)
        else
            passed = e:var(WAVE_B) > other
        end
        if passed and not turned then
            e:set_var(WAVE_TURN, 1)
        end
        e:set_var(WAVE_A, rate)
    end
    e:set_var(WAVE, (at + 1) & 0x3F)
end

-- `funcs_4A33CD`.
local WAVES <const> = {
    [0] = wave_rest,
    wave_swell,
    function(e)
        wave_rise(e, 1)
    end,
    wave_fall,
    function(e)
        wave_rise(e, 8)
    end,
    wave_ebb,
    wave_breathe,
}

-- `FUN_004a33b0`: the second form's part 10 heaves by the wave `WAVE_MODE`
-- names.
local function wave(e)
    if e:kind() & 1 == 0 then
        return
    end
    local run = WAVES[e:var(WAVE_MODE)]
    if run then
        run(e)
    end
    morph_10(e)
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
    -- The second form's shadow follows its height.
    if e:routine(0) ~= 0 and e:kind() & 1 ~= 0 then
        local _, y = e:pos()
        set_shadow(e, tdiv(y * 0x17, 100) + 0x8FC, tdiv(y * 0xD, 100) + 0x514)
    end
    local seen = look_round(e)
    local zero = e:routine(0)
    if zero == 0 then
        init(e)
    elseif zero == 1 then
        move(e, seen)
    elseif zero == 2 then
        hurt(e, seen)
    end
    spurt.run(e, SPURT, SPURT_N, SPURT_DIR)
    wave(e)
    eyes(e)
    e:seq_sound()
end
