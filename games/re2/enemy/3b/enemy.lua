-- The giant moth's larvae, `Em_3B` (entity id 0x3B).
--
-- `Em_3B` (`0x4b0370`) runs `Routine_0` from `0x52bf20`: 0 is the init
-- (`FUN_004b03d0`), 1 the move (`FUN_004b06c0`), 3 the death
-- (`FUN_004b0e80`) and 7 `FUN_004b0fd0`; 2 and 4 are `nullsub`. The move runs
-- `Routine_1` from `0x52bf50`. The engine runs `Oba_ck_em` and `Sca_ck_em`
-- with `0x400` after `update`.
--
-- `Routine_1` from `Type & 0xF` (`0x52bf40`): room 613's six (`0x2008`)
-- wriggle on their table (5). Room 614's one (`0x6002`, `Routine_1` 2) is a
-- nest on the ceiling: once the room's script sets `Sce_free0` (cuts 4 and 5)
-- it counts down about 300 ticks (faster while the player walks or runs),
-- then drops two or five larvae (`0x6001`) around where the player stood, up
-- to 24 at once less 4 for each moth in the room, and counts again. A dropped
-- larva falls to the floor (1) and crawls at the player (0), and within 1800
-- and facing them now and then bites (`Routine_2` 1), at most one larva at a
-- time (`0x989eec`'s 0x10, for 90 ticks): the bite is effect kind 0x2B, three
-- that fly at the player and take 5 each that reach them. The wall kinds
-- (`0x2003` to `0x2006`, `Routine_1` 3) only hold their pose; no room places
-- them, nor 4's kind. As it dies its parts go flat and its shadow, a pool
-- now, spreads; then both shrink away.

local CNT_219 <const> = 0 -- `+0x219`, a count down.
local CNT_21C <const> = 1 -- `+0x21c`: a count down.
local TURN <const> = 2 -- `+0x21e`: the wriggle's turn a tick, 2 or -2.
local B21A <const> = 3 -- `+0x21a`.
local B21B <const> = 4 -- `+0x21b`.
local B224 <const> = 5 -- `+0x224`: 1 raises the dead flag at the death.
local SHADOW <const> = 6 -- The shadow's `Half_x` (`Kage_work`'s `+4`).
local COUNT <const> = 7 -- `+0x21d`: the larvae left to drop.
local DROP_X <const> = 8 -- `+0x21e`: where they drop around.
local DROP_Z <const> = 9 -- `+0x220`.
local MOST <const> = 10 -- `+0x222`: the most larvae at once.
local SHADOW_Z <const> = 11 -- The shadow's `Half_z` (`Kage_work`'s `+6`).

local ROOM_BANK <const> = 5

-- `0x52bf40`: `Routine_1` by `Type & 0xF`.
local START <const> = { [0] = 0, 1, 2, 3, 3, 3, 3, 4, 5, 0, 0, 0, 0, 0, 0, 0 }

local function i16(value)
    value = value & 0xFFFF
    return value >= 0x8000 and value - 0x10000 or value
end

