-- arklay's start for bow_object_203: the state of the original's tick 344 after
-- --start claire --no-enemies --warp 203:-18700:0:-19000:1024 --life 200
-- --give 2:0xC:60, facing room 203's box (oracle/re2.md, "Climbing onto an
-- object"). The inputs EQUIP slot 2 through the status screen.
local api = ...
api:set_player_pos(-18700, 0, -19000)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
-- Claire's own: the handgun and its 13 and the knife.
api:set_item_slot(0, 0x03, 13)
api:set_item_slot(1, 0x01, 1)
api:set_item_slot(2, 0x0C, 60)
api:set_equipped(0x03)
