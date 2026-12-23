-- arklay's start for s5_leon_504_from_503: the state the original has at its tick 344 after --warp
-- 504:-15093:0:-20758:3168:0 --warp-from 503 --flag 1:3 --flag 3:192 --flag 4:103 --life 200. The room's first live
-- tick leaves the player at -15093, 0, -20412 facing 3168.
local api = ...
api:set_health(200)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x503)
api:set_re2_flag(1, 3)
api:set_re2_flag(3, 192)
api:set_re2_flag(4, 103)
api:set_player_pos(-15093, 0, -20412)
api:set_player_angle(3168)
api:set_room_camera(0)
