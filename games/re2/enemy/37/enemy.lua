-- A tentacle of G5, `Em_37` (entity id 0x37). Room 704 puts four in the
-- works after the body's (`Em_36`, `enemy/36/enemy.lua`, the first work):
-- tentacle `K` is the one in work `K + 1`, and the first is placed with
-- `Type` 1.
--
-- `Em_37` (`0x4a8770`) first puts a tentacle's root on the body: on part 2
-- of it as the last draw left it, at `ROOT[K]` (`0x52b2e0`) while `+0x219`
-- is 0, or at a place nearer the core while it is 2. Then it runs
-- `Routine_0` from `0x52b300`: 0 is the init (`Em37_Init`, `0x4a89b0`) and
-- 1 the move (`Em37_Move`, `0x4a8df0`), `Routine_1` from `0x52b368`. The
-- init leaves it in routine 8 (`Em37_mv08_br`, `0x4a9b60`), the scene's
-- entrance, whose steps the body starts, or, for `Type` 1, in routine 15
-- (`Em37_mv0f_br`, `0x4ab860`), held off the body until the room's script
-- raises `Sce_free0`'s bit 0.
--
-- Ported so far: the root's place, the init, the quake it asks of the body
-- (`Em37_hari_quake`, `0x4ac890`), the routines of the room's scene: 15
-- and 8, the whip (9, `Em37_mv09_br`, `0x4a9df0`), the hang (10,
-- `Em37_mv0a_br`, `0x4aa380`), the way back in (6, `Em37_mv06_br`,
-- `0x4a9a80`) and the wait out of sight (0, `Em37_mv00_br`, `0x4a8e40`),
-- the volley's lash (11, `Em37_mv0b_br`, `0x4aa5a0`) and its death (14,
-- `Em37_mv0e_br`, `0x4ab140`), which the dying body sends it into, its
-- four boxes (`Em37_ob_at`, `0x4ac350`), which the player is pushed out
-- of, and the `Type` 8 work its init makes (`Em37_Set_enemy_work`,
-- `0x4ac570`), whose four boxes further out push the player in its own
-- run (`Em37_ob_at1`, `0x4ac450`) and tell the tentacle so, and the two
-- attacks the idling body sends it into, which those boxes land: the
-- strike (3, `Em37_mv03_br`, `0x4a9570`) and the stab (13, `Em37_mv0d_br`,
-- `0x4aae30`). Routines 1, 2, 4, 5, 7 and 12, which nothing found starts,
-- aren't ported.
--
-- A tentacle is four parts in a row. The draw (`ko_joint_trans2`) scales
-- each part's place on the one before by that one's size, so a tentacle
-- is as far out as `LEN` (part 0's `Size_x`) says: the parts' places
-- follow that (`e:stretch_part`), for the blood that starts on them and
-- for the boxes, which are on the parts as the last draw left them, or as
-- the routine has composed them whole since (`Em37_trans`, `0x4ac180`: the
-- whip and the lash, to find their tip). It is drawn as part 0's mesh by
-- the skin pass (`Em37_after`, `0x4a8dd0`: `MulJh` and `Jh_sort`; the
-- engine's `joint_skin`), which bends it with its four parts and then draws
-- it at part 0's size: along the part's own axes, or, for a lash stuck in
-- the car, along the room's. The draw doesn't scale a tentacle whose root is
-- outside the camera's first zone (`Joint_trans2`'s `Hit_ck_point4`). The parts'
-- places follow that; the skin doesn't, but the zones of room 704's cuts cover
-- the car.
--
-- `e:var` and `e:set_var` are the fields of the original's work from
-- `+0x218` on.

local K <const> = 0 -- `+0x218`: which tentacle it is, from 0.
local ROOT_MODE <const> = 1 -- `+0x219`: where its root is held.
local TOUCH <const> = 2 -- `+0x220`
local QUAKE_CNT <const> = 3 -- `+0x222`: the ticks it shakes the room for.
local LEN <const> = 4 -- `Size_x` of part 0: how far it is out, to 0x1000. The body writes it too.
local BOXES <const> = 6 -- The work with its outer boxes.
local REACH_X <const> = 9 -- `+0x21a`: 0x2000 past where the lash struck.
local REACH_LEN <const> = 10 -- `+0x21c`: how far out it was when it struck.
local STRUCK <const> = 11 -- `+0x223`: the lash has struck.
local RGB <const> = 12 -- Part 0's `Poly_rgb` once its death darkens it (0 before).
local REST <const> = 13 -- `Size_x` of parts 1 to 3: `LEN`, but for a tentacle stuck in the car.
-- Part 1 is its whole way from part 0 (its `Be_flg` without 0x800), and part
-- 0 is drawn at its size along the room's axes (its with 0x2000 for 0x400).
local WHOLE <const> = 14
-- What its death has taken off part 0's `Size_y` and added to its `Size_z`.
local FLAT_Y <const> = 15
local FLAT_Z <const> = 16

-- The fields of the work with the outer boxes (`Type` 8): `K`, and from
-- here the places of parts 3, 2 and 1, nine fields.
local BOX_PARTS <const> = 1

-- The body's fields (`enemy/36/enemy.lua`): the one the quake's bits go
-- in, and the one with the tentacles that are out (bit `K + 4`).
local BODY_QUAKE <const> = 7
local BODY_BUSY <const> = 10

-- `0x52b2e0`: each tentacle's root on the body's part 2.
local ROOT <const> = {
    [0] = { 965, -2243, -1933 },
    { 1615, -706, -2440 },
    { 1409, -683, 2495 },
    { 957, -2426, 1958 },
}

-- `Em37_mv08_br`'s clips.
local RISE_CLIP <const> = { [0] = 14, 14, 16, 15 }

-- `0x52b3b8`: the way each tentacle points (`Cdir_x`, `Cdir_y`, `Cdir_z`)
-- for the hang and for the whip.
local HANG_DIR <const> = { [0] = { 768, 0, 32 }, { 1536, 0, 32 }, { 2560, 0, 32 }, { 3584, 0, 32 } }
local WHIP_DIR <const> = { [0] = { 2304, 0, 128 }, { 2816, 0, 128 }, { 64, 0, -64 }, { 1920, 0, 128 } }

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

-- The root goes with the body's part 2, the core, which the body's init
-- hangs on its part 0 (`ApplyMatrixSV` of the place by its `Workm`, plus
-- where it is), as the last draw left the body.
local function hold_root(e)
    local mode = e:var(ROOT_MODE)
    local k = e:var(K)
    local x, y, z = table.unpack(ROOT[k])
    if mode == 2 then
        y = tdiv(y, 2) - ((k == 1 or k == 2) and 0x5DC or 0x514)
        z = tdiv(z, 2)
    elseif mode ~= 0 then
        return
    end
    x, y, z = e:work0_point(2, x, y, z)
    if x then
        e:set_pos(x, y, z)
    end
end

-- `Em37_Init`, for `Type` 0 and 1. A `Type` 0 one starts at its place on
-- the body by the body's own facing. It makes a second work where it
-- then is, `Type` 8, for its outer boxes.
local function init(e)
    e:set_d_life(0x82)
    e:set_be_flg(e:be_flg() | 8)
    e:routines(1, 0, 0, 0)
    e:set_damage_flg(0)
    e:set_sce_flg(0)
    e:set_damage_cnt(0)
    e:set_life(-1)
    e:set_neck_flags(0)
    e:set_var(ROOT_MODE, 0)
    e:set_var(TOUCH, 0)
    e:set_var(QUAKE_CNT, 0)
    e:set_oba_count(0)
    e:set_shadow(0)
    local k = e:slot() - 1
    e:set_var(K, k)
    e:clip(0, 0, 0)
    e:joint(0x100)
    e:set_be_flg(e:be_flg() | 0xC)
    e:set_unseen_parts(e:unseen_parts() | 0xF)
    e:set_var(LEN, 0)
    local kind = e:kind() & 0xFFF
    if kind == 0 then
        local x, y, z = e:work0_pos()
        if x then
            local at = ROOT[k]
            local dx, dy, dz = e:rot_apply(0, e:work0_angle(), 0, at[1], at[2], at[3])
            e:set_pos(x + dx, y + dy, z + dz)
        end
    end
    e:set_routine(1, 8)
    local boxes = e:spawn(0x37, 8, { [K] = k }, 8)
    if boxes then
        local x, y, z = e:pos()
        e:place_spawn(x, y, z, 0, {}, false)
    end
    e:set_var(BOXES, boxes or 0)
    if kind == 1 then
        e:set_routine(1, 0xF)
        e:set_var(ROOT_MODE, 1)
    end
end

-- Bits of the `Be_flg` of the work with its outer boxes.
local function box_work_bits(e, clear, set)
    local other = e:var(BOXES)
    if other ~= 0 then
        e:slot_be_bits(other, clear, set)
    end
end

local function point(e, dir)
    e:set_cdir(dir[1], dir[3])
    e:set_angle(dir[2])
end

-- The shake of a tentacle that has struck: three `Rnd`s move it by up to
-- 15 each way, one way on even ticks and the other on odd ones.
local function shake(e, ticks)
    local sign = ticks & 1 ~= 0 and -1 or 1
    local x = (e:rnd() & 0xF) * sign
    local y = (e:rnd() & 0xF) * sign
    local z = (e:rnd() & 0xF) * sign
    e:add_pos(x, y, z)
end

-- `Em37_mv08_br`, the scene's entrance. Step 0 holds its clip's first
-- frame with nothing out, the second tentacle's root nearer the core,
-- until the body starts step 1: its root lets go of the body and it grows
-- out by 0x100 a tick through its clip. It then drives itself in along x
-- for 37 ticks, shaking the room for 7 (steps 3 and 4), and waits. From
-- the body's step 6 it works itself further in and shakes for 181 ticks;
-- from 8 it draws back in by 0x40 a tick, turning, until under half out.
local function rise(e)
    local two = e:routine(2)
    local k = e:var(K)
    if two == 0 then
        e:clip(RISE_CLIP[k], 0, 0)
        e:set_hidden_parts(e:hidden_parts() & ~1)
        if k == 1 then
            e:set_unseen_parts(e:unseen_parts() | 1)
            e:set_var(ROOT_MODE, 2)
        end
        e:set_angle(0)
        e:set_cdir(0, 0)
        e:set_var(LEN, 0)
        return
    end
    if two == 1 then
        e:set_routine(2, 2)
        e:set_var(ROOT_MODE, 1)
        e:sound(0)
        two = 2
    end
    if two == 2 then
        if e:joint(0x100) then
            e:set_routine(2, 3)
        end
        local len = i16(e:var(LEN)) + 0x100
        e:set_var(LEN, len > 0x1000 and 0x1000 or len)
        return
    end
    if two == 3 then
        e:clip(0, 0, 7)
        e:set_timer(0, 0)
        e:set_routine(2, 4)
        e:sound(2)
        e:set_var(QUAKE_CNT, 7)
        two = 4
    end
    if two == 4 then
        local ticks = i16(e:timer(0))
        if ticks < 5 then
            e:add_pos(ticks * -10, 0, 0)
        end
        if ticks > 5 and ticks < 0x23 then
            e:add_pos(10, 0, 0)
        end
        if ticks == 0x24 then
            e:set_routine(2, 5)
        end
        e:set_timer(0, (ticks + 1) & 0xFFFF)
    elseif two == 5 then
        e:set_timer(0, 0)
    elseif two == 6 then
        local ticks = i16(e:timer(0))
        if ticks < 0x14 then
            e:add_pos(-ticks, 0, 0)
        end
        if ticks > 0xF and ticks < 0xB4 then
            shake(e, ticks)
        end
        if ticks > 0xA0 then
            e:add_pos(5, 0, 0)
        end
        if ticks == 0xB4 then
            e:set_routine(2, 7)
        end
        e:set_timer(0, (ticks + 1) & 0xFFFF)
    elseif two == 8 then
        e:joint(0x200)
        local len = i16(e:var(LEN)) - 0x40
        e:set_angle(e:angle() + (k < 2 and -0x10 or 0x10))
        if len < 0x800 then
            len = 0
            e:set_routine(2, 9)
            e:sound(0)
        end
        e:set_var(LEN, len)
    end
end

-- Add to `Cdir_z` of the four parts (`Em37_move`, `0x4ac1f0`, turns their
-- matrices to match).
local function bend(e, zero, one, two, three)
    e:turn_part(0, 0, 0, zero)
    e:turn_part(1, 0, 0, one)
    e:turn_part(2, 0, 0, two)
    e:turn_part(3, 0, 0, three)
end

-- Whether the tip (1500 along part 3, the parts composed whole on this
-- tick: `Em37_trans`) has left the car: under the floor (a height above
-- 0), more than 5000 up, or past either side (-27000 and -19800 in z).
local function tip_out(e)
    e:compose_parts()
    local _, y, z = e:drawn_part_point(3, 0x5DC, 0, 0)
    if not y then
        return false
    end
    y, z = i16(y), i16(z)
    return y > 0 or y < -5000 or z < -27000 or z > -0x4D58
end

-- The curl of a tentacle that has struck (`Timer1`, which `Timer2` runs
-- down), until its parts would bend back past straight.
local function curl(e)
    local by = i16(e:timer(1))
    bend(e, by, -by, -by, -(by // 2))
    by = i16(by - e:timer(2) * 2)
    e:set_timer(1, by & 0xFFFF)
    if by == 0 then
        e:set_timer(0, 0)
    end
    local _, turned = e:cdir()
    for part = 0, 3 do
        local _, _, z = e:part_rot(part)
        turned = turned + z
    end
    if turned & 0xFFF > 0x800 then
        bend(e, -by, by, by, by // 2)
        e:set_timer(1, 0)
        e:set_timer(2, 0)
    end
end

-- Steps 1 to 3 of the whip and of the lash: out on clip 0 faster by 8 a
-- tick and, past 0xc00, on clip 2 faster by 0x10, swinging down (`Cdir_z`
-- by `Timer1`, which falls by 4 a tick but for the ticks of step 2). Full
-- out it swings on until its tip leaves the car, where it has struck
-- (step 4).
local function swing_out(e, two)
    if two == 1 then
        e:joint(0x40)
        local speed = e:timer(0)
        local len = i16(e:var(LEN) + speed)
        e:set_var(LEN, len)
        e:set_timer(0, (speed + 8) & 0xFFFF)
        if len > 0xC00 then
            e:set_routine(2, 2)
            e:clip(2, 0, 0x1F)
        end
        local swing = i16(e:timer(1))
        local pitch, roll = e:cdir()
        e:set_cdir(pitch, roll - swing)
        e:set_timer(1, (swing - 4) & 0xFFFF)
        return
    end
    if two == 2 then
        e:joint(0x80)
        local speed = e:timer(0)
        local len = i16(e:var(LEN) + speed)
        e:set_timer(0, (speed + 0x10) & 0xFFFF)
        if len > 0x1000 then
            len = 0x1000
            e:set_routine(2, 3)
            e:sound(0xF)
        end
        e:set_var(LEN, len)
    end
    if two == 2 or two == 3 then
        local swing = i16(e:timer(1))
        local pitch, roll = e:cdir()
        e:set_cdir(pitch, roll - swing)
        if e:routine(2) == 3 then
            e:set_timer(1, (swing - 4) & 0xFFFF)
        end
        if tip_out(e) and e:timer(2) == 0 then
            e:set_routine(2, 4)
        end
        return
    end
end

-- `Em37_mv09_br`, the scene's whip. It points its own way from nearer the
-- core and grows out on clip 0 and then clip 2, faster each tick, swinging
-- down (`Cdir_z` by `Timer1`, which falls by 4 a tick). Full out, it
-- swings on until its tip (1500 along part 3) is under the floor, more than
-- 5000 up or past -27000 or -19800 in z: it has struck (step 4), its root
-- lets go of the body, the room shakes for 7 ticks and its parts curl for
-- 61, until they would bend back past straight. From the body's step 7
-- they uncurl and it shakes for 181 ticks; from 9 it draws back in.
local function whip(e)
    local two = e:routine(2)
    if two == 0 then
        e:clip(0, 0, 0)
        point(e, WHIP_DIR[e:var(K)])
        e:set_timer(1, 0x40)
        e:set_timer(2, 0)
        e:set_timer(0, 0)
        e:set_var(ROOT_MODE, 2)
        e:set_routine(2, 1)
        e:set_var(LEN, 0)
        e:set_hidden_parts(e:hidden_parts() & ~1)
        e:set_oba_count(4)
        e:sound(0)
        two = 1
    end
    if two >= 1 and two <= 3 then
        swing_out(e, two)
        return
    end
    if two == 4 then
        e:set_timer(1, 0x40)
        e:set_timer(0, 0x3C)
        e:set_routine(2, 5)
        e:set_timer(2, 1)
        e:set_var(ROOT_MODE, 1)
        e:sound(2)
        e:set_var(QUAKE_CNT, 7)
        two = 5
    end
    if two == 5 then
        local wait = i16(e:timer(0))
        e:set_timer(0, (wait - 1) & 0xFFFF)
        if wait == 0 then
            e:set_routine(2, 6)
            e:clip(0, 0, 0x3F)
            e:set_timer(0, 8)
        end
        curl(e)
    elseif two == 6 then
        e:set_timer(0, 0)
    elseif two == 7 then
        local ticks = i16(e:timer(0))
        if ticks < 10 then
            bend(e, ticks * -2, ticks * 2, ticks * 2, ticks)
        end
        if ticks > 7 and ticks < 0xAF then
            shake(e, ticks)
        end
        if ticks > 0xA5 then
            bend(e, 4, -4, -4, -2)
        end
        if ticks == 0xB4 then
            e:set_routine(2, 8)
        end
        e:set_timer(0, (ticks + 1) & 0xFFFF)
    elseif two == 9 then
        e:joint(0x40)
        local speed = e:timer(0)
        local len = i16(e:var(LEN) - speed)
        e:set_timer(0, (speed + 4) & 0xFFFF)
        local pitch, roll = e:cdir()
        e:set_cdir(pitch, roll + 8)
        if len < 0 then
            len = 0
            e:set_routine(2, 10)
            e:sound(0)
        end
        e:set_var(LEN, len)
    end
end

-- A blow lands: the player is the tentacle's (`pEnemy_ptr`, for
-- `Pldamage_Em37`, on its second bank's clips) in routine 5 with `one`,
-- with `Damage_cnt`'s 0x80 until that lets them go: no strike and no lash
-- lands on them meanwhile, though a stab does, for less.
local function hold_player(e, one)
    e:pl_set_routine(5, one, 0, 0)
    e:pl_hold()
    e:pl_set_damage_cnt(e:pl_damage_cnt() | 0x80)
end

-- A strike's or a lash's blow: the stagger, forward for a player who faces
-- the way the tentacle does (`Cdir_ck`) and back for one who doesn't.
local function stagger_player(e)
    hold_player(e, e:cdir_player() and 0 or 1)
end

-- `0x52b3e8`: the way a tentacle points for the volley's lash, one of four
-- for each (`K + (Rnd & 3) * 4`).
local LASH_DIR <const> = {
    [0] = { 1920, 0, 128 }, { 64, 0, -64 }, { 64, 0, -64 }, { 1536, 0, 128 },
    { 2048, 0, 128 }, { 2560, 0, 128 }, { 896, 0, 128 }, { 2048, 0, 128 },
    { 2944, 0, 128 }, { 3072, 0, 128 }, { 896, 0, 128 }, { 1280, 0, 128 },
    { 2304, 0, 128 }, { 2816, 0, 128 }, { 64, 0, -64 }, { 1920, 0, 128 },
}

-- How far out a tentacle stuck in the car is while the body carries its
-- root on: `REACH_LEN` by what is left of the 0x2000 to `REACH_X`.
local function stuck_len(e)
    local x = e:pos()
    local part = tdiv((i16(e:var(REACH_X)) - x) * 0x100, 0x2000)
    e:set_var(LEN, i16(((part * i16(e:var(REACH_LEN))) & 0xFFFFFFFF) >> 8))
end

-- `Em37_mv0b_br`, the volley's lash: the whip from the body, which its root
-- stays on, pointing one of four ways by a `Rnd`. Where it strikes it
-- stays (steps 6 to 8), stretched as the body walks on, shaking from the
-- body's step 7; the body's step 9 lets it out to its length again, and it
-- draws back in. Stuck, its first part is drawn its whole way out and the
-- other three keep the length it struck at. A lash that touches a player
-- no blow holds, on a tick it swings on clip 2 (steps 2 and 3, the ones it
-- strikes the car on too), takes 15 off their life, to no less than 0, and
-- staggers them as a strike does.
local function lash(e)
    local two = e:routine(2)
    if two == 0 then
        e:clip(0, 0, 0)
        point(e, LASH_DIR[e:var(K) + (e:rnd() & 3) * 4])
        e:set_timer(1, 0x40)
        e:set_timer(2, 0)
        e:set_timer(0, 0)
        e:set_var(ROOT_MODE, 0)
        e:set_routine(2, 1)
        e:set_var(LEN, 0)
        e:set_hidden_parts(e:hidden_parts() & ~1)
        e:sound(0)
        e:slot_var_bits(0, BODY_BUSY, 0x10 << e:var(K), 0)
        two = 1
    end
    if two >= 1 and two <= 3 then
        swing_out(e, two)
        if two ~= 1 and e:var(TOUCH) & 2 ~= 0 and e:pl_damage_cnt() == 0 then
            e:pl_life_down(0xF, true)
            stagger_player(e)
        end
        return
    end
    if two == 4 then
        e:set_timer(1, 0x40)
        e:set_timer(0, 0x3C)
        e:set_routine(2, 5)
        e:set_timer(2, 1)
        e:sound(2)
        e:set_var(QUAKE_CNT, 7)
        e:set_var(STRUCK, 1)
        two = 5
    end
    if two == 5 then
        local wait = i16(e:timer(0))
        e:set_timer(0, (wait - 1) & 0xFFFF)
        if wait == 0 then
            e:set_routine(2, 6)
            e:clip(0, 0, 0x3F)
            e:set_timer(0, 8)
            local x = e:pos()
            e:set_var(REACH_X, i16(x + 0x2000))
            e:set_var(REACH_LEN, e:var(LEN))
        end
        curl(e)
    elseif two == 6 then
        e:set_var(TOUCH, e:var(TOUCH) | 1)
        e:set_var(WHOLE, 1)
        stuck_len(e)
        e:set_timer(0, 0)
    elseif two == 7 or two == 8 then
        if two == 7 then
            local ticks = i16(e:timer(0))
            if ticks < 10 then
                bend(e, ticks * -2, ticks * 2, ticks * 2, ticks)
            end
            if ticks > 5 and ticks < 0x50 then
                shake(e, ticks)
            end
            if ticks > 0x50 then
                bend(e, 4, -4, -4, -2)
            end
            if ticks == 0x5A then
                e:set_routine(2, 8)
            end
            stuck_len(e)
            e:set_timer(0, (ticks + 1) & 0xFFFF)
        end
        e:set_timer(2, 0)
        e:clip(0, 0, 0x3F)
        stuck_len(e)
    elseif two == 9 then
        local pitch, roll = e:cdir()
        e:set_cdir(pitch, roll - 1)
        local len = i16(e:var(LEN) + 0x80)
        local full = i16(e:var(REACH_LEN))
        if full < len then
            len = full
            e:set_var(TOUCH, e:var(TOUCH) & ~1)
            e:set_var(WHOLE, 0)
            e:set_routine(2, 10)
            e:sound(0)
        end
        e:set_var(LEN, len)
        e:joint(0x40)
    elseif two == 10 then
        e:joint(0x40)
        local speed = e:timer(0)
        local len = i16(e:var(LEN) - speed)
        e:set_timer(0, (speed + 1) & 0xFFFF)
        local pitch, roll = e:cdir()
        e:set_cdir(pitch, roll - 1)
        if len < 0 then
            len = 0
            e:routines(1, 0, 0, 0)
        end
        e:set_var(LEN, len)
    end
end

-- `0x52b3b0`: the way a strike points (`Cdir_x`), by tentacle.
local STRIKE_DIR <const> = { [0] = 896, 1088, 2976, 3200 }

-- `0x52b3a8`, for a strike on clip 7 and on clip 8: the frames between
-- which it swings down by 8 a tick, and those between which it swings by 4
-- more and lands.
local STRIKE_FRAMES <const> = { [0] = { 30, 55, 60, 70 }, { 38, 50, 52, 60 } }

-- `Em37_mv03_br`, the strike the idling body sends a free tentacle into.
-- It comes out pointing its own way by 0x40 a tick on clip 0, levelling
-- off past 0x7e8; past 0xc00 a `Rnd` chooses clip 7 or 8, and full out
-- another the ticks it would wait (which nothing reads). The clip swings it
-- down through its frames, and on the last of them a player its outer
-- boxes touched on the tick before (`TOUCH`'s 4), whom no blow holds, is
-- struck while the body lives: 15 off their life, the stagger, or from
-- more than 6000 off the throw, turned to 0x280 by the first two tentacles
-- and 0xd80 by the others; a player it kills dies their own death. Then
-- clip 0 draws it back in by 0x40 a tick and the body has it back.
local function strike(e)
    local two = e:routine(2)
    local k = e:var(K)
    if two == 0 then
        e:clip(0, 0, 0)
        e:set_routine(2, 1)
        e:set_neck_flags(e:neck_flags() & 0xFD)
        e:set_hidden_parts(e:hidden_parts() & ~1)
        e:set_cdir(STRIKE_DIR[k], -0x240)
        e:set_angle(0)
        e:slot_var_bits(0, BODY_BUSY, 0, 0x10 << k)
        e:sound(0)
        two = 1
    end
    if two == 1 then
        e:joint(0x40)
        local len = i16(e:var(LEN) + 0x40)
        e:set_var(LEN, len)
        if len > 0xC00 then
            e:set_routine(2, 2)
            local clip = e:rnd() & 1
            e:set_timer(3, clip)
            e:clip(7 + clip, 0, 0x1F)
        end
        if len > 0x7E8 then
            local pitch, roll = e:cdir()
            roll = i16(roll + 0x20)
            e:set_cdir(pitch, roll > 0x20 and 0x20 or roll)
        end
    elseif two == 2 then
        e:joint(0x80)
        local len = i16(e:var(LEN) + 0x40)
        if len > 0x1000 then
            len = 0x1000
            e:set_routine(2, 3)
            e:set_timer(0, (e:rnd() & 0xF) + 10)
        end
        e:set_var(LEN, len)
        local frames = STRIKE_FRAMES[e:timer(3)]
        local frame = e:move_cnt()
        if frames[1] < frame and frame < frames[2] then
            local pitch, roll = e:cdir()
            e:set_cdir(pitch, i16(roll + 8))
        end
    elseif two == 3 then
        -- The table is the clip's that began the swing, whichever clip
        -- the end of that one has just started.
        local frames = STRIKE_FRAMES[e:timer(3)]
        if e:joint(0x80) then
            e:set_routine(2, 4)
            e:clip(0, 0, 0x1F)
        end
        local frame = e:move_cnt()
        local pitch, roll = e:cdir()
        if frames[1] < frame and frame < frames[2] then
            roll = i16(roll + 8)
        end
        local lands = frames[3] < frame and frame < frames[4]
        if lands then
            roll = i16(roll + 4)
        end
        e:set_cdir(pitch, roll)
        if lands and e:var(TOUCH) & 4 ~= 0 and e:pl_damage_cnt() == 0 and (e:work0_life() or 0) >= 0 then
            if e:pl_life_down(0xF, false) == 2 then
                e:pl_set_routine(3, 0, 0, 0)
                e:pl_hold()
                e:pl_set_damage_cnt(e:pl_damage_cnt() | 0x80)
            elseif e:distance() > 6000 then
                hold_player(e, 2)
                e:set_player_angle(k < 2 and 0x280 or 0xD80)
            else
                stagger_player(e)
            end
            e:sound(3)
        end
    elseif two == 4 then
        e:joint(0x80)
        local len = i16(e:var(LEN) - 0x40)
        if len < 0 then
            len = 0
            e:routines(1, 0, 0, 0)
            e:slot_var_bits(0, BODY_BUSY, 0x10 << k, 0)
        end
        e:set_var(LEN, len)
    end
end

-- `0x52b468`, by tentacle: the clip a stab swings on and the way it starts
-- tilted (`Cdir_z`).
local STAB <const> = { [0] = { 23, -128 }, { 21, -256 }, { 21, -256 }, { 23, -128 } }

-- `Em37_mv0d_br`, the stab the idling body sends a free tentacle into from
-- further off. It turns to the player by 16 a tick as it comes out on clip
-- 0, tilting up by 8 a tick, and until it is back in its work with the
-- outer boxes pushes under `Be_flg`'s 0x100000 (`Oba_ck_hit`: no more than
-- 100 a box along z or towards -x; a push of more than 100 towards +x is
-- left as it is, with 100 towards +z for its z). Past 0xdf4 its own clip
-- plays; from that clip's frame 21 it swings down faster by 8 a tick, to
-- level, and on frames 26 to 32 a player its outer boxes touched on the
-- tick before is stabbed, once a stab: 15 off their life for one no blow
-- holds (`Damage_cnt` 0), or 10 for one another blow still holds, who has
-- life left, never to less than 0. Clip 0 then draws it back in by 0x80 a
-- tick.
local function stab(e)
    local two = e:routine(2)
    local k = e:var(K)
    if two == 0 then
        e:clip(0, 0, 0)
        e:set_routine(2, 1)
        e:set_hidden_parts(e:hidden_parts() & ~1)
        e:goto_player(0x10)
        e:set_cdir(0, STAB[k][2])
        e:slot_var_bits(0, BODY_BUSY, 0, 0x10 << k)
        e:sound(0)
        e:set_be_flg(e:be_flg() | 0x100000)
        two = 1
    end
    if two == 1 then
        e:goto_player(0x10)
        e:joint(0x40)
        local len = i16(e:var(LEN) + 0x40)
        e:set_var(LEN, len)
        if len > 0xDF4 then
            e:set_routine(2, 2)
            e:set_timer(1, 0)
            e:clip(STAB[k][1], 0, 0x1F)
        end
        local pitch, roll = e:cdir()
        e:set_cdir(pitch, i16(roll - 8))
        return
    end
    if two == 2 then
        local len = i16(e:var(LEN) + 0x40)
        if len > 0x1000 then
            len = 0x1000
            e:set_routine(2, 3)
        end
        e:set_var(LEN, len)
        e:set_timer(3, 0)
    end
    if two == 2 or two == 3 then
        local frame = e:move_cnt()
        if frame > 0x14 then
            local swing = i16(e:timer(1))
            local pitch, roll = e:cdir()
            roll = i16(roll + swing)
            e:set_cdir(pitch, roll > 0 and 0 or roll)
            e:set_timer(1, (swing + 8) & 0xFFFF)
        end
        if frame > 0x19 and frame < 0x21 and e:var(TOUCH) & 4 ~= 0 then
            if e:pl_damage_cnt() == 0 then
                e:pl_life_down(0xF, true)
                hold_player(e, 3)
                e:sound(3)
                e:set_timer(3, 1)
            elseif e:timer(3) == 0 and e:player_life() >= 0 then
                e:pl_life_down(10, true)
                hold_player(e, 4)
                e:sound(3)
                e:set_timer(3, 1)
            end
        end
        if e:joint(0x80) then
            e:set_routine(2, e:routine(2) + 1)
        end
        return
    end
    if two == 4 then
        e:set_routine(2, 5)
        e:clip(0, 0, 0x3F)
        two = 5
    end
    if two == 5 then
        e:joint(0x40)
        local len = i16(e:var(LEN) - 0x80)
        if len < 0 then
            len = 0
            e:routines(1, 0, 0, 0)
            e:slot_var_bits(0, BODY_BUSY, 0x10 << k, 0)
            e:set_be_flg(e:be_flg() & ~0x100000)
        end
        e:set_var(LEN, len)
    end
end

-- `Em37_mv0a_br`, the scene's hang: on the body again, pointing its own
-- way, it grows out by 0x40 a tick on clip 0 and, past half out, on one of
-- clips 9 to 11, then writhes on a clip of those three from a frame two
-- `Rnd`s choose, each for 60 to 75 ticks (30 to 45 the first time). The
-- body's step 4 has it lash once on clip 7 or 8 and writhe again.
local function hang(e)
    local two = e:routine(2)
    local k = e:var(K)
    if two == 0 then
        e:set_routine(2, 1)
        e:clip(0, 0, 0)
        e:set_hidden_parts(e:hidden_parts() & ~1)
        point(e, HANG_DIR[k])
        e:set_var(ROOT_MODE, 0)
        e:sound(0)
        two = 1
    end
    if two == 1 then
        e:joint(0x40)
        local len = i16(e:var(LEN) + 0x40)
        e:set_var(LEN, len)
        if len > 0x800 then
            e:set_routine(2, 2)
            e:clip(9 + k % 3, 0, 0x1F)
        end
    elseif two == 2 then
        e:joint(0x80)
        local len = i16(e:var(LEN) + 0x40)
        if len > 0x1000 then
            len = 0x1000
            e:set_routine(2, 3)
            e:set_timer(0, (e:rnd() & 0xF) + 0x1E)
        end
        e:set_var(LEN, len)
    elseif two == 3 then
        e:joint(0x40)
        local wait = i16(e:timer(0))
        e:set_timer(0, (wait - 1) & 0xFFFF)
        if wait == 0 then
            local frame = e:rnd() % 0x5A
            e:clip(9 + e:rnd() % 3, frame, 0x3F)
            e:set_timer(0, (e:rnd() & 0xF) + 0x3C)
        end
    else
        if two == 4 then
            e:set_routine(2, 5)
            e:clip(7 + (e:rnd() & 1), 0, 0x1F)
        end
        if e:joint(0x80) then
            e:set_routine(2, 3)
            e:clip(9 + e:rnd() % 3, 0, 0x3F)
            e:set_timer(0, (e:rnd() & 0xF) + 0x1E)
        end
    end
end

-- `Em37_mv06_br`: back in, by 0x40 a tick on clip 0, and then out of sight.
local function draw_in(e)
    local two = e:routine(2)
    if two == 0 then
        e:clip(0, 0, 0x1F)
        e:set_routine(2, 1)
    elseif two ~= 1 then
        return
    end
    e:joint(0x80)
    local len = i16(e:var(LEN)) - 0x40
    if len < 0 then
        len = 0
        e:routines(1, 0, 0, 0)
    end
    e:set_var(LEN, len)
end

-- `Em37_mv00_br`: out of sight on clip 0, with a `Rnd` for a wait.
local function hidden(e)
    if e:routine(2) == 0 then
        e:clip(0, 0, 0x3F)
        e:set_routine(2, 1)
        e:set_neck_flags(e:neck_flags() & 0xFD)
        e:set_timer(0, (e:rnd() & 0x3F) + 0x3C)
        e:set_hidden_parts(e:hidden_parts() | 1)
    end
end

-- `Em37_mv0f_br`, the first tentacle's before the scene: held on clip 13's
-- first frame at its full length, out of the pushes, until the room's
-- script raises `Sce_free0`'s bit 0. Then clip 13 plays at 0x40 and it
-- goes on to the entrance, on the body again.
local function held(e)
    local two = e:routine(2)
    if two == 0 then
        e:set_angle(0)
        e:set_cdir(0, 0)
        e:clip(0xD, 0, 0)
        e:set_be_flg(e:be_flg() | 2)
        box_work_bits(e, 0, 2)
        e:set_var(LEN, 0x1000)
        if e:sce_free(0) & 1 ~= 0 then
            e:set_routine(2, 1)
        end
    elseif two == 1 then
        if e:joint(0x40) then
            e:set_routine(2, 2)
        end
    elseif two == 2 then
        e:routines(1, 8, 0, 0)
        e:set_var(ROOT_MODE, 0)
        e:set_var(LEN, 0)
        e:set_be_flg(e:be_flg() & ~2)
        box_work_bits(e, 2, 0)
    end
end

-- An effect of blood on a part, its row by a `Rnd` and its size by
-- another, at a place on the part.
local function bleed(e, row, size, part, x, y, z)
    row = row + (e:rnd() & 1)
    e:effect(0, row, e:rnd() * 8 + size, e:angle(), part, x or 0, y or 0, z or 0)
end

-- The same, at a place up to 128 off each way by three `Rnd`s.
local function spatter(e, row, size)
    local x = 0x80 - e:rnd()
    local y = 0x80 - e:rnd()
    local z = 0x80 - e:rnd()
    bleed(e, row, size, 0, x, y, z)
end

-- `Em37_mv0e_br`, its death. It shows, straight, out of the pushes and
-- marked out in the body's field; it grows out by 0x100 a tick on clip 0
-- and, past half out, on one of clips 17 to 20, and full out lets go of
-- the body and writhes on clip 17 or 18 for 100 to 131 ticks (step 3).
-- Then, on clip 19 or 20, it falls, faster by 2 a tick, and bounces off
-- the floor (a height of -50) four times, each a sixteenth as fast, with
-- sound 1 (step 4); lies for 150 ticks, darkening every fourth (step 5);
-- and on one of clips 9 to 11 shrinks by 6 a tick, darkening, until its
-- blend runs down to 0x40 (step 6), its first part flatter by 0x20 a tick
-- and wider by 0x10 (`Size_y` and `Size_z`, which the draw scales the
-- second part's place by). It bleeds throughout: every other tick of its
-- clip, every fourth and every eighth as it goes.
local function die(e)
    local two = e:routine(2)
    if two == 0 then
        e:set_routine(2, 1)
        e:clip(0, 0, 0)
        e:set_hidden_parts(e:hidden_parts() & ~1)
        e:set_cdir(0, 0)
        e:set_angle(0)
        e:slot_var_bits(0, BODY_BUSY, 0, 0x10 << e:var(K))
        e:set_be_flg(e:be_flg() | 2)
        box_work_bits(e, 0, 2)
        two = 1
    end
    if two == 1 then
        e:joint(0x40)
        local len = i16(e:var(LEN) + 0x100)
        e:set_var(LEN, len)
        if len > 0x800 then
            e:set_routine(2, 2)
            e:clip(0x11 + (e:rnd() & 3), 0, 0x1F)
        end
        if e:move_cnt() & 1 == 0 then
            spatter(e, 0x10, 0x2770)
        end
    elseif two == 2 then
        if e:joint(0x80) then
            e:set_routine(2, 3)
        end
        local len = i16(e:var(LEN) + 0x100)
        e:set_var(LEN, len)
        if len > 0x1000 then
            e:set_routine(2, 3)
            local clip = 0x11 + (e:rnd() & 1)
            e:set_var(ROOT_MODE, 1)
            e:clip(clip, 0, 0x1F)
            e:set_timer(1, 0)
            e:set_timer(3, 3)
            e:set_timer(0, (e:rnd() & 0x1F) + 100)
        end
        if e:move_cnt() & 3 == 0 then
            spatter(e, 0x10, 0x1FA0)
        end
    elseif two == 3 then
        if e:joint(0x80) then
            e:clip(0x11 + (e:rnd() & 1), 0, 0x1F)
        end
        local left = i16(e:timer(0))
        e:set_timer(0, (left - 1) & 0xFFFF)
        if left == 0 then
            e:set_routine(2, 4)
            local clip = 0x13 + (e:rnd() & 1)
            e:set_timer(3, 3)
            e:clip(clip, 0, 0x3F)
        end
        if e:move_cnt() & 7 == 0 then
            spatter(e, 0, 0x1FA0)
        end
    elseif two == 4 then
        e:joint(0x40)
        local speed = i16(e:timer(0))
        e:add_pos(0, speed, 0)
        if i16(speed + 2) < 0x3D then
            e:set_timer(0, (speed + 2) & 0xFFFF)
            if e:move_cnt() & 1 == 0 then
                bleed(e, 0, 0x1FA0, 0)
            end
            if e:move_cnt() & 7 == 0 then
                spatter(e, 0x10, 0x1FA0)
            end
        else
            e:set_timer(0, (speed + 0x20) & 0xFFFF)
        end
        local _, y = e:pos()
        if y > -50 then
            speed = i16(e:timer(0))
            e:set_timer(0, (-speed // 16) & 0xFFFF)
            local bounces = e:timer(3) & 0xFF
            e:add_pos(0, -speed, 0)
            e:set_timer(3, (bounces - 1) & 0xFF)
            if bounces == 0 then
                e:set_routine(2, 5)
                e:set_timer(0, 0x96)
            end
            for part = 0, 2 do
                bleed(e, 0, 0x1FA0, part)
            end
            e:sound(1)
        end
    elseif two == 5 then
        if e:joint(0x40) then
            e:clip(0x13 + (e:rnd() & 1), 0, 0x3F)
        end
        local left = i16(e:timer(0))
        e:set_timer(0, (left - 1) & 0xFFFF)
        if left == 0 then
            local clips = e:rnd() + e:rnd()
            e:set_routine(2, 6)
            e:clip(9 + clips % 3, 0, 0x7F)
        end
        if e:timer(0) & 3 == 0 then
            local rgb = e:var(RGB)
            rgb = (rgb == 0 and 0x808080 or rgb) - 0x10101
            e:set_var(RGB, rgb)
            e:set_part_rgb(0, rgb)
        end
        if e:move_cnt() & 1 == 0 then
            spatter(e, 0, 0x1FA0)
        end
    elseif two == 6 then
        e:joint(0x20)
        e:set_var(LEN, i16(e:var(LEN) - 6))
        e:set_var(FLAT_Y, e:var(FLAT_Y) + 0x20)
        e:set_var(FLAT_Z, e:var(FLAT_Z) + 0x10)
        local rgb = e:var(RGB)
        if rgb == 0 then
            rgb = 0x808080
        end
        if rgb & 0xFF ~= 0x20 then
            rgb = rgb - 1
        end
        if rgb & 0xFF00 ~= 0 then
            rgb = rgb - 0x100
        end
        if rgb & 0xFF0000 ~= 0x300000 then
            rgb = rgb - 0x10000
        end
        e:set_var(RGB, rgb)
        e:set_part_rgb(0, rgb)
        if e:hokan() == 0x40 then
            e:set_routine(2, 7)
        end
    end
end

local ROUTINE <const> = {
    [0] = hidden,
    [3] = strike,
    [6] = draw_in,
    [8] = rise,
    [9] = whip,
    [10] = hang,
    [11] = lash,
    [0xD] = stab,
    [0xE] = die,
    [0xF] = held,
}

-- `Em37_hari_quake`: its bit of the body's quake (bit `K + 1`) is up while
-- its count runs down.
local function quake(e)
    local bit = 2 << e:var(K)
    local count = e:var(QUAKE_CNT)
    if count ~= 0 then
        e:set_var(QUAKE_CNT, count - 1)
        e:slot_var_bits(0, BODY_QUAKE, bit, bit)
    else
        e:slot_var_bits(0, BODY_QUAKE, bit, 0)
    end
end

-- A part's place (`Workm`) as the last draw left it, or as the routine has
-- composed it since.
local function part_at(e, part)
    local x, y, z = e:drawn_part_point(part, 0, 0, 0)
    if not x then
        return 0, 0, 0
    end
    return x, y, z
end

-- `Em37_ob_at`: its four boxes, on part 1, on part 0, and a quarter and
-- half of the way from part 1 to part 0. Nothing touches them here (its
-- `Oba_ck_hit` from the player does nothing, as its `Be_flg` has 4): the
-- player's own pushes find them, once the whip has given it `nOba`. The
-- work with the outer boxes is told where parts 3, 2 and 1 are and put in
-- play for this tick, pushing no further than 100 if this one does. (On
-- the tick the init makes that work these writes find no work yet and are
-- dropped: it is made in play, and with every place 0, which is what the
-- original's parts read before their first draw.)
local function boxes(e)
    local x0, y0, z0 = part_at(e, 0)
    local x1, y1, z1 = part_at(e, 1)
    local dx, dy, dz = i16(x0 - x1), i16(y0 - y1), i16(z0 - z1)
    e:set_box(0, x1, y1, z1, 500, 500)
    e:set_box(1, x0, y0, z0, 1200, 500)
    e:set_box(2, x1 + dx // 4, y1 + dy // 4, z1 + dz // 4, 600, 500)
    e:set_box(3, x1 + dx // 2, y1 + dy // 2, z1 + dz // 2, 700, 500)
    e:set_var(TOUCH, e:var(TOUCH) & ~6)
    local other = e:var(BOXES)
    if other == 0 then
        return
    end
    local x2, y2, z2 = part_at(e, 2)
    local x3, y3, z3 = part_at(e, 3)
    for index, value in ipairs({ x3, y3, z3, x2, y2, z2, x1, y1, z1 }) do
        e:set_slot_var(other, BOX_PARTS + index - 1, value)
    end
    e:slot_be_bits(other, 0x100000, 1 | (e:be_flg() & 0x100000))
end

-- `Em37_ob_at1`, all a `Type` 8 work does: its boxes on its tentacle's
-- parts 3, 2 and 1 and halfway from part 1 to part 2, the player's push
-- out of them, which raises `TOUCH`'s 2 and 4 in the tentacle, and out of
-- play again until the tentacle's next run. Its first run stands for the
-- `Em37_Init` the tentacle's own init calls on it, which for `Type` 8
-- leaves it no life and in routine 1, which nothing runs.
local function outer_boxes(e)
    if e:routine(0) == 0 then
        e:set_d_life(0x82)
        e:set_life(-1)
        e:routines(1, 0, 0, 0)
    end
    local at = {}
    for index = 0, 8 do
        at[index] = e:var(BOX_PARTS + index)
    end
    e:set_box(0, at[0], at[1], at[2], 800, 500)
    e:set_box(1, at[3], at[4], at[5], 600, 500)
    e:set_box(2, at[6], at[7], at[8], 600, 500)
    e:set_box(
        3,
        at[6] + i16(at[3] - at[6]) // 2,
        at[7] + i16(at[4] - at[7]) // 2,
        at[8] + i16(at[5] - at[8]) // 2,
        600,
        500
    )
    local touched = e:push_player()
    e:slot_var_bits(e:var(K) + 1, TOUCH, 6, touched and 6 or 0)
    e:set_be_flg(e:be_flg() & ~1)
end

function update(e)
    if e:kind() == 8 then
        outer_boxes(e)
        return
    end
    local zero = e:routine(0)
    -- Nothing fills the tables its hit and its death jump through
    -- (`Em37_Damage`, `0x4ab920`, and `Em37_Die`, `0x4ab950`): a shot
    -- changes nothing of it.
    if zero == 2 or zero == 3 then
        e:restore_routine()
        zero = e:routine(0)
    end
    if zero ~= 0 then
        hold_root(e)
    end
    if zero == 0 then
        init(e)
    elseif zero == 1 then
        local routine = ROUTINE[e:routine(1)]
        if routine then
            routine(e)
        end
    end
    quake(e)
    -- The parts' sizes, which the draw scales the next part's place by
    -- (`ko_joint_trans2`): parts 1 to 3 take part 0's `Size_x` but while it
    -- is stuck in the car, where part 1 is its whole way out too.
    if e:var(TOUCH) & 1 == 0 then
        e:set_var(REST, e:var(LEN))
    end
    local len, rest = i16(e:var(LEN)), i16(e:var(REST))
    local y, z = i16(0x1000 - e:var(FLAT_Y)), i16(0x1000 + e:var(FLAT_Z))
    local whole = e:var(WHOLE) ~= 0
    if whole then
        e:stretch_part(1, 0x1000, 0x1000, 0x1000)
    else
        e:stretch_part(1, len, y, z)
    end
    -- Part 0's own, for the skin (`Jh_sort`): the stuck lash's step 6 takes
    -- its `Be_flg`'s 0x400 for 0x2000, and step 9 gives it back.
    e:set_part_size(0, len, y, z)
    e:size_parts(0x400, 1, not whole)
    e:size_parts(0x2000, 1, whole)
    e:stretch_part(2, rest, 0x1000, 0x1000)
    e:stretch_part(3, rest, 0x1000, 0x1000)
    e:seq_sound()
    boxes(e)
end
