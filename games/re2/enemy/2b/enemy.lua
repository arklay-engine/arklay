-- The Super Tyrant, `Em_2B` (entity id 0x2b): scenario B's last fight, in
-- room 702.
--
-- The whole state machine. The engine runs `Root_ck`, `Damage_cnt`'s count
-- and the animation before `update`, and `Oba_ck_em` and `Sca_ck_em` after
-- it. The player's side of its blows, `FUN_00483410`, is in the engine.
--
-- Not ported: the heartbeat's blend of part 5's own vertices (the parts
-- hanging from it move), and the slow frames of its end (`BYTE_0098f07a`, the
-- game's frames a tick, is 5 from the blast until the room's script ends the
-- scene).
--
-- Everything that lasts past a tick lives on the entity: `e:var` and
-- `e:set_var` are the fields of the original's work that the engine doesn't
-- read, and the routines' globals.

local TMP <const> = 0 -- `+0x218`: the routines `Mot_play_init` last saw.
-- `+0x21c`: 1 the charge's run, 2 the rocket can end it, 4 no heartbeat, 8 the
-- kill.
local FLAGS <const> = 1
local PULSE <const> = 2 -- `+0x21e`: the heartbeat's step.
local PULSE_COUNT <const> = 3 -- `DWORD_006895f8`: its count.
local WEAPON <const> = 4 -- `+0x21f`: the weapon of the last hit.
-- `+0x220`: what goes on bleeding each tick after a hit, by the weapon that
-- set it (`BLEEDS`), and `+0x228`, its count.
local BLEEDING <const> = 5
local BLEED_COUNT <const> = 6
local COOLDOWN <const> = 7 -- `+0x22a`: no blow is chosen until it runs out.
local LAST_TURN <const> = 8 -- `+0x22b`: the turn to the player a tick ago.
local HAND_X <const> = 9 -- `+0x22c`: where the claw was last tick.
local HAND_Z <const> = 10 -- `+0x22e`.
local TICKS <const> = 11 -- `+0x234`: the ticks since its last blow landed.
local LIGHT <const> = 12 -- `+0x236`: it lights its cut.
-- Its end: where it stood (`+0x230`, `+0x232`), and where the player stood,
-- faced and saw from (`WORD_006895d6`, `WORD_006895d4`, `WORD_006895f0`,
-- `WORD_006895b4`).
local DIED_X <const> = 13
local DIED_Z <const> = 14
local PL_X <const> = 15
local PL_Z <const> = 16
local PL_DIR <const> = 17
local PL_CUT <const> = 18
-- The double slash keeps each claw's last place in globals: the right's
-- (`DWORD_006895ec`, `DWORD_006895dc`) and the left's (`DWORD_00689604`,
-- `DWORD_006895fc`).
local RIGHT_X <const> = 21
local RIGHT_Z <const> = 22
local LEFT_X <const> = 23
local LEFT_Z <const> = 24
-- `arg4` and `DWORD_006895cc`: where the impale holds the player.
local HOLD_X <const> = 25
local HOLD_Z <const> = 26
-- `FUN_004822f0`'s two counts and their bits: one hit in four of the heavy
-- handguns' and the gatling gun's (`DAT_006895e4`, `DAT_006895b8`), one in
-- three of the shotguns', the grenades' and the spark shot's
-- (`DAT_006895f4`, `DAT_00689600`).
local FLINCH_FOUR <const> = 28
local FLINCH_FOUR_BITS <const> = 29
local FLINCH_THREE <const> = 30
local FLINCH_THREE_BITS <const> = 31
-- `DWORD_006895bc`: `+0x1d2` as the hit that began the burst's blood left it.
local SMG_HEIGHT <const> = 32
local SPARK_AT <const> = 33 -- `BYTE_0068960c`: the spark shot's next record.
-- `0x529680`'s records of the parts its end blows off, eight words each from
-- here: the way it flies, its speed and what the speed gains a tick, its
-- rise, the ticks since it last landed, its spin and what the spin gains, and
-- which way up it is. The original keeps them in the table itself, so a
-- second end in one run of the game starts from what the first left there.
local LOOSE <const> = 40
local LOOSE_DIR <const> = 0
local LOOSE_SPEED <const> = 1
local LOOSE_GAIN <const> = 2
local LOOSE_RISE <const> = 3
local LOOSE_TICKS <const> = 4
local LOOSE_SPIN <const> = 5
local LOOSE_SPIN_GAIN <const> = 6
local LOOSE_SIDE <const> = 7

local FLAG_CHARGING <const> = 1
local FLAG_ROCKET <const> = 2
local FLAG_STILL <const> = 4
local FLAG_KILLING <const> = 8

local KIND_SCENE <const> = 0x4000

local KEY_FIRE <const> = 0x40
local KEY_AIM <const> = 0x100
-- `fg_status`: the quake, a voice, a scene's bars, no `Cut_check`, and the
-- rocket launcher held up.
local STATUS_QUAKE <const> = 4
local STATUS_SCENE <const> = 0x110
local STATUS_ROCKET <const> = 0x40000

local RIGHT_CLAW <const> = 10
local LEFT_CLAW <const> = 16

-- `0x529aa8`: the fire `FUN_00481cb0` lights on the body, each `x, y, z` on
-- its part, the size and the part.
local FIRES <const> = {
    { 0, -100, 0, 12288, 5 },
    { -350, -300, 0, 7297, 4 },
    { 390, -200, 400, 5097, 5 },
    { 300, -100, -70, 7197, 4 },
    { 100, 0, 0, 5545, 13 },
    { 600, -200, -250, 9661, 5 },
    { -300, -200, -200, 7515, 5 },
    { -300, -100, 330, 5346, 5 },
    { -150, 300, 280, 5946, 6 },
    { 0, 300, -300, 5946, 12 },
    { 300, 600, 0, 6246, 13 },
    { -70, 800, -200, 6346, 13 },
    { 0, 0, 0, 6137, 8 },
    { -400, -300, 0, 6137, 8 },
}

local function i16(value)
    value = value & 0xFFFF
    return value >= 0x8000 and value - 0x10000 or value
end

local function i32(value)
    value = value & 0xFFFFFFFF
    return value >= 0x80000000 and value - 0x100000000 or value
end

local function i8(value)
    value = value & 0xFF
    return value >= 0x80 and value - 0x100 or value
end

local function abs(value)
    return value < 0 and -value or value
end

local function go(e, one)
    e:routines(1, one, 0, 0)
end

local function sub(e)
    return e:routine(2)
end

local function set_sub(e, two)
    e:set_routine(2, two)
end

