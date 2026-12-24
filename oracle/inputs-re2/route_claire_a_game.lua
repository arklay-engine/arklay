-- arklay's start for route_claire_a_game.txt: Claire's new game in room 100 as it starts, with the enemies on and no flags raised,
-- as a plain `record --start claire` has it. The words are what the reference's route searches with no route read of the
-- stack (its `rk`): room 212's dogs walk the walkway by them. The runner hands over the later ones on their ticks.
local api = ...
api:set_re2_root_stack(0, 0, 0x103fc18, 8, 0xffff832b, 0xffff850b, 0, 640, 0x1020800)
-- What the memory under 608's power unit, on each of her four visits, and under 60D's arm held for their `Life`, which
-- neither's init sets.
for _ = 1, 4 do api:set_re2_enemy_var("608:0", 0, 17677) end
api:set_re2_enemy_var("60D:0", 0, 108)
-- And under the zombies of 209, 20C and 508 on her first visit, for their `Dest` and `Spd`.
api:set_re2_enemy_dest("209:3", 5, 7)
api:set_re2_enemy_dest("209:4", 0, 781)
api:set_re2_enemy_dest("209:5", 8049, 30784)
api:set_re2_enemy_dest("20C:2", -40, -1)
api:set_re2_enemy_dest("20C:3", -40, -1)
api:set_re2_enemy_speed("20C:2", -188, 0, -15569)
api:set_re2_enemy_speed("20C:3", 368, 0, -15666)
api:set_re2_enemy_dest("508:3", 3341, 3341)
