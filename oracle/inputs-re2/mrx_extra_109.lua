-- arklay's start for mrx_extra_109: Leon at room 109's south door with fg_status's extra-mode bit (1:6), where
-- --warp 109:-13894:0:-25290:2144:5 --flag 1:6 --life 200 leaves him.
local api = ...
api:set_player_pos(-13894, 0, -25290)
api:set_player_angle(2144)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(5)
api:set_re2_flag(1, 6)
