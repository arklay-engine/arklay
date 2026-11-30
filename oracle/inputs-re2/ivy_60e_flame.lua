-- arklay's start for ivy_60e_flame: ivy_60e.lua's as Claire, with the record's --give 2:0x0A:30.
-- The inputs EQUIP slot 2 through the status screen (oracle/re2.md).
local api = ...
api:set_player_pos(-26256, -18000, -22254)
api:set_player_angle(115)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
-- Claire's own: the handgun and its 13 and the knife.
api:set_item_slot(0, 0x03, 13)
api:set_item_slot(1, 0x01, 1)
api:set_item_slot(2, 0x0A, 30)
api:set_equipped(0x03)
