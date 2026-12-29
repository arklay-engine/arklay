-- arklay's start for outfit_118: where --var 32:8 --warp 118:-24617:0:-24996:1024 --life 200 leaves the player: Leon in his third outfit (id 8),
-- as Set_room's case 10 makes him, with the new game's handgun and knife.
local api = ...
api:set_health(200)
api:set_re2_rnd(6114)
api:set_player_pos(-24617, 0, -24996)
api:set_player_angle(1024)
api:set_room_camera(0)
api:re2_change_player(8)