local function next_sub(e, by)
    e:set_routine(2, (e:routine(2) + (by or 1)) & 0xFF)
end

local function timer(e, index)
    return i16(e:timer(index))
end

local function has(e, flag)
    return e:var(FLAGS) & flag ~= 0
end

local function set_flag(e, flag)
    e:set_var(FLAGS, e:var(FLAGS) | flag)
end

local function clear_flag(e, flag)
    e:set_var(FLAGS, e:var(FLAGS) & ~flag)
end

-- `Mot_play_sp`: the clip from its start if it isn't playing, the frame's
-- speed, and the step if the clip hasn't ended.
local function mot_play_sp(e, clip, hokan)
    if e:move_no() ~= clip then
        e:clip(clip, 0, hokan)
    end
    e:spd()
    if e:joint(0x1000 // (hokan + 1)) then
        return 1
    end
    e:add_speed_xz()
    return 0
end

-- `Mot_play`: the same without the speed.
local function mot_play(e, clip, hokan, reverse)
    if e:move_no() ~= clip then
        e:clip(clip, 0, hokan)
    end
    return e:joint(0x1000 // (hokan + 1), reverse) and 1 or 0
end

-- `FUN_0047dbb0`, Mr. X's too: the turn to the player, signed.
local function to_player(e)
    local turn = (e:direction_to_player() - e:angle()) & 0xFFF
    if turn > 0x800 then
        turn = turn - 0x1000
    end
    return turn
end

local function player_xz(e)
    local x, _, z = e:player_pos()
    return x, z
end

local function goto_player(e, rate)
    local x, z = player_xz(e)
    e:goto_point(x, z, rate)
end

-- A part's place as `Game_loop`'s draw left it.
local function part_at(e, part)
    local x, y, z = e:drawn_part_point(part, 0, 0, 0)
    if not x then
        return e:pos()
    end
    return x, y, z
end

-- `FUN_00481490`: the blow's damage, and the fall if it kills.
local function hurt_player(e, down)
    if e:pl_life_down(down) & 2 ~= 0 then
        e:pl_set_routine(3, 0, 0, 0)
    end
end

-- `FUN_00481c00`: `Pl_damage`'s stagger, from in front or behind.
local function stagger_player(e)
    e:pl_set_routine(2, e:cdir_player() and 1 or 0, 0, 0)
    e:pl_hold()
end

-- `fg_stop |= 0x1000000`: `Pad_set` takes no input.
local function stop_input(e)
    e:set_flag(2, 7, true)
end

-- `FUN_00481c30`: the blow throws the player, back or round, on its `pSub1`
-- clips.
local function throw_player(e)
    e:pl_set_routine(5, 1, 0, 0)
    if e:cdir_player() then
        e:player_goto_angle(e:angle(), 0x200)
        e:pl_set_routine_at(1, 2)
    else
        e:player_goto_angle((e:angle() - 0x800) & 0xFFF, 0x200)
    end
    e:pl_hold()
end

-- `FUN_00481070`: the sweep of a claw since last tick past the player, once
-- a blow (`Timer0`), with blood where it lands.
local function claw_hit(e, part, from, to, half, reach)
    local old_x, old_z = e:var(HAND_X), e:var(HAND_Z)
    local x, y, z = part_at(e, part)
    e:set_var(HAND_X, i16(x))
    e:set_var(HAND_Z, i16(z))
    local count = e:move_cnt()
    if count < from or count > to then
        return false
    end
    local bx, _, bz = e:pos()
    local now = e:hypot(bx - x, bz - z)
    local before = e:hypot(bx - old_x, bz - old_z)
    if timer(e, 0) ~= 0 or e:distance() >= (now + before + 500 + reach) >> 1 then
        return false
    end
    local low = i16(e:direction(bx, bz, old_x, old_z))
    local high = i16(e:direction(bx, bz, x, z))
    if high < low then
        low, high = high, low
    end
    local span = (high - low) & 0xFFF
    if span > 0x7FF then
        low = low - 0x1000 + span
        span = 0x1000 - span
    end
    local at = (e:direction_to_player() + (half - low)) & 0xFFF
    if at == 0 or at >= span + half * 2 then
        return false
    end
    local px, pz = player_xz(e)
    e:call_effect(0, 6, 0x2800, e:angle(), px, y, pz)
    e:set_timer(0, 1)
    return true
end

-- `FUN_004817e0` with no point: an effect where a part is.
local function part_effect(e, kind, row, size, dir, part)
    local x, y, z = part_at(e, part)
    e:call_effect(kind, row, size, dir, x, y, z)
end

-- State 0, which only a hit it shrugs off can come back to.
local function standing(e)
    if sub(e) == 0 then
        e:clip(5, 10, 0)
        e:joint(0x1000)
    end
end

-- `FUN_00480cc0`: walking after the player, and choosing the next blow.
local function walking(e)
    local turn = to_player(e)
    local off = abs(turn)
    local away = e:distance()
    if away > 0xAF0 then
        e:set_sce_free(3, 1)
    end
    local life = e:player_life()
    if life < 0 then
        go(e, 6)
        return
    end
    local function walk()
        if sub(e) == 0 then
            mot_play_sp(e, 1, 0xF)
            e:goto_dest(0x20)
        end
        e:set_var(LAST_TURN, i8(turn))
    end
    if e:var(TICKS) > 0xDC and off < 300 and away > 0xDAC then
        go(e, 4)
        e:set_var(TICKS, 0)
        return walk()
    end
    if e:var(COOLDOWN) ~= 0 then
        return walk()
    end
    local near = 0x8FC
    if e:rnd() & 0x3F == 1 then
        near = 0xA28
    end
    if life < 0x51 then
        near = 0x76C
    end
    if away < near then
        if life < 0x29 then
            go(e, 3)
            return walk()
        end
        if off < 400 then
            local swing
            if e:var(LAST_TURN) < turn then
                swing = e:rnd() & 3 > 2
            else
                swing = true
            end
            if swing and turn < 0x8C and e:rnd() & 3 < 3 then
                go(e, 2)
            else
                go(e, 3)
            end
            return walk()
        end
    end
    local far = 0x1964
    if e:rnd() & 0x3F == 0x17 then
        far = 0x157C
    end
    if away > far and away < 0x1D4C and off < 300 then
        go(e, 4)
    else
        e:goto_dest(0x20)
    end
    return walk()
end

-- `FUN_00480e80`: the swing of the right claw, which the impale follows
-- when it lands on a player close in front.
local function swing(e)
    local turn = to_player(e)
    local two = sub(e)
    if two == 0 then
        e:set_timer(0, 0)
        e:set_move_cnt(0)
        set_sub(e, 1)
    elseif two == 2 then
        go(e, 1)
        return
    elseif two ~= 1 then
        return
    end
    if claw_hit(e, RIGHT_CLAW, 0xE, 0x13, 200, e:player_at_w()) then
        stagger_player(e)
        e:sound(5)
        e:set_var(COOLDOWN, 0x1E)
        if not has(e, FLAG_KILLING) then
            e:set_var(TICKS, 0)
            hurt_player(e, e:hard_mode() and 0x1E or 0xF)
        end
    end
    next_sub(e, mot_play_sp(e, 2, 0xF))
    goto_player(e, 0x10)
    local close = turn < 300 and turn > -0x96 and e:distance() < 0x708
    if has(e, FLAG_KILLING) then
        stop_input(e)
    end
    if has(e, FLAG_KILLING) and timer(e, 0) ~= 0 and close then
        local bx, _, bz = e:pos()
        e:player_goto_point(bx, bz, 0x80)
        local dx, dz = e:rotate(e:angle(), 100, 200)
        e:player_approach(i16(dx) + bx, i16(dz) + bz, 0x96)
    end
    if e:move_cnt() == 0x14 then
        if timer(e, 0) ~= 0 and e:player_life() >= 0 and close then
            go(e, 5)
        end
        if has(e, FLAG_KILLING) then
            go(e, 5)
        end
    end
end

-- `FUN_00481250`: the slash with both claws, which throws the player, or
-- starts the kill when it takes the last of their life.
local function double_slash(e)
    local two = sub(e)
    if two == 0 then
        e:set_timer(0, 0)
        e:set_move_cnt(0)
        set_sub(e, 1)
    elseif two == 2 then
        go(e, 1)
        return
    elseif two ~= 1 then
        return
    end
    local reach = e:player_at_w() * 3
    e:set_var(HAND_X, i16(e:var(RIGHT_X)))
    e:set_var(HAND_Z, i16(e:var(RIGHT_Z)))
    local right = claw_hit(e, RIGHT_CLAW, 0xF, 0x13, 0xAA, reach)
    local right_x, right_z = e:var(HAND_X), e:var(HAND_Z)
    e:set_var(HAND_X, i16(e:var(LEFT_X)))
    e:set_var(HAND_Z, i16(e:var(LEFT_Z)))
    local left = claw_hit(e, LEFT_CLAW, 0xF, 0x13, 0xAA, reach)
    if right or left then
        hurt_player(e, e:hard_mode() and 0x1E or 0xF)
        e:sound(5)
        e:set_var(TICKS, 0)
        e:set_var(COOLDOWN, 0x30)
        if e:player_life() < 0 then
            set_flag(e, FLAG_KILLING)
            -- `fg_system |= 0x4000100`: a held death's `Die`.
            e:pl_held_kill()
            e:pl_start_die()
            go(e, 7)
            stop_input(e)
            stagger_player(e)
        else
            throw_player(e)
        end
    end
    e:set_var(RIGHT_X, right_x)
    e:set_var(RIGHT_Z, right_z)
    e:set_var(LEFT_X, e:var(HAND_X))
    e:set_var(LEFT_Z, e:var(HAND_Z))
    local count = e:move_cnt()
    if e:player_life() > 0x50 and count > 9 and count < 0xD and e:distance() > 0xB54 then
        go(e, 1)
        return
    end
    if count == 0x1E and timer(e, 0) == 0 then
        goto_player(e, 0x20)
        go(e, 1)
        return
    end
    next_sub(e, mot_play_sp(e, 4, 0xF))
    goto_player(e, 8)
end

-- `FUN_00481610`: the charge, a run at the player that ends in a slash once
-- they are out of its way or it has run its length.
local function charge(e)
    local two = sub(e)
    if two == 0 then
        set_flag(e, FLAG_CHARGING)
        e:set_timer(0, 0)
        e:set_move_cnt(0)
        set_sub(e, 1)
    elseif two ~= 1 then
        return
    end
    local px, pz = player_xz(e)
    if e:move_cnt() < 0x1B and e:goto_ck(px, pz, 700) ~= 0 then
        clear_flag(e, FLAG_CHARGING)
        e:set_move_cnt(0x1B)
        e:set_hokan(0)
        e:spd()
    end
    local count = e:move_cnt()
    if count > 0x15 and count < 0x1A then
        for part = 9, 11 do
            part_effect(e, 1, 6, 0x800, i16(e:angle()), part)
        end
    end
    if mot_play_sp(e, 8, 0xF) ~= 0 then
        clear_flag(e, FLAG_CHARGING)
        go(e, 1)
    end
    if claw_hit(e, RIGHT_CLAW, 0x1B, 0x21, 400, e:player_at_w() * 2) then
        throw_player(e)
        e:sound(5)
        e:set_var(TICKS, 0)
        hurt_player(e, e:hard_mode() and 0x23 or 0xF)
    end
    goto_player(e, e:move_cnt() < 0x14 and 0x40 or 0x10)
end

-- `FUN_00481b50`: the body moves so that the right claw's joint stays where
-- the pose's chain from the root would put it.
local function hold_claw(e)
    local x, _, z = part_at(e, 3)
    local cx, _, cz = e:part_point(3, 0, 0, 0)
    if cx then
        e:add_pos(x - cx, 0, z - cz)
    end
end

-- `FUN_004818a0`: the second slash, and in the kill the impale.
local function impale(e)
    local two = sub(e)
    if two == 0 then
        e:set_timer(0, 0)
        local dx, dz = e:rotate(e:angle(), 900, -180)
        local bx, _, bz = e:pos()
        e:set_var(HOLD_X, i16(dx) + bx)
        e:set_var(HOLD_Z, i16(dz) + bz)
        next_sub(e)
    elseif two == 2 then
        if e:move_cnt() == 0xB then
            e:pl_set_routine(5, 0, 0, 0)
            e:pl_hold()
            -- The original stores the sum as it is; `set_player_angle`
            -- keeps the player's facing to 12 bits.
            e:set_player_angle((e:angle() + 0x800) & 0xFFF)
            e:pl_set_base()
            for part = 8, 11 do
                e:set_part_rgb(part, 0x5050D0)
            end
        end
        e:set_move_no(3)
        if mot_play(e, 3, 3) ~= 0 then
            go(e, has(e, FLAG_KILLING) and 6 or 1)
        end
        if e:move_cnt() < 0xC then
            hold_claw(e)
        else
            e:null_pos_set(0)
        end
        return
    elseif two ~= 1 then
        return
    end
    if claw_hit(e, RIGHT_CLAW, 6, 10, 200, e:player_at_w()) then
        stagger_player(e)
        e:sound(5)
        if not has(e, FLAG_KILLING) then
            hurt_player(e, e:hard_mode() and 0x14 or 10)
        end
    end
    if e:move_cnt() == 0xF and not has(e, FLAG_KILLING) then
        go(e, 1)
        e:set_var(COOLDOWN, 0x1E)
    end
    mot_play_sp(e, 9, 3)
    goto_player(e, 0x20)
    if has(e, FLAG_KILLING) then
        e:player_approach(e:var(HOLD_X), e:var(HOLD_Z), 200)
        if e:move_cnt() == 0x29 then
            e:set_move_cnt(10)
            next_sub(e)
        end
    end
end

-- `FUN_00481d20`: the player is dead; it turns away and walks, a frame on
-- every other draw buffer.
local function walking_off(e)
    local px, pz = player_xz(e)
    local bx, _, bz = e:pos()
    local away = e:direction(px, pz, bx, bz)
    if sub(e) == 0 then
        if e:draw_buffer() ~= 0 then
            mot_play_sp(e, 1, 3)
        end
        e:goto_angle(away, 8)
    end
end

-- `FUN_00481d80`: the kill's start, drawing the player in front of it for
-- the swing.
local function killing(e)
    local two = sub(e)
    if two == 0 then
        e:set_timer(0, 0)
        e:set_timer(1, 0)
        e:set_be_flg(e:be_flg() | 0xA)
        e:pl_or_be_flg(0xA)
        next_sub(e)
    elseif two == 2 then
        e:set_timer(0, e:timer(0) + 1)
        if timer(e, 0) == 0xF then
            go(e, 2)
        end
        e:set_move_cnt(0)
        mot_play(e, 2, 0xF)
        return
    elseif two ~= 1 then
        return
    end
    e:set_timer(0, e:timer(0) + 1)
    if timer(e, 0) == 7 then
        e:set_timer(0, 0)
        next_sub(e)
    end
    local bx, _, bz = e:pos()
    if timer(e, 1) == 0 then
        local dx, dz = e:rotate(e:angle(), 2000, 0)
        local arrived = e:player_approach(i16(dx) + bx, i16(dz) + bz, 400)
        e:set_timer(1, arrived and 1 or 0)
    end
    goto_player(e, 0x100)
    e:player_goto_point(bx, bz, 0x100)
    e:set_move_cnt(0)
    mot_play(e, 2, 0xF)
end

-- `FUN_00481fa0`: off the stage until the room's scene (`Sce_free0`) drops
-- it in, lands it and lets it go.
local function scene(e)
    local two = sub(e)
    if two == 0 then
        e:set_kind(e:kind() | KIND_SCENE)
        e:set_move_cnt(0)
        mot_play_sp(e, 10, 0)
        e:set_timer(0, 0)
        set_sub(e, 1)
        two = 1
    end
    if two == 1 then
        if e:sce_free(0) == 1 then
            e:set_kind(e:kind() & ~KIND_SCENE)
            e:set_move_cnt(1)
            set_sub(e, 2)
            e:set_var(LIGHT, 1)
        end
        return
    elseif two == 2 then
        e:set_move_no(10)
        if e:move_cnt() < 0x10 then
            mot_play_sp(e, 10, 0)
        elseif e:sce_free(0) == 2 then
            set_sub(e, 3)
        end
        return
    elseif two == 3 then
        e:set_move_no(10)
        next_sub(e, mot_play_sp(e, 10, 0))
    elseif two == 4 then
        e:set_timer(0, e:timer(0) + 1)
        if timer(e, 0) > 5 then
            set_sub(e, 5)
        end
    elseif two == 5 then
        mot_play(e, 10, 3, true)
    else
        return
    end
    if e:sce_free(0) == 3 then
        go(e, 1)
    end
end

local NORMAL <const> = {
    [0] = standing,
    [1] = walking,
    [2] = swing,
    [3] = double_slash,
    [4] = charge,
    [5] = impale,
    [6] = walking_off,
    [7] = killing,
    [8] = scene,
}

-- `0x5297d8`: where blood comes from, each `x, y, z` on its part, the turn
-- from its facing and the part: 18 for a hit from in front, then 18 from
-- behind, each in three sixes by where the hit landed.
local BLOOD <const> = {
    [0] = { 200, 600, 100, 0, 1 },
    { 100, 400, 0, 300, 2 },
    { 200, 600, 200, -100, 18 },
    { 200, 200, 0, 400, 19 },
    { 100, 700, 100, -100, 19 },
    { 100, 700, 100, -100, 2 },
    { 200, 0, 300, -200, 0 },
    { 200, 100, 0, 200, 18 },
    { 400, -200, 100, 0, 4 },
    { 500, -400, -100, 200, 4 },
    { 300, 600, 100, -400, 1 },
    { 300, 400, 200, 100, 18 },
    { 500, -100, 300, 0, 1 },
    { 100, 0, 100, -400, 7 },
    { 300, -200, 50, 400, 13 },
    { 300, -300, 150, -200, 4 },
    { 500, -200, -250, 300, 5 },
    { 200, 100, 0, -400, 6 },
    { -200, 500, -150, 1901, 2 },
    { -200, 100, 50, 2601, 2 },
    { -200, 500, -200, 2000, 1 },
    { -300, 300, 0, 1601, 18 },
    { -200, 100, -100, 1601, 18 },
    { -200, 600, 0, 2301, 19 },
    { -300, 400, -300, 2001, 1 },
    { -400, 100, -400, 1901, 0 },
    { -300, -200, 200, 2501, 4 },
    { -300, 100, -300, 1701, 5 },
    { -200, 400, 100, -1499, 7 },
    { -200, 500, -200, -2099, 13 },
    { -200, 100, -100, -2299, 5 },
    { -200, -100, 100, -1799, 5 },
    { -300, -400, -400, -2399, 5 },
    { -300, -400, 400, -1699, 5 },
    { -200, -200, -100, -1999, 7 },
    { -100, -200, -100, -2199, 13 },
}

-- `FUN_00482340`: `count` effects at rows of `BLOOD` drawn from `Rnd`. Flag
-- 2 takes the half for the side the player is on, flag 1 the six of the
-- hit's height (`+0x1d2` as the shot left it, `band * 3 + region`, before
-- `FUN_00482100` writes the reaction there), and flag 4 leaves the effect on
-- the part (`FUN_00468710`);
-- without it the effect is where the part was (`FUN_004817e0`, whose
-- `blood_censor` is taken as 0).
local function blood(e, count, kind, row, size, flags)
    local base, range = 0, 0x24
    if flags & 2 ~= 0 then
        if e:cdir_player() then
            base = 0x12
        end
        range = 0x12
    end
    if flags & 1 ~= 0 then
        range = 6
        base = base + (e:damage_no() % 3) * 6
    end
    for _ = 1, count do
        local point = BLOOD[e:rnd() % range + base]
        local dir = i16(point[4] + e:angle())
        if flags & 4 ~= 0 then
            e:effect(kind, row, size, dir, point[5], point[1], point[2], point[3])
        else
            local x, y, z = e:drawn_part_point(point[5], point[1], point[2], point[3])
            if not x then
                x, y, z = e:pos()
            end
            e:call_effect(kind, row, size, dir, i16(x), i16(y), i16(z))
        end
    end
end

-- `FUN_00482450`, the sub-machine gun's (and 0x12's) blood, which `+0x220`
-- keeps calling each tick after the hit: a drop at once, then one more on
-- each of the `+0x228` counts 4, 7 and 10 while fire is held, placed by the
-- hit it began with. At 10 it stops calling itself; a hit by any weapon
-- while it runs sets the count back to 0, so it draws its first drop again.
local function bleed_smg(e)
    local count = e:var(BLEED_COUNT)
    if count == 0 then
        e:set_var(SMG_HEIGHT, e:damage_no())
        blood(e, 1, 0, 6, 0x2000, 3)
        e:set_var(BLEEDING, 0xF)
        e:set_var(BLEED_COUNT, 1)
        return
    end
    if count == 4 or count == 7 or count == 10 then
        local reaction = e:damage_no()
        e:set_damage_no(e:var(SMG_HEIGHT))
        if e:key() & 0x40 ~= 0 then
            blood(e, 1, 0, 6, 0x1800, 3)
        end
        e:set_damage_no(reaction)
        if count == 10 then
            e:set_var(BLEEDING, 0)
        end
    end
    e:set_var(BLEED_COUNT, (count + 1) & 0xFF)
