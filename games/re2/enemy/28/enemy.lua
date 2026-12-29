-- The G adult, `Em_28` (entity id 0x28): the grown G of room 303 and 309 in
-- scenario A, which spits the G embryos (`Em_27`) and bites.
--
-- `Em_28` (0x476ef0) runs `Root_ck` toward the player, counts `Damage_cnt` and
-- its own counters down, runs `Routine_0` from `funcs_476F4F` (0x5289d8): 0 is
-- the init (`FUN_004771d0`), 1 the move (`FUN_00477870`), 2 the hit
-- (`FUN_00479b00`), 3 the death (`FUN_0047b5b0`) and 4 the rest of a hit
-- (`FUN_0047bc80`). Then it counts its timers down, draws `Rnd` twice for the
-- eye's next target when the frame asks for a sound (`Now_seq` `0x8000000`),
-- animates the eye, runs the wobble (`Routine_3`'s 1), the spark trail
-- (`FUN_004797a0`) and the death's break-up (`FUN_0047ab00`), turns the neck,
-- and plays the frame's sound. The engine then runs `Oba_set_ofs`, places
-- `Atd[1]` and `Atd[2]` on parts 3 and 0x12, and runs `Oba_ck_hit` and
-- `Sca_ck_em` (`0x400`).
--
-- `FUN_00477870` switches on `Type`: 0 is the adult proper, which chooses its
-- state with a pre (`funcs_47789B`, 0x528a40: 0, 1 and 9 have one) and runs
-- the state from `funcs_4778B2` (0x528a68). The init gives a `Type` 1 the
-- state 1 and `Type` 0 (the room's other adult, with `Routine_3`'s 1 set), and
-- a `Type` 0 `Type`'s `0x4000` and the birth (state 8).
--
-- Nothing reaches `Routine_0` 4 (`FUN_0047bc80`) or `FUN_00477870`'s `Type`
-- 1 (0x4778c0, the only other), which the init has made a 0: both call through
-- tables (0x689588, 0x68955c) that nothing in the game writes.
--
-- The colours and masks of the parts (the birth's, the death's and the
-- break-up's) are the trace's `zp`. The neck's turn is a third of
-- `Rot_neck_em_n`'s on each of parts 2 to 4 (`Neck::apply`); the wobble
-- places every part (`FUN_004e0070`) as well as part 1's children.

local eyes = require("/lib/eyes")

local COOL <const> = 0 -- `+0x218`: the wait before it spits again.
local COUNT <const> = 1 -- `+0x21a`: the ticks it has been turned away from the player.
local WAIT <const> = 2 -- `+0x21c`: a wait the states set and `FUN_004779a0` counts down.
local LOCK <const> = 3 -- `+0x21d`: counts down every tick; a bite waits on it.
local B21E <const> = 4 -- `+0x21e`.
local B21F <const> = 5 -- `+0x21f`: bit 1 the wobble, 0x10 and 0x20 the states 0x16 and 2's.
local MARK <const> = 6 -- `+0x220` (`Id`): at least 1 once the adult is hurt.
local HURT <const> = 7 -- `+0x222` (`At_obj_no`): the hurt marker, `0x82` while a move goes on.
local SINGLE <const> = 8 -- `+0x228`: counts down.
local PHASE <const> = 9 -- `+0x221` (`Sc_id`): where the wobble is in its table.
local SWAY <const> = 10 -- Part 1's morph weight, which the wobble moves about.
local BRK <const> = 11 -- Part 9's `Free[0]` (`+0x98`): where the break-up is.
local BRK_CNT <const> = 12 -- Part 9's `Timer1` (`+0x79`).
local BRK_N <const> = 13 -- Part 9's `Timer2` (`+0x7a`).
local BRK_T0 <const> = 14 -- Part 9's `Timer0` (`+0x84`).
local FLAG223 <const> = 18 -- `+0x223`: the magnum's trail, 1 to start it and 2 while it runs.
local TRAIL <const> = 23 -- `+0x224`: the spray the trail is at.
local TRAIL_DIR <const> = 24 -- `+0x226`: the way it was sprayed.
local SWELL <const> = 25 -- Part 1's second morph weight, once the death moves it.
local SWOLLEN <const> = 26 -- 1 once `SWELL` holds the weight.
local SHRINK <const> = 27 -- The ticks the death's boxes have shrunk.
local WEIGHTED <const> = 28 -- 1 once `SWAY` holds part 1's first morph weight.
-- `Kage_work_set`'s size, both ways, and colour.
local SHADOW <const> = 0x514
local SHADOW_RGB <const> = 0x808080
local STAIN <const> = 29 -- How many times the death has grown the shadow.
-- The eye's pupil (0x689550 and the globals after it).
local PUPIL <const> = 30

-- Part 1, the body, whose pupil is on these triangles and quads of it
-- (`Em28_eye`, `0x47bce0`), and how far it looks: the most and the least
-- down, then across.
local EYE_PART <const> = 1
local PUPIL_TRIANGLES <const> = {
    0xC, 0x30, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3F, 0x92, 0x93, 0x9A, 0x9E,
}
local PUPIL_QUADS <const> = { 1, 9, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A }
local PUPIL_EDGES <const> = { 3, -3, 15, -15 }

-- The parts under the flags of `Be_flg` that have the draw read their sizes
-- (`e:size_parts`): 0x400, 0x2000 and 0x800.
local OWN <const> = 0x400
local SQUASHED <const> = 0x2000
local PLACED <const> = 0x800

local function bits(first, last)
    return (1 << last + 1) - (1 << first)
end

-- The sizes of the parts the birth grows, and the ones of them that are
-- placed by their parent's.
local BIRTH_SIZES <const> = {
    { 2, 4, 0, 0x1000, 0x1000 },
    { 9, 0xF, 0x1000, 0, 0x1000 },
    { 0x10, 0x11, 0x400, 0xC00, 0x400 },
    { 0x12, 0x16, 0x800, 0xC00, 0x800 },
}
local BIRTH_PLACED <const> = bits(3, 4) | bits(10, 12) | bits(0xE, 0xF) | bits(0x11, 0x16)

-- The birth's parts: 0xd to 0xf and 4 aren't drawn (`Be_flg`'s `0x4000`)
-- until it grows them, and the parts that grow start tinted (`Poly_rgb`
-- 0x608060) and brighten back to 0x808080.
local BIRTH_UNSEEN <const> = 1 << 4 | 1 << 0xD | 1 << 0xE | 1 << 0xF
local BIRTH_TINTED <const> = { 2, 4, 9, 10, 11, 12, 13, 14, 15, 16, 17 }
local BIRTH_TINT <const> = 0x608060

-- `BYTE_005289f8`: the wobble's sine, as signed bytes.
local WOBBLE <const> = {
    [0] = 12, 23, 35, 43, 51, 60, 66, 71, 75, 79, 82, 86, 89, 92, 94, 96, 97, 98, 99, 100,
    99, 98, 97, 96, 94, 92, 89, 87, 85, 83, 80, 78, 75, 72, 68, 65, 62, 58, 54, 49,
    44, 39, 34, 29, 24, 19, 13, 7, 0, -6, -15, -11, -26, -30, -32, -34, -35, -35, -34, -31,
    -25, -20, -10, 0,
}

local LIFE <const> = 600
local LIFE_EASY <const> = 400
local LIFE_HARD <const> = 1000

local function i8(value)
    value = value & 0xFF
    return value >= 0x80 and value - 0x100 or value
end

local function i16(value)
    value = value & 0xFFFF
    return value >= 0x8000 and value - 0x10000 or value
end

-- Somewhere else for the eye to look (`DWORD_00689558`'s last two bytes): a
-- draw for down, then one for across.
local function aim(e)
    local down = 3 - e:rnd() % 6
    eyes.look(e, PUPIL, down, 15 - e:rnd() % 30)
end

-- `Goto00_ck` at the player.
local function face(e, rate)
    local px, _, pz = e:player_pos()
    return e:goto_ck(px, pz, rate)
end

-- `Goto00` at the player.
local function turn_to_player(e, rate)
    local px, _, pz = e:player_pos()
    e:goto_point(px, pz, rate)
end

-- Part 1's first morph weight: the model's until the birth sets it.
local function weight(e)
    if e:var(WEIGHTED) ~= 0 then
        return e:var(SWAY)
    end
    local first = e:morph_weights(1)
    return first or 0
end

local function set_weight(e, value)
    e:set_var(WEIGHTED, 1)
    e:set_var(SWAY, i16(value))
end

-- Part 1's second morph weight (`pSa_dat_head[4]`), which the death swells:
-- the model's until the birth or the death first sets it.
local function swell(e)
    if e:var(SWOLLEN) ~= 0 then
        return e:var(SWELL)
    end
    local _, weight = e:morph_weights(1)
    return weight or 0
end

local function set_swell(e, weight)
    e:set_var(SWOLLEN, 1)
    e:set_var(SWELL, i16(weight))
end

-- `FUN_004771d0`.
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
    e:set_neck_flags(0)
    e:set_be_flg(e:be_flg() | 0x400000)
    -- Part 2 isn't drawn (`0x4774fb`).
    e:set_unseen_parts(e:unseen_parts() | 1 << 2)
    e:set_var(COOL, 10)
    e:set_var(COUNT, 0)
    e:set_var(WAIT, (e:rnd() >> 1) + 0x78)
    e:set_var(LOCK, 0)
    e:set_var(B21E, 0)
    e:set_var(B21F, 0)
    e:set_var(MARK, 6)
    e:set_var(HURT, 0)
    e:set_var(SINGLE, 0)
    e:set_var(PHASE, 0)
    e:set_var(SWAY, 0)
    eyes.reset(e, PUPIL, false)
    -- `Atd[0]` to `Atd[2]`: 0x514 (800 for the others) wide, 1500 high from
    -- -1500; `Eff_at_r` 800 and `nOba` 3.
    e:set_atd(0, 0, -1500, 0x514, 1500, 0x514)
    e:set_be_flg(e:be_flg() | 0xC000000)
    e:clip(1, 0, 0)
    e:joint(0x100)
    e:set_be_flg(e:be_flg() | 4)
    local low = e:kind() & 0xFFF
    if low == 1 then
        e:set_var(B21F, e:var(B21F) | 1)
        e:set_routine(1, 1)
        e:set_kind(0)
        return
    end
    -- The body the adult is born from: part 1's first weight full, the
    -- curled clip 0xc's first frame, and the parts it grows out at their
    -- first sizes.
    e:set_kind(e:kind() | 0x4000)
    set_weight(e, 0x1000)
    set_swell(e, 0)
    e:morph(1, 0x1000, 0)
    e:morph_all(1, 0x1000, 0)
    e:clip(0xC, 0, 0)
    e:joint(0x100, true)
    e:set_routine(1, 8)
    for _, row in ipairs(BIRTH_SIZES) do
        local first, last, x, y, z = table.unpack(row)
        for part = first, last do
            e:set_part_size(part, x, y, z)
        end
        e:size_parts(OWN, bits(first, last), true)
    end
    e:size_parts(PLACED, BIRTH_PLACED, true)
    e:set_neck_flags(e:neck_flags() | 2)
end

-- `FUN_004778f0`, the pre of state 0.
local function pre_0(e)
    face(e, 0x400)
    face(e, 0x338)
    e:routines(1, 1, 0, 0)
end

-- The bite's and the turn's pre, `FUN_004779a0` (state 1) and `FUN_004795f0`
-- (state 9): `walk` is 1 or 9.
local function pre_walk(e, walk)
    local near = e:distance()
    local wide, aimed, any
    if walk == 1 then
        wide = face(e, 0x4C8)
    else
        wide = face(e, 0x5F4)
    end
    aimed = face(e, 0x338)
    any = face(e, 0x400)
    if any ~= 0 then
        e:set_var(COUNT, (e:var(COUNT) + (walk == 1 and 1 or 2)) & 0xFFFF)
    end
    if walk == 1 then
        if e:var(WAIT) ~= 0 then
            e:set_var(WAIT, e:var(WAIT) - 1)
        end
        if wide ~= 0 and near < 6000 and e:var(COUNT) > 0x3C then
            e:routines(1, 2, 0, 0)
        end
        -- The point 2000 ahead: a spit goes where nothing blocks it.
        if e:enemies() < 5 and e:var(COOL) == 0 then
            local x, _, z = e:pos()
            local ahead, _, ahead_z = e:rot_apply(0, e:angle(), 0, 2000, 0, 0)
            local ground = e:ground()
            local product = (ground * 0x6E5D4C3B) // 0x100000000
            local v = product - ground
            local floor = ((v // 1024) - (v < 0 and -1 or 0)) & 0x1F
            local info = e:sca_ck_info(x + ahead, z + ahead_z, floor, 0x400, 400)
            if info == 0 then
                e:routines(1, 6, 0, 0)
            end
        end
        if aimed == 0 then
            if near < 0xDAC and e:pl_damage_cnt() == 0 and e:var(LOCK) == 0 then
                e:routines(1, 3, 0, 0)
            end
            if near < 2000 then
                e:routines(1, 9, 0, 0)
            end
        end
    else
        if wide ~= 0 and near < 5000 and e:var(COUNT) > 0x5A then
            e:routines(1, 2, 0, 0)
        end
        if aimed == 0 and near < 0xDAC and e:pl_damage_cnt() == 0 and e:var(LOCK) == 0
            and e:timer(0) < 0x1E then
            e:routines(1, 3, 0, 0)
        end
        if near > 0xDAC then
            e:routines(1, 1, 0, 0)
        end
    end
end

-- Starts the clip of a state's first step.
local function start(e, clip, count, hokan, neck_on)
    e:clip(clip, count, hokan)
    if neck_on then
        e:set_neck_flags(e:neck_flags() | 2)
    else
        e:set_neck_flags(e:neck_flags() & ~2)
    end
end

-- 0x477940: the stand.
local function state_0(e)
    local sub = e:routine(2)
    if sub == 0 then
        local draw = e:rnd()
        e:set_routine(2, 1)
        e:clip(0, draw & 0x1F, 0x3F)
        e:set_neck_flags(e:neck_flags() & ~2)
    elseif sub ~= 1 then
        return
    end
    e:joint(0x40)
end

-- 0x477b30: the walk toward `Dest`.
local function state_1(e)
    local sub = e:routine(2)
    if sub == 0 then
        start(e, 1, 0, 0x3F, false)
        e:set_routine(2, 1)
    elseif sub ~= 1 then
        return
    end
    local dx, dz = e:dest()
    local spd = e:speed()
    if spd > 0xF then
        e:goto_point(dx, dz, 8)
    end
    if spd > 10 then
        e:goto_point(dx, dz, 8)
    end
    e:spd()
    e:joint(0x40)
    if not e:in_cut_view() then
        local sx, sy, sz = e:speed()
        e:set_speed(i16(sx + 0x32), sy, sz)
    end
    e:add_speed_xz()
end

-- The hurt marker the bite, the turn and the retreat keep up.
local function keep_hurt(e)
    if i8(e:var(HURT)) < 3 then
        e:set_var(HURT, e:var(HURT) | 0x82)
    end
    if i8(e:var(MARK)) < 2 then
        e:set_var(MARK, 1)
    end
end

-- 0x477c00: the turn away.
local function state_2(e)
    keep_hurt(e)
    local sub = e:routine(2)
    if sub == 0 then
        e:set_routine(2, 1)
        e:set_var(B21F, e:var(B21F) | 0x20)
        start(e, 8, 0, 0x1F, true)
        e:set_var(COUNT, 0)
    elseif sub ~= 1 then
        return
    end
    turn_to_player(e, -0x20)
    e:spd()
    if not e:joint(0x80) then
        e:add_speed_xz()
        return
    end
    e:set_angle((e:angle() + 0x800) & 0xFFFF)
    e:routines(1, 1, 0, 0)
    e:set_var(WAIT, (e:rnd() >> 1) + 0x78)
    e:set_var(B21F, e:var(B21F) & 0xDF)
    e:set_var(HURT, e:var(HURT) & 0x7F)
end

-- 0x477cf0: the bite.
local function state_3(e)
    keep_hurt(e)
    local sub = e:routine(2)
    e:set_var(LOCK, 0xF)
    if sub == 0 then
        start(e, 4, 0, 0x3F, true)
        e:set_routine(2, 1)
        e:set_timer(0, 0)
        e:set_timer(1, 0)
    elseif sub ~= 1 then
        if sub == 2 then
            e:set_var(LOCK, 0x1E)
        end
        return
    end
    e:spd()
    if e:joint(0x40) then
        e:set_var(HURT, e:var(HURT) & 0x7F)
        e:set_angle((e:angle() + 0x400) & 0xFFFF)
        e:routines(1, 1, 0, 0)
        turn_to_player(e, 0x10)
        e:set_var(WAIT, (e:rnd() >> 1) + 0x78)
    end
    e:add_speed_xz()
    local count = e:move_cnt()
    if count > 5 and count < 0x1E then
        turn_to_player(e, 8)
        if e:distance_now() > 0x1194 or face(e, 0x4C8) ~= 0 then
            e:routines(1, 1, 0, 0)
            e:set_var(LOCK, 0xF)
            e:set_var(HURT, e:var(HURT) & 0x7F)
        end
    end
    e:set_angle((e:angle() + 0x200) & 0xFFFF)
    turn_to_player(e, 4)
    e:set_angle((e:angle() - 0x200) & 0xFFFF)
    if (count - 0x36) & 0xFFFF < 0x16 then
        e:set_angle((e:angle() + 0x200) & 0xFFFF)
        turn_to_player(e, 0x20)
        e:set_angle((e:angle() - 0x200) & 0xFFFF)
        if e:timer(0) == 0 then
            local ax, _, az = e:own_part(0xC)
            local bx, _, bz = e:own_part(10)
            local px, _, pz = e:player_pos()
            if (e:hypot(ax - px, az - pz) < 800 or e:hypot(bx - px, bz - pz) < 1000)
                and e:pl_damage_cnt() == 0 then
                local result = e:pl_life_down(e:hard_mode() and 0x2D or 0x1E, false)
                if result == 2 then
                    e:pl_set_routine(3, 0, 0, 0)
                else
                    local behind = ((e:direction_from_player() - e:player_angle()) & 0xFFF) < 0x800
                    e:pl_set_routine(5, behind and 1 or 0, 0, 0)
                    e:pl_hold()
                end
                e:pl_set_damage_cnt(e:pl_damage_cnt() | 0x80)
                e:pl_set_sub1()
                e:set_timer(0, 1)
                e:set_timer(1, 4)
                e:sound(6)
            end
        end
    end
    -- The claw trails blood (kind 0, row 1) from part 0xC on the four ticks
    -- from the hit, less each tick.
    if e:timer(0) ~= 0 and e:timer(1) ~= 0 then
        local left = e:timer(1) - 1
        e:set_timer(1, left)
        e:effect(0, 1, left * 200 + 0x818, 0, 0xC, 0, 0, 0)
    end
end

-- `Set_enemy_work('\'')`: an embryo (`Type` 2) at part 4 of the adult's
-- feet's height, turned from its facing by `turn` less a draw.
local function release(e, turn)
    local slot = e:spawn(0x27, 2, {})
    if slot == nil then
        return
    end
    local x, _, z = e:own_part(4)
    local _, y = e:pos()
    local draw = e:rnd()
    e:place_spawn(x, y, z, (e:angle() - draw + turn) & 0xFFFF, {}, false)
end

-- 0x478100: the spit, three embryos, the first from the room's template.
local function state_6(e)
    keep_hurt(e)
    local sub = e:routine(2)
    if sub == 0 then
        e:clip(5, 0, 0x3F)
        local flags = e:var(B21F)
        e:set_routine(2, 1)
        if flags & 4 == 0 then
            e:free_work(1)
            e:set_var(B21F, flags | 4)
        end
        release(e, 0x80)
        e:set_timer(0, 0x78)
        e:set_neck_flags(e:neck_flags() | 2)
    elseif sub ~= 1 then
        return
    end
    local t0 = e:timer(0)
    if t0 == 100 and e:enemies() < 5 then
        release(e, 0x880)
    end
    if t0 == 0x5A and e:enemies() < 5 and e:rnd() & 1 ~= 0 then
        release(e, 0x480)
    end
    if e:joint(0x40) then
        e:set_hokan(0x3F)
        aim(e)
    end
    t0 = i16(e:timer(0))
    if t0 < 0x3C and t0 & 0xF == 0 then
        local x = 0x80 - e:rnd()
        local z = 0x80 - e:rnd()
        e:effect(0, 0x15, 0x1000, i16(e:angle()), 4, x, 0, z)
    end
    e:set_timer(0, (t0 - 1) & 0xFFFF)
    if t0 == 0 then
        e:set_var(HURT, e:var(HURT) & 0x7F)
        e:routines(1, 1, 0, 0)
        local draw = e:rnd()
        local cool = draw + 300
        e:set_var(COOL, cool)
        if e:enemies() < 4 then
            e:set_var(COOL, cool >> 1)
        end
        if e:distance() < 4000 and e:pl_damage_cnt() == 0 then
            e:routines(1, 3, 0, 0)
        end
    end
end

-- 0x478020: the stagger after a hit, onto 0x478090.
local function state_4(e)
    local sub = e:routine(2)
    if sub == 0 then
        start(e, 2, 0, 0x3F, true)
        e:set_routine(2, 1)
    elseif sub ~= 1 then
        return
    end
    e:spd()
    if e:joint(0x40) then
        e:routines(1, 5, 0, 0)
    end
    e:add_speed_xz()
end

-- 0x478090.
local function state_5(e)
    local sub = e:routine(2)
    if sub == 0 then
        start(e, 3, 0, 0x3F, false)
        e:set_routine(2, 1)
    elseif sub ~= 1 then
        return
    end
    e:spd()
    if e:joint(0x40) then
        e:routines(1, 1, 0, 0)
    end
    e:add_speed_xz()
end

-- 0x4783e0.
local function state_7(e)
    local sub = e:routine(2)
    if sub == 0 then
        e:clip(10, 0, 0x3F)
        e:set_routine(2, 1)
        e:set_var(WAIT, (e:rnd() >> 1) + 0x78)
        e:set_neck_flags(e:neck_flags() & ~2)
    elseif sub ~= 1 then
        return
    end
    e:spd()
    if e:joint(0x40) then
        e:routines(1, 1, 0, 0)
    end
    e:add_speed_xz()
end

-- 0x4796c0: the retreat, the walk backward.
local function state_9(e)
    local sub = e:routine(2)
    if sub == 0 then
        start(e, 1, 0, 0x3F, false)
        e:set_routine(2, 1)
        local draw = e:rnd()
        e:set_speed(10, 0, 0)
        e:set_timer(0, (draw & 0x1F) + 0x82)
    elseif sub ~= 1 then
        return
    end
    local spd = e:speed()
    if spd > 0xF then
        turn_to_player(e, 4)
    end
    if spd > 10 then
        turn_to_player(e, 4)
    end
    e:joint(0x40, true)
    e:add_speed_xz_at(0x800)
    local left = e:timer(0)
    e:set_timer(0, left - 1)
    if left == 0 then
        e:routines(1, 1, 0, 0)
    end
end

-- 0x478460's `asStack_40`: how much the birth's parts grow (times 3), and
-- part 1's first weight shrinks, a tick along its swell.
local GROW <const> = {
    [0] = 5, 14, 26, 37, 44, 48, 50, 48, 45, 40, 33, 26, 19, 14, 7, 0,
    -5, -10, -15, -19, -23, -26, -28, -30, -29, -27, -23, -19, -16, -11, -6, -1,
}

-- A draw for a spray's way, `0x40 - (Rnd & 0x7f)`.
local function jitter(e)
    return 0x40 - (e:rnd() & 0x7F)
end

-- Three draws for a spray's vector the birth throws away.
local function jitter3(e)
    jitter(e)
    jitter(e)
    jitter(e)
end

-- A row the birth picks with a draw: 8 or 0x10.
local function row_8_or_16(e)
    return ((e:rnd() & 1) + 1) * 8
end

-- The vector `0x3f4 - 4 Rnd, -200, 0x200 - 4 Rnd` of part 1's sprays.
local function part1_vector(e)
    local vx = 0x3F4 - e:rnd() * 4
    local vz = 0x200 - e:rnd() * 4
    return vx, -200, vz
end

local function dir_draw(e)
    return i16(e:rnd() << 4)
end

-- A step of the birth's colours: `Poly_rgb + 0x10001` (red and blue) on
-- each of `parts`, until the first one's red is 0x80.
local function brighten(e, parts)
    if e:part_rgb(parts[1]) & 0xFF == 0x80 then
        return
    end
    for _, part in ipairs(parts) do
        e:set_part_rgb(part, (e:part_rgb(part) + 0x10001) & 0xFFFFFFFF)
    end
end

-- Add to the sizes of parts `first` to `last`.
local function resize(e, first, last, dx, dy, dz)
    for part = first, last do
        local x, y, z = e:part_size(part)
        e:set_part_size(part, x + dx, y + dy, z + dz)
    end
end

-- Parts `first` to `last` are as big as they get.
local function grown(e, first, last)
    e:size_parts(OWN, bits(first, last), false)
    e:size_parts(PLACED, bits(first, last), false)
end

-- The growth after every step of the birth (`Timer0` is how far it is,
-- `Timer2` where part 1's swell is in `GROW`): the sprays from parts 1, 2, 9
-- and 0x10, and the parts growing to full size, each stopping there. A
-- group of parts brightens as it grows (parts 2 and 4) or once it is full
-- size (9 to 0xc, 0xd to 0xf, and 0x10 and 0x11 after `Timer0` 200), and
-- parts 4 and 0xd to 0xf are drawn from `Timer0` 0xa0 and 0x3c on.
local function grow(e)
    local t0 = i16(e:timer(0))
    local odd = t0 & 1
    local every8 = t0 & 7 == 0
    if t0 > 1 and t0 < 0xF then
        local vx, vy, vz = part1_vector(e)
        local dir = dir_draw(e)
        e:effect(0, 8, e:rnd() * 8 + 0x17D0, dir, 1, vx, vy, vz)
        vx, vy, vz = part1_vector(e)
        dir = dir_draw(e)
        e:effect(0, 0x10, e:rnd() * 8 + 0x17D0, dir, 1, vx, vy, vz)
    end
    if t0 > 1 and e:var(B21E) & 8 == 0 then
        local t2 = e:timer(2)
        local w = i16(weight(e) - GROW[t2] * 3)
        t2 = (t2 + 1) & 0x1F
        e:set_timer(2, t2)
        if w < 0 then
            w = 0
            e:set_var(B21E, e:var(B21E) | 8)
            e:set_var(B21F, e:var(B21F) | 1)
        end
        set_weight(e, w)
        e:morph(1, w, swell(e))
        e:morph_all(1, w, swell(e))
        if t2 & 1 == 0 then
            local vx, vy, vz = part1_vector(e)
            local dir = dir_draw(e)
            local row = row_8_or_16(e)
            e:effect(0, row, e:rnd() * 8 + 0xC18, dir, 1, vx, vy, vz)
        end
    end
    local t2 = e:timer(2)
    if t0 > 0xE6 then
        if e:part_size(4) < 0x1000 then
            resize(e, 4, 4, odd * 100 - 10, 0, 0)
            if t2 < 5 then
                jitter3(e)
            end
            brighten(e, { 2, 4 })
        else
            grown(e, 4, 4)
        end
    end
    if t0 > 0xA0 then
        e:set_unseen_parts(e:unseen_parts() & ~(1 << 4))
        local vx, vy, vz
        local spray = true
        if e:part_size(2) < 0x1000 then
            resize(e, 2, 3, odd * 0x46 + 10, 0, 0)
            vx = jitter(e)
            vz = jitter(e)
            local dir = dir_draw(e)
            e:effect(0, 8, e:rnd() * 4 + 0x1000, dir, 2, vx, 0x40, vz)
            vy = -0x40
        else
            grown(e, 2, 3)
            spray = every8
            if spray then
                vx = jitter(e)
                vy = jitter(e)
                vz = jitter(e)
            end
        end
        if spray then
            local dir = dir_draw(e)
            local row = row_8_or_16(e)
            e:effect(0, row, e:rnd() * 4 + 0xC18, dir, 2, vx, vy, vz)
        end
    end
    if t0 > 100 then
        local _, size = e:part_size(9)
        if size < 0x1000 then
            resize(e, 9, 12, 0, GROW[t2] * 3, 0)
        else
            grown(e, 9, 12)
            brighten(e, { 9, 10, 11, 12 })
        end
        if t2 < 0xF or every8 then
            local vx = jitter(e)
            local vy = jitter(e)
            local vz = jitter(e)
            local dir = dir_draw(e)
            e:effect(0, 8, e:rnd() * 8 + 0x830, dir, 9, vx, vy, vz)
        end
    end
    if t0 > 0x3C then
        e:set_unseen_parts(e:unseen_parts() & ~(1 << 0xD | 1 << 0xE | 1 << 0xF))
        local _, size = e:part_size(0xD)
        if size < 0x1000 then
            resize(e, 0xD, 0xF, 0, odd * 0x50 + 0x14, 0)
            if odd ~= 0 then
                jitter3(e)
            end
        else
            grown(e, 0xD, 0xF)
            brighten(e, { 0xD, 0xE, 0xF })
        end
        if t2 < 0xF then
            jitter3(e)
        end
    end
    if t0 > 1 then
        local flags = e:var(B21E)
        local x, y, z = e:part_size(0x10)
        if y < 0x1000 and flags & 0x10 == 0 then
            resize(e, 0x10, 0x11, 0, GROW[t2] * 3, 0)
            local vx = jitter(e)
            local vy = jitter(e)
            local vz = jitter(e)
            local dir = dir_draw(e)
            local row = row_8_or_16(e)
            e:effect(0, row, e:rnd() * 8 + 0xC18, dir, 0x10, vx, vy, vz)
        else
            resize(e, 0x10, 0x11, 0, 0x1000 - y, 0)
            flags = flags | 0x10
            if t0 > 200 then
                brighten(e, { 0x10, 0x11 })
            end
        end
        if t2 < 0xF or every8 then
            jitter3(e)
        end
        if x < 0x1000 and flags & 0x20 == 0 then
            resize(e, 0x10, 0x11, GROW[t2] * 3, 0, GROW[t2] * 3)
        else
            resize(e, 0x10, 0x11, 0x1000 - x, 0, 0x1000 - z)
            grown(e, 0x10, 0x11)
            flags = flags | 0x20
        end
        x, y, z = e:part_size(0x12)
        if y < 0x1000 and flags & 0x40 == 0 then
            resize(e, 0x12, 0x16, 0, GROW[t2] * 3, 0)
            jitter3(e)
        else
            -- Its height takes the flags off, whatever its width.
            resize(e, 0x12, 0x16, 0, 0x1000 - y, 0)
            grown(e, 0x12, 0x16)
            flags = flags | 0x40
        end
        if t2 < 0xF or every8 then
            jitter3(e)
        end
        if x < 0x1000 and flags & 0x80 == 0 then
            -- The parts past the first widen by less, and are only full size
            -- as the first is.
            resize(e, 0x12, 0x12, odd * 0x14 + 10, 0, odd * 0x14 + 10)
            resize(e, 0x13, 0x16, odd * 10 + 10, 0, odd * 10 + 10)
        else
            resize(e, 0x12, 0x12, 0x1000 - x, 0, 0x1000 - z)
            x, y, z = e:part_size(0x13)
            resize(e, 0x13, 0x16, 0x1000 - x, 0, 0x1000 - z)
            grown(e, 0x12, 0x16)
            flags = flags | 0x80
        end
        e:set_var(B21E, flags)
    end
end

-- 0x478460: the birth (`Type` 0). The body waits, one draw a tick, until the
-- room's scene sets `Sce_free0`; it throbs six times (clip 0xc, sounds 8 and
-- 9), then the adult grows out of it (clip 0xc, then 0xd) and walks (state
-- 1). Each tick ends with the growth.
local function state_8(e)
    local sub = e:routine(2)
    if sub == 0 then
        e:clip(0xC, 0, 7)
        e:set_timer(0, 0)
        e:set_timer(1, 1)
        e:set_part_size(4, 0x200, 0x1000, 0x1000)
        local draw = e:rnd()
        e:set_timer(2, 5)
        e:set_timer(3, (draw & 7) + 7)
        e:set_unseen_parts(e:unseen_parts() | BIRTH_UNSEEN)
        if e:sce_free(0) & 1 ~= 0 then
            e:set_routine(2, 1)
        end
        for _, part in ipairs(BIRTH_TINTED) do
            e:set_part_rgb(part, BIRTH_TINT)
        end
    elseif sub == 1 then
        local left = e:timer(3)
        e:set_timer(3, left - 1)
        if left == 0 then
            e:set_routine(2, 2)
            e:sound(8)
            aim(e)
        end
    elseif sub == 2 then
        if e:joint(0x200) then
            e:set_routine(2, 1)
            local draw = e:rnd()
            e:set_timer(3, (draw & 7) + 7)
            local pulses = e:timer(2)
            e:set_timer(2, pulses - 1)
            if pulses == 0 then
                e:set_routine(2, 3)
                e:set_timer(3, 0x78)
                e:set_timer(2, 0)
                eyes.look(e, PUPIL, 0, 0)
                e:sound(9)
            end
        end
    elseif sub == 3 then
        e:set_timer(0, e:timer(0) + 1)
        e:set_hokan(0x30)
        e:joint(0x40)
        local left = e:timer(3)
        e:set_timer(3, left - 1)
        if left == 0 then
            e:set_routine(2, 4)
            e:clip(0xD, 0, 0x3F)
        end
    elseif sub == 4 then
        e:set_timer(0, e:timer(0) + 1)
        if e:joint(0x40) then
            e:set_routine(2, 5)
        end
        if e:timer(0) & 0x10 ~= 0 then
            aim(e)
        end
    elseif sub == 5 then
        set_weight(e, 0)
        e:set_kind(e:kind() & ~0x4000)
        e:routines(1, 1, 0, 0)
        grown(e, 0x10, 0x16)
        eyes.look(e, PUPIL, 0, 0)
    end
    e:set_timer(1, -i16(e:timer(1)))
    grow(e)
end

local PRE = { [0] = pre_0 }
local STATES = {
    [0] = state_0,
    state_1,
    state_2,
    state_3,
    state_4,
    state_5,
    state_6,
    state_7,
    state_8,
    state_9,
}

-- `FUN_00477870`, `Type` 0.
local function move(e)
    local state = e:routine(1)
    if state == 0 then
        pre_0(e)
    elseif state == 1 then
        pre_walk(e, 1)
    elseif state == 9 then
        pre_walk(e, 9)
    end
    local run = STATES[e:routine(1)]
    if run then
        run(e)
    end
end

-- `BYTE_00528d16`: per state (the weapon that hit, as `Routine_1`), the spray's
-- strength (the second spray needs over 3) and what the hurt marker loses.
-- Its rows end at the gatling gun (0x12): a Beretta's hit lands as weapon 3
-- or 6 (`Weapon_at_ck`), so no body sees 0x13.
local HIT_TABLE <const> = {
    [0] = { 0, 0 }, { 2, 3 }, { 2, 1 }, { 2, 1 }, { 2, 1 }, { 10, 3 }, { 15, 3 }, { 4, 2 },
    { 6, 2 }, { 16, 0 }, { 16, 0 }, { 20, 0 }, { 6, 0 }, { 2, 1 }, { 16, 0 }, { 1, 0 }, { 4, 0 },
    { 20, 0 }, { 2, 0 },
}

-- `FUN_00479b00`'s blood on the first tick of a hit: it sprays from part 1 away
-- from the player (`Esp_call` kind 0 row 9 and 8), the draws kept in order.
local function hit_blood(e, weapon)
    local dir = e:direction_to_player()
    local vz = 0x80 - e:rnd()
    local vx, vy = 800, 0
    if e:damage_no() == 0 then
        vx, vy = 500, 200
    end
    local x, y, z = e:rot_apply(0, dir, vz, vx, vy, vz)
    local px, py, pz = e:drawn_part_point(1, 0, 0, 0)
    x, y, z = i16(x + (px or 0)), i16(y + (py or 0)), i16(z + (pz or 0))
    e:call_effect(0, 9, e:rnd() * 8 + 0x1FA0, dir, x, y, z)
    if HIT_TABLE[weapon][1] > 3 then
        y = i16(y + 0x40 - (e:rnd() & 0x3F))
        e:call_effect(0, 8, e:rnd() * 8 + 0x1FA0, dir, x, y, z)
    end
    if e:rnd() & 3 == 0 then
        e:call_effect(0x00, 0x10, 0x17D0, dir, x, y, z)
        e:call_effect(0x1F, 0x08, 0x17D0, i16(dir + e:rnd() * -4 + 0x200), x, y, z)
    end
end

-- The eye looks elsewhere on every sixteenth frame of a hit's and a death's
-- steps, or every fourth with `mask` 3.
local function shake(e, mask)
    if e:move_cnt() & (mask or 0xF) == 0 then
        aim(e)
    end
end

-- The fire and smoke a weapon's hit starts on the adult's parts: each row a
-- part, its size's base, and the effect's kind and row (5 and 4 a flame, 4 and
-- 0xF smoke), in the original's order.
local GRENADE_FIRE <const> = { -- `FUN_0047a030`
    { 2, 0x1FA0, 5, 4 }, { 0, 0x13E8, 5, 4 }, { 16, 0x1000, 5, 4 },
    { 2, 0x1000, 4, 0xF }, { 0, 0x1000, 4, 0xF }, { 13, 0xC18, 4, 0xF },
}
local FLAME_FIRE <const> = { -- `FUN_00479e70`
    { 2, 0x1FA0, 5, 4 }, { 0, 0x1FA0, 5, 4 }, { 5, 0x17D0, 5, 4 }, { 16, 0x17D0, 5, 4 },
}
local ACID_SMOKE <const> = { -- `FUN_00479f50`
    { 2, 0x17D0, 4, 0xF }, { 0, 0x1FA0, 4, 0xF }, { 5, 0x1000, 4, 0xF }, { 16, 0x1000, 4, 0xF },
}
local ROCKET_FIRE <const> = { -- `FUN_0047a170`
    { 2, 0x3328, 5, 4 }, { 0, 0x3E58, 5, 4 }, { 16, 0x3328, 5, 4 }, { 10, 0x2770, 5, 4 },
    { 3, 0x17D0, 5, 4 }, { 9, 0x2770, 5, 4 }, { 5, 0x2770, 5, 4 },
    { 2, 0x17D0, 4, 0xF }, { 0, 0x17D0, 4, 0xF }, { 13, 0x17D0, 4, 0xF }, { 9, 0x17D0, 4, 0xF },
}
local SPARK_SMOKE <const> = { { 2, 0x17D0, 4, 0xF }, { 0, 0x1FA0, 4, 0xF } } -- `FUN_0047a3c0`'s last two

-- Starts `list`'s effects, each on its part's `Workm` with no offset, sized
-- `Rnd * 4` over its base and turned as the adult faces.
local function burn(e, list)
    for _, fire in ipairs(list) do
        e:effect(fire[3], fire[4], e:rnd() * 4 + fire[2], i16(e:angle()), fire[1], 0, 0, 0)
    end
end

-- `FUN_0047a3c0`: the spark shot's sparks (kind 6, row 0), seven of them within
-- 0x80 of parts 0, 1, 9, 5 and 3, the first on each of 0 and 1 0x368 to 0x467 above
-- it, with smoke on parts 2 and 0 when `smoke` is set.
local SPARKS <const> = {
    { 0, 0x17D0, -0x368 }, { 0, 0x17D0, 0x80 }, { 1, 0x1BB8, -0x368 }, { 1, 0x1BB8, 0x80 }, { 9, 0x13E8, 0x80 },
    { 5, 0x13E8, 0x80 }, { 3, 0x13E8, 0x80 },
}

local function sparks(e, smoke)
    for _, spark in ipairs(SPARKS) do
        local x = 0x80 - e:rnd()
        local y = spark[3] - e:rnd()
        local z = 0x80 - e:rnd()
        e:effect(6, 0, e:rnd() * 8 + spark[2], i16(e:angle()), spark[1], x, y, z)
    end
    if smoke then
        burn(e, SPARK_SMOKE)
    end
end

-- What the weapon that hits or kills starts on the adult. The flamethrower's
-- fire (0x10), which a hit starts again only every 0x2D ticks, is the callers'.
local function weapon_fire(e, weapon)
    if weapon == 9 then
        burn(e, GRENADE_FIRE)
    elseif weapon == 0x11 then
        burn(e, ROCKET_FIRE)
    elseif weapon == 0xA then
        burn(e, FLAME_FIRE)
    elseif weapon == 0xB then
        burn(e, ACID_SMOKE)
    elseif weapon == 0xE then
        sparks(e, true)
    end
end

-- `Cdir_y += part 0's Cdir_y`, which is then 0: the turn the walk's frame left
-- on the root goes to the body, and the flinch's clip blends from none.
local function take_root_turn(e)
    local _, y = e:part_rot(0)
    e:set_angle((e:angle() + y) & 0xFFFF)
    e:turn_part(0, 0, -y, 0)
end

-- `FUN_0047b240`: the flinch of a hit that most weapons start.
local function flinch(e)
    local sub = e:routine(2)
    e:set_var(HURT, e:var(HURT) | 0x82)
    if sub == 0 then
        take_root_turn(e)
        e:clip(6, 0, 7)
        e:set_routine(2, 1)
        e:set_neck_flags(e:neck_flags() & ~2)
        e:set_timer(0, 0)
        e:set_var(B21F, e:var(B21F) | 0x10)
    elseif sub ~= 1 then
        shake(e)
        return
    end
    e:spd()
    if e:joint(0x200) then
        e:routines(1, 1, 0, 0)
        e:set_var(HURT, e:var(HURT) & 0x7F)
        grown(e, 2, 3)
        e:set_var(B21F, e:var(B21F) & ~0x10)
    end
    e:add_speed_xz()
    shake(e)
end

-- `0x47b360`: the heavy flinch, which `funcs_479E5B` gives the acid round
-- (0xB), the spark shot (0xE) and the rocket launcher (0x11). It flinches on
-- clip 6 as `FUN_0047b240` does (a rocket's hit smoking as an acid round's,
-- `FUN_00479f50`), then on clip 0xA with smoke on parts 9, 13, 3 and 1 (kind
-- 4, row 0xF, sized `Rnd * 4` over 0x17D0, 0x1FA0, 0x1000 and 0x1000), and
-- walks again; it shakes every fourth frame. Hit by the spark shot, it also
-- throws sparks (`FUN_0047a3c0`) on every fourth frame of the first clip,
-- before it moves, and once more, with smoke, as the second starts.
local HEAVY_SMOKE <const> = {
    { 9, 0x17D0, 4, 0xF }, { 13, 0x1FA0, 4, 0xF }, { 3, 0x1000, 4, 0xF }, { 1, 0x1000, 4, 0xF },
}

local function heavy_flinch(e)
    local sub = e:routine(2)
    e:set_var(HURT, e:var(HURT) | 0x82)
    if sub == 0 then
        e:clip(6, 0, 7)
        e:set_neck_flags(e:neck_flags() & ~2)
        e:set_routine(2, 1)
        take_root_turn(e)
        if e:routine(1) == 0x11 then
            burn(e, ACID_SMOKE)
        end
        e:set_var(B21F, e:var(B21F) | 0x10)
        sub = 1
    end
    if sub == 1 then
        local spark = e:routine(1) == 0xE
        if spark and e:move_cnt() & 3 == 0 then
            sparks(e, false)
        end
        e:spd()
        if e:joint(0x200) then
            e:set_neck_flags(e:neck_flags() & ~2)
            e:clip(0xA, 0, 0x3F)
            e:set_routine(2, 2)
            burn(e, HEAVY_SMOKE)
            if spark then
                sparks(e, true)
            end
        end
        e:add_speed_xz()
    elseif sub == 2 then
        e:spd()
        if e:joint(0x40) then
            e:routines(1, 1, 0, 0)
            e:set_var(HURT, e:var(HURT) & 0x7F)
        end
        e:add_speed_xz()
    end
    shake(e, 3)
end

-- `FUN_0047a790`: the hit of a hurt adult (`Id` 0): it reels (clip 2), shakes
-- (clip 9) for 180 ticks with blood, then gets up (clips 0xb and 3).
local function reel(e)
    local sub = e:routine(2)
    e:set_var(HURT, e:var(HURT) | 0x52)
    if sub == 0 then
        e:clip(2, 0, 0x1F)
        e:set_var(B21E, e:var(B21E) | 1)
        e:set_routine(2, 1)
        e:set_var(B21F, e:var(B21F) | 2)
        e:set_neck_flags(e:neck_flags() & ~2)
        e:loose_part(9)
        sub = 1
    end
    if sub == 1 then
        e:spd()
        if e:joint(0x80) then
            e:set_routine(2, 2)
            e:clip(9, 0, 0x1F)
            for part = 10, 12 do
                e:hold_part_turn(part, true)
            end
            e:set_timer(0, 0xB4)
            e:set_timer(3, 0)
        end
        e:add_speed_xz()
        -- The arm, off the body, still turns with it (`MulMatrix0`).
        e:turn_loose_part(9, 1)
    elseif sub == 2 then
        local timer = e:timer(3)
        e:set_timer(3, timer - 1)
        if timer == 0 then
            e:set_timer(3, (e:rnd() & 1) + 1)
            e:set_timer(1, 0x20 - (e:rnd() & 0x3F))
            e:set_speed_x(0x10 - (e:rnd() & 0x1F))
            local spd_z = 0x10 - (e:rnd() & 0x1F)
            e:set_speed_z(spd_z)
        end
        local sx = e:speed_x()
        local _, _, sz = e:speed()
        e:set_angle((e:angle() + e:timer(1)) & 0xFFFF)
        e:add_pos(sx, 0, sz)
        e:joint(0x80)
        local t0 = e:timer(0)
        e:set_timer(0, (t0 - 1) & 0xFFFF)
        if t0 == 0 then
            e:set_routine(2, 3)
            e:set_var(BRK_T0, 0xFF)
        end
        -- On part 1's `Workm`, within 0x40 of part 9's offset.
        if e:timer(0) & 3 == 0 then
            local ox, oy, oz = e:part_offset(9)
            local x = ox - (e:rnd() & 0x7F) + 0x40
            local y = oy - (e:rnd() & 0x7F) + 0x40
            local z = oz - (e:rnd() & 0x7F) + 0x40
            e:effect(0, 9, e:rnd() * 8 + 0x1000, i16(e:angle() - 0x400), 1, x, y, z)
        end
    elseif sub == 3 or sub == 4 then
        if sub == 3 then
            e:clip(0xB, 0, 0x1F)
            e:set_routine(2, 4)
        end
        if e:joint(0x80) then
            e:set_routine(2, 5)
            e:clip(3, 0, 0x1F)
        end
    elseif sub == 5 then
        if e:joint(0x80) then
            e:routines(1, 1, 0, 0)
            e:set_var(B21F, e:var(B21F) & ~2)
            e:set_var(MARK, 6)
            e:set_var(HURT, e:var(HURT) & 0x7F)
        end
    end
    shake(e)
end

-- `FUN_0047b5b0`'s `asStack_10`: the throb of part 1's second morph weight.
local THROB <const> = { [0] = 0x1F, 0x28, 0x16, -0x14, -0x1E, 10, 0x16, 0 }

-- `Timer2` counts down to the next throb, which `Timer3` (`0xff` between
-- them) steps through `THROB`; at 0 it starts one and waits `reload` more.
local function throb(e, reload)
    local wait = e:timer(2)
    if wait == 0 then
        e:set_timer(3, 0)
        e:set_timer(2, reload(e:rnd()))
    else
        e:set_timer(2, wait - 1)
    end
    local step = e:timer(3)
    if step == -1 then
        return nil
    end
    e:set_timer(3, step + 1 > 7 and -1 or step + 1)
    return THROB[step]
end

-- `FUN_0047b5b0`, `Routine_0` 3: the death, the adult's only `Joint_move2`
-- (`J_seq2`, which eases the parts' matrices). It falls (clip 7, then 0xe), its
-- boxes shrink and part 1 swells, then it lays the room's young (`Em_27`
-- `Type` 3, up to four bodies in the room) and throbs for 500 ticks. As it
-- dies its parts go flat (the arm, if it was off, keeps the size it had
-- grown to) and its shadow spreads and turns green.
local function death(e)
    if e:var(B21F) & 0x20 ~= 0 then
        e:set_life(0)
        e:restore_routine()
        move(e)
        return
    end
    local sub = e:routine(2)
    local weapon = e:routine(1)
    local mask
    if sub == 0 then
        e:set_died()
        e:clip(7, 0, 0x3F)
        if e:var(B21F) & 2 ~= 0 then
            e:set_move_cnt(0x32)
            e:spd()
        end
        e:set_routine(2, 1)
        e:set_damage_cnt(e:damage_cnt() | 0x80)
        e:set_timer(3, 0)
        -- A death while the arm is off stops its break-up at once.
        if e:var(B21E) & 2 ~= 0 then
            e:set_timer(3, 1)
            e:set_var(B21E, e:var(B21E) & ~2)
        end
        weapon_fire(e, weapon)
        if (weapon == 5 or weapon == 6) and e:var(FLAG223) == 0 then
            e:set_var(FLAG223, 1)
        end
        if weapon == 0x10 then
            burn(e, FLAME_FIRE)
        end
        e:set_var(B21F, e:var(B21F) | 0x40)
        sub = 1
    end
    if sub == 1 then
        e:spd()
        if e:joint2(0x40) then
            e:set_routine(2, 2)
            e:clip(0xE, 0, 0x3F)
            e:set_timer(0, 0)
            e:set_timer(2, (e:rnd() & 0x1F) + 8)
            local parts = bits(0, 0x16)
            if e:timer(3) ~= 0 then
                parts = parts & ~bits(9, 12)
            end
            for part = 0, 0x16 do
                if parts & 1 << part ~= 0 then
                    e:set_part_size(part, 0x1000, 0x1000, 0x1000)
                end
            end
            -- Part 1, which swells, isn't squashed.
            e:size_parts(SQUASHED, parts & ~2, true)
            e:set_timer(3, -1)
            e:sound(0xC)
        end
        e:add_speed_xz()
        mask = 0xF
    elseif sub == 2 then
        e:joint2(0x40)
        local shrunk = e:var(SHRINK)
        if 0x514 - 6 * shrunk > 300 then
            shrunk = shrunk + 1
            e:set_var(SHRINK, shrunk)
            local w = 0x514 - 6 * shrunk
            e:set_atd(0, 0, -1500, w, 1500, w)
        end
        local t0 = e:timer(0)
        if t0 == 0x3C then
            e:clip(0xF, 0, 0x3F)
        elseif t0 == 0x78 then
            e:clip(0x10, 0, 0x3F)
        end
        local _, height = e:part_size(0)
        if height > 0x14 then
            for part = 0, 0x16 do
                local _, y = e:part_size(part)
                if y > 0x14 then
                    resize(e, part, part, -4, -7, -4)
                end
            end
        end
        -- The shadow's colour, until its green is 0x10.
        local stain = e:var(STAIN)
        local color = SHADOW_RGB + stain * 0xFF01
        if color & 0xFF00 ~= 0x1000 then
            stain = stain + 1
            e:set_var(STAIN, stain)
            e:set_shadow(SHADOW + stain * 5)
            e:set_shadow_color(color + 0xFF01)
        end
        local weight = swell(e) + 10
        local step = throb(e, function(draw)
            return (draw & 0x1F) + 0xC
        end)
        if step then
            weight = weight + step * -2
        end
        weight = i16(weight)
        if weight > 0x1000 then
            weight = 0x1000
            e:set_routine(2, 3)
        end
        set_swell(e, weight)
        if i16(t0) % 3 == 0 then
            -- Parts 1, 2 and 4 go toward 0x406040: red and blue a step
            -- while red isn't 0x40, green a step while it isn't 0x60.
            for _, part in ipairs({ 1, 2, 4 }) do
                local rgb = e:part_rgb(part)
                if rgb & 0xFF ~= 0x40 then
                    rgb = (rgb - 0x10001) & 0xFFFFFFFF
                end
                if rgb & 0xFF00 ~= 0x6000 then
                    rgb = (rgb - 0x100) & 0xFFFFFFFF
                end
                e:set_part_rgb(part, rgb)
            end
            local vx = 0x400 - e:rnd() * 8
            local vz = 0x400 - e:rnd() * 8
            local dir = i16(e:rnd() << 4)
            e:effect(0, 9, e:rnd() * 8 + 0x830, dir, 1, vx, -200, vz)
        end
        e:set_timer(0, (t0 + 1) & 0xFFFF)
        mask = 7
    else
        if sub == 3 then
            e:set_be_flg(e:be_flg() | 2)
            -- Every part but part 1 goes out of play (`Be_flg` 0 on all 23,
            -- then 1 on part 1: `0x47bb20`).
            e:set_hidden_parts(0x7FFFFF & ~2)
            e:set_unseen_parts(0)
            for _, flag in ipairs({ OWN, SQUASHED, PLACED }) do
                e:size_parts(flag, bits(0, 0x16), false)
            end
            local x, y, z = e:pos()
            for _ = 1, 4 - e:enemies() do
                if e:spawn(0x27, 3, {}) then
                    e:place_spawn(x, y, z, (e:rnd() << 4) & 0xFFFF, {}, false)
                else
                    e:rnd()
                end
            end
            e:set_routine(2, 4)
            e:set_timer(0, 500)
            e:set_timer(1, swell(e) & 0xFFFF)
            eyes.look(e, PUPIL, 0, 10)
            sub = 4
        end
        if sub == 4 then
            local step = throb(e, function(draw)
                return (draw & 0x3F) + 0x10
            end)
            if step then
                set_swell(e, step * 3 + i16(e:timer(1)))
            end
            local t0 = e:timer(0)
            e:set_timer(0, (t0 - 1) & 0xFFFF)
            if t0 == 0 then
                e:set_var(B21F, e:var(B21F) & ~1)
                e:set_routine(2, 5)
            end
        end
        return
    end
    if e:move_cnt() & mask == 0 then
        aim(e)
    end
end

-- `FUN_00479b00`, `Routine_0` 2: the hit. `Routine_1` is the weapon.
local function hit(e)
    local weapon = e:routine(1)
    if e:routine(2) == 0 then
        aim(e)
        if weapon ~= 0x10 then
            hit_blood(e, weapon)
        end
        if e:var(MARK) ~= 0 then
            local left = i8(e:var(MARK) - HIT_TABLE[weapon][2])
            e:set_var(MARK, left < 1 and 1 or left)
            e:set_angle((e:angle() - 0x23E) & 0xFFFF)
            local turning = face(e, 0x1C2)
            e:set_angle((e:angle() + 0x23E) & 0xFFFF)
            if turning == 0 and e:var(MARK) == 1 then
                e:set_var(MARK, 0)
            end
        end
        weapon_fire(e, weapon)
        if weapon == 0x10 and e:var(SINGLE) == 0 then
            burn(e, FLAME_FIRE)
            e:set_var(SINGLE, 0x2D)
        end
        if (weapon == 5 or weapon == 6) and e:var(FLAG223) == 0 then
            e:set_var(FLAG223, 1)
        end
        e:set_var(B21F, e:var(B21F) & ~0x20)
        if e:var(HURT) ~= 0 then
            e:restore_routine()
            if e:routine(0) ~= 2 then
                move(e)
                return
            end
            if e:var(B21F) & 0x10 ~= 0 and e:var(MARK) == 0 then
                e:set_var(MARK, 1)
            end
        end
    end
    -- `funcs_479E5B` is indexed by `Routine_1` as it stands now: a hit
    -- during a flinch has put back the flinch's own (`+0x1fc`).
    local flinching = e:routine(1)
    if e:var(MARK) == 0 then
        reel(e)
    elseif flinching == 0xB or flinching == 0xE or flinching == 0x11 then
        heavy_flinch(e)
    else
        flinch(e)
    end
end

-- `FUN_004797a0`: the trail of blood a magnum's hit (`+0x223` 1) throws from
-- part 0 along the way the player stood, four sprays a tick for four ticks.
local function trail(e)
    local state = e:var(FLAG223)
    if state == 1 then
        e:set_var(FLAG223, 2)
        e:set_var(TRAIL, 0)
        e:set_var(TRAIL_DIR, e:direction_to_player())
    elseif state ~= 2 then
        return
    end
    local dir = i16(e:var(TRAIL_DIR))
    local n = i8(e:var(TRAIL))
    local x0, _, z0 = e:pos()
    local ax, _, az = e:rot_apply(0, dir, 0, (-1 - n) * 200, 200, 0)
    local bx, _, bz = e:rot_apply(0, dir, 0, -200, 0, 0)
    local _, y = e:drawn_part_point(0, 0, 0, 0)
    y = y or 0
    local function size()
        return i8(e:var(TRAIL)) * -0xA0 + 0x1080 - e:rnd()
    end
    e:call_effect(0, 9, size(), dir, x0 + ax, y, z0 + az)
    e:set_var(TRAIL, e:var(TRAIL) + 1)
    local x = x0 - e:rnd() + bx + 0x80 + ax
    local z = z0 - e:rnd() + bz + 0x80 + az
    local big = size()
    e:call_effect(0, 9 - (e:rnd() & 1), big, dir, x, y, z)
    if i8(e:var(TRAIL)) == 1 then
        e:call_effect(0, 0xA, 0x1000, dir + 0x800, x, y, z)
    end
    e:set_var(TRAIL, e:var(TRAIL) + 1)
    x, z = bx * 2 + x0 + ax, bz * 2 + z0 + az
    e:call_effect(0, 9, size(), dir, x, y, z)
    e:set_var(TRAIL, e:var(TRAIL) + 1)
    x = bx * 3 - e:rnd() + x0 + 0x80 + ax
    z = bz * 3 - e:rnd() + z0 + 0x80 + az
    big = size()
    e:call_effect(0, 9 - (e:rnd() & 1), big, dir, x, y, z)
    local last = i8(e:var(TRAIL))
    e:set_var(TRAIL, last + 1)
    if last > 12 then
        e:set_var(FLAG223, 0)
    end
end

-- The parts that come off in the break-up: 9, and those under it.
local BRK_PARTS <const> = { 9, 10, 11, 12 }
local BRK_BITS <const> = 0x1E00

-- `step` on the `Poly_rgb` of parts 9 to 0xc, whose words are dwords.
local function break_rgb(e, step)
    for _, part in ipairs(BRK_PARTS) do
        e:set_part_rgb(part, (e:part_rgb(part) + step) & 0xFFFFFFFF)
    end
end

-- `FUN_0047ab00`: the break-up of part 9 once `B21E` bit 0 is set (the reel
-- starts it): blood from the head in states 0 to 3, the colour's fade in 4 to
-- 6, and the regrowth in 8. The draws are the original's. Part 9 leaves
-- the skeleton (`Be_flg`'s 0x40) until state 6, with the parts under it, and
-- falls to the floor, where they go flat and fade as light added to the frame;
-- the new ones grow from nothing, the last first, each putting the next out as
-- it does.
local function breakup(e)
    local flags = e:var(B21E)
    if flags & 1 ~= 0 then
        flags = (flags & ~1) | 2
        e:set_var(B21E, flags)
        e:set_var(BRK, 0)
        e:loose_part(9)
    end
    if flags & 2 == 0 then
        return
    end
    local state = e:var(BRK)
    local dir = i16(e:angle() - 0x400)
    local ox, oy, oz = e:part_offset(9)
    -- A point within 0x40 of part 9's offset, three draws.
    local function spot()
        local x = ox - (e:rnd() & 0x7F) + 0x40
        local y = oy - (e:rnd() & 0x7F) + 0x40
        local z = oz - (e:rnd() & 0x7F) + 0x40
        return x, y, z
    end
    -- A point within 0x40 of the part's origin, three draws.
    local function scatter()
        local x = 0x40 - (e:rnd() & 0x7F)
        local y = 0x40 - (e:rnd() & 0x7F)
        local z = 0x40 - (e:rnd() & 0x7F)
        return x, y, z
    end
    if state == 0 then
        e:set_var(BRK, 1)
        e:set_var(BRK_T0, 100)
        e:set_var(BRK_N, 4)
        e:set_var(BRK_CNT, 0)
        local x, y, z = spot()
        e:effect(0, 9, 0x1F40, dir, 1, x, y, z)
        state = 1
    end
    if state == 1 then
        local count = i8(e:var(BRK_CNT) + 1)
        e:set_var(BRK_CNT, count & 0xFF)
        if count < 0x5A and count & 3 == 0 then
            local x, y, z = spot()
            e:effect(0, 8, e:rnd() * 8 + 0x1000, dir, 1, x, y, z)
            x, y, z = scatter()
            e:effect(0, 8, e:rnd() * 8 + 0x1000, 0, 9, x, y, z)
        end
        local t0 = i16(e:var(BRK_T0) + 0x1E)
        e:set_var(BRK_T0, t0 & 0xFFFF)
        local px, y, pz = e:loose_part(9)
        y = y + t0
        local limit = e:ground() - 200
        e:move_loose_part(9, px, y < limit and y or limit, pz)
        if limit < y then
            e:set_var(BRK_N, e:var(BRK_N) - 1)
            e:set_var(BRK_T0, (-t0 >> 1) & 0xFFFF)
            local x, vy, z = scatter()
            e:effect(0, 8, e:rnd() * 8 + 0x1000, 0, 9, x, vy, z)
            if e:var(BRK_N) == 0 then
                e:set_var(BRK, 2)
            end
        end
    elseif state == 2 or state == 3 then
        if state == 2 then
            e:set_var(BRK, 3)
            for part = 9, 12 do
                e:set_part_size(part, 0x1000, 0x1000, 0x1000)
            end
            e:size_parts(SQUASHED, bits(9, 12), true)
            e:set_var(BRK_T0, 0)
        end
        e:set_var(BRK_T0, e:var(BRK_T0) + 1)
        local px, py, pz = e:loose_part(9)
        e:move_loose_part(9, px, py + 2, pz)
        resize(e, 9, 12, 0x14, -0x28, 0x14)
        break_rgb(e, -0x10001)
        if e:var(BRK_T0) & 1 == 0 then
            local vx, vy, vz = 0x80 - e:rnd(), 0x80 - e:rnd(), 0x80 - e:rnd()
            local part = 10 + (e:rnd() & 1)
            e:effect(0, 8, e:rnd() * 4 + 0x448, 0, part, vx, vy, vz)
        end
        local _, height = e:part_size(9)
        if height < 0x28 then
            e:set_var(BRK, 4)
        end
    elseif state == 4 or state == 5 then
        e:set_var(BRK, 5)
        if state == 4 then
            e:set_added_parts(BRK_BITS)
            break_rgb(e, -0x2000)
        end
        if e:part_rgb(9) & 0xFF ~= 0 then
            break_rgb(e, -0x10001)
        end
        if (e:part_rgb(9) >> 8) & 0xFF == 0 then
            e:set_var(BRK, 6)
        else
            break_rgb(e, -0x100)
        end
    elseif state == 6 or state == 7 then
        if state == 6 then
            e:set_var(BRK, 7)
            e:set_var(BRK_T0, 0)
            e:join_part(9)
            e:set_added_parts(0)
            e:size_parts(SQUASHED, bits(9, 12), false)
            e:size_parts(OWN, bits(9, 12), true)
            e:size_parts(PLACED, bits(10, 12), true)
            for _, part in ipairs(BRK_PARTS) do
                e:hold_part_turn(part, false)
                e:set_part_rgb(part, 0x508050)
                e:set_part_size(part, 0x1000, 0, 0x1000)
            end
        end
        if e:var(BRK_T0) == 0xFF then
            e:set_var(BRK, 8)
            e:set_var(BRK_N, 4)
            e:set_var(BRK_T0, 0)
            e:set_var(BRK_CNT, 1)
        end
    elseif state == 8 then
        local t0 = (e:var(BRK_T0) + 1) & 0xFFFF
        e:set_var(BRK_T0, t0)
        if t0 & 3 == 0 then
            local vx, vy, vz = 0x80 - e:rnd(), 0x80 - e:rnd(), 0x80 - e:rnd()
            e:effect(0, 8, e:rnd() * 8 + 0xC18, dir, 9, vx, vy, vz)
            vx, vy, vz = 0x80 - e:rnd(), 0x80 - e:rnd(), 0x80 - e:rnd()
            e:effect(0, 17, e:rnd() * 8 + 0x830, dir, 9, vx, vy, vz)
        end
        if i16(t0) > 0x3C and e:part_rgb(9) & 0xFF ~= 0x80 then
            break_rgb(e, 0x80008)
        end
        local cnt = i8(e:var(BRK_CNT))
        e:set_var(BRK_CNT, -cnt & 0xFF)
        -- The part that grows.
        local part = e:var(BRK_N) + 8
        local x, y, z = e:part_size(part)
        y = i16(y + (cnt + 2) * 0x78)
        if y > 0x1000 then
            y = 0x1000
            e:size_parts(OWN, 1 << part, false)
            e:size_parts(PLACED, 1 << part + 1, false)
            e:set_var(BRK_N, e:var(BRK_N) - 1)
            if e:var(BRK_N) == 0 then
                e:set_var(BRK, 9)
            end
        end
        e:set_part_size(part, x, y, z)
    end
end

function update(e)
    local hurt = e:var(HURT) & 0x7F
    if hurt ~= 0 then
        e:set_var(HURT, e:var(HURT) - 1)
    end
    local routine = e:routine(0)
    if routine == 0 then
        init(e)
    elseif routine == 1 then
        move(e)
    elseif routine == 2 then
        hit(e)
    elseif routine == 3 then
        death(e)
    end
    if e:var(COOL) ~= 0 then
        e:set_var(COOL, e:var(COOL) - 1)
    end
    if e:var(LOCK) ~= 0 then
        e:set_var(LOCK, e:var(LOCK) - 1)
    end
    if e:var(SINGLE) ~= 0 then
        e:set_var(SINGLE, e:var(SINGLE) - 1)
    end
    if e:now_seq() & 0x8000000 ~= 0 then
        aim(e)
    end
    eyes.move(e, PUPIL, EYE_PART, PUPIL_TRIANGLES, PUPIL_QUADS, PUPIL_EDGES)
    -- The wobble (`Routine_3`'s 1): part 1's first morph weight swings about
    -- where it was, and the body is posed on it.
    if e:var(B21F) & 1 ~= 0 then
        local phase = e:var(PHASE)
        local weights = { e:morph_weights(1) }
        weights[1] = i16(weight(e) - 5 * WOBBLE[phase])
        if e:var(SWOLLEN) ~= 0 then
            weights[2] = e:var(SWELL)
        end
        e:morph(1, table.unpack(weights))
        e:morph_all(1, table.unpack(weights))
        e:set_var(PHASE, (phase + 1) & 0x3F)
    end
    trail(e)
    breakup(e)
    -- `Rot_neck_em_n` on `Neck_no` 4 (rate 0x20, limit 0x32c, from `Init`):
    -- the posing turns parts 2 to 4 a third of it each.
    if e:var(B21F) & 0x40 == 0 then
        e:rot_neck_part(4, 0x20, 0x32C)
    end
    e:seq_sound()
end
