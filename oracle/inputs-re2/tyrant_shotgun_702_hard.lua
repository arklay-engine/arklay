-- arklay's start for tyrant_shotgun_702_hard (HARD, whose new game leaves `Rnd` elsewhere): where --warp 702:-26400:0:-26200:2048 --var 35:300 --flag 1:1 --flag 4:160 --life 200
-- --give 2:84:1 --give 3:85:1 --equip 7 --give 0:7:200 leaves the player (the room's walls move them from the warp's place), in the plugs' area
-- with both plugs, in scenario B with the room's first scene done.
local api = ...
api:set_player_pos(-25340, 0, -26098)
api:set_player_angle(2048)
api:set_health(200)
api:set_re2_rnd(58231)
api:set_room_camera(0)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 160)
api:set_re2_var(35, 300)
api:set_item_slot(0, 0x07, 200)
api:set_item_slot(1, 0x01, 1)
api:set_item_slot(2, 84, 1)
api:set_item_slot(3, 85, 1)
api:set_equipped(0x07)
