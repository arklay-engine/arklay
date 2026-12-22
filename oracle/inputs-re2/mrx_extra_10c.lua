-- arklay's start for mrx_extra_10c: Leon at room 10C's upper door with fg_status's extra-mode bit (1:6), where
-- --warp 10C:-25450:-3600:-15800:0:7 --flag 1:6 --life 200 leaves him.
local api = ...
api:set_player_pos(-25450, -3600, -15800)
api:set_player_angle(0)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(7)
api:set_re2_flag(1, 6)
