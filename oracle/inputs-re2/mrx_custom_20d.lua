-- arklay's start for mrx_custom_20d: the state of the original's tick 344 after
-- --warp 20D:-22400:0:-19000:1024 --flag 1:1 --flag 4:78 --life 200 --give 2:0x04:18 --give 3:0x14:60.
-- The inputs EQUIP slot 2 through the status screen (oracle/re2.md).
local api = ...
api:set_player_pos(-22400, 0, -19000)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 78)
api:set_item_slot(0, 0x02, 18)
api:set_item_slot(1, 0x01, 1)
api:set_item_slot(2, 0x04, 18)
api:set_item_slot(3, 0x14, 60)
api:set_equipped(0x02)
