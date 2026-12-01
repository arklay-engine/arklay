-- arklay's start for tyrant_claire_bowgun_702: where --start claire --warp 702:-26400:0:-26200:2048 --var 35:300 --flag 1:1 --flag 4:160
-- --life 200 --give 2:84:1 --give 3:85:1 --give 4:0xC:100 leaves Claire (the room's walls move her from the warp's place), in the
-- plugs' area with both plugs, in scenario B with the room's first scene done.
local api = ...
api:set_player_pos(-25440, 0, -26198)
api:set_player_angle(2048)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 160)
api:set_re2_var(35, 300)
api:set_item_slot(0, 0x03, 13)
api:set_item_slot(1, 0x01, 1)
api:set_item_slot(2, 84, 1)
api:set_item_slot(3, 85, 1)
api:set_item_slot(4, 0x0C, 100)
api:set_equipped(0x03)
