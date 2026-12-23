-- arklay's start for se_g00_flash: the state of the original's tick 344 after its record's warp into room G00 of an
-- Extreme Battle game: the mode's two flags (`fg_system`'s 0x1000000, `fg_status`'s 0x4000), Leon as its
-- character and level 1 (variables 30 and 31) (oracle/re2.md, "Extreme Battle's door").
local api = ...
api:set_player_pos(2094, 0, -9968)
api:set_player_angle(3331)
api:set_health(200)
api:set_re2_rnd(6114)
-- the play clock a tick before: the record's boot and its warp took 6 seconds and 37 sixtieths to tick 344
api:set_re2_play_clock(6, 35)
api:set_re2_flag(0, 7)
api:set_re2_flag(1, 17)
api:set_re2_var(30, 0)
api:set_re2_var(31, 1)
-- the last scene, on the room's load
api:set_re2_flag(4, 5)
api:set_room_camera(4)