end

-- `0x529988`: where the spark shot's sparks go, a tick each, by
-- `BYTE_0068960c`'s place in its 24 records: the point on the part and the
-- part. The records missing here have `+10`'s bit 2, which skips them; none
-- has bit 1, which would go on to the next in the same tick.
local SPARK_POINTS <const> = {
    [2] = { 600, -500, -400, 5 },
    [4] = { 100, -200, 0, 13 },
    [6] = { 100, -300, 0, 2 },
    [9] = { -400, 0, -200, 5 },
    [11] = { 0, 500, 0, 19 },
    [15] = { 0, 0, 300, 6 },
    [17] = { -100, -100, -200, 14 },
    [20] = { 300, -300, 200, 4 },
    [22] = { -400, -200, 100, 8 },
}

-- `FUN_00482540`, the spark shot's sparks (kind 6, size `Rnd * 2 + 0x1400`)
-- on the parts' `Workm`, which `+0x220` keeps calling each tick after the
-- hit: the first call only sets it going from the first record, then one
-- record a tick until `+0x228` reaches 0x15.
local function sparks(e)
    local count = e:var(BLEED_COUNT)
    if count == 0 then
        e:set_var(SPARK_AT, 0)
        e:set_var(BLEEDING, 0xE)
        e:set_var(BLEED_COUNT, 1)
        return
    end
    local at = e:var(SPARK_AT)
    local point = SPARK_POINTS[at]
    if point then
        e:effect(6, 0, e:rnd() * 2 + 0x1400, 0, point[4], point[1], point[2], point[3])
    end
    e:set_var(SPARK_AT, (at + 1) % 24)
    if count == 0x15 then
        e:set_var(BLEEDING, 0)
        e:set_var(BLEED_COUNT, 0x16)
        return
    end
    e:set_var(BLEED_COUNT, (count + 1) & 0xFF)
