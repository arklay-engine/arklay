-- arklay's start for s5_leon_500_shoot: the state the original has at its tick 344 after --warp
-- 500:-19720:0:-22800:150:0 --warp-from 40E --flag 1:3 --life 200. The cut is the warp's: the load then moves it to 1.
local api = ...
api:set_health(200)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x40E)
api:set_re2_flag(1, 3)
api:set_re2_enemy_dest("500:0", -19720, -22800)
api:set_player_pos(-19720, 0, -22800)
api:set_player_angle(150)
api:set_room_camera(0)