-- `FUN_004b0660`: a larva on a wall, posed (`Cdir`), dying for good
-- (`B224`), and kept off (`Be_flg`'s `0x4000000`) unless it's within 3600
-- above the player.
local function on_wall(e, x, y, z)
    e:set_cdir(x, z)
    e:set_angle(y)
    e:set_be_flg(e:be_flg() | 0x800040C)
    local _, at_w, at_h, w = e:body_box()
    e:set_body_box(0, at_w, at_h, w)
    e:set_var(B224, 1)
    local _, py = e:player_pos()
    local _, my = e:pos()
    if py - 0xE10 < my then
        e:set_be_flg(e:be_flg() | 0x4000000)
    end
end

-- `0x52bf4c`: the most larvae a nest keeps, by the moths in the room.
local MOST_BY_MOTHS <const> = { [0] = 24, 20, 13, 0 }

-- `FUN_004b03d0`.
local function init(e)
    e:routines(1, START[e:kind() & 0xF], 0, 0)
    e:set_damage_flg(0)
    e:set_d_life(0xD)
    e:set_life(1)
    e:set_be_flg(e:be_flg() | 0x4400002)
    e:set_body_box(-200, 100, 200, 200)
    e:set_var(B21A, 0)
    e:set_var(B21B, 0xF)
    e:set_var(CNT_21C, 0)
    e:clip(0, e:rnd() & 0xF, 0)
    e:joint(0x80)
    e:set_be_flg(e:be_flg() | 0x400000)
    -- `Kage_work_set`'s `0xc801f4`.
    e:set_var(SHADOW, 0x1F4)
    e:set_var(SHADOW_Z, 0xC8)
    local kind = e:kind()
    if kind == 0x6002 then
        e:set_be_flg(e:be_flg() | 0x80400)
        local moths = e:count_of(0x3A)
        e:set_var(MOST, MOST_BY_MOTHS[moths < 3 and moths or 3])
    elseif kind == 0x6001 then
        e:set_be_flg(e:be_flg() | 0x400)
        e:set_cdir(0, 0)
        e:set_angle((e:rnd() & 0xFF) << 4)
    elseif kind == 0x2003 then
        on_wall(e, (e:rnd() & 0xFF) << 4, 0, 0x400)
    elseif kind == 0x2004 then
        on_wall(e, 0x400, ((e:rnd() & 0xFF) + 0x40) << 4, 0)
    elseif kind == 0x2005 then
        on_wall(e, (e:rnd() & 0xFF) << 4, 0, -0x400)
    elseif kind == 0x2006 then
        on_wall(e, -0x400, ((e:rnd() & 0xFF) + 0x40) << 4, 0)
    else
        if kind == 0x2008 then
            e:set_var(B224, 1)
        end
        e:set_angle((e:rnd() & 0xFF) << 4)
    end
    e:set_speed(0, 0, 0)
end

-- `FUN_004b0d20`: turning one way and then the other in place, `0x1000` over
-- 2 a tick each way. With the player's `Type` (`DAT_00989ffe`, the weapon
-- outside a script's move) 0x11, the body box reaches the floor.
local function wriggle(e)
    if e:routine(2) == 0 then
        e:set_routine(2, 1)
        e:set_speed(2, 0, 0)
        e:set_var(TURN, (e:rnd() & 1) ~= 0 and 2 or -2)
        e:set_timer(0, 0x1000)
    end
    e:set_angle(e:angle() + e:var(TURN))
    e:add_speed_xz()
    e:joint(0x80)
    e:set_timer(0, e:timer(0) - 2)
    if i16(e:timer(0)) < 0 then
        e:set_var(TURN, -e:var(TURN))
        e:set_timer(0, 0x1000)
    end
    local _, y = e:pos()
    if e:weapon() == 0x11 then
        -- The words as the original stores them.
        e:set_body_box(i16(y), 100, (-y) & 0xFFFF, 200)
    else
        e:set_body_box(-200, 100, 200, 200)
    end
end

-- `FUN_004b0710`'s crawl (`Routine_2` 0): 2 a tick, turning toward the
-- player 2 a tick every fourth (or with `Routine_3` 2, by `Root_ck`'s way for
-- `Timer0` ticks), away for 90 ticks after a bite. One within 1800 and facing
-- the player may bite, when no other larva has for 90 ticks.
local function crawl_on(e)
    local px, _, pz = e:player_pos()
    local three = e:routine(3)
    local rate = 0
    if three == 0 then
        e:set_routine(3, 1)
        e:set_speed(2, 0, 0)
        e:set_timer(2, (e:rnd() + 1) & 7)
        three = 1
    end
    if three == 1 then
        if e:timer(2) == 0 then
            rate = e:goto_ck(px, pz, 2)
            e:set_timer(2, 4)
        end
    elseif three == 2 then
        e:root_ck(px, pz)
        local dx, dz = e:dest()
        rate = e:goto_ck(dx, dz, 2)
        e:set_timer(0, e:timer(0) - 1)
        if e:timer(0) == 0 then
            e:set_routine(3, 1)
        end
    end
    e:set_timer(2, e:timer(2) - 1)
    if e:var(CNT_21C) ~= 0 then
        rate = -rate
    end
    e:set_angle(e:angle() + rate)
    e:add_speed_xz()
    if e:var(CNT_21C) == 0
        and e:room_enemy() & 0x10 == 0
        and e:goto_ck(px, pz, 0x100) == 0
        and e:distance() < 0x708
        and (1 << (e:rnd() & 0xF)) & 0x27E4 ~= 0
    then
        e:set_room_enemy(e:room_enemy() | 0x10)
        e:set_var(CNT_21C, 0x5A)
        e:set_routine(2, 1)
        e:set_routine(3, 0)
    end
    e:joint(0x80)
end

-- `FUN_004b0710`'s bite (`Routine_2` 1): rearing for 30 ticks (clip 1), the
-- bite (effect kind 0x2B on part 2, and sound 0), and back to the crawl at
-- clip 0's end.
local function bite(e)
    local three = e:routine(3)
    if three == 0 then
        e:set_routine(3, 1)
        e:clip(1, 0, 0x3F)
        e:set_timer(0, 0x1E)
        three = 1
    end
    if three == 1 then
        e:joint(0x40)
        e:set_timer(0, e:timer(0) - 1)
        if e:timer(0) == 0 then
            e:set_routine(3, 2)
        end
        return
    end
    if three == 2 then
        e:effect(0x2B, 0, 0x1000, i16(e:angle()), 2, 0, 0, 0)
        e:set_routine(3, 3)
        e:clip(0, 0, 0x3F)
        e:sound(0)
        three = 3
    end
    if three == 3 then
        e:joint(0x40)
        if e:hokan() == 0 then
            e:set_routine(2, 0)
            e:set_routine(3, 0)
        end
    end
end

-- `FUN_004b0710`, `Routine_1` 0: nothing while `fg_room`'s 31 holds.
local function crawl(e)
    if e:flag(ROOM_BANK, 0x1F) then
        return
    end
    if e:routine(2) == 0 then
        crawl_on(e)
    else
        bite(e)
    end
end

-- `FUN_004b09c0`, `Routine_1` 1: a dropped larva falls, rolled 0x200, to the
-- floor, and crawls (0).
local function fall(e)
    if e:flag(ROOM_BANK, 0x1F) then
        return
    end
    if e:routine(2) == 0 then
        e:set_routine(2, 1)
        e:set_kind(e:kind() & ~0x4000)
        e:set_speed(0, 0x28, 0)
        e:set_cdir(0, 0x200)
        e:set_damage_cnt(e:damage_cnt() | 0x80)
    end
    local sx, sy, sz = e:speed()
    if i16(sy) < 0x258 then
        e:set_speed(sx, sy + 0x28, sz)
    end
    local _, y = e:pos()
    local _, fy = e:speed()
    e:set_pos_y(y + i16(fy))
    local x, ny, z = e:pos()
    local ground = e:ground()
    if ny >= ground then
        e:set_cdir(0, 0)
        e:routines(1, 0, 0, 0)
        e:set_pos_y(ground)
        e:set_damage_cnt(e:damage_cnt() & 0x7F)
        e:sound(1)
    end
    e:joint(0x80)
end

-- `FUN_004b0ad0`: a nest's count, once `Sce_free0` is set, from about 300
-- (less 10 a tick while the player walks, 15 while they run), and then, or
-- once the player's dead, a draw a tick for the drop: 8 in 16 drop, five in
-- 4 of 16 else two, around where the player is.
local function nest_wait(e)
    if e:routine(3) == 0 then
        e:set_routine(3, 1)
        e:set_timer(0, 0x12C - (e:rnd() & 0x1F))
    end
    if e:sce_free(0) == 0 then
        return
    end
    if e:pl_routine(0) == 1 then
        local move = e:pl_routine(1)
        if move == 1 or move == 3 then
            e:set_timer(0, e:timer(0) - 10)
        elseif move == 2 then
            e:set_timer(0, e:timer(0) - 15)
        end
    end
    e:set_timer(0, e:timer(0) - 1)
    if i16(e:timer(0)) > 0 and e:player_life() >= 0 then
        return
    end
    if (1 << (e:rnd() & 0xF)) & 0x5335 ~= 0 then
        e:set_var(COUNT, (1 << (e:rnd() & 0xF)) & 0x990 ~= 0 and 5 or 2)
        local px, _, pz = e:player_pos()
        e:set_var(DROP_X, i16(px))
        e:set_var(DROP_Z, i16(pz))
        e:set_routine(2, 1)
        e:set_routine(3, 0)
    end
    e:set_timer(0, 0)
end

-- `FUN_004b11a0`: a larva of `kind` at `(x, nest's y, z)`, while the nest
-- has fewer about than its most, with the nest's sound bank (`Be_flg`'s
-- 0x2000).
local function drop_one(e, kind, x, z)
    if e:var(B21A) >= e:var(MOST) then
        return nil
    end
    local slot = e:spawn(0x3B, kind, {}, e:be_flg() & 0x2000)
    if not slot then
        return nil
    end
    local _, y = e:pos()
    e:place_spawn(x, y, z, 0, {}, false)
    e:set_var(B21A, (e:var(B21A) + 1) & 0xFF)
    return slot
