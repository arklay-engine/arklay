-- arklay's start for Claire A's results as her whole route leaves them
-- (oracle/re2-regress.d/result.toml), as `record --flag 0:10 --flag 1:0 --flag 29:3`
-- has them: result_claire_a.lua's, with the one zapping flag the route raises
-- before them (29:3, room 40A).
local api = ...
api:set_re2_flag(0, 10)
api:set_re2_flag(1, 0)
api:set_re2_flag(29, 3)
api:set_re2_sce_rnd(0x138201C3)
