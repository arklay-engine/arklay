-- arklay's start for vines_60a_claire_spent: the state before the original's tick 344 after
-- --start claire --warp 60A:-14600:0:-14800:1200:1 --life 200 --give 2:0x0A:1.
-- The inputs EQUIP slot 2 through the status screen (oracle/re2.md).
local api = ...
api:set_player_pos(-14600, 0, -14800)
api:set_player_angle(1200)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(1)
api:set_item_slot(0, 0x03, 13)
api:set_item_slot(1, 0x01, 1)
api:set_item_slot(2, 0x0A, 1)
api:set_equipped(0x03)
