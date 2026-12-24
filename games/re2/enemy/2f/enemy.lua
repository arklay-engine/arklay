-- The vines, `Em_2F` (entity id 0x2f).
--
-- A room places one with `Type` 0 as the template the ivy grows its own from
-- (`Set_enemy_work`), and some alone, with `Type` 0x20 and up. An ivy's vine
-- has the part it grows on, plus one, in `Type`'s low byte, and its ivy in
-- the `parent_` bindings: it sits on that part each tick, and takes its routine from the
-- command the ivy left in its `+0x225` and `+0x227`. The engine runs the
-- animation and `Oba_ck_em` and `Sca_ck_em` after `update`.
--
-- When its ivy dies the vine falls with it (`Routine_0` 2), and the chosen
-- one lashes the player who comes near. Its ivy's commands 0x44 to 0x46 send
-- it to `Routine_0` 2's rise, melt and blowing off. A vine alone sways and
-- lashes in `Routine_1` 9; a shot sends it back there, and the flame burns
-- it (`Routine_0` 3). The burn and the melt shrink it (`Size`, which the
-- draw scales the body by while `Be_flg`'s `0x800` is up). The engine draws
-- it as its part 0's mesh bent over its three parts (`crate::joint_skin`,
-- the original's `Jh_set` skin).

local INDEX <const> = 0 -- `+0x218`: which of its ivy's vines, from 0.
local BITS <const> = 1 -- `+0x219`: the commands `+0x227` that are for it.
local YAW <const> = 5 -- `+0x220`: its turn from its ivy's; its memory's until its first move.
local WAIT <const> = 6 -- `+0x222`.
local CHOSEN <const> = 7 -- `+0x223`.
local SPIN <const> = 8 -- `+0x224`: the turn `Em_2F`'s init chose.
local ROLL <const> = 9 -- `+0x226`: its roll from its ivy's.
local HIT <const> = 10 -- `+0x229`: its lash hit this swing.
local SHAKEN <const> = 11 -- `+0x22a`: state 6 ran.
local FALLEN <const> = 12 -- `+0x22b`: state 8 ran.
local ALONE <const> = 13 -- `+0x22c`: placed alone, with no ivy.
local LASHES <const> = 14 -- `+0x22f`: the lashes left after its ivy dies.
local KEPT_TWO <const> = 15 -- `+0x22d`: a vine alone's last `Routine_2`.
local KEPT_THREE <const> = 16 -- `+0x22e`: and its `Routine_3`.
local SIZE <const> = 17 -- `Size`: a vine's scale as it burns or melts.
local RGB <const> = 18 -- Its parts' `Poly_rgb` as last set, plus one.
local BLOWN <const> = 19 -- `+0x230`: its parts were blown off.

-- `Size`, for the routines that read it back and for the draw.
local function shrink(e, size)
    e:set_var(SIZE, size)
    e:set_size(size)
end

-- `fg_room_enemy`'s bit for a vine alone that has burnt.
local ROOM_BURNT <const> = 0x10

-- The ivy's fields (`lib/ivy.lua`).
local IVY_TARGET <const> = 0
local IVY_COMMAND <const> = 8
local IVY_COMMAND_TO <const> = 9
local IVY_F238 <const> = 16

local KIND_GROWN <const> = 0x2000
local KIND_TEMPLATE <const> = 0x4000

local function i16(value)
    value = value & 0xFFFF
    return value >= 0x8000 and value - 0x10000 or value
end

local function set_clip(e, word)
    e:clip(word & 0xFF, (word >> 8) & 0xFF, (word >> 16) & 0xFF)
end

-- `0x52a124`, `FUN_0048a220`'s rows: `Esp_call`'s kind, row and size, at a
-- part's `Workm`, along the vine.
local PART_EFFECTS <const> = {
    [0] = { 0, 0x11, 0x1000 },
    { 0, 0x11, 0x800 },
    { 4, 0xF, 0xC00 },
    { 6, 0, 0x1000 },
    { 5, 6, 0x1000 },
    { 5, 6, 0x800 },
}

local function part_effect(e, part, row)
    local entry = PART_EFFECTS[row]
    e:effect(entry[1], entry[2], entry[3], e:angle(), part, 0, 0, 0)
end

-- Its three parts' `Poly_rgb`, kept (plus one) for `darken`.
local function paint(e, rgb)
    e:set_var(RGB, rgb + 1)
    for part = 0, 2 do
        e:set_part_rgb(part, rgb)
    end
end

-- `FUN_00489ed0`: on its ivy's part, turned as the ivy is and by its own.
local function place(e)
    local part = (e:kind() & 0xFF) - 1
    local x, y, z = e:parent_part(part)
    e:set_pos(x, y, z)
    e:set_angle(e:var(YAW) + e:parent_angle())
    e:set_tilt(0, e:var(ROLL) & 0xFFF)
end

-- `FUN_00488a70`.
local function init(e)
    e:routines(1, 0, 0, 0)
    e:set_be_flg(e:be_flg() | 0x44A)
    e:set_life(-1)
    e:set_neck_flags(1)
    e:set_var(WAIT, 0)
    e:set_var(ROLL, 0)
    e:set_var(HIT, 0)
    e:set_var(SHAKEN, 0)
    e:set_var(FALLEN, 0)
    e:set_body_ofs_x(0)
    e:set_body_box(-500, 500, 500, 500)
    local rnd = e:rnd()
    e:set_kind(e:kind() | KIND_GROWN)
    e:clip(0, rnd & 15, 7)
    e:view_parts_alone(1 << 1 | 1 << 2)
    if e:kind() & 0xFF == 0 then
        e:set_be_flg(e:be_flg() | 0x80400)
        e:set_kind(e:kind() | KIND_TEMPLATE)
        e:set_vine_hits(0)
        return
    end
    e:set_var(ALONE, 0)
    -- Its part 0's `Be_flg` takes `0x4000`: the part is the vine's whole
    -- length, which the draw bends over its three parts (`FUN_0048a2e0`) and
    -- doesn't draw as it is.
    e:set_unseen_parts(1)
    if e:kind() & 0xFF < 0x20 then
        e:set_kind(e:kind() | KIND_TEMPLATE)
        local turn = e:rnd() * 2
        e:set_angle(turn)
        e:set_var(SPIN, turn)
        place(e)
        return
    end
    -- Alone (`Routine_1` 9).
    e:set_tilt(0x400, 0)
    e:set_routine(1, 9)
    e:set_var(ALONE, 1)
    e:set_be_flg(e:be_flg() | 0x18010000)
    if e:kind() == 0x2021 then
        e:set_life(-1)
    else
        e:set_life(1)
        e:set_angle(0x800)
    end
end

-- `FUN_00488d40`: at rest on the ivy, `Routine_1` 0 to 2.
local function rest(e)
    if e:routine(2) == 0 then
        e:set_var(YAW, e:var(SPIN))
        e:set_routine(2, 1)
        e:set_var(ROLL, 0)
        local one = e:routine(1)
        set_clip(e, (((e:var(INDEX) << (one + 2)) + 0x700) * 0x100 + one) & 0xFFFFFFFF)
    end
    e:joint(0x200)
    place(e)
end

-- Where its ivy's target (`+0x218`) stands: `pPl`, or `splayer_work`.
local function target_xz(e)
    local x, _, z
    if e:parent_var(IVY_TARGET) ~= 0 then
        x, _, z = e:splayer_work_pos()
    end
    if not x then
        x, _, z = e:player_pos()
    end
    return x, z
end

-- How far from it that target is.
local function target_distance(e)
    if e:parent_var(IVY_TARGET) ~= 0 then
        return e:l_spl() & 0x3FFFFFFF
    end
    return e:distance()
end

-- `FUN_00489030`: `Routine_1` 4, wrapped round the player the ivy holds.
local function wrap(e)
    local sub = e:routine(2)
    if sub == 0 then
        e:set_routine(2, 1)
        local a = e:rnd()
        local b = e:rnd()
        set_clip(e, (a & 7) * 0x100 + 0x70005 + (b & 1))
        local bx, _, bz = e:pos()
        local tx, tz = target_xz(e)
        e:set_timer(0, e:direction(bx, bz, tx, tz))
        sub = 1
    end
    if sub == 1 then
        e:set_var(YAW, i16(e:timer(0) - e:parent_angle()))
        e:set_var(ROLL, i16(e:var(ROLL) - 0x100 - (e:rnd() & 0x1F)))
        if e:var(ROLL) < -0x3FF then
            e:set_routine(2, 2)
        end
    elseif sub == 2 then
        if e:parent_var(IVY_COMMAND_TO) ~= 0 then
            e:set_routine(2, 3)
            set_clip(e, e:var(INDEX) * 0x800 + 0x70001)
        end
    elseif sub == 3 then
        e:set_var(YAW, i16(e:timer(0) - e:parent_angle()))
        e:set_var(ROLL, i16(e:var(ROLL) + (e:rnd() & 0x1F) + 0x100))
        e:joint(0x200)
        if e:var(ROLL) >= 0 then
            e:set_routine(2, 4)
        end
    end
    e:joint(0x200)
    place(e)
end

-- `FUN_004891a0`: `Routine_1` 5, shaken by its ivy's hit, then at rest.
local function shaken(e)
    if e:routine(2) == 0 then
        e:set_routine(2, 1)
        local rnd = e:rnd()
        e:set_var(ROLL, 0)
        e:clip(5, rnd & 7, 7)
        e:set_var(YAW, e:var(SPIN))
    end
    if e:joint(0x200) then
        e:routines(1, 2, 0, 0)
    end
    place(e)
end

-- `FUN_00489210`: `Routine_1` 6.
local function shake(e)
    e:set_var(SHAKEN, 1)
    e:joint(0x200)
    e:set_var(CHOSEN, e:var(CHOSEN) & 0x7F)
    e:set_routine(2, 0)
    e:set_routine(3, 0)
    e:set_routine(1, e:var(FALLEN) == 0 and 2 or 8)
end

-- `FUN_00489260`: `Routine_1` 7.
local function hang(e)
    e:joint(0x200)
    e:set_var(ROLL, 0x400)
    place(e)
end

-- `FUN_00489290`: `Routine_1` 8.
local function drop(e)
    if e:routine(2) == 0 then
        e:set_var(ROLL, 0x400)
        e:set_routine(2, 1)
        e:set_var(FALLEN, 1)
        local rnd = e:rnd()
        e:clip(0, rnd & 7, 0)
        e:joint(0x200)
        if e:var(CHOSEN) == 1 and e:var(SHAKEN) == 0 then
            e:routines(2, 2, 0, 0)
            e:set_var(WAIT, 0)
            e:set_timer(2, 1)
        end
    end
    place(e)
end

-- `fg_room_enemy`'s bit for a hit that left the player on their last legs.
local ROOM_SPAT <const> = 0x20

-- `FUN_0048a050(e, 0)`: the vine's parts 1 and 2 within 700 of the player, on
-- the player's floor, take `down` (`Pl_life_down` that can't kill) and send
-- them into their hit, front or back (`FUN_004b2670`). -1 when the player is
-- already reeling (`+0x1d3`'s 0x80).
local function lash_hits_player(e, down)
    local px, _, pz = e:player_pos()
    for part = 1, 2 do
        local x, _, z = e:own_part(part)
        if e:player_life() >= 0 and e:point_within(px, pz, x, z, 700) and e:same_floor() then
            if e:pl_damage_cnt() & 0x80 ~= 0 then
                return -1
            end
            local result = e:pl_life_down(down, true)
            if result == 2 then
                e:pl_set_routine(3, 0, 0, 0)
            else
                if result == 1 then
                    e:set_room_enemy(e:room_enemy() | ROOM_SPAT)
                end
                e:pl_set_routine(2, e:cdir_player() and 1 or 0, 0, 0)
                e:pl_set_damage_cnt(e:pl_damage_cnt() | 0x80)
            end
            e:sound(0)
            return 1
        end
    end
    return 0
end

-- `FUN_0048a050(e, 1)`: the same on the partner. `Spl_life_down` with 1 only
-- gives 0.
local function lash_hits_partner(e, down)
    local px, _, pz = e:splayer_pos()
    for part = 1, 2 do
        local x, _, z = e:own_part(part)
        if e:splayer_life() >= 0 and e:point_within(px, pz, x, z, 700)
            and e:splayer_floor() == e:floor() then
            if e:splayer_damage_cnt() & 0x80 ~= 0 then
                return -1
            end
            e:splayer_life_down(down, 1)
            e:splayer_set_routine(2, e:cdir_splayer() and 1 or 0, 0, 0)
            e:splayer_set_damage_cnt(e:splayer_damage_cnt() | 0x80)
            e:sound(0)
            return 1
        end
    end
    return 0
end

-- `FUN_0048a010`: the player, then the partner with them.
local function lash_hits(e, down)
    local hit = lash_hits_player(e, down)
    if hit == 0 and e:splayer_pos() then
        hit = lash_hits_partner(e, down)
    end
    return hit
end

-- `FUN_00488db0`: `Routine_1` 3, the vine's own lash, by `Routine_2`.
local function lash(e)
    local two = e:routine(2)
    if two == 0 then
        -- `0x488e10`: a wait of 1 to 4 ticks, longer for the later vines.
        e:set_routine(2, 1)
        e:set_timer(0, (e:rnd() & 3) + e:var(INDEX) * 2 + 1)
        e:joint(0x200)
    elseif two == 1 then
        -- `0x488e60`: then the swing's clip and its aim at the player.
        local left = (e:timer(0) - 1) & 0xFFFF
        e:set_timer(0, left)
        if left == 0 then
            e:set_routine(2, 2)
            e:set_var(HIT, 0)
            e:clip(4, 0, 7)
            local aim = e:parent_angle()
            local bits = e:var(BITS)
            if bits == 3 then
                aim = aim + ((e:rnd() & 1) << 11) + 0x400
            else
                aim = (bits & 2 ~= 0 and 0x800 or 0) - 0x400 + aim
            end
            local px, pz = target_xz(e)
            e:set_timer(1, (aim + e:goto_ck(px, pz, 0x100)) & 0xFFFF)
        end
        e:joint(0x200)
    elseif two == 2 then
        -- `0x488f40`: the swing, rolling one way and then the other, and its
        -- hit on the clip's `0x20000` frames.
        e:set_var(YAW, i16(e:timer(1) - e:parent_angle()))
        local done = e:joint(0x200)
        e:seq_sound()
        local seq = e:now_seq()
        if seq & 0x20000 ~= 0 and e:var(HIT) == 0 then
            e:set_var(HIT, lash_hits(e, 5) & 0xFF)
        end
        local away = e:var(BITS) & 1 ~= 0
        if seq & 0x10000 == 0 then
            e:set_var(ROLL, i16(e:var(ROLL) + (away and -0x14 or 0x14)))
        else
            e:set_var(ROLL, i16(e:var(ROLL) + (away and 0x14 or -0x14)))
        end
        -- `FUN_00489000`.
        if done and e:routine(0) == 1 then
            e:routines(1, 2, 0, 0)
            e:set_var(CHOSEN, e:var(CHOSEN) & 0x7F)
        end
    end
    local damage_cnt
    if e:parent_var(IVY_TARGET) ~= 0 then
        damage_cnt = e:splayer_damage_cnt()
    else
        damage_cnt = e:pl_damage_cnt()
    end
    if damage_cnt & 0x80 ~= 0 then
        e:set_var(HIT, 1)
    end
    place(e)
end

-- `FUN_00489380`: a vine alone sways on clip 1 or 2, from a random frame
-- first, until the player comes within 2000 while its wait is out; type
-- 0x21 (room 60E's) only sways.
local function sway(e)
    if e:routine(3) == 0 then
        e:set_routine(3, 1)
        local a = e:rnd()
        local b = e:rnd()
        e:clip(1 + (b & 1), a & 0xF, 7)
    end
    if e:joint(0x200) then
        e:clip(1 + (e:rnd() & 1), 0, 7)
    end
    if e:kind() ~= KIND_GROWN | 0x21 and e:var(WAIT) == 0 and e:distance() < 2000 then
        e:set_routine(2, 1)
        e:set_routine(3, 0)
    end
end

-- `FUN_00489410`: its lash, facing 0x400 on clip 4; on the clip's
-- `0x20000` frames its parts 1 and 2 take 1 off the player within 700
-- (`FUN_0048a010`), once a lash. Then it faces 0x800 again and waits 30 to
-- 45 ticks.
local function whip(e)
    if e:routine(3) == 0 then
        e:set_routine(3, 1)
        e:clip(4, 0, 7)
        e:set_angle(0x400)
        e:set_var(HIT, 0)
    end
    if e:joint(0x200) then
        e:set_routine(2, 0)
        e:set_routine(3, 0)
        local rnd = e:rnd()
        e:set_angle(0x800)
        e:set_var(WAIT, (rnd & 0xF) + 0x1E)
    end
    e:seq_sound()
    if e:now_seq() & 0x20000 ~= 0 and e:var(HIT) == 0 then
        e:set_var(HIT, lash_hits(e, 1) & 0xFF)
    end
end

-- `FUN_00489310`: `Routine_1` 9, a vine placed alone. It keeps its last
-- `Routine_2` and `Routine_3` (`+0x22d`, `+0x22e`) for a hit to go back to,
-- and burns out (`Routine_0` 3, `Routine_1` 0xA) when the scene's
-- `+0x1d4` is 1 or another vine alone has burnt (`fg_room_enemy`'s 0x10).
local function alone(e)
    if e:routine(2) == 0 then
        sway(e)
    else
        whip(e)
    end
    e:set_var(KEPT_TWO, e:routine(2))
    e:set_var(KEPT_THREE, e:routine(3))
    if e:sce_free(0) == 1 or e:room_enemy() & ROOM_BURNT ~= 0 then
        e:set_life(-1)
        e:routines(3, 0xA, 0, 0)
    end
end

local STATES <const> = { [0] = rest, rest, rest, lash, wrap, shaken, shake, hang, drop, alone }

-- `FUN_004894b0`'s `Routine_1` 0: falls with its dead ivy, rolling out to
-- one side and down until part 2 meets the ivy's `Ground`.
local function fall(e)
    local two = e:routine(2)
    if two == 0 then
        e:set_routine(2, 1)
        local rnd = e:rnd()
        e:set_timer(0, rnd & 1 ~= 0 and 0x18 or -0x18)
        e:set_var(YAW, e:var(SPIN))
        e:clip(1, (e:var(INDEX) * 8) & 0xFF, 0xF)
        two = 1
    end
    if two == 1 then
        local turn = i16(e:timer(0))
        e:set_var(YAW, i16(e:var(YAW) + 0x18))
        e:set_var(ROLL, i16(e:var(ROLL) + turn))
        local roll = e:var(ROLL)
        if roll > 0x3FF or roll < -0x3FF then
            e:set_routine(2, 2)
            e:set_timer(0, turn < 1 and -8 or 8)
        end
        e:joint(0x100)
    elseif two == 2 then
        e:set_var(ROLL, i16(e:var(ROLL) - i16(e:timer(0))))
        e:set_var(YAW, i16(e:var(YAW) - 8))
        local _, y = e:own_part(2)
        if e:parent_ground() <= y then
            e:set_routine(2, 3)
            e:set_timer(0, (e:rnd() & 7) + 0xF)
        end
        e:joint(0x100)
    elseif two == 3 then
        if e:joint(0x100) then
            e:set_routine(2, 4)
            e:clip(3, e:var(INDEX) & 0xFF, 0xF)
        end
    elseif two == 4 then
        if e:joint(0x100) then
            if e:var(CHOSEN) == 1 and e:var(SHAKEN) == 0 then
                e:routines(2, 2, 0, 0)
                e:set_var(WAIT, 0)
                e:set_var(LASHES, 2)
            else
                e:set_routine(2, 5)
            end
        end
    end
    place(e)
end

-- `FUN_00489840`: the chosen vine waits by its dead ivy for the player.
local function idle(e)
    local three = e:routine(3)
    if three == 0 then
        e:set_routine(3, 1)
        e:set_timer(0, (e:rnd() & 0x1F) + 0x1E)
        three = 1
    end
    if three == 1 then
        local left = (e:timer(0) - 1) & 0xFFFF
        e:set_timer(0, left)
        if left == 0 then
            e:set_routine(3, 2)
            e:clip(3, 0x3C, 7)
        end
    elseif three == 2 then
        if e:joint(0x200) then
            e:set_routine(3, 0)
        end
    end
    if target_distance(e) < 1000 and e:var(WAIT) == 0 then
        e:set_routine(2, 1)
        e:set_routine(3, 0)
    end
end

-- `FUN_004898f0`: the chosen vine's lash by its dead ivy. It swings on
-- clip 4, its roll turned toward 0x800 by 0x100 a tick, and its parts take
-- 5 off the player within 700 on the clip's `0x20000` frames; from the
-- `0x10000` frame it turns back as many steps, and rests on clip 3 at the
-- roll it started from. The way back goes by that roll's sign (`Timer1` < 1
-- adds), so one that started at roll 0 turns on the same way, as in the
-- original. A miss costs one of its lashes (`+0x22f`); with none left, or
-- after a hit, it waits by its ivy for good (`Routine_2` 2), else it waits
-- 60 ticks.
local function dead_lash(e)
    local three = e:routine(3)
    if three == 0 then
        e:set_routine(3, 1)
        e:set_timer(0, e:var(YAW) & 0xFFFF)
        e:set_timer(1, e:var(ROLL) & 0xFFFF)
        e:clip(4, 0, 7)
        e:set_timer(2, 0)
        e:set_timer(3, 0)
        e:set_var(ROLL, i16(e:var(ROLL) & 0xFFF))
        e:set_var(HIT, 0)
        three = 1
    end
    if three == 1 then
        local away = i16(0x800 - e:var(ROLL))
        if away > 0x100 or away < -0x100 then
            e:set_var(ROLL, i16(e:var(ROLL) + (away < 1 and -0x100 or 0x100)))
            e:set_timer(2, (e:timer(2) + 1) & 0xFF)
        end
        e:joint(0x200)
        e:seq_sound()
        local seq = e:now_seq()
        if seq & 0x20000 ~= 0 and e:var(HIT) == 0 then
            e:set_var(HIT, lash_hits(e, 5) & 0xFF)
        end
        if seq & 0x10000 ~= 0 then
            e:set_routine(3, 2)
        end
    elseif three == 2 then
        if e:timer(3) == 0 and e:joint(0x200) then
            e:set_timer(3, 1)
        end
        local steps = e:timer(2)
        if steps == 0 then
            e:set_routine(3, 3)
            e:set_var(ROLL, i16(e:timer(1)))
            e:clip(3, 0x3C, 7)
            return
        end
        e:set_var(ROLL, i16(e:var(ROLL) + (i16(e:timer(1)) < 1 and 0x100 or -0x100)))
        e:set_timer(2, steps - 1)
    elseif three == 3 then
        e:joint(0x200)
        if e:hokan() == 0 then
            local left = e:var(HIT) == 0 and (e:var(LASHES) - 1) & 0xFF or 0
            e:set_var(LASHES, left)
            if left ~= 0 then
                e:set_routine(2, 0)
                e:set_routine(3, 0)
                e:set_var(WAIT, 0x3C)
                return
            end
            e:set_routine(2, 2)
            e:set_routine(3, 0)
        end
    end
end

-- `FUN_004894b0`'s `Routine_1` 2, by `Routine_2`: the wait, then the lash.
local function wait_dead(e)
    local two = e:routine(2)
    if two == 0 then
        idle(e)
    elseif two == 1 then
        dead_lash(e)
    end
    if e:var(FALLEN) ~= 0 then
        local command = e:parent_var(IVY_COMMAND)
        if command == 7 then
            shake(e)
            e:set_routine(0, 1)
            return
        end
        if command == 0x45 then
            shake(e)
            e:routines(2, 4, 0, 0)
        end
    end
    place(e)
end

-- `FUN_0048a1c0`: its three parts' `Poly_rgb` a step darker, each channel
-- down to 0, from what they last were (`RGB`, plus one; 0 before any).
local function darken(e)
    local rgb = e:var(RGB)
    rgb = rgb == 0 and 0x808080 or rgb - 1
    local darker = 0
    for shift = 0, 16, 8 do
        local channel = (rgb >> shift) & 0xFF
        if channel ~= 0 then
            channel = channel - 1
        end
        darker = darker | channel << shift
    end
    paint(e, darker)
end

-- `0x489af0`: `Routine_1` 3, command 0x44 (an ivy's landing from state 8):
-- it rolls back up from 0x400 by 0x20 a tick, then rests.
local function rise(e)
    local two = e:routine(2)
    if two == 0 then
        e:set_routine(2, 1)
        e:set_var(ROLL, 0x400)
        e:clip(0, (e:var(INDEX) * 8) & 0xFF, 0xF)
        two = 1
    end
    if two == 1 then
        local roll = i16(e:var(ROLL) - 0x20)
        if roll < 0 then
            roll = 0
            e:routines(1, 0, 0, 0)
        end
        e:set_var(ROLL, roll)
    end
    e:joint(0x100)
    place(e)
end

-- `0x489b70`: `Routine_1` 4, command 0x45 (the acid): its parts 0x3F2F5F
-- and row 2's burst at part 0, its clip 5 from a random frame unless it
-- has fallen, and it shrinks by 0x20 a tick from 0x1000 to 0xA00, where it
-- stops and its parts run down for 30 draws.
local function melt(e)
    local two = e:routine(2)
    if two == 0 then
        e:set_routine(2, 1)
        shrink(e, 0x1000)
        e:set_be_flg(e:be_flg() | 0x800)
        paint(e, 0x3F2F5F)
        part_effect(e, 0, 2)
        if e:var(FALLEN) == 0 then
            e:clip(5, e:rnd() & 7, 7)
        end
        two = 1
    end
    if two ~= 1 then
        place(e)
        return
    end
    local size = e:var(SIZE) - 0x20
    if size < 0xA00 then
        e:set_routine(2, 2)
        size = 0xA00
        for part = 0, 2 do
            e:melt_part(part, 0x1E, 0x14, true)
        end
    end
    shrink(e, size)
    if e:var(FALLEN) == 0 then
        e:joint(0x100)
    end
    place(e)
end

-- `0x489c90`: `Routine_1` 5, command 0x46 (the grenade rounds' death): its
-- three parts are blown off along its facing, each with row 0's burst, and
-- it does nothing more.
local function blown(e)
    if e:routine(2) ~= 0 then
        return
    end
    e:set_routine(2, 1)
    e:set_var(BLOWN, 1)
    e:view_parts_with_body(7)
    for part = 0, 2 do
        e:blow_part(part, e:angle(), 100, -200, 5, 0x104010, 30)
        part_effect(e, part, 0)
    end
end

-- `FUN_004894b0`: `Routine_0` 2, by `Routine_1`.
local FALLS <const> = { [0] = fall, nil, wait_dead, rise, melt, blown }

local function falling(e)
    local entry = FALLS[e:routine(1)]
    if entry then
        entry(e)
    end
end

-- `FUN_0048a190`: the command's state, or with `0x40` a `Routine_0`.
local function obey(e, state)
    if state & 0x40 == 0 then
        e:set_routine(1, state)
        e:set_routine(2, 0)
        e:set_routine(3, 0)
    else
        e:routines(2, state & 0xF, 0, 0)
    end
end

-- `FUN_00488c90`.
local function main(e)
    if e:kind() & 0xFF == 0 then
        return
    end
    local state = STATES[e:routine(1)]
    if state then
        state(e)
    end
    if e:var(ALONE) ~= 0 or not e:has_parent() then
        return
    end
    local command = e:parent_var(IVY_COMMAND)
    if command == 0 then
        return
    end
    local wanted = ((command & 0x7F) - 1) & 0xFF
    if e:routine(1) == wanted then
        return
    end
    if command & 0x80 ~= 0 then
        if e:parent_var(IVY_COMMAND_TO) == e:var(INDEX) then
            obey(e, wanted)
        end
    elseif e:parent_var(IVY_COMMAND_TO) & e:var(BITS) ~= 0 then
        obey(e, wanted)
    end
end

-- `FUN_00489d40`: a vine alone that a shot "kills" lives on, back in
-- `Routine_1` 9 where it was. The fifth shot at any of them raises
-- `fg_room`'s flag 0x14, and room 60A's `main_01` then shows a message.
local function shot(e)
    if e:vine_hits() < 4 then
        e:set_vine_hits(e:vine_hits() + 1)
    else
        e:set_flag(5, 0x14, true)
    end
    e:set_life(1)
    e:routines(1, 9, e:var(KEPT_TWO), e:var(KEPT_THREE))
    alone(e)
end

-- `FUN_00489da0`: a vine alone burns (the flame rounds, the flamethrower,
-- or `alone`'s end): its fire's sound once a room (`fg_room_enemy`'s 0x10,
-- which burns the others too), a burst of row 4 or 5 at its three parts
-- every 12 ticks, and it shrinks by 0x20 a tick from 0x1000 to its end
-- (`Routine_0` 7), its parts darkening (`FUN_0048a1c0`). The bursts are
-- called with `Be_flg`'s `0x800` down and follow the shrinking parts.
local function burn(e)
    if e:routine(2) == 0 then
        e:set_routine(2, 1)
        e:set_be_flg(e:be_flg() | 0x800)
        shrink(e, 0x1000)
        local a = e:rnd()
        local b = e:rnd()
        e:set_timer(0, 1)
        e:set_angle(0x800)
        e:clip(5 + (b & 1), a & 7, 7)
        e:set_died()
        if e:room_enemy() & ROOM_BURNT == 0 then
            e:sound(8)
        end
        e:set_room_enemy(e:room_enemy() | ROOM_BURNT)
    end
    e:joint(0x100)
    local left = (e:timer(0) - 1) & 0xFFFF
    e:set_timer(0, left)
    if left == 0 then
        e:set_be_flg(e:be_flg() & ~0x800)
        local row = e:var(SIZE) < 0x801 and 5 or 4
        for part = 0, 2 do
            part_effect(e, part, row)
        end
        e:set_timer(0, 0xC)
        e:set_be_flg(e:be_flg() | 0x800)
    end
    darken(e)
    local size = e:var(SIZE) - 0x20
    if size < 0 then
        e:set_kind(e:kind() | 0x4000)
        shrink(e, 0)
        e:routines(7, 0, 0, 0)
    else
        shrink(e, size)
    end
end

-- `FUN_00489d20`: `Routine_0` 3, a vine alone's hit, by weapon
-- (`DWORD_0052a0d4`): the flame rounds' and the flamethrower's burn it.
local function hit_alone(e)
    if e:var(ALONE) == 0 then
        return
    end
    local weapon = e:routine(1)
    if weapon == 0xA or weapon == 0x10 then
        burn(e)
    elseif weapon ~= 0 then
        shot(e)
    end
end

-- `0x489ec0`: `Routine_0` 7, a burnt vine's end: `Type`'s `0x4400` each tick.
local function burnt(e)
    e:set_kind(e:kind() | 0x4400)
end

local ROUTINES <const> = { [0] = init, main, falling, hit_alone, [7] = burnt }

-- `Em_2F`.
function update(e)
    if e:damage_cnt() & 0x7F ~= 0 then
        e:set_damage_cnt(e:damage_cnt() - 1)
    end
    if e:var(WAIT) ~= 0 then
        e:set_var(WAIT, e:var(WAIT) - 1)
    end
    local routine = ROUTINES[e:routine(0)]
    if routine then
        routine(e)
    end
    -- A shaken vine fades with its burnt or sparked ivy (`+0x238`).
    if e:var(ALONE) == 0 and e:var(SHAKEN) ~= 0 and e:has_parent() and e:parent_var(IVY_F238) ~= 0 then
        darken(e)
    end
end
