-- arklay's start for mrx_604_leon: Leon in scenario B in room 604's cut 3, a few steps from cut 6, where
-- --warp 604:-14000:-18000:-11500:1024:3 --flag 1:1 --life 200 leaves him.
local api = ...
api:set_player_pos(-14000, -18000, -11500)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(3)
api:set_re2_flag(1, 1)
