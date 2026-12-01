-- arklay's start for s5_leon_500_after: the state the original has at its tick 344 after --warp
-- 500:-18600:0:-23355:150:1 --warp-from 40E --flag 1:3 --flag 3:192 --life 200.
local api = ...
api:set_health(200)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x40E)
api:set_re2_flag(1, 3)
api:set_re2_flag(3, 192)
api:set_player_pos(-18600, 0, -23355)
api:set_player_angle(150)
api:set_room_camera(1)
