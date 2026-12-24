-- An eye that looks about by moving its texture over its polygons:
-- `Em36_core_me_mv` (`0x4a83b0`) for G5's two (`Em_36`), the same code on
-- its own table as `Em34_eye` (`0x4a4100`) has for G4's. G1's
-- (`Em30_core_me_mv`, `0x48f940`) and the G adult's (`Em28_eye`, `0x47bce0`)
-- turn the same way.

local M = {}

-- Some parts have a second copy of their packet, and the step goes to that one
-- (`0x6806b0` for G5's core, `0x6805d0` for G4's part 10). The part's link
-- empties it and its draw fills it (`FUN_004444b0` and `MarniSortEmdGallery`,
-- `0x444ea0`): until the part is drawn for the first time the eye turns and
-- its texture stays, and it is off by those steps from then on. The first
-- draw is only looked for here, in the enemy's own tick, so one made while
-- `fg_stop` holds the enemies is missed; none of G5's is.

-- An eye's fields, from its first: where it looks, where it is to look, how
-- fast it turns, which way and how far its texture has moved, each down the
-- texture and then across it, and whether the part has been drawn.
M.FIELDS = 11
local AT <const> = 0
local TO <const> = 2
local SPEED <const> = 4
local WAY <const> = 6
local MOVED <const> = 8
local DRAWN <const> = 10

local function i8(value)
    value = value & 0xFF
    return value >= 0x80 and value - 0x100 or value
end

-- One way of it: faster by 1 a tick toward where it is to look, a third
-- slower as it passes it, and still there once it is slower than 3, never
-- further than `most` one way and `least` the other. The texture moves as
-- far, if it can.
local function turn(e, at_field, most, least, drawn)
    local to_field = at_field + TO
    local speed_field, way_field = at_field + SPEED, at_field + WAY
    local at, to = e:var(at_field), e:var(to_field)
    local from = at
    local speed, was = e:var(speed_field), e:var(way_field)
    local way = was
    if to < at then
        way = -1
    elseif at < to then
        way = 1
    end
    if was == -way then
        -- C's division, toward 0.
        local twice = speed * 2
        speed = twice < 0 and -(-twice // 3) or twice // 3
    end
    if at == to and speed > -3 and speed < 3 then
        way, speed = 0, 0
    end
    speed = speed + way
    at = i8(at + speed)
    if at > most then
        at = most
    elseif at < least then
        at = least
    end
    e:set_var(at_field, at)
    e:set_var(speed_field, speed)
    e:set_var(way_field, way)
    local moved_field = at_field + MOVED
    if drawn then
        e:set_var(moved_field, e:var(moved_field) + at - from)
    end
    return e:var(moved_field)
end

-- As the body's init leaves the eye with fields from `first`: straight ahead.
-- `second` is whether its part has the second packet.
function M.reset(e, first, second)
    for field = first, first + M.FIELDS - 1 do
        e:set_var(field, 0)
    end
    e:set_var(first + DRAWN, second and 0 or 1)
end

-- Where it is to look (`Em36_core_set_dest`): `down` and `across`, in texels.
function M.look(e, first, down, across)
    e:set_var(first + TO, down)
    e:set_var(first + TO + 1, across)
end

-- A tick of the eye: `triangles` and `quads` of `part`'s mesh are its
-- polygons, and `edges` is how far it looks from the middle, as the table has
-- it: the most and the least down, then the most and the least across.
function M.move(e, first, part, triangles, quads, edges)
    local drawn = e:var(first + DRAWN) ~= 0
    local down = turn(e, first + AT, edges[1], edges[2], drawn)
    local across = turn(e, first + AT + 1, edges[3], edges[4], drawn)
    e:shift_texture(part, triangles, quads, across, down)
    -- This tick's draw comes next.
    if e:in_cut_view() and (e:hidden_parts() | e:unseen_parts()) & 1 << part == 0 then
        e:set_var(first + DRAWN, 1)
    end
end

return M
