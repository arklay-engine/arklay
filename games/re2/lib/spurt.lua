-- A magnum's spurt out of the far side of William Birkin's later forms:
-- `FUN_00499750` for G3 (`Em_33`) and `FUN_0049ffe0` for G4 (`Em_34`), the
-- same code on each form's own fields. `enemy/33/enemy.lua` and
-- `enemy/34/enemy.lua` load this.

local M = {}

local function i16(value)
    value = value & 0xFFFF
    return value >= 0x8000 and value - 0x10000 or value
end

-- A tick of it, toward where the player was when it began, for three
-- ticks: eight drops a tick along a line from part 9's height, each other
-- one scattered by two `Rnd`s, 20 `Rnd`s a tick in all. `state`, `count` and
-- `dir` are the entity's fields for its step (1 starts it, 2 while it
-- runs), its drops so far, a signed byte (G4's may start as anything, see
-- its init), and the direction it began with.
function M.run(e, state, count, dir)
    local step = e:var(state)
    if step == 1 then
        e:set_var(state, 2)
        e:set_var(count, 0)
        e:set_var(dir, e:direction_to_player())
    elseif step ~= 2 then
        return
    end
    local to = i16(e:var(dir))
    local n = e:var(count)
    local ax, ay, az = e:rot_apply(0, to, 0, i16(n * -100), 200, 0)
    local step_y = e:damage_no() % 3 == 0 and 500 or -500
    local bx, _, bz = e:rot_apply(0, to, 0, -100, step_y, 0)
    local x, _, z = e:pos()
    x, z = i16(x), i16(z)
    local _, part_y = e:drawn_part_point(9, 0, 0, 0)
    local y = i16((part_y or 0) + ay)
    for drop = 1, 8 do
        local k = drop - 1
        local px, pz, row, size
        if drop % 2 == 1 then
            px = i16(bx * k + x + ax)
            pz = i16(bz * k + z + az)
            size = 0x65C - n * 0x24 - e:rnd()
            row = 1
        else
            px = i16(bx * k - e:rnd() + x + 0x80 + ax)
            pz = i16(bz * k - e:rnd() + z + 0x80 + az)
            size = 0x65C - n * (drop == 8 and 0x1E or 0x24) - e:rnd()
            row = e:rnd() & 1 == 0 and 1 or 0
        end
        e:call_effect(0, row, size & 0xFFFF, to, px, y, pz)
        if drop == 2 and n == 1 then
            e:call_effect(0, 2, 0x17D0, i16(to + 0x800), px, y, pz)
            e:call_effect(0, 2, 0xC18, i16(to + 0x800), px, y, pz)
        end
        local was = n
        n = ((n + 0x81) & 0xFF) - 0x80
        if drop == 8 and was > 0x10 then
            e:set_var(state, 0)
        end
    end
    e:set_var(count, n)
end

return M
