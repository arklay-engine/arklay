-- arklay's start for mirror_acid_b0e: the state of the original's tick 344 after its record's warp into room B0E of an
-- Extreme Battle game: the mode's two flags (`fg_system`'s 0x1000000, `fg_status`'s 0x4000) and level 1 (variables 30
-- and 31), Claire with acid rounds. Camera 3 has the room's script put its mirror up.
local api = ...
api:set_player_pos(-22000, 0, -14600)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(3)
api:set_item_slot(0, 11, 60)
api:set_equipped(11)
api:set_re2_flag(0, 7)
api:set_re2_flag(1, 17)
api:set_re2_var(30, 1)
api:set_re2_var(31, 1)
