-- arklay's start for s5_leon_502_door0: the state the original has at its tick 344 after --warp
-- 502:-5909:0:-25893:2000:11 --warp-from 508 --flag 1:3 --flag 3:192 --flag 4:103 --flag 7:8 --flag 7:9 --flag 7:47
-- --flag 7:48 --life 200. The room's first live tick leaves the player at -5909, 0, -25923 facing 2000.
local api = ...
api:set_health(200)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x508)
api:set_re2_flag(1, 3)
api:set_re2_flag(3, 192)
api:set_re2_flag(4, 103)
api:set_re2_flag(7, 8)
api:set_re2_flag(7, 9)
api:set_re2_flag(7, 47)
api:set_re2_flag(7, 48)
api:set_re2_enemy_dest("502:0", 3902, -3011)
api:set_re2_enemy_dest("502:1", -5586, 128)
api:set_re2_enemy_dest("502:2", 0, 0)
api:set_re2_enemy_dest("502:3", -5909, -25893)
api:set_re2_enemy_dest("502:4", 0, 0)
api:set_player_pos(-5909, 0, -25923)
api:set_player_angle(2000)
api:set_room_camera(11)
