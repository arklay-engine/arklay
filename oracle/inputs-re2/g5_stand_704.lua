-- arklay's start for g5_stand_704: where --warp 704:20066:0:-23376:2048:12 --var 35:300 --flag 4:137 --life 200
-- leaves the player, at the train's rear with G5 placed (4:137) and 300 seconds on the countdown (variable 35,
-- which the scene's end starts counting again), and the speeds the works of G5 and its four tentacles hold as the
-- original's load placed them (nothing of theirs writes them before the scene).
local api = ...
api:set_player_pos(20066, 0, -23376)
api:set_player_angle(2048)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(12)
api:set_re2_flag(4, 137)
api:set_re2_var(35, 300)
api:set_re2_enemy_speed("704:0", -12013, -1557, 11559)
api:set_re2_enemy_speed("704:1", 10794, 0, 7724)
api:set_re2_enemy_speed("704:2", 2404, 0, 7784)
api:set_re2_enemy_speed("704:3", -27243, -27243, -27243)
api:set_re2_enemy_speed("704:4", 24672, 24672, 24672)