end

-- `0x52bf74`: the ticks to the next larva, by a draw.
local DROP_WAIT <const> = { [0] = 0, 2, 0, 0, 0, 1, 2, 0 }

-- `FUN_004b0bd0`: the larvae drop, each from 112 short of to 128 past the
-- place on each axis, some a tick or two apart; then the next step (`Routine_2` + 1).
local function nest_drop(e)
    if e:routine(3) ~= 0 then
        e:set_timer(0, e:timer(0) - 1)
        if e:timer(0) == 0 then
            e:set_routine(3, 0)
        end
        return
    end
    while e:var(COUNT) ~= 0 do
        e:set_var(COUNT, e:var(COUNT) - 1)
        local x = (((e:rnd() & 0xF) - 7) << 4) + e:var(DROP_X)
        local z = (((e:rnd() & 0xF) - 7) << 4) + e:var(DROP_Z)
        if not drop_one(e, 0x6001, x, z) then
            e:set_routine(3, 0)
            e:set_routine(2, e:routine(2) + 1)
            return
        end
        local wait = DROP_WAIT[e:rnd() & 7]
        e:set_timer(0, wait)
        if wait ~= 0 then
            e:set_routine(3, 1)
            return
        end
    end
    e:set_var(COUNT, 0xFF)
    e:set_routine(3, 0)
    e:set_routine(2, e:routine(2) + 1)
