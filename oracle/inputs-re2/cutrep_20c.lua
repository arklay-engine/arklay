-- arklay's start for the cutrep_20c runs: Leon in scenario B in room 20C once room 20D's wall has come down (4:78),
-- a few steps south of the area under Mr. X and on camera 1, where
-- --warp 20C:-10500:0:-17500:3072:1 --flag 1:1 --flag 4:78 leaves him.
local api = ...
api:set_player_pos(-10500, 0, -17500)
api:set_player_angle(3072)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(1)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 78)
