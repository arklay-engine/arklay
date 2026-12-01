-- arklay's start for mrx_602_leon: Leon in scenario B in room 602, a few steps from cut 5, where
-- --warp 602:-10500:0:-18500:3072:0 --flag 1:1 --flag 34:43 --life 200 leaves him.
local api = ...
api:set_player_pos(-10500, 0, -18500)
api:set_player_angle(3072)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_flag(1, 1)
api:set_re2_flag(34, 43)