end

-- `FUN_004b0e70`: back to the count.
local function nest_again(e)
    e:set_routine(2, 0)
    e:set_routine(3, 0)
end

-- `FUN_004b0e30`: `Routine_1` 4's start, five larvae at once at its own
-- place when `Sce_free0` is set.
local function nest_now(e)
    if e:sce_free(0) == 0 then
        return
    end
    e:set_sce_free(0, 0)
    e:set_var(COUNT, 5)
    local x, _, z = e:pos()
    e:set_var(DROP_X, i16(x))
    e:set_var(DROP_Z, i16(z))
    e:set_routine(2, 1)
end

-- `FUN_004b0cc0`: every 16 ticks the larvae about are counted again.
local function count_larvae(e)
    if e:var(B21B) == 0 then
        e:set_var(B21A, e:count_of(0x3B))
        e:set_var(B21B, 0xF)
    else
        e:set_var(B21B, e:var(B21B) - 1)
    end
end

local NEST <const> = { [0] = nest_wait, nest_drop, nest_again }
local NEST_NOW <const> = { [0] = nest_now, nest_drop, nest_again }

-- `FUN_004b0aa0` and `FUN_004b0e00`, `Routine_1` 2 and 4.
local function nest(steps)
    return function(e)
        local step = steps[e:routine(2)]
        if step then
            step(e)
        end
        count_larvae(e)
    end
end

-- `FUN_004b0d00`, `Routine_1` 3: a larva on a wall holds its pose.
local function hold(e)
    e:joint(0x80)
end

local MOVES <const> = {
    [0] = crawl,
    [1] = fall,
    [2] = nest(NEST),
    [3] = hold,
    [4] = nest(NEST_NOW),
    [5] = wriggle,
    [6] = nest_wait,
    [7] = nest_drop,
    [8] = nest_again,
}

-- `FUN_004b06c0`: `CNT_21C`'s end lets the next bite (`0x989eec`'s 0x10).
local function move(e)
    local left = e:var(CNT_21C)
    if left ~= 0 then
        left = (left - 1) & 0xFF
        e:set_var(CNT_21C, left)
        if left == 0 then
            e:set_room_enemy(e:room_enemy() & ~0x10)
        end
    end
    if e:var(CNT_219) ~= 0 then
        e:set_var(CNT_219, e:var(CNT_219) - 1)
    end
    local step = MOVES[e:routine(1)]
    if step then
        step(e)
    end
end

-- `0x52bfb0`: the effects' rows, `{ kind, row, size }`.
local ROWS <const> = {
    [0] = { 0, 9, 0x1800 },
    { 0, 1, 0x1000 },
    { 0, 9, 0x2000 },
    { 5, 4, 0x1000 },
    { 4, 15, 0xC00 },
}

