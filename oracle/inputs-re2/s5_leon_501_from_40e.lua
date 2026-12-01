-- arklay's start for s5_leon_501_from_40e: the state the original has at its tick 344 after --warp
-- 501:-32000:-32000:-32000:3072:1 --warp-from 40E --flag 1:3 --flag 3:192 --flag 4:103 --life 200.
local api = ...
api:set_health(200)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x40E)
api:set_re2_flag(1, 3)
api:set_re2_flag(3, 192)
api:set_re2_flag(4, 103)
api:set_re2_enemy_dest("501:255", 3902, -3011)
api:set_player_pos(-32000, -32000, -32000)
api:set_player_angle(3072)
api:set_room_camera(1)
