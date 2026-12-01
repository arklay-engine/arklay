-- arklay's start for mrx_back_20d: on EASY (Rnd 52295), where
-- --difficulty easy --warp 20D:-22400:0:-17500:1024 --flag 1:1 --flag 4:78 --life 200 leaves the player: 6800 behind
-- Mr. X as the room places him, facing the way he faces, with EASY's own items.
local api = ...
api:set_player_pos(-22400, 0, -17500)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(52295)
api:set_room_camera(0)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 78)
