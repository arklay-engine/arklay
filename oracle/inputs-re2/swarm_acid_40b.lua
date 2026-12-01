-- arklay's start for swarm_acid_40b: the state of the original's tick 344 after
-- --start claire --warp 40B:-7824:0:-25140:2000:0 --life 200 --give 2:0x0B:30.
-- The inputs EQUIP the grenade launcher with acid rounds from slot 2 through
-- the status screen (oracle/re2.md).
local api = ...
api:set_player_pos(-7824, 0, -25140)
api:set_player_angle(2000)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
-- Claire's own: the handgun and its 13 and the knife.
api:set_item_slot(0, 0x03, 13)
api:set_item_slot(1, 0x01, 1)
api:set_item_slot(2, 0x0B, 30)
api:set_equipped(0x03)
