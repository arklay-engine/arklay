-- arklay's start for kicked_head_11a: the state the original has at its tick 344 after --start claire
-- --warp 11A:-2640:0:-480:1024:1 --life 200 --give 0:3:200 --give 2:0x14:60.
local api = ...
api:set_player_pos(-2640, 0, -480)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(1)
api:set_item_slot(0, 0x03, 200)
api:set_item_slot(1, 0x01, 1)
api:set_item_slot(2, 0x14, 60)
api:set_re2_enemy_dest("11A:0", -2640, -480)
api:set_re2_enemy_dest("11A:1", -2640, -480)
api:set_re2_enemy_speed("11A:0", -11264, -3598, 1)
api:set_re2_enemy_speed("11A:1", -11692, 0, -18350)
