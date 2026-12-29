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
-- (`FUN_004a0640`) and 3 the death (`FUN_004a1a20`), which raises
-- `Sce_free0`'s bit 2 for the room's ending. Below 700 life the walk goes to routine 0
-- (`FUN_0049bf30`), the change into the second form (`Type`'s bit 0), which
-- the room's script frames (`Sce_free0`'s bits 1, 3 and 4).
--
-- Everything that lasts past a tick lives on the entity: `e:flags` is the
-- word at `+0x21a`, which `Em_34` reads too, and `e:var` and `e:set_var`
-- are the fields of the original's work that the engine doesn't read, with
-- the globals routine 1 keeps at `0x689702`.

local eyes = require("/lib/eyes")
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
-- `+0x238`: 20 more for each hit on the second form, and one for each tick
-- its run is off the player's line; what makes it try something else.
local HURT <const> = 18
local WALL_DIR <const> = 19 -- `+0x218`: the facing along the wall it clings to.
local WALL_SIDE <const> = 22 -- `+0x21f`: the side of the wall's record it struck.
local FALL <const> = 34 -- `+0x224`: what a leap's fall has run up to.
local LEDGE <const> = 37 -- `+0x236`: the leaps it still makes from ledge to ledge.
local NEAR_CNT <const> = 38 -- `+0x237`: the ticks its run has kept near the player.
-- `+0x23a` (the low byte) and `+0x23b` (the high): the lunges before it may
-- bite again, and the pounces since its last leap to a ledge.
local COUNTS <const> = 39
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
-- `Parts0_pos_y` as the death moves it (`e:set_parts0_y`).
local ROOT_Y <const> = 40
-- Part 0x1a's `+0x98`: how far the neck has turned.
local NECK_TURN <const> = 41
local LAST <const> = 41
-- `Em34_Me` (`0x52a978`): its three eyes' fields (`lib/eyes.lua`), the part
-- each is on, its polygons there from 0 (triangles and quads), how far it
-- looks from the middle, and the span and the most of where it looks next.
-- The second one's quads (`0x689708`) are never set. Part 10 alone has the
-- second packet.
local EYES <const> = {
    {
        first = LAST + 1,
        part = 16,
        triangles = { 46, 54, 58 },
        quads = { 26, 29, 31, 32, 33, 34, 35, 44, 45, 46, 47, 48, 49, 52 },
        edges = { 18, -17, 15, -12 },
        span = 30,
        most = 15,
        last = { 5, 0 },
    },
    {
        first = LAST + 1 + eyes.FIELDS,
        part = 5,
        triangles = { 0, 24, 28, 33, 40, 41, 42, 43 },
        quads = {},
        edges = { 5, -5, 5, -5 },
        span = 20,
        most = 10,
        last = { 0, 5 },
    },
    {
        first = LAST + 1 + 2 * eyes.FIELDS,
        part = 10,
        second = true,
        triangles = { 47, 48, 49, 50, 51, 52, 53, 54, 57, 186, 189, 190 },
        quads = { 23, 24, 25, 26, 68 },
        edges = { 18, -17, 15, -12 },
        span = 30,
        most = 15,
        last = { 7, -8 },
    },
}
-- Field 20 is `Ground`, which the engine writes (`e:ground`).
local GROUND <const> = 20

-- `+0x21a`'s bits.
local F_STAGGER <const> = 0x1 -- `STAGGER` runs down.
local F_HIT <const> = 0x2 -- The attack under way has struck the player.
local F_NO_DODGE <const> = 0x4 -- A hit doesn't make the second form leap away.
local F_WALL <const> = 0x8 -- This pounce has clung to a wall.
local F_FALLING <const> = 0x10 -- A leap is past its top, on clip 14.
local F_HIGH <const> = 0x20 -- It is on a ledge.
local F_WIDE <const> = 0x40 -- The engine's next `Sca_ck_em` takes `0x600`.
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
    local quotient = value // by
    if quotient < 0 and quotient * by ~= value then
        quotient = quotient + 1
    end
    return quotient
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

-- Part 10's five weights.
local function weights_10(e)
    return i16(e:var(W_10)),
        i16(e:var(W_10_REST)),
        i16(e:var(W_10_REST + 1)),
        i16(e:var(W_10_REST + 2)),
        i16(e:var(W_10_REST + 3))
end

-- `Sa_parts_allmv` on part 10.
local function morph_10(e)
    e:morph(10, weights_10(e))
end

-- The death's: every part's place moves by part 10's weights too
-- (`FUN_004e0070`).
local function morph_body(e)
    morph_10(e)
    e:morph_all(10, weights_10(e))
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