-- `FUN_004b10e0`: row `row` at `part`, toward the player.
local function effect_at_part(e, part, row)
    local r = ROWS[row]
    local x, _, z = e:pos()
    local px, _, pz = e:player_pos()
    local dir = e:direction(x, z, px, pz)
    local ox, oy, oz = e:own_part(part)
    e:call_effect(r[1], r[2], r[3], dir, ox, oy, oz)
end

-- `0x52bf87`: the death's row of `ROWS` by the weapon.
local DIE_ROWS <const> = { [0] = 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 4, 0, 0, 0, 0, 3, 0, 0, 0 }

-- `FUN_004b0e80`, `Routine_0` 3: the blood, then eight ticks of `Timer0`
-- from 0x1000 by 0x200, which flattens its three parts (`Size_y`), the shadow
-- spreading 0x10 by 0x20 a tick, to the body (`Routine_0` 7, the weapon kept
-- in `Routine_1`). The parts' `Be_flg` 0x80 draws nothing (`MarniOut`).
local function die(e)
    if e:routine(2) == 0 then
        e:set_routine(2, 1)
        e:clip(0, 0, 0)
        e:joint(0x80)
        effect_at_part(e, 0, DIE_ROWS[e:routine(1)])
        if e:var(B224) ~= 0 then
            e:set_died()
        end
        e:own_pool()
        e:set_pool(0)
        e:set_shadow_color(0xAF4FAF)
        for part = 0, 2 do
            e:set_part_size(part, 0x1000, 0x1000, 0x1000)
        end
        e:size_parts(0x400, 7, true)
        e:set_timer(0, 0x1000)
        return
    end
    for part = 0, 2 do
        local x, _, z = e:part_size(part)
        e:set_part_size(part, x, e:timer(0), z)
    end
    e:set_timer(0, e:timer(0) - 0x200)
    e:set_var(SHADOW, i16(e:var(SHADOW) + 0x10))
    e:set_var(SHADOW_Z, i16(e:var(SHADOW_Z) + 0x20))
    e:set_shadow(e:var(SHADOW), e:var(SHADOW_Z))
    if i16(e:timer(0)) < 0x100 then
        e:set_timer(0, 0x1000)
        e:routines(7, e:routine(1), 0, 0)
    end
end

-- `0x52bf9b`: the body's wait by the weapon.
local WAITS <const> = { [0] = 0, 1, 1, 1, 1, 1, 1, 1, 1, 5, 15, 5, 45, 1, 15, 1, 15, 1, 1, 1 }

-- `FUN_004b0fd0`, `Routine_0` 7: a wait by the weapon, then its parts shrink
-- along the floor (0x80 a tick) and the shadow 12 by 4 a tick, and with the
-- shadow's width gone the body goes (`Kill_enemy_work`). Both hold while
-- `fg_stop`'s 0x80000000 is up, which arklay's stops raise with the
-- 0x20000000 that keeps `update` from running at all.
local function body(e)
    local two = e:routine(2)
    if two == 0 then
        e:set_routine(2, 1)
        e:set_timer(0, WAITS[e:routine(1)])
        two = 1
    end
    if two == 1 then
        e:set_timer(0, e:timer(0) - 1)
        if e:timer(0) == 0 then
            e:set_routine(2, 2)
            e:set_timer(0, 0x1000)
        end
        return
    end
    if two ~= 2 then
        return
    end
    for part = 0, 2 do
        local _, y = e:part_size(part)
        e:set_part_size(part, e:timer(0), y, e:timer(0))
    end
    local timer = i16(e:timer(0)) - 0x80
    e:set_timer(0, timer < 0 and 0 or timer)
    local depth = i16(e:var(SHADOW_Z)) - 4
    e:set_var(SHADOW_Z, depth > 0 and depth or 0)
    local width = i16(e:var(SHADOW))
    if width == 0 then
        return
    end
    width = i16(width - 0xC)
    e:set_var(SHADOW, width > 0 and width or 0)
    e:set_shadow(e:var(SHADOW), e:var(SHADOW_Z))
    if width <= 0 then
        -- A larva that bit lets the next bite.
        if e:var(CNT_21C) ~= 0 then
            e:set_room_enemy(e:room_enemy() & ~0x10)
        end
        e:kill()
    end
end

local STATES <const> = { [0] = init, [1] = move, [3] = die, [7] = body }

function update(e)
    if e:damage_cnt() & 0x7F ~= 0 then
        e:set_damage_cnt(e:damage_cnt() - 1)
    end
    local state = STATES[e:routine(0)]
    if state then
        state(e)
    end
end
