-- A player that sees the game (`scripts/re2-sweep.py chase`, oracle/re2.md, "The room sweep"): follows a play run's
-- planned input in arklay, and while an enemy is near fights, walks into it, runs from it, struggles as it is hurt or
-- opens the status screen. Prints the buttons of each traced tick, which become the run's input for both games.
-- Run after the runner's driver for the run, with SEED, FROM (the first tick it may leave the plan on), PULL and BEAT
-- (how long the weapon's trigger is held, and the ticks from a pull to the next) set.
local state = SEED
local function rnd(n) state = (state * 1103515245 + 12345) % 2147483648; return (state >> 12) % n end
local function chance(p) return rnd(100) < p end
local function pick(list) return list[rnd(#list) + 1] end
local function enemies()
    local list, rows = {}, game:re2_zombies()
    if rows == "-" then return list end
    for row in rows:gmatch("[^;]+") do
        local slot, rest = row:match("^(%d+):(.*)$")
        local f = {}
        for word in rest:gmatch("[^,]+") do f[#f + 1] = word end
        list[#list + 1] = { slot = slot, id = tonumber(f[1], 16) or 0, x = tonumber(f[2]), y = tonumber(f[3]), z = tonumber(f[4]),
            r0 = tonumber(f[6]), life = tonumber(f[14] or "0") or 0 }
    end
    return list
end
local px, py, pz, turn = 0, 0, 0, 0
local function off(e)
    local want = math.floor(math.atan(-(e.z - pz), e.x - px) * 2048 / math.pi + 0.5)
    return (want - turn + 0x800) % 0x1000 - 0x800
end
local function near(range, floor)
    local best, far
    for _, e in ipairs(enemies()) do
        if (e.r0 == 1 or e.r0 == 2 or e.r0 == 4) and e.x and math.abs(e.y - py) < (floor or 3000) then
            local d = math.sqrt((e.x - px) ^ 2 + (e.z - pz) ^ 2)
            if d < range and (not far or d < far) then best, far = e, d end
        end
    end
    return best, far
end
-- An act queues steps, first to last. A step is { n, keys } (n ticks of the buttons) or a function that gives a tick's
-- buttons, or nil when it is done (it may put steps before what follows it).
local steps = {}
local function wait(n, ...)
    if n > 0 then steps[#steps + 1] = { n, { ... } } end
end
local function run(f) steps[#steps + 1] = f end
-- What `f` queues comes before the rest of the queue.
local function first(f)
    local rest = steps
    steps = {}
    f()
    for _, step in ipairs(rest) do steps[#steps + 1] = step end
end
local function next_keys()
    while steps[1] do
        local step = steps[1]
        if type(step) == "table" then
            step[1] = step[1] - 1
            if step[1] <= 0 then table.remove(steps, 1) end
            return step[2]
        end
        table.remove(steps, 1)
        local keys = step()
        if keys then
            table.insert(steps, 1, step)
            return keys
        end
    end
end
local function side(by) return by > 0 and "right" or "left" end
local function face(within)
    local left = 30
    run(function()
        local e = near(9000)
        left = left - 1
        if not e or left < 0 then return end
        local by = off(e)
        if math.abs(by) > (within or 100) then return { side(by) } end
    end)
end
local acts = {}
function acts.fight()
    face()
    local tilt = pick({ "", "", "", "", "up", "down", "down" })
    wait(8 + rnd(10), "aim")
    for _ = 1, 2 + rnd(7) do
        local left = 12
        run(function()
            local e = near(9000)
            left = left - 1
            if e and left >= 0 and math.abs(off(e)) >= 160 then return { "aim", side(off(e)) } end
        end)
        run(function()
            local e, d = near(9000)
            if not e then steps = {} return end
            if e.y < py - 1200 then tilt = "up"
            elseif d < 900 and chance(25) then tilt = "down"
            elseif chance(20) then tilt = pick({ "", "up", "down" }) end
            first(function()
                wait(3 + rnd(5), "aim", tilt)
                wait(PULL, "aim", "fire", tilt)
                wait(math.max(2, BEAT - PULL - (chance(20) and rnd(10) or 0)), "aim", tilt)
            end)
        end)
    end
    wait(4 + rnd(12))
end
function acts.hug()
    local left = 90
    run(function()
        local e, d = near(9000)
        left = left - 1
        if not e or left < 0 then return end
        local by = off(e)
        if d < 500 then return {} end
        if math.abs(by) > 300 then return { side(by) } end
        return { "up", chance(50) and "run" or "", math.abs(by) > 60 and side(by) or "" }
    end)
end
function acts.flee()
    local left = 26
    run(function()
        local e = near(9000)
        left = left - 1
        if e and left >= 0 and math.abs(off(e)) <= 1500 then return { off(e) > 0 and "left" or "right" } end
    end)
    wait(20 + rnd(70), "up", "run")
end
function acts.back() wait(15 + rnd(40), "down") end
function acts.screen()
    wait(3, "start") wait(28 + rnd(6))
    for _ = 1, 1 + rnd(5) do wait(2, pick({ "down", "down", "right", "left", "up" })) wait(7) end
    for _ = 1, 1 + rnd(3) do wait(2, "confirm") wait(14 + rnd(12)) end
    for _ = 1, 6 do wait(2, "cancel", "run") wait(18) end
end
function acts.press() for _ = 1, 1 + rnd(3) do wait(2, "action") wait(6 + rnd(12)) end end
local MASH = { "left", "right", "up", "down", "action", "left action", "right cancel run", "up action" }
function acts.mash()
    for _ = 1, 6 + rnd(18) do
        local keys = {}
        for word in pick(MASH):gmatch("%S+") do keys[#keys + 1] = word end
        wait(1 + rnd(3), table.unpack(keys)) wait(rnd(2))
    end
end
local function start(name) steps = {} acts[name]() end
local rest, hurt, last_life, still, lx, lz = 0, 0, game:health(), 0, 0, 0
local plan, applied, before = {}, nil, nil
local updates, bound = 0, ticks * 2 + 10000
while trace_ticks() < ticks and updates < bound and mode() == "play" do
    local index = trace_ticks()
    if index ~= applied then
        applied = index
        if held[index] then plan = held[index] end
        local want = plan
        if index >= FROM then
            px, py, pz = game:player_pos(); turn = game:player_angle()
            local life = game:health()
            if life < last_life then hurt = 40 end
            last_life = life; hurt = math.max(0, hurt - 1)
            local up = before and before:find("up")
            still = (up and px == lx and pz == lz) and still + 1 or 0
            lx, lz = px, pz
            if hurt == 39 and chance(75) then start("mash") end
            if not steps[1] then
                if still > 12 then still = 0; start(pick({ "mash", "back", "press" }))
                elseif rest > 0 then rest = rest - 1
                elseif near(7000) then
                    if chance(12) then rest = 20 + rnd(90)
                    else
                        local roll = rnd(100)
                        local name = roll < 62 and "fight" or roll < 77 and "hug" or roll < 86 and "flee" or roll < 92 and "back" or roll < 97 and "screen" or "press"
                        start(name)
                    end
                end
            end
            local got = next_keys()
            if got then
                want = {}
                for _, key in ipairs(got) do if key ~= "" then want[#want + 1] = key end end
            end
        end
        local word = table.concat(want, " ")
        if word ~= before then
            before = word; release()
            if #want > 0 then hold(table.unpack(want)) end
            print("pad " .. index .. " " .. word)
        end
    end
    if draw_ticks then draw_ticks(false) end
    tick(); updates = updates + 1
end
