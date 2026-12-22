-- arklay's start for mrx_30a_claire: Claire in scenario B, with Sherry beside her (1:3), on room 30A's upper walkway a few
-- steps from the scene's area, where --start claire --warp 30A:-500:-1800:-16000:0:2 --flag 1:1 --flag 1:3 leaves her.
local api = ...
api:set_player_pos(-500, -1800, -16000)
api:set_player_angle(0)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(2)
api:set_re2_flag(1, 1)
api:set_re2_flag(1, 3)