-- `FUN_0049b920`. The engine draws part 0x1a's `Jh_set` skin in the second
-- form; its shadow (`Kage_work9_set`, 1500 by 1800 on part 0) is hidden until
-- the drop, for `Type` 0.
local function init(e)
    e:routines(1, 0, 0, 0)
    e:set_damage_flg(0)
    e:set_sce_flg(0)
    e:set_damage_cnt(0)
    -- It sets neither `+0x236` nor `+0x23b`, nor the spurt's `+0x220` to
    -- `+0x223`: they start as the memory under its work held them, which the
    -- engine gives.
    local held_pounces = e:var(COUNTS) & 0xFF00
    for index = 0, LAST do
        if index ~= GROUND and index ~= LEDGE and (index < SPURT or index > SPURT_DIR) then
            e:set_var(index, 0)
        end
    end
    e:set_var(COUNTS, held_pounces)
    for _, eye in ipairs(EYES) do
        eyes.reset(e, eye.first, eye.second)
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
        e:set_shadow_off()
        e:set_kind(0x4000)
        return
    end
    -- The second form from the start (`Type` 2 and 3, Extreme Battle's): no
    -- part swollen, low and wide as the change leaves it, and straight into
    -- the charge (routine 4), with 90 ticks before it may lunge or bite
    -- (routines 14 and 15). Hard mode gives it no more life.
    e:set_kind(3)
    set_weights(e, 0, 0)
    set_weight(e, 0x1A, 0)
    e:morph_all(0, 0)
    morph_10(e)
    e:set_life(e:easy() and SECOND_LIFE_EASY or SECOND_LIFE)
    e:set_sce_free(0, e:sce_free(0) | 2)
    e:set_body_box(-1500, 0x44C - 0x32, 0x5DC, 0x44C - 0x32)
    set_shadow(e, 0x8FC, 0x514)
    e:set_be_flg((e:be_flg() | 0x2000) & ~0x10000000)
    e:set_var(REST, 0x5A)
    e:set_var(CNT_23C, 0x5A)
    e:set_speed(0, 0, 0)
    e:set_routine(1, 4)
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
    if e:flags() & F_HIGH ~= 0 then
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

local function bites(e)
    return e:var(COUNTS) & 0xFF
end

local function set_bites(e, count)
    e:set_var(COUNTS, (e:var(COUNTS) & 0xFF00) | (count & 0xFF))
end

local function pounces(e)
    return (e:var(COUNTS) >> 8) & 0xFF
end

local function set_pounces(e, count)
    e:set_var(COUNTS, (e:var(COUNTS) & 0xFF) | ((count & 0xFF) << 8))
end

-- A signed byte, as the original reads `Timer2` and `Timer3`.
local function i8(value)
    value = value & 0xFF
    return value >= 0x80 and value - 0x100 or value
end

-- `FUN_004a4020`: the speed that takes it `along` a tick on the facing `dir`,
-- with `up` for `Spd_y`.
local function set_speed_on(e, dir, along, up)
    local x, _, z = e:rot_apply(0, dir, 0, i16(along), 0, 0)
    e:set_speed(i16(x), i16(up), i16(z))
end

-- A tick of a leap's arc: `Pos_y` by `Spd_y`, which gains `gain` less what
-- `FALL` has run up to.
local function arc(e, gain)
    local sx, sy, sz = e:speed()
    local _, y = e:pos()
    e:set_pos_y(y + sy)
    local fall = i16(e:var(FALL))
    e:set_speed(sx, i16(sy - fall + gain), sz)
    e:set_var(FALL, i16(fall + 2))
end

-- `Add_speedXZ`'s plain form in the air: `Pos` by `Spd_x` and `Spd_z`.
local function drift(e)
    local sx, _, sz = e:speed()
    e:add_pos(sx, 0, sz)
end

-- Which way the player faces from the line it struck them along: 1 when
-- they face within a quarter turn of it.
local function player_side(e)
    return ((e:player_angle() - e:direction_to_player() + 0x400) & 0xFFF) < 0x800 and 1 or 0
end

-- The blood of a blow for the six ticks after it: two drops from part 10
-- and one at the player's part 0. Seven `Rnd`s a tick.
local function blow_blood(e, size)
    local dir = e:angle()
    local y = i16(e:rnd() * -2 + 0x100)
    local z = i16(e:rnd() * -2 + 0x100)
    e:effect(0, 0, e:rnd() * 4 + size, dir, 10, 0x76C, y, z)
    e:effect(0, 1, e:rnd() * 4 + size, dir, 10, 2000, y, z)
    local x = i16(e:rnd() * -2 + 0x100)
    z = i16(e:rnd() * -2 + 0x100)
    e:player_part_effect(0, 0, e:rnd() * 4 + size, 0, 0, x, -200, z)
end

-- Whether the player is within `reach` of the point `ahead` along part 10
-- as the last draw left it (`L_pos_ckXZM`), and not already struck.
local function body_reaches(e, ahead, reach)
    local x, _, z = e:drawn_part_point(10, ahead, 0, 0)
    if not x then
        return false
    end
    local px, _, pz = e:player_pos()
    return e:hypot(z - pz, x - px) < reach and e:pl_damage_cnt() == 0
end

-- A blow that knocks the player down or kills them: `Pl_damage`'s
-- `Routine_1` 2 or 3 by `side`, or `Pl_die` with G4 out of the shots' way.
local function knock_down(e, life, hard, side)
    if e:pl_life_down(e:hard_mode() and hard or life, false) == 2 then
        e:pl_set_routine(3, 0, 0, 0)
        e:set_damage_cnt(e:damage_cnt() | 0x80)
    else
        e:pl_set_routine(2, 2 + side, 0, 0)
    end
    e:pl_set_damage_cnt(e:pl_damage_cnt() | 0x80)
    e:pl_hold()
end

-- `FUN_0049d220`, before routine 3's clip: what the second form does next.
local function run_choice(e, seen)
    local far = e:distance()
    local px, _, pz = e:player_pos()
    local off_5f4 = e:goto_ck(px, pz, 0x5F4)
    local off_2c8 = e:goto_ck(px, pz, 0x2C8)
    local off_338 = e:goto_ck(px, pz, 0x338)
    local off_100 = e:goto_ck(px, pz, 0x100)
    local near = #seen.near
    local function leap_on()
        e:routines(1, 0x11, 0, 0)
        e:set_var(HURT, 0)
        count_down(e, LEDGE)
    end
    if e:flags() & F_HIGH ~= 0 then
        e:set_var(HURT, (e:var(HURT) + 1) & 0xFFFF)
        if near > 2 then
            leap_on()
        end
        if e:var(LEDGE) == 0 and off_2c8 == 0 then
            e:routines(1, 5, 0, 0)
            e:set_var(HURT, 0)
            if far > 8000 or e:rnd() & 3 == 0 then
                e:routines(1, 0xB, 0, 0)
                e:set_var(LEAP, 5)
            end
        end
        if e:var(HURT) > 0x96 then
            e:routines(1, 5, 0, 0)
            if far > 8000 then
                e:routines(1, 0xB, 0, 0)
                e:set_var(LEAP, 5)
            end
            if near ~= 0 then
                leap_on()
            end
        end
        return
    end
    local first = e:kind() & 0xFFF ~= 3
    if e:pl_damage_cnt() == 0 then
        if off_338 == 0 and far < 0xCE4 and e:var(REST) == 0 then
            e:routines(1, 0xE, 0, 0)
            if bites(e) ~= 0 then
                set_bites(e, bites(e) - 1)
            end
        end
        if
            e:var(CNT_23C) == 0
            and off_100 == 0
            and far < 0xED8
            and (bites(e) == 0 or e:player_life() < 0x1E)
        then
            e:routines(1, 0xF, 0, 0)
            set_bites(e, (e:rnd() & 3) + 3)
            if not first then
                set_bites(e, (e:rnd() & 1) + 2)
            end
            return
        end
    end
    if off_338 ~= 0 then
        e:set_var(HURT, (e:var(HURT) + 1) & 0xFFFF)
    end
    local function to_ledge(mask)
        e:routines(1, 0x10, 0, 0)
        e:set_var(LEDGE, (e:rnd() & mask) + 1)
    end
    if first and near > 2 and off_338 ~= 0 and e:var(CNT_232) == 0 then
        to_ledge(1)
    end
    if first and near ~= 0 and off_5f4 ~= 0 and e:var(CNT_232) < 0x2D and e:var(HURT) > 100 then
        to_ledge(1)
    end
    if off_2c8 == 0 and far > 3000 and e:var(CNT_232) == 0 and e:in_sight() then
        e:routines(1, 5, 0, 0)
        set_pounces(e, pounces(e) + 1)
        if e:pl_routine(1) == 5 then
            e:routines(1, 0xC, 0, 0)
        end
    end
    if first and pounces(e) > 4 and near ~= 0 then
        to_ledge(3)
    end
    if e:var(HURT) > 200 then
        e:routines(1, e:in_sight() and 5 or 4, 0, 0)
        if first and e:rnd() & 3 ~= 0 and near ~= 0 then
            to_ledge(1)
        end
    end
    if far > 8000 and e:var(CNT_232) == 0 and not e:in_sight() then
        e:routines(1, 4, 0, 0)
    end
    if off_338 ~= 0 or far > 0x9C3 then
        return
    end
    if e:player_life() < 0 then
        e:routines(1, 0xA, 0, 0)
    end
end

-- Routine 3 (`FUN_0049d5f0`): the second form's run on clip 5 toward
-- `Dest`, turning the faster the faster it goes. After 150 ticks within
-- 0xdac of the player with more than one bite still to come it hops back
-- (routine 11, `LEAP` 4).
local function run(e)
    local two = e:routine(2)
    e:set_flags(e:flags() | F_WIDE)
    if two == 0 then
        e:clip(5, 0, 0xF)
        e:set_routine(2, 1)
        e:set_timer(0, 0)
        e:set_timer(2, (e:rnd() & 0xF) + 1)
        e:set_var(WALL_CNT, 0)
        e:sound(0)
    elseif two ~= 1 then
        return
    end
    e:spd()
    if e:speed_x() > 0x14 then
        e:goto_dest(4)
    end
    if e:speed_x() > 0x1E then
        e:goto_dest(8)
    end
    local high = e:flags() & F_HIGH ~= 0
    if high then
        e:goto_dest(8)
        if e:timer(2) & 0xFF ~= 0 then
            e:goto_dest(i8(e:timer(2)))
        end
    end
    if e:distance() < 0xDAC and not high then
        local kept = (e:var(NEAR_CNT) + 1) & 0xFF
        e:set_var(NEAR_CNT, kept)
        if kept > 0x96 and bites(e) > 1 then
            e:routines(1, 0xB, 0, 0)
            e:set_var(LEAP, 4)
            e:set_var(NEAR_CNT, 0)
        end
    end
    if e:joint(0x100) then
        e:sound(0xB)
    end
    e:add_speed_xz()
end

-- `abStack_18` of `FUN_0049d770`: what `Timer3` takes by two `Rnd`s.
local CHARGE_BY <const> = { [0] = 0x32, 0xCE, 0x28, 0xD8, 0, 0, 0x50, 0xB0 }

local function charge_draw(e)
    local shift = e:rnd() & 3
    e:set_timer(3, CHARGE_BY[(e:rnd() >> shift) & 7])
end

-- Routine 4 (`FUN_0049d770`): the charge on clip 0, gaining 10 a tick,
-- at a third of its pace while it is more than 0x200 off its way and
-- two thirds less again past 0x400. At full pace part 10 knocks the player
-- down for 20 life (30 in hard mode); within 0x1194 of them `Timer2` takes
-- 0x81 and the clip's next end starts the run again, or the hop back.
local function charge(e)
    local two = e:routine(2)
    e:set_flags(e:flags() | F_WIDE)
    if two == 0 or two == 1 then
        if two == 0 then
            e:clip(0, 0, 7)
            e:set_routine(2, 1)
            e:set_timer(2, 0)
            e:set_timer(0, 0)
            e:set_timer(1, 0)
            e:goto_dest(0x40)
            charge_draw(e)
            e:set_flags(e:flags() & ~F_HIT)
            e:set_var(WALL_CNT, 0)
            if e:rnd() & 1 ~= 0 then
                e:sound(10)
            end
        end
        if e:flags() & F_HIT == 0 then
            local wall = e:var(WALL_CNT)
            if wall == 0 then
                e:goto_dest(0x40)
            else
                e:set_var(WALL_CNT, wall - 1)
                e:goto_point(i16(e:var(WALL_X)), i16(e:var(WALL_Z)), -0x20)
            end
        end
        e:spd()
        local dx, dz = e:dest()
        local slow = e:timer(2) & 0x40 ~= 0
        if e:goto_ck(dx, dz, 0x200) ~= 0 or slow then
            local sx, sy, sz = e:speed()
            local third_x = i16(tdiv(sx * 16, 3) // 16)
            local third_z = i16(tdiv(sz * 16, 3) // 16)
            sx, sz = i16(sx - third_x), i16(sz - third_z)
            if e:goto_ck(dx, dz, 0x400) ~= 0 or slow then
                sx, sz = i16(sx - third_x), i16(sz - third_z)
            end
            e:set_speed(sx, sy, sz)
        end
        if e:flags() & F_HURT ~= 0 then
            e:set_timer(2, 0xC0)
            e:sound(0xB)
        end
        if e:joint(0x100) then
            charge_draw(e)
            local left = e:timer(2) & 0xFF
            if left >= 0x80 then
                if left & 0xF == 0 then
                    e:routines(1, 3, 0, 0)
                    if e:rnd() & 1 ~= 0 then
                        e:routines(1, 0xB, 0, 0)
                        e:set_var(LEAP, 4)
                    end
                    e:set_var(CNT_232, 0x5A)
                    if left & 0x40 ~= 0 then
                        e:set_var(REST, e:player_life() < 0x1E and 0 or 0x1E)
                    end
                end
                e:set_timer(2, (left - 1) & 0xFF)
            end
        end
        e:set_speed_x(e:speed_x() + 10)
        held_by_wall(e, 4)
        if e:speed_x() > 200 and e:timer(2) & 0x40 == 0 and body_reaches(e, 0x578, 0x5DC) then
            local side = player_side(e)
            e:pl_life_down(e:hard_mode() and 0x1E or 0x14, true)
            e:pl_set_routine(2, 2 + side, 0, 0)
            e:pl_set_damage_cnt(e:pl_damage_cnt() | 0x80)
            e:pl_hold()
            e:set_flags(e:flags() | F_HIT)
            e:set_timer(1, 6)
            e:goto_player(-0x80)
            e:sound(7)
        end
        if e:distance() < 0x1194 and e:timer(2) & 0x80 == 0 then
            e:set_timer(2, 0x81)
        end
        e:add_speed_xz()
    end
    local left = e:timer(1)
    if left ~= 0 then
        e:goto_player(-0x10)
        e:set_timer(1, left - 1)
        blow_blood(e, 0xC18)
    end
end

-- `WORD_0052a898`: the places round the player it tries when the one it
-- would land on from a ledge is in a wall.
local ROUND_PLAYER <const> = {
    { 0, 0 },
    { 700, 700 },
    { 700, -700 },
    { -700, 700 },
    { -700, 700 },
    { 1400, 1400 },
    { 1400, -1400 },
    { -1400, 1400 },
    { -1400, -1400 },
}

-- `FUN_004a42b0`: where a leap at the player comes down, `reach` short of
-- them on its side, and how far that is. From a ledge (`clear`) a place in
-- a wall (`Sca_ck_info`, 0x578, `0x500`) gives way to the first free one of
-- `ROUND_PLAYER`, or to its last.
local function leap_target(e, reach, clear)
    local x, _, z = e:pos()
    local px, _, pz = e:player_pos()
    local dir = e:direction(i16(px), i16(pz), i16(x), i16(z))
    local ox, _, oz = e:rot_apply(0, dir, 0, reach, 0, 0)
    local tx, tz = px + ox, pz + oz
    if clear and e:sca_ck_info(tx, tz, 0, 0x500, 0x578) ~= 0 then
        for _, place in ipairs(ROUND_PLAYER) do
            tx, tz = px + place[1], pz + place[2]
            if e:sca_ck_info(tx, tz, 0, 0x500, 0x578) == 0 then
                break
            end
        end
    end
    return i16(tx), i16(tz), e:hypot(tz - z, tx - x)
end

-- `FUN_004a3260`: the facing along a wall whose record it struck on an
-- even or an odd side, the way that is within a quarter turn of its own.
local function wall_dir(e, odd)
    local dir = (~odd & 1) * 0x400
    if ((dir - e:angle() + 0x400) & 0xFFF) > 0x7FF then
        dir = dir + 0x800
    end
    return dir
end

-- What a leap finds under it (`Sca_ck_hit` at its box, 0x578, `0x400`):
-- with nothing there, or once it is lower than -3600, it is on the floor's
-- level again (and off the ledge, for the hop).
local function over_floor(e, off_ledge)
    local _, y = e:pos()
    local bx, bz, by = e:box_pos()
    local ground, ceiling, struck = e:sca_ck_hit(bx, by, bz, 0x578, 0x400)
    if struck then
        ground = ceiling
    end
    if i16(ground) == 0 or y > -0xE10 then
        if off_ledge then
            e:set_flags(e:flags() & ~F_HIGH)
        end
        e:set_floor(0)
    end
end

-- Routine 5 (`FUN_0049dd30`): the pounce.
local function pounce(e)
    local two = e:routine(2)
    e:set_timer(0, (e:timer(0) + 1) & 0xFFFF)
    if two == 0 then
        e:set_flags(e:flags() & ~F_HIT)
        e:clip(6, 0, 7)
        e:set_routine(2, 1)
        e:set_var(FALL, 0)
        e:set_timer(3, 0)
        e:set_timer(2, 0)
        e:set_var(HURT, 0)
        if e:rnd() & 1 ~= 0 then
            e:set_flags(e:flags() | F_NO_DODGE)
        end
        two = 1
    end
    if two == 1 then
        e:spd()
        e:goto_player(0x10)
        e:joint(0x200)
        if e:move_cnt() == 0x13 then
            e:set_routine(2, 2)
            local high = e:flags() & F_HIGH ~= 0
            local tx, tz, far = leap_target(e, 0x5DC, high)
            local along = i16(far >> 4)
            if along < 400 and e:rnd() & 1 ~= 0 then
                along = 400
            elseif along > 600 then
                along = 600
            end
            local x, _, z = e:pos()
            if (x > -0x1838 or x < -0x51A4 or z > -0x1E14 or z < -0x5FB4) and e:rnd() & 3 == 0 then
                along = along + 300
                e:goto_point(tx, tz, -0x40)
            end
            if high then
                along = i16(far // 0x15)
            end
            set_speed_on(e, e:direction(i16(x), i16(z), tx, tz), along, -900)
            e:set_flags(e:flags() | F_LEAP | F_NO_DODGE)
            e:goto_point(tx, tz, 0x20)
            e:set_timer(0, 0)
            e:sound(2)
        end
        local _, y = e:pos()
        if e:move_cnt() > 0xF and y > -0x5DC and body_reaches(e, 0x578, 0x5DC) then
            local side = player_side(e)
            e:pl_life_down(e:hard_mode() and 0x19 or 0xF, true)
            e:pl_set_routine(2, side, 0, 0)
            e:pl_set_damage_cnt(e:pl_damage_cnt() | 0x80)
            e:pl_hold()
            e:set_timer(2, 6)
            e:sound(7)
        end
    elseif two == 2 then
        e:step(e:joint(0x200))
        arc(e, 0x78)
    elseif two == 3 or two == 4 then
        if two == 3 then
            e:clip(0xD, 0, 0xF)
            e:set_routine(2, 4)
        end
        e:goto_player(0x20)
        if e:flags() & F_FALLING ~= 0 then
            e:goto_player(0x80)
        end
        e:joint(0x100)
        arc(e, 0x78)
        local _, sy = e:speed()
        if sy > 0 and e:flags() & F_FALLING == 0 then
            e:clip(0xE, 0, 0xF)
            e:set_flags(e:flags() | F_FALLING)
        end
        e:sca_ck_em(0x400)
        local x, y, z = e:pos()
        local ground = e:ground()
        if ground < y then
            e:set_pos_y(ground)
            local sx, _, sz = e:speed()
            e:set_speed(sx, 0, sz)
            e:routines(1, 6, 0, 0)
            y = ground
        end
        local bx, bz = e:box_pos()
        local _, records = e:sca_ck_info(bx, bz, e:floor(), 0x1100, 0x6A4)
        local px, _, pz = e:player_pos()
        if records[1] and e:flags() & F_WALL == 0 and y < -0xC80 and e:goto_ck(px, pz, 0x40) ~= 0 then
            e:set_flags(e:flags() | F_WALL)
            e:routines(1, 7, 0, 0)
            local side = e:sca_side(records[1], x, z)
            e:set_var(WALL_SIDE, side)
            e:set_var(WALL_DIR, wall_dir(e, side & 1))
        end
        if e:flags() & F_FALLING ~= 0 and y > -2000 and body_reaches(e, 1000, 2000) then
            knock_down(e, 0x1E, 0x2D, player_side(e))
            e:set_flags(e:flags() | F_HIT)
            e:set_timer(2, 6)
            e:sound(7)
        end
        over_floor(e, false)
    end
    local left = e:timer(2) & 0xFF
    if left ~= 0 then
        e:set_timer(2, left - 1)
        blow_blood(e, 0x1000)
    end
    drift(e)
end

-- Routine 6 (`FUN_0049e4f0`): the landing on clip 15 from its frame 2 at
-- 0x400. On a ledge (`Ground` -3600) it takes `+0x21a`'s 0x20 and a box
-- 500 wide. Then the run, with 90 ticks before it leaps or pounces again,
-- or after a blow that struck, one time in four, routine 10.
local function land(e)
    local two = e:routine(2)
    if two == 0 then
        local flags = e:flags()
        flags = (flags & 0xFF00) | (flags & 0x43)
        e:clip(0xF, 2, 3)
        e:set_routine(2, 1)
        if e:ground() == -3600 then
            flags = flags | F_HIGH
            local ofs_y, _, at_h = e:body_box()
            e:set_body_box(ofs_y, 500, at_h, 500)
            e:set_flags(flags)
            e:sound(4)
        else
            e:set_flags(flags)
            e:sound(3)
        end
    elseif two == 2 then
        local struck = e:flags() & F_HIT ~= 0
        e:routines(1, 3, 0, 0)
        e:set_var(CNT_232, 0x5A)
        if struck and e:rnd() & 3 == 0 then
            e:routines(1, 10, 0, 0)
        end
        return
    elseif two ~= 1 then
        return
    end
    if e:joint(0x400) then
        e:set_routine(2, 2)
    end
end

-- `WORD_0052aab4`: by the side of the record it struck, the facing along
-- the wall that turns it the other way (clip 0x10 for clip 7).
local WALL_TURNS <const> = { [0] = 0xC00, 0, 0x400, 0x800 }

-- Routine 7 (`FUN_0049e5d0`): a pounce that met a wall high up clings to
-- it, slides along it and down, and springs off at the player.
local function wall(e)
    local two = e:routine(2)
    if two == 2 then
        e:goto_player(0x20)
        e:joint(0x400)
        arc(e, 0x78)
        e:sca_ck_em(0x400)
        local _, y = e:pos()
        local ground = e:ground()
        if ground < y then
            e:set_pos_y(ground)
            local sx, _, sz = e:speed()
            e:set_speed(sx, 0, sz)
            e:routines(1, 6, 0, 0)
            y = ground
        end
        if y >= -0x5DB and body_reaches(e, 1000, 2000) then
            knock_down(e, 0x1E, 0x2D, player_side(e))
            e:set_timer(2, 6)
            e:sound(6)
            e:set_flags(e:flags() | F_HIT)
        end
    elseif two == 0 or two == 1 then
        if two == 0 then
            e:clip(7, 0, 0xF)
            e:set_timer(3, 0)
            e:set_routine(2, 1)
            if e:var(WALL_DIR) & 0xFFFF == WALL_TURNS[e:var(WALL_SIDE)] then
                e:clip(0x10, 0, 0xF)
                e:set_timer(3, 1)
            end
            local _, sy = e:speed()
            e:set_speed(400, sy, 0)
            e:set_floor(0)
            e:set_timer(2, 0)
        end
        local frame = e:move_cnt()
        if frame < 0xF then
            e:goto_angle(i16(e:var(WALL_DIR)), 0x80)
            e:add_speed_xz()
            local slower = i16(e:speed_x() - 0x28)
            e:set_speed_x(slower < 0 and 0 or slower)
        end
        if frame > 0xD and frame < 0x16 then
            local _, y = e:pos()
            e:set_pos_y(y + (e:rnd() & 0x7F) + 0x14)
        end
        if frame > 0x15 then
            local px, _, pz = e:player_pos()
            local turn = e:goto_ck(px, pz, 0x80)
            if e:timer(3) & 0xFF == 0 then
                if turn < 0 then
                    e:set_angle(e:angle() + turn)
                end
            elseif turn > 0 then
                e:set_angle(e:angle() + turn)
            end
            e:set_speed_x(e:speed_x() + 100)
        end
        if e:joint(0x100) then
            e:set_flags(e:flags() & ~F_FALLING)
            e:set_routine(2, 2)
            local sx, _, sz = e:speed()
            e:set_speed(sx, 100, sz)
            e:clip(0xE, 0, 3)
        end
    end
    local left = e:timer(2) & 0xFF
    if left ~= 0 then
        e:set_timer(2, left - 1)
        blow_blood(e, 0x1000)
    end
end

-- Routines 9 and 10 (`FUN_0049ebf0`, `FUN_0049ec50`): clips 10 and 0x12,
-- then the run; routine 10 again over a dead player.
local function stand(e)
    local two = e:routine(2)
    local over = e:routine(1) == 10
    if two == 0 then
        e:clip(over and 0x12 or 10, 0, 0xF)
        e:set_routine(2, 1)
    elseif two ~= 1 then
        return
    end
    e:spd()
    if e:joint(0x100) then
        e:routines(1, 3, 0, 0)
        if over and e:player_life() < 0 then
            e:routines(1, 10, 0, 0)
        end
    end
    e:add_speed_xz()
end

-- Routine 11 (`FUN_0049ecd0`): the hop on clip 0x13, by `LEAP`: 1 to one
-- side of the player's line, 2 square to it, 3 away to one side, 4 straight
-- away, and 5 to one of the three points round the platform past the
-- player's nearest (`Timer3`), which it then charges from.
local function hop(e, seen)
    local two = e:routine(2)
    if two == 0 then
        e:set_flags(e:flags() | F_NO_DODGE)
        e:clip(0x13, 0, 0xF)
        e:set_routine(2, 1)
        e:set_var(FALL, 0)
        e:set_timer(3, 0)
        two = 1
    end
    if two == 1 then
        e:joint(0x100)
        if e:move_cnt() ~= 0x12 then
            return
        end
        e:sound(2)
        e:set_routine(2, 2)
        local x, _, z = e:pos()
        local dir = e:direction_to_player()
        local along, up = 0x226, -400
        local leap = e:var(LEAP)
        local function side()
            local shift = e:rnd() & 3
            return (e:rnd() >> shift) & 1
        end
        if leap == 1 then
            dir = dir + side() * -0x400 + 0x200
        elseif leap == 2 then
            dir = dir + side() * -0x800 + 0x400
        elseif leap == 3 then
            dir = dir + side() * -0x400 + 0xA00
        elseif leap == 4 then
            dir = dir + 0x800
        elseif leap == 5 then
            local round = seen.round
            local to = (e:rnd() % 3 + round + 3) & 7
            if round > 7 then
                to = to + 8
            end
            e:set_timer(3, to)
            local point = ROUND_POINTS[to]
            along = e:hypot(z - point[2], x - point[1]) // 5
            up = -600
            dir = e:direction(i16(x), i16(z), point[1], point[2])
        end
        set_speed_on(e, dir, along, up)
        local sx, _, sz = e:speed()
        e:set_timer(0, tdiv(sx, -5))
        e:set_timer(1, tdiv(sz, -5))
        e:goto_dest(0x80)
        e:set_flags(e:flags() | F_LEAP)
        return
    end
    if two == 2 or two == 3 then
        if two == 2 then
            e:step(e:joint(0x100))
        end
        e:goto_player(0x100)
        arc(e, 0x8C)
        e:sca_ck_em(0x400)
        local _, y = e:pos()
        local ground = e:ground()
        if ground < y then
            local flags = e:flags()
            e:set_flags((flags & 0xFF00) | (flags & 0x7B))
            e:set_pos_y(ground)
            local sx, _, sz = e:speed()
            e:set_speed(sx, 0, sz)
            e:set_routine(2, 4)
            e:clip(0x14, 6, 8)
            e:sound(ground == 0 and 3 or 4)
        end
        over_floor(e, true)
        drift(e)
    elseif two == 4 then
        local sx, sy, sz = e:speed()
        local back_x, back_z = i16(e:timer(0)), i16(e:timer(1))
        sx = i16(sx + back_x)
        if i16(sx ~ back_x) >= 0 then
            sx = 0
        end
        sz = i16(sz + back_z)
        if i16(sz ~ back_z) >= 0 then
            sz = 0
        end
        e:set_speed(sx, sy, sz)
        if e:joint(0x200) then
            e:routines(1, 3, 0, 0)
            e:set_var(CNT_233, 0x3C)
            e:set_var(REST, 0)
            if e:var(LEAP) == 5 then
                e:routines(1, 4, 0, 0)
            end
        end
        drift(e)
    end
end

-- Routine 12 (`FUN_0049f1b0`): over a player it has down (their
-- `Routine_1` 5) it rears on clips 0x15 and 0x16 for 31 ticks and pounces
-- from the clip's eighth frame, or hops back from one out of its way.
local function rear(e)
    local two = e:routine(2)
    if two == 0 or two == 1 then
        if two == 0 then
            e:set_flags(e:flags() & ~F_HIT)
            e:clip(0x15, 0, 0xF)
            e:set_routine(2, 1)
        end
        e:spd()
        if e:joint(0x100) then
            e:set_routine(2, 2)
            e:clip(0x16, 0, 0xF)
            e:set_timer(0, 0x1E)
        end
        e:add_speed_xz()
    elseif two == 2 then
        e:spd()
        e:joint(0x100)
        e:add_speed_xz()
        local left = e:timer(0) & 0xFFFF
        e:set_timer(0, (left - 1) & 0xFFFF)
        if left == 0 then
            e:set_routine(2, 3)
            local px, _, pz = e:player_pos()
            if e:goto_ck(px, pz, 0x400) ~= 0 then
                e:routines(1, 0xB, 0, 0)
                e:set_var(LEAP, 4)
            end
        end
    elseif two == 3 then
        e:clip(6, 8, 7)
        e:spd()
        e:set_var(FALL, 0)
        e:goto_player(0x10)
        e:joint(0x200)
        e:set_flags(e:flags() | F_LEAP)
        e:routines(1, 5, 1, 0)
        e:set_timer(2, 0)
        e:sound(2)
    end
end

-- Routine 14 (`FUN_0049f4d0`): the lunge on clip 0x1a, whose hit frame
-- knocks down a player within 0x5dc of the point 0x578 along part 10 for
-- 20 life (30 in hard mode), or kills them.
local function lunge(e)
    local two = e:routine(2)
    if two == 0 then
        e:clip(0x1A, 0, 0xF)
        e:set_routine(2, 1)
        e:set_timer(3, 0)
        e:set_timer(2, 0)
        e:set_timer(0, 0)
    elseif two ~= 1 then
        return
    end
    e:spd()
    if e:joint(0x100) then
        local struck = e:flags() & F_HIT ~= 0
        e:routines(1, 3, 0, 0)
        e:set_var(REST, 0xF)
        if struck then
            local rest = (e:rnd() & 0xF) + 0xF
            e:set_var(CNT_232, 0x5A)
            e:set_var(REST, rest)
            if e:rnd() & 1 ~= 0 and e:distance() < 0xE10 and bites(e) > 1 then
                e:routines(1, 0xB, 0, 0)
                e:set_var(LEAP, (e:rnd() & 1) + 3)
            end
        end
    end
    if e:now_seq() & 0x10000 ~= 0 then
        e:goto_player(0x10)
        if body_reaches(e, 0x578, 0x5DC) then
            local side = player_turned(e) and 1 or 0
            if e:timer(2) & 0xFF ~= 0 then
                side = side ~ 1
            end
            knock_down(e, 0x14, 0x1E, side)
            e:set_timer(3, 6)
            e:set_timer(0, i8(e:timer(2)) & 0xFFFF)
            e:sound(6)
        end
    end
    local left = e:timer(3) & 0xFF
    if left ~= 0 then
        e:set_timer(3, left - 1)
        blow_blood(e, 0x1000)
    end
    e:add_speed_xz()
end

-- Routine 15 (`FUN_0049f830`): the bite, on clip 0x1b at 0x200. It turns
-- to the player and takes them in its jaws (their routine 5,
-- `em_damage_table[0x34]`, on its second bank's clips, from the base its
-- own clip starts at) for 70 life, or for all but 100 of a life above 170;
-- one it kills dies there (their routine 6 with `Routine_1` 2). Blood at
-- frame 8 and from part 10 each tick after it (six `Rnd`s), and four more
-- `Rnd`s at frame 0x1e of a kill. Afterwards the run, with 150 ticks (250
-- after a kill) before it lunges or leaps, and 150 before it bites again.
-- A kill raises `fg_system`'s `0x100` (`e:pl_held_kill`); the stain on part
-- 10 isn't modelled.
local function bite(e)
    local two = e:routine(2)
    if two == 0 then
        e:clip(0x1B, 0, 7)
        e:set_routine(2, 1)
        e:goto_player(0x800)
        e:pl_hold()
        e:pl_set_base()
        e:pl_set_routine(5, 0, 0, 0)
        e:set_timer(3, 0)
        local life = e:player_life()
        if e:pl_life_down(life > 0xAA and life - 100 or 0x46, false) == 2 then
            e:pl_set_routine(6, 2, 0, 0)
            e:set_damage_cnt(e:damage_cnt() | 0x80)
            e:pl_held_kill()
            e:set_timer(3, 1)
        end
        e:pl_set_sub1()
        e:pl_set_damage_cnt(e:pl_damage_cnt() | 0x80)
        e:set_damage_cnt(e:damage_cnt() | 0x80)
        e:set_be_flg(e:be_flg() | 0x1000)
        e:pl_or_be_flg(0x1000)
        e:pl_set_timer(1, (e:angle() + 0x800) & 0xFFFF)
    elseif two ~= 1 then
        return
    end
    local kills = e:timer(3) & 1 ~= 0
    e:pl_follow_base()
    e:null_pos_set(0)
    if e:joint(0x200) then
        e:routines(1, 3, 0, 0)
        e:set_var(REST, kills and 0xFA or 0x96)
        e:set_var(CNT_232, kills and 0xFA or 0x96)
        e:set_var(CNT_23C, 0x96)
        e:set_damage_cnt(e:damage_cnt() & 0x7F)
        e:set_be_flg(e:be_flg() & ~0x1000)
    end
    local frame = e:move_cnt()
    local dir = e:angle()
    if frame == 8 then
        e:effect(0, 0, 0x1BB8, dir, 10, 0x76C, 0x100, 0)
        e:effect(0, 1, 0x1FA0, dir, 10, 2000, 0, 0)
    end
    local function spray()
        local x = i16(e:rnd() * -2 + 0x86C)
        local y = i16(e:rnd() * -2 + 0x100)
        local z = i16(e:rnd() * -2 + 0x100)
        return x, y, z
    end
    if kills and frame == 0x1E then
        local x, y, z = spray()
        e:effect(0, 0, e:rnd() * 2 + 0x1FA0, dir, 10, x, y, z)
    end
    if frame > 8 then
        local x, y, z = spray()
        e:effect(0, 0, e:rnd() * 2 + 0x830, dir, 10, x, y, z)
        x = i16(e:rnd() * -2 + 0x8D0)
        e:effect(0, 1, e:rnd() * 2 + 0x830, dir, 10, x, y, z)
    end
end

-- Routines 16 and 17 (`FUN_0049fbd0`): the leap to one of the ledges'
-- points it faces (`Timer2`), 18 ticks of flight from the floor and 16
-- from ledge to ledge, its speed set each tick to arrive on time.
local function leap(e, seen)
    local two = e:routine(2)
    if two == 0 then
        -- The choice starts a leap only with a point in sight.
        local count = #seen.near
        e:set_timer(2, count > 0 and seen.near[e:rnd() % count + 1] or 0)
    end
    local point = LEAP_POINTS[i8(e:timer(2))]
    local tx, tz = point[1], point[2]
    e:set_timer(0, (e:timer(0) + 1) & 0xFFFF)
    if two == 0 then
        e:set_flags(e:flags() & ~F_HIT)
        e:clip(6, 0, 7)
        e:set_routine(2, 1)
        e:set_var(FALL, 0)
        e:set_timer(3, 0)
        set_pounces(e, 0)
        e:set_var(HURT, 0)
        two = 1
    end
    if two == 1 then
        e:spd()
        e:goto_point(tx, tz, 0x10)
        e:joint(0x200)
        if e:move_cnt() == 0x13 then
            e:set_routine(2, 2)
            local sx = e:speed()
            local ledge = e:routine(1) == 0x11
            e:set_speed(sx, ledge and -800 or -1100, 0)
            e:set_timer(3, ledge and 0x10 or 0x12)
            e:set_timer(0, 0)
            e:goto_point(tx, tz, 0x20)
            e:set_flags(e:flags() | F_NO_DODGE | F_LEAP)
            e:sound(2)
        end
    elseif two == 2 then
        e:goto_point(tx, tz, 0x40)
        e:step(e:joint(0x200))
        arc(e, 0x78)
    elseif two == 3 or two == 4 then
        if two == 3 then
            e:clip(0xD, 0, 0xF)
            e:set_routine(2, 4)
        end
        e:goto_player(0x20)
        if e:flags() & F_FALLING ~= 0 then
            e:goto_player(0x20)
        end
        e:joint(0x100)
        arc(e, 0x78)
        local _, sy = e:speed()
        if sy > 0 and e:flags() & F_FALLING == 0 then
            e:clip(0xE, 0, 0xF)
            e:set_flags(e:flags() | F_FALLING)
        end
        e:sca_ck_em(0x400)
        local _, y = e:pos()
        local ground = e:ground()
        if ground < y then
            e:set_pos_y(ground)
            local sx, _, sz = e:speed()
            e:set_speed(sx, 0, sz)
            e:routines(1, 6, 0, 0)
            if ground == -3600 then
                e:set_flags(e:flags() | F_HIGH)
            end
            y = ground
        end
        if y < -0xED8 then
            e:set_floor(2)
        end
        if y > -0xE10 then
            e:set_floor(0)
        end
    end
    local left = i8(e:timer(3))
    if left ~= 0 then
        local x, _, z = e:pos()
        local _, sy = e:speed()
        local along = e:hypot(tz - z, tx - x) // left
        set_speed_on(e, e:direction(i16(x), i16(z), tx, tz), along, sy)
        drift(e)
        e:set_timer(3, (left - 1) & 0xFF)
    end
end

-- `funcs_49BEDB` and `funcs_49BEF2`.
local CHOICE <const> = { [1] = walk_choice, [3] = run_choice, [8] = back_choice }
local ROUTINE <const> = {
    [0] = change,
    [1] = walk,
    [2] = swipe,
    [3] = run,
    [4] = charge,
    [5] = pounce,
    [6] = land,
    [7] = wall,
    [8] = back,
    [9] = stand,
    [10] = stand,
    [0xB] = hop,
    [0xC] = rear,
    [0xD] = drop,
    [0xE] = lunge,
    [0xF] = bite,
    [0x10] = leap,
    [0x11] = leap,
}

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

-- What each of part 10's first four weights tips the neck by, out of
-- 0x1000 (`DAT_0052ab50`).
local TIPS <const> = { [0] = -128, -358, -412, -512 }

-- `FUN_004a3f30`: part 0x1a turns toward the player's head
-- (`Rot_neck_em_n`), or back to its pose under `Neck_flg`'s 2, and is
-- turned for the draw by what is left of the turn in twelve bits, less
-- 0xfff (not 0x1000) past 0x800, as G5's. The second form's swelling part
-- 10 tips it back too, by 0x2c8 at most.
local function neck(e)
    e:set_neck_turn(i16(e:var(NECK_TURN)))
    e:rot_neck_part(0x1A, 0x10, 0xE4)
    local turn = e:neck_turn()
    e:set_var(NECK_TURN, turn)
    local drawn = turn & 0xFFF
    if drawn > 0x800 then
        drawn = drawn - 0xFFF
    end
    e:set_neck_turn(drawn)
    local tip = 0
    if e:kind() & 1 ~= 0 then
        for index = 0, 3 do
            local weight = index == 0 and i16(e:var(W_10)) or i16(e:var(W_10_REST + index - 1))
            tip = tip + TIPS[index] * 16 * weight // 0x10000
        end
        if tip < -0x2C8 then
            tip = -0x2C8
        elseif tip > 0 then
            tip = 0
        end
    end
    e:set_neck_pitch(tip)
end

-- `Em_34`'s eyes: every 32 frames of the clip, unless `+0x21a`'s 0x800, two
-- `Rnd`s give each somewhere to look (`FUN_004a40d0`), across and then down.
local function look_about(e)
    if e:move_cnt() & 0x1F ~= 0 or e:flags() & F_EYES_STILL ~= 0 then
        return
    end
    for _, eye in ipairs(EYES) do
        local across = eye.most - e:rnd() % eye.span
        eyes.look(e, eye.first, eye.most - e:rnd() % eye.span, across)
    end
end

-- `asStack_30` of `FUN_004a1a20`: what the dead form's last weight takes,
-- twice over, on each of the eight ticks of a throb.
local THROB <const> = { [0] = 0x1F, 0x28, 0x16, -0x14, -0x1E, 10, 0x16, 0 }

-- Blood from the dying form: a gush at a point of part 10 (six `Rnd`s: the
-- point, the direction, the row and the size) or of part 0x1a (five).
local function gush(e, x, by, size)
    x = i16(e:rnd() * -2 + x)
    local y = i16(e:rnd() * -2 + 0x7D)
    local z = i16(e:rnd() * -2 + 0x7D)
    local dir = e:rnd() << 4
    local row = e:rnd() & 1
    e:effect(0, row, e:rnd() * by + size, dir, 10, x, y, z)
end

local function neck_gush(e, x, y, size)
    y = y - e:rnd()
    local z = 0x40 - e:rnd()
    local dir = e:rnd() << 4
    local row = 0x10 + (e:rnd() & 1)
    e:effect(0, row, e:rnd() * 4 + size, dir, 0x1A, x, y, z)
end

-- The parts that shrink as it dies.
local SHRINKING <const> = { 0, 1, 2, 3, 5, 6, 7, 9 }

-- `Routine_0` 3 (`FUN_004a1a20`): the death. The last hit bleeds as any on
-- the second form; a leap under way is played out first (`+0x21a`'s `0x80`
-- and `0x100`), and the death starts again once it has landed. Then it
-- raises `Sce_free0`'s bit 2 for the room's scene (`main_0E`) and falls on
-- clip 0x11 at 0x200, bleeding from parts 10 and 0x1a, part 10's last
-- weight growing by 4 a tick to 0x800 and its root sinking by 4 to 0x800
-- past the clip's frame 0x3c, and the clip's end puts the root back to
-- 0x1000 (clip 0x1c's rise of 0x10 a tick is for a root still below it,
-- which nothing here leaves). On clip 0x1c the weight grows by 2 a tick and throbs (`THROB`, every 10 to 41
-- ticks by a `Rnd`) until it passes 0x13e8, where it lies still. A
-- level in Extreme Battle (`WORD_0098eb22`) spares it three of the bursts of
-- blood. On clip 0x1c `SHRINKING`'s parts lose 8 of their 0x1000 a tick, down
-- to 0x80. The shadow's colour (`DWORD_00689714`) colours a shadow the
-- original never shows, and the stain on part 10 (`Be_flg`'s `0x80`) draws
-- nothing.
local function death(e, seen)
    local two = e:routine(2)
    e:set_flags(e:flags() | F_WIDE)
    if two == 0 then
        local weapon = e:routine(1)
        e:set_died()
        hit_blood(e, weapon, true)
        weapon_blood(e, weapon)
        if e:flags() & F_LEAP ~= 0 then
            e:restore_routine()
            move(e, seen)
            e:set_flags(e:flags() | F_DIE)
            return
        end
        e:set_sce_free(0, e:sce_free(0) | 4)
        e:clip(0x11, 0, 7)
        e:set_routine(2, 1)
        e:set_damage_cnt(e:damage_cnt() | 0x80)
        e:set_flags(e:flags() | F_BOX_HELD)
        e:set_neck_flags(e:neck_flags() | 2)
        e:set_be_flg(e:be_flg() | 2)
        e:set_var(ROOT_Y, 0x1000)
        for _, part in ipairs(SHRINKING) do
            e:set_part_size(part, 0x1000, 0x1000, 0x1000)
            e:size_parts(0x400, 1 << part, true)
        end
        two = 1
    end
    if two == 1 then
        local frame = e:move_cnt()
        local all = e:extreme_level() == 0
        if frame > 10 and frame < 0x5A then
            gush(e, 0x39D, 4, 0x13E8)
            if all then
                gush(e, 0x39D, 4, 0xC18)
            end
        end
        if frame > 0x5A and frame & 3 == 0 then
            gush(e, 0x39D, 8, 0x1000)
            if all then
                gush(e, 0x39D, 8, 0x830)
            end
        end
        if (frame > 5 and frame < 0x23) or (frame > 0x3C and frame < 0x5A) then
            neck_gush(e, 300, 0x19E, 0x17D0)
        end
        if all and frame > 5 and frame & 3 == 0 then
            neck_gush(e, 200, 0x19E, 0x1000)
        end
        if e:joint(0x200) then
            e:set_routine(2, 2)
            e:set_var(ROOT_Y, 0x1000)
            e:set_parts0_y(0x1000)
            e:set_timer(2, 0)
            local wait = e:rnd()
            e:clip(0x1C, 0, 7)
            e:set_timer(1, 0)
            e:set_timer(3, (wait & 0x1F) + 10)
        end
        if e:move_cnt() > 0x3C then
            local weight = i16(e:var(W_10_REST + 3) + 4)
            local root = i16(e:var(ROOT_Y) - 4)
            e:set_var(ROOT_Y, root < 0x800 and 0x800 or root)
            e:set_parts0_y(e:var(ROOT_Y))
            e:set_var(W_10_REST + 3, weight > 0x800 and 0x800 or weight)
            morph_body(e)
        end
    elseif two == 2 then
        if e:part_size(0) > 0x80 then
            for _, part in ipairs(SHRINKING) do
                local x, y, z = e:part_size(part)
                e:set_part_size(part, x - 8, y - 8, z - 8)
            end
        end
        local ticks = e:timer(1)
        if ticks & 7 == 0 then
            gush(e, 0x39D, 8, 0x1000)
            gush(e, 0x145, 8, 0x1000)
        end
        if i16(ticks) < 0x1E and ticks & 3 == 0 then
            neck_gush(e, 200, 0x16C, 0x1000)
        end
        e:set_timer(1, (ticks + 1) & 0xFFFF)
        e:joint(0x200)
        local weight = i16(e:var(W_10_REST + 3) + 2)
        local root = i16(e:var(ROOT_Y))
        if root < 0x1000 then
            e:set_var(ROOT_Y, root + 0x10)
            e:set_parts0_y(root + 0x10)
        end
        local wait = e:timer(3) & 0xFF
        if wait == 0 then
            local step = i8(e:timer(2))
            weight = i16(weight + THROB[step] * 2)
            if step + 1 < 8 then
                e:set_timer(2, step + 1)
            else
                e:set_timer(2, 0)
                e:set_timer(3, (e:rnd() & 0x1F) + 10)
            end
        else
            e:set_timer(3, wait - 1)
        end
        e:set_var(W_10_REST + 3, weight)
        if weight > 0x13E8 then
            e:set_flags(e:flags() | F_EYES_STILL)
            for _, eye in ipairs(EYES) do
                eyes.look(e, eye.first, eye.last[1], eye.last[2])
            end
            e:set_routine(2, 3)
        end
        morph_body(e)
    elseif two == 3 then
        e:set_move_cnt(1)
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
    elseif zero == 3 then
        death(e, seen)
    end
    spurt.run(e, SPURT, SPURT_N, SPURT_DIR)
    wave(e)
    neck(e)
    look_about(e)
    for _, eye in ipairs(EYES) do
        eyes.move(e, eye.first, eye.part, eye.triangles, eye.quads, eye.edges)
    end
    e:seq_sound()
end