end

-- `+0x220`'s callbacks, by the weapon that set them.
local BLEEDS <const> = { [0xE] = sparks, [0xF] = bleed_smg }

-- `FUN_004822f0`: one hit in `n`, at a random place among them. The counts
-- are the executable's own words, 0 until the first hit of a session, which
-- neither flinches nor draws.
local function flinch_ck(e, n, count_var, bits_var)
    local count = e:var(count_var) & 0xFFFFFFFF
    local left = (count - 1) & 0xFFFFFFFF
    if count > 0x20 or left == 0 then
        e:set_var(count_var, n)
        e:set_var(bits_var, i32(0x80000000 >> (e:rnd() % n)))
    else
        e:set_var(count_var, i32(left))
    end
    local bits = e:var(bits_var) & 0xFFFFFFFF
    e:set_var(bits_var, i32(bits << 1))
    return bits & 0x80000000 ~= 0
end

-- `FUN_00482100`: the blood each weapon draws, and whether the hit makes it
-- flinch: never during the charge's run, nor from the handguns, the flame
-- rounds, the bowgun or the sub-machine gun. It leaves how the tyrant takes
-- the hit in `+0x1d2` (`REACTIONS`), over where the shot landed.
local function bleed(e)
    e:set_var(TICKS, 0)
    e:set_var(BLEED_COUNT, 0)
    local weapon = e:var(WEAPON)
    -- 0: one hit in four flinches; 1: none does; 2: one in three.
    local class = 0
    if weapon == 2 or weapon == 3 or weapon == 4 then
        blood(e, 1, 0, 6, 0x2000, 3)
        class = 1
    elseif weapon == 5 or weapon == 6 or weapon == 0xD then
        blood(e, 1, 0, 6, 0x2000, 3)
    elseif weapon == 7 then
        blood(e, 4, 0, 6, 0x2400, 3)
        blood(e, 2, 0, 6, 0x2300, 2)
        class = 2
    elseif weapon == 8 then
        blood(e, 4, 0, 6, 0x2600, 3)
        blood(e, 4, 0, 6, 0x2500, 2)
        class = 2
    elseif weapon == 9 then
        blood(e, 3, 4, 6, 0x1100, 7)
        class = 2
    elseif weapon == 0xA then
        blood(e, 5, 4, 6, 0x1100, 7)
        class = 1
    elseif weapon == 0xB then
        blood(e, 3, 4, 9, 0x1100, 7)
        class = 2
    elseif weapon == 0xC then
        class = 1
    elseif weapon == 0xE then
        sparks(e)
        class = 2
    elseif weapon == 0xF then
        bleed_smg(e)
        class = 1
    elseif weapon == 0x12 then
        bleed_smg(e)
    end
    local flinches = false
    if not has(e, FLAG_CHARGING) then
        if class == 0 then
            flinches = flinch_ck(e, 4, FLINCH_FOUR, FLINCH_FOUR_BITS)
        elseif class == 2 then
            flinches = flinch_ck(e, 3, FLINCH_THREE, FLINCH_THREE_BITS)
        end
    end
    if not flinches then
        e:set_damage_no(0)
    elseif e:damage_flg() & 0x20 == 0 then
        e:set_damage_no(1)
    else
        e:set_damage_no(2)
    end
