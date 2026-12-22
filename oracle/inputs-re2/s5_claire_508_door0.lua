-- arklay's start for s5_claire_508_door0: the state the original has at its tick 344 after --start claire --warp
-- 508:-26285:0:-25414:0:0 --warp-from 502 --flag 1:3 --flag 4:103 --flag 7:11 --flag 7:12 --flag 7:13 --flag 7:55
-- --life 200.
local api = ...
api:set_health(200)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x502)
api:set_re2_flag(1, 3)
api:set_re2_flag(4, 103)
api:set_re2_flag(7, 11)
api:set_re2_flag(7, 12)
api:set_re2_flag(7, 13)
api:set_re2_flag(7, 55)
api:set_re2_enemy_dest("508:0", 3902, -3011)
api:set_re2_enemy_dest("508:1", -5586, 128)
api:set_re2_enemy_dest("508:2", 4096, 0)
api:set_re2_enemy_dest("508:3", 4096, 0)
-- What 502's works hold as its load places them (the reference's `zd` at 436), which a warp's memory isn't known by.
api:set_re2_enemy_dest("502:0", 3902, -3011)
api:set_re2_enemy_dest("502:1", -5586, 128)
api:set_re2_enemy_dest("502:2", -30428, 1268)
api:set_re2_enemy_dest("502:3", -5909, -25893)
api:set_re2_enemy_dest("502:4", -20460, 1268)
api:set_player_pos(-26285, 0, -25414)
api:set_player_angle(0)
api:set_room_camera(0)
