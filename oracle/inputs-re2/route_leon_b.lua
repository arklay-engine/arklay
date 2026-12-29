-- What the memory under some zombies held for their `Dest` in route_leon_b's recording (oracle/re2-deviations.md, "What a zombie's slot held before"),
-- from the works' use before the game. The values go to a slot's visits in order, so 205's first visit, which arklay's memory knows, is given its own.
local api = ...
api:set_re2_enemy_dest("105:2", 8190, 9249)
api:set_re2_enemy_dest("205:2", 208, 0)
api:set_re2_enemy_dest("205:2", -25730, -9900)
api:set_re2_enemy_dest("205:3", -2935, -17438)
api:set_re2_enemy_dest("205:3", -6900, -16650)
api:set_re2_enemy_dest("211:2", -11316, 3222)
api:set_re2_enemy_dest("211:3", 19436, 1420)
api:set_re2_enemy_dest("211:4", 24436, 1420)
-- The original has counted the 189 boot ticks before arklay's first (`offset`) towards its first second of play as well (oracle/re2.md, "The clock"):
-- its count to the next one is 5 on this tick. The results' clear time is the one the recording shows with it.
api:set_re2_play_clock(0, 5)