end

-- Reaction 0 (`0x482630`): it takes the hit and goes on with what it was
-- doing, or walks if that wasn't a move.
local function carry_on(e)
    e:restore_routine()
    if e:routine(0) ~= 1 then
        go(e, 1)
        return
    end
    local normal = NORMAL[e:routine(1)]
    if normal then
        normal(e)
    end
end

-- Reaction 1 (`0x482660`): a flinch from in front, one of two clips, still
-- turning to the player.
local function flinch(e)
    local three = e:routine(3)
    if three == 0 then
        e:set_routine(3, 1)
        e:set_timer(0, e:rnd() & 1)
    elseif three == 2 then
        go(e, 1)
        return
    elseif three ~= 1 then
        return
    end
    local ended = mot_play_sp(e, timer(e, 0) + 6, 3)
    e:set_routine(3, (e:routine(3) + ended) & 0xFF)
    goto_player(e, 8)
end

-- Reaction 2 (`0x4826d0`): a flinch from a hit in the back.
local function flinch_back(e)
    local three = e:routine(3)
    if three == 0 then
        e:set_routine(3, mot_play_sp(e, 5, 0xF))
    elseif three == 1 then
        go(e, 1)
    end
end

local REACTIONS <const> = { [0] = carry_on, flinch, flinch_back }

