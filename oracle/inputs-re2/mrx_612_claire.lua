-- arklay's start for mrx_612_claire: Claire in scenario B in room 612's cut 1, a few steps from the scene's area,
-- where --start claire --warp 612:-21500:0:-9500:3720:1 --flag 1:1 --flag 34:43 --life 200 leaves her.
local api = ...
api:set_player_pos(-21500, 0, -9500)
api:set_player_angle(3720)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(1)
api:set_re2_flag(1, 1)
api:set_re2_flag(34, 43)
