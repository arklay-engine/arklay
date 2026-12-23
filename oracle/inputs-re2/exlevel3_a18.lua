-- arklay's start for exlevel3_a18: the state of the original's tick 344 after its record's warp into room A18 of an
-- Extreme Battle game: the mode's two flags (`fg_system`'s 0x1000000, `fg_status`'s 0x4000), Leon as its
-- character and level 3 (variables 30 and 31), at its door from room A19
-- (oracle/re2.md, "Extreme Battle's level 3").
local api = ...
api:set_player_pos(-24907, 0, -25508)
api:set_player_angle(3064)
api:set_health(200)
api:set_re2_rnd(6114)
-- the play clock a tick before: the record's boot and its warp took 6 seconds and 37 sixtieths to tick 344
api:set_re2_play_clock(6, 35)
api:set_re2_flag(0, 7)
api:set_re2_flag(1, 17)
api:set_re2_var(30, 0)
api:set_re2_var(31, 3)
