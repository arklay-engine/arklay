-- arklay's start for mrx_10d_leon: Leon in scenario B in room 10E by its door to room 10D, with 8:106 set, where
-- --warp 10E:-24200:0:-25000:2048:0 --flag 1:1 --flag 8:106 --life 200 leaves him.
local api = ...
api:set_player_pos(-24200, 0, -25000)
api:set_player_angle(2048)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_flag(1, 1)
api:set_re2_flag(8, 106)
