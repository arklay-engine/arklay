-- arklay's start for exmrx_f11: the state of the original's tick 344 after its record's warp into room F11 of an
-- Extreme Battle game: the mode's two flags (`fg_system`'s 0x1000000, `fg_status`'s 0x4000), Leon as its
-- character and level 3 (variables 30 and 31), where room 611's door from 606 leaves the player.
local api = ...
api:set_player_pos(-8895, 0, 7625)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
-- the play clock a tick before: the record's boot and its warp took 6 seconds and 37 sixtieths to tick 344
api:set_re2_play_clock(6, 35)
api:set_re2_flag(0, 7)
api:set_re2_flag(1, 17)
api:set_re2_var(30, 0)
api:set_re2_var(31, 3)
-- the enemies' works as the load left them: `Dest` and the speeds are what the memory held
api:set_re2_enemy_dest("F11:0", -30639, 30784)
api:set_re2_enemy_dest("F11:1", -4620, 545)
api:set_re2_enemy_speed("F11:0", 27518, 129, 27490)
api:set_re2_enemy_speed("F11:1", -814, -7871, 4110)
