-- arklay's start for moth_613_flamer: the state of the original's tick 344 after
-- --warp 613:-26300:0:-18000:0 --life 200 --give 2:0x10:100 --give 3:0x17:100.
-- The inputs EQUIP the flamethrower in slot 2 through the status screen (oracle/re2.md).
local api = ...
api:set_player_pos(-26300, 0, -18000)
api:set_player_angle(0)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_item_slot(0, 0x02, 18)
api:set_item_slot(1, 0x01, 1)
api:set_item_slot(2, 0x10, 100)
api:set_item_slot(3, 0x17, 100)
api:set_equipped(0x02)
