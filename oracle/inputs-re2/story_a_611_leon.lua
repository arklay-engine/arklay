-- arklay's start for story_a_611_leon: where `--warp 611:3801:0:-21601:2703:11 --warp-from 60C --flag 3:36 --flag 3:161 --flag 34:14 --flag 4:106 --flag 4:130 --life 200` leaves the player.
local api = ...
api:set_player_pos(3801, 0, -21601)
api:set_player_angle(2703)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(11)
api:set_re2_var(27, 0x60C)
api:set_re2_flag(3, 36)
api:set_re2_flag(3, 161)
api:set_re2_flag(34, 14)
api:set_re2_flag(4, 106)
api:set_re2_flag(4, 130)
-- `Life`, which the machine's init does not set, as its work's memory held it.
api:set_re2_enemy_var("611:0", 0, 17677)
