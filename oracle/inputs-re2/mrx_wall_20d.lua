-- arklay's start for mrx_wall_20d: Leon in scenario B in room 20D before its middle burner with the gas on, where
-- --warp 20D:-21600:0:-12052:3072:0 --flag 1:1 --flag 4:84 --life 200 leaves him.
local api = ...
api:set_player_pos(-21600, 0, -12052)
api:set_player_angle(3072)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 84)
