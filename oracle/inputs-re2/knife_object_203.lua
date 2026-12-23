-- arklay's start for knife_object_203: the state of the original's tick 344
-- after --no-enemies --warp 203:-18700:0:-19000:1024 --life 200, facing room
-- 203's box (oracle/re2.md, "Climbing onto an object"). The inputs EQUIP the
-- knife through the status screen.
local api = ...
api:set_player_pos(-18700, 0, -19000)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_item_slot(0, 0x02, 18)
api:set_item_slot(1, 0x01, 1)
api:set_equipped(0x02)
