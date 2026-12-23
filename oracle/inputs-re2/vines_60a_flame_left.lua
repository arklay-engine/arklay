-- arklay's start for vines_60a_flame_left: the state before the original's tick 344 after
-- --warp 60A:-14200:0:-16239:2300:1 --life 200 --give 2:0x10:100.
-- The inputs EQUIP slot 2 through the status screen (oracle/re2.md).
local api = ...
api:set_player_pos(-14200, 0, -16239)
api:set_player_angle(2300)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(1)
api:set_item_slot(0, 0x02, 18)
api:set_item_slot(1, 0x01, 1)
api:set_item_slot(2, 0x10, 100)
api:set_equipped(0x02)
