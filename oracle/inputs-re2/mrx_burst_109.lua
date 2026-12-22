-- arklay's start for mrx_burst_109: Leon in scenario B at room 109's north door with the fire out (4:0), where
-- --warp 109:-4696:0:-1380:560:0 --flag 1:1 --flag 4:0 --life 200 leaves him.
local api = ...
api:set_player_pos(-4696, 0, -1380)
api:set_player_angle(560)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 0)
