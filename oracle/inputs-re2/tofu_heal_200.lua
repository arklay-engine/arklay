-- arklay's start for tofu_heal_200: TO-FU (`--var 32:13`, `fg_system`'s 8 and 1, `fg_status`'s 0x2000000) in room 200
-- with his own items, the knife in hand, and 150 life.
local api = ...
api:set_health(150)
api:set_re2_rnd(6114)
api:set_re2_flag(0, 28)
api:set_re2_flag(1, 6)
api:set_re2_flag(0, 31)
api:set_item_slot(0, 0x01, 1)
api:set_item_slot(1, 0x26, 1)
api:set_item_slot(2, 0x26, 1)
api:set_item_slot(3, 0x28, 1)
api:set_equipped(0x01)
api:set_player_pos(-12200, -1800, -1900)
api:set_player_angle(1024)
api:set_room_camera(0)
api:re2_change_player(13)