-- `FUN_004820c0`: a hit. The engine sets `Routine_0` 2 with the weapon in
-- `Routine_1`.
local function hurt(e)
    if e:routine(1) ~= 0xFF then
        e:set_var(WEAPON, e:routine(1))
        e:set_routine(1, 0xFF)
        bleed(e)
    end
    local reaction = REACTIONS[e:damage_no()]
    if reaction then
        reaction(e)
    end
end

-- `FUN_00481f30`: its fire lights the cut, flickering with the draw buffer.
local function glow(e)
    local x, y, z = e:pos()
    if e:draw_buffer() == 0 then
        e:light_cut(2, x, y - 0x1194, z, 7000, 0xAA, 0x46, 0)
    else
        e:light_cut(2, x, y - 0x1194, z, 10000, 200, 0x5F, 0)
    end
end

-- `FUN_004814b0`: the heart on part 5 beats, its morph's weight up over ten
-- ticks and down over ten.
local function heartbeat(e)
    local step = e:var(PULSE)
    local count = e:var(PULSE_COUNT)
    local function weight()
        return i16((count * count * 0x800) // 100)
    end
    if step == 0 then
        count = 0
        step = 1
    end
    if step == 1 or step == 3 then
        e:morph(5, step == 1 and weight() or i16(0x1000 - weight()))
        count = count + 1
        if count == 10 then
            step = step + 1
        end
    elseif step == 2 or step == 4 then
        local down = step == 2
        count = count - 1
        if count == 0 then
            step = down and 3 or 1
        end
        e:morph(5, down and i16(0x1000 - weight()) or weight())
    end
    e:set_var(PULSE, step)
    e:set_var(PULSE_COUNT, count)
end

-- `FUN_00480ad0`.
local function init(e)
    e:routines(1, 8, 0, 0)
    e:clip(0, 0, 0)
    e:joint(0x1000)
    e:set_damage_flg(0)
    e:set_sce_flg(0)
    e:set_be_flg(e:be_flg() | 0x1C000000)
    -- 250 with `fg_system`'s `0x20` (`0x529b7c`), 200 without (`0x529b7e`).
    local life = 20000 + (e:easy() and 250 or 200)
    if e:hard_mode() then
        life = life + 1
    end
    e:set_life(life)
    e:set_var(FLAGS, FLAG_ROCKET)
    e:set_var(PULSE, 0)
    e:set_var(COOLDOWN, 0)
    e:set_var(TICKS, 0)
    e:set_var(LIGHT, 0)
    for index = 0, 3 do
        e:set_sce_free(index, 0)
    end
    e:set_body_box(-1800, 1000, 1800, 1000)
    e:set_body_ofs_x(0)
    -- `Esp_call2`: each has an id, which its end puts out.
    for index, fire in ipairs(FIRES) do
        e:light_flame(fire[4], fire[5], fire[1], fire[2], fire[3], 0x8F + index)
    end
end

-- C's division, toward 0.
local function div(value, by)
    local quotient = value // by
    if quotient < 0 and quotient * by ~= value then
        quotient = quotient + 1
    end
    return quotient
end

-- `0x529680`: the parts that fly off whole, and whether each smokes where it
-- lies.
local LOOSE_PARTS <const> = {
    { 1, true }, { 2, true }, { 4, true }, { 6, true }, { 8, false },
    { 9, false }, { 10, false }, { 11, false }, { 12, true }, { 14, true },
    { 15, false }, { 16, false }, { 17, false }, { 18, false }, { 19, false },
}
-- The parts that burst (`FUN_00483310`).
local BURST_PARTS <const> = { 0, 3, 5, 7, 0xD, 0x14 }

local function loose(e, index, field)
    return e:var(LOOSE + (index - 1) * 8 + field)
end

local function set_loose(e, index, field, value)
    e:set_var(LOOSE + (index - 1) * 8 + field, i16(value))
end

-- Whether a part lies on its other side (`+0x6c` in the second or third
-- quarter).
local function lies_over(spin)
    return spin >= 0x400 and spin <= 0xBFF
end

-- `FUN_00482ea0`: the parts leave the skeleton, each with its own draws.
-- `Rnd` starts again from `0x2de4`, and nothing puts back what it held.
local function scatter(e)
    e:set_rnd(0x2DE4)
    for index, record in ipairs(LOOSE_PARTS) do
        local part = record[1]
        local x, y, z, rx, ry, rz = e:loose_part(part)
        set_loose(e, index, LOOSE_DIR, e:rnd() << 4)
        set_loose(e, index, LOOSE_SPEED, 200 + div(i8(e:rnd()), 2))
        set_loose(e, index, LOOSE_GAIN, 0)
        set_loose(e, index, LOOSE_RISE, -200 + i8(e:rnd()))
        set_loose(e, index, LOOSE_SPIN, i8(e:rnd()) * 2)
        set_loose(e, index, LOOSE_SPIN_GAIN, 0)
        rz = rz & 0xFFF
        e:set_loose_part(part, x, y, z, rx, ry, rz)
        set_loose(e, index, LOOSE_SIDE, lies_over(rz) and 1 or 0)
        set_loose(e, index, LOOSE_TICKS, 0)
    end
end

-- `FUN_00482fa0`: each part falls, bounces off the floor at a twenty-eighth
-- of its fall and a twentieth of its speed, and spins until it lies flat.
local function fall(e)
    for index, record in ipairs(LOOSE_PARTS) do
        local part = record[1]
        local x, y, z, rx, ry, rz = e:loose_part(part)
        local ticks = i16(loose(e, index, LOOSE_TICKS) + 1)
        set_loose(e, index, LOOSE_TICKS, ticks)
        local gain = div(ticks * ticks * 0x62, 0x14) + div((ticks * -0x62 + 0x62) * (ticks - 1), 0x14)
        local rise = i16(gain + loose(e, index, LOOSE_RISE))
        set_loose(e, index, LOOSE_RISE, rise)
        if y >= 0 then
            set_loose(e, index, LOOSE_SPEED, div(loose(e, index, LOOSE_SPEED), 0x14))
            rise = div(rise, -28)
            set_loose(e, index, LOOSE_RISE, rise)
            y = 0
            set_loose(e, index, LOOSE_TICKS, 0)
            rz = rz & 0xFFF
            local over = rz < 0x400 or (rz < 0xC00 and rz > 0x800)
            set_loose(e, index, LOOSE_SPIN_GAIN, over and 10 or -10)
        end
        local spin = loose(e, index, LOOSE_SPIN)
        local spin_gain = loose(e, index, LOOSE_SPIN_GAIN)
        rz = (rz + spin) & 0xFFF
        spin = i16(spin + spin_gain)
        local side = lies_over(rz) and 1 or 0
        if spin_gain == 0 then
            set_loose(e, index, LOOSE_SIDE, side)
        elseif side ~= loose(e, index, LOOSE_SIDE) then
            spin = div(spin, -20)
        end
        if spin < 10 and ((rz > 0x3F6 and rz < 0x40A) or (rz > 0xBF6 and rz < 0xC0A)) then
            spin = 0
            set_loose(e, index, LOOSE_SPIN_GAIN, 0)
        end
        set_loose(e, index, LOOSE_SPIN, spin)
        local speed = loose(e, index, LOOSE_SPEED)
        local dx, dz = e:rotate(loose(e, index, LOOSE_DIR) + e:angle(), speed, 0)
        e:set_loose_part(part, x + dx, y + rise, z + dz, rx, ry, rz)
        set_loose(e, index, LOOSE_SPEED, speed + loose(e, index, LOOSE_GAIN))
    end
end

-- `FUN_004831c0`: smoke from the parts that have it.
local function smoke(e)
    for _, record in ipairs(LOOSE_PARTS) do
        if record[2] then
            e:effect(4, 0xE, 0x2000, e:rnd() << 4, record[1], 0, 0, 0)
        end
    end
end

-- `FUN_00483240`: the parts go from the stage of its end to where it stood,
-- dark; one that would lie in a wall is gone (`Be_flg = 0`).
local function settle(e)
    local by_x = e:var(DIED_X) + 0x38D3
    local by_z = e:var(DIED_Z) + 0x392C
    for _, record in ipairs(LOOSE_PARTS) do
        local part = record[1]
        local x, y, z, rx, ry, rz = e:loose_part(part)
        x, z = x + by_x, z + by_z
        e:set_loose_part(part, x, y, z, rx, ry, rz)
        if e:wall_at(x, 0, z) then
            e:drop_part(part)
        end
        e:set_part_rgb(part, 0x404040)
    end
end

-- `FUN_00483380`: the player `away` in front of it, facing it but for 50.
local function place_player(e, away)
    local x, _, z = e:pos()
    x, z = i16(x), i16(z)
    local dx, dz = e:rotate(e:angle(), away, 0)
    local px, pz = i16(dx + x), i16(dz + z)
    e:set_player_xz(px, pz)
    e:set_player_angle(e:direction(px, pz, x, z) - 0x32)
end

-- One of the three views of the rocket's flight: a rocket from the
-- launcher's muzzle on the view's second tick, and `Esp_move` stopped
-- (`fg_stop`'s `0x10000000`) on `still`.
local function flight(e, kind, row, group, still, length)
    local count = timer(e, 0)
    if count == 1 then
        e:player_part_effect(kind, row, 0x1000, 0, 11, 600, 0, 400, group)
        e:se_on(0x1000001, true)
    end
    if count == still then
        e:set_flag(2, 3, true)
    end
    count = count + 1
    e:set_timer(0, count)
    return count == length
end

-- The next view (`Cut_change`), with the last one's rocket and smoke gone.
local function next_view(e, group, cut, away)
    e:set_flag(2, 3, false)
    e:kill_effects(3, 10)
    e:kill_effect_group(group)
    e:cut_change(cut)
    e:cut_load()
    place_player(e, away)
    e:set_timer(0, 0)
    next_sub(e)
end

-- `0x482720`, `Routine_0` 3: the rocket that ends it. The room's script
-- (`main_0F`, `main_10`) steps `Sce_free1` through it.
local function ending(e)
    local step = sub(e)
    if step == 0 then
        set_flag(e, FLAG_STILL)
        e:set_damage_cnt(e:damage_cnt() | 0x80)
        e:set_be_flg(e:be_flg() | 10)
        local x, y, z = e:pos()
        e:set_var(DIED_X, i16(x))
        e:set_var(DIED_Z, i16(z))
        e:set_pos(-14547, y, -14636)
        e:set_angle(0x598)
        e:set_timer(1, 0)
        e:set_timer(2, 0)
        e:clip(5, 10, 0)
        e:joint(0x1000)
        -- `fg_stop |= 0x81000000`: neither `Player_move` nor the pad.
        e:set_flag(2, 0, true)
        stop_input(e)
        local px, _, pz = e:player_pos()
        e:set_var(PL_X, i16(px))
        e:set_var(PL_Z, i16(pz))
        e:set_var(PL_DIR, e:player_angle())
        e:set_var(PL_CUT, e:cut())
        e:set_status(STATUS_SCENE)
        e:set_player_pos(-19025, 200, -20861)
        e:set_player_angle(0x1151)
        e:cut_change(0xB)
        e:cut_load()
        e:set_sce_free(1, 1)
        e:set_timer(0, 0)
        next_sub(e)
        step = 1
    end
    if step == 1 then
        -- The player fires once let go, and keeps the aim after; the rocket
        -- itself is gone six ticks on.
        if timer(e, 1) == 0 then
            e:force_key(KEY_AIM | KEY_FIRE)
            e:set_timer(2, 1)
        else
            e:force_key(KEY_AIM)
        end
        if e:timer(2) == 8 then
            e:kill_effects(2, 0xD)
        end
        if i8(e:timer(2)) > 0 then
            e:set_timer(2, e:timer(2) + 1)
        end
        local scene = e:sce_free(1)
        if scene == 2 then
            e:set_timer(1, 1)
            e:set_flag(2, 0, false)
        elseif scene == 3 then
            e:set_flag(2, 0, true)
            e:cut_change(8)
            e:pl_or_be_flg(0x80400)
            e:cut_load()
            place_player(e, 10000)
            e:set_timer(0, 0)
            next_sub(e)
            step = 2
        else
            return
        end
        if scene == 2 then
            return
        end
    end
    if step == 2 then
        if flight(e, 2, 0xD, 0x80, 0xF, 0x28) then
            next_sub(e)
        end
        return
    end
    if step == 3 then
        next_view(e, 0x80, 9, 5000)
        step = 4
    end
    if step == 4 then
        if flight(e, 2, 0xD, 0x81, 7, 0x20) then
            next_sub(e)
        end
        return
    end
    if step == 5 then
        next_view(e, 0x81, 10, 3000)
        step = 6
    end
    if step == 6 then
        if flight(e, 0x27, 0xA, 0x82, nil, 10) then
            next_sub(e)
            e:kill_effect_group(0x82)
        end
        return
    end
    if step == 7 then
        e:kill_effect_group(0x82)
        e:set_status(STATUS_QUAKE)
        local x, _, z = e:pos()
        e:set_be_flg(e:be_flg() | 0x400)
        e:call_effect(3, 0x1F, 0x5000, 0, x, -1800, z)
        e:se_on(0x10A0001)
        e:se_on(0x20F0001)
        for group = 0x90, 0x9E do
            e:kill_effect_group(group)
        end
        e:xa_play(3)
        scatter(e)
        for _, part in ipairs(BURST_PARTS) do
            e:blow_part(part, e:angle() + 0x800, 0, -10, 0, 0x202038, 0)
        end
        e:set_kind(e:kind() | KIND_SCENE)
        e:set_timer(0, 0)
        next_sub(e)
        step = 8
    end
    if step == 8 then
        fall(e)
        local count = timer(e, 0)
        e:set_timer(0, count + 1)
        if count < 0xE then
            local x, _, z = e:pos()
            local fx = i8(e:rnd()) * 0x14 + i16(x)
            local fy = (i8(e:rnd()) - 0x7D) * 0x14
            local fz = i8(e:rnd()) * 0x14 + i16(z)
            e:call_effect(3, 0x1F, 0x5000, 0, fx, fy, fz)
        end
        if count + 1 == 0x10 then
            e:clear_status(STATUS_QUAKE)
            -- `Be_flg = 0`: gone, and out of `Parts_down`'s hands.
            for _, part in ipairs(BURST_PARTS) do
                e:drop_part(part)
            end
            smoke(e)
        end
        if count + 1 > 0x4F then
            e:set_died()
            e:set_player_pos(e:var(PL_X), 0, e:var(PL_Z))
            e:set_player_angle(e:var(PL_DIR))
            e:set_var(LIGHT, 0)
            next_sub(e)
        end
        return
    end
    if step == 9 and e:sce_free(1) == 4 then
        settle(e)
        local _, y = e:pos()
        e:set_pos(e:var(DIED_X), y, e:var(DIED_Z))
        e:cut_change(e:var(PL_CUT))
        -- `fg_stop &= 0x7effffff`.
        e:set_flag(2, 0, false)
        e:set_flag(2, 7, false)
        e:pl_clear_be_flg(0x80400)
        e:cut_load()
        next_sub(e)
    end
end

local function routine_word(e)
    return e:routine(0) | e:routine(1) << 8 | e:routine(2) << 16
end

function update(e)
    -- With the rocket launcher in the player's hands no shot finds it
    -- (`Damage_cnt`'s `0x80`).
    local count = e:damage_cnt()
    e:set_damage_cnt(e:weapon() == 0x11 and count | 0x80 or count & 0x7F)
    -- The rocket launcher held up with a rocket in it (`Tama_ck_i`), the
    -- tyrant within 300 of the aim and the fire down: its end, and the fire
    -- is taken from `Key` before `Player_move` reads it.
    if has(e, FLAG_ROCKET) and e:status(STATUS_ROCKET) and e:loaded() then
        e:clear_status(STATUS_ROCKET)
        if e:kind() & KIND_SCENE == 0 then
            local x, _, z = e:pos()
            local px, _, pz = e:player_pos()
            local off = (e:direction(i16(px), i16(pz), i16(x), i16(z)) - e:player_angle()) & 0xFFF
            if off > 0x800 then
                off = off - 0x1000
            end
            if e:key() & KEY_FIRE ~= 0 and abs(off) < 300 then
                e:routines(3, 0, 0, 0)
                e:force_key(0, KEY_FIRE)
            end
        end
    end
    e:set_sce_free(3, 0)
    local zero = e:routine(0)
    if zero == 0 then
        init(e)
    elseif zero == 1 then
        local normal = NORMAL[e:routine(1)]
        if normal then
            normal(e)
        end
        -- `Mot_play_init`: a new state starts its clip afresh.
        local now = routine_word(e)
        if now ~= e:var(TMP) then
            e:set_move_no(0xFF)
        end
        e:set_var(TMP, now)
    elseif zero == 2 then
        hurt(e)
    elseif zero == 3 then
        ending(e)
    end
    if not has(e, FLAG_STILL) then
        heartbeat(e)
    end
    if e:var(LIGHT) ~= 0 then
        glow(e)
    end
    e:seq_sound()
    local bleeding = BLEEDS[e:var(BLEEDING)]
    if bleeding then
        bleeding(e)
    end
    if e:life() < 20000 then
        e:set_sce_free(2, 1)
    end
    if e:life() < 10000 then
        e:set_life(10000)
    end
    local cooldown = i8(e:var(COOLDOWN))
    if cooldown > 0 then
        e:set_var(COOLDOWN, cooldown - 1)
    end
    e:set_var(TICKS, (e:var(TICKS) + 1) & 0xFFFF)
end
