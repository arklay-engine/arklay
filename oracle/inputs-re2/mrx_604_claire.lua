-- arklay's start for mrx_604_claire: Claire in scenario B in room 604's cut 6, a few steps from cut 3, where
-- --start claire --warp 604:-14000:-18000:-15500:3072:6 --flag 1:1 --life 200 leaves her.
local api = ...
api:set_player_pos(-14000, -18000, -15500)
api:set_player_angle(3072)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(6)
api:set_re2_flag(1, 1)
