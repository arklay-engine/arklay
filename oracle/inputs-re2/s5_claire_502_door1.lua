-- arklay's start for s5_claire_502_door1: the state the original has at its tick 344 after --start claire --warp
-- 502:-25800:0:-14670:0:0 --warp-from 501 --flag 1:3 --flag 4:103 --flag 7:8 --flag 7:9 --flag 7:47 --flag 7:48 --life
-- 200.
local api = ...
api:set_health(200)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x501)
api:set_re2_flag(1, 3)
api:set_re2_flag(4, 103)
api:set_re2_flag(7, 8)
api:set_re2_flag(7, 9)
api:set_re2_flag(7, 47)
api:set_re2_flag(7, 48)
api:set_re2_enemy_dest("502:0", 3902, -3011)
api:set_re2_enemy_dest("502:1", -5586, 128)
api:set_re2_enemy_dest("502:2", -30428, 1268)
api:set_re2_enemy_dest("502:3", -25444, 1268)
api:set_re2_enemy_dest("502:4", -20460, 1268)
api:set_player_pos(-25800, 0, -14670)
api:set_player_angle(0)
api:set_room_camera(0)
