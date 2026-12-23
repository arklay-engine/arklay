-- arklay's start for knife_702: where --warp 702:-26400:0:-26200:2048 --var 35:300 --flag 1:1 --flag 4:160 --life 2000
-- --give 2:84:1 --give 3:85:1 leaves the player, as tyrant_handgun_702's.
local api = ...
api:set_player_pos(-25340, 0, -26098)
api:set_player_angle(2048)
api:set_health(2000)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 160)
api:set_re2_var(35, 300)
api:set_item_slot(0, 0x02, 18)
api:set_item_slot(1, 0x01, 1)
api:set_item_slot(2, 84, 1)
api:set_item_slot(3, 85, 1)
api:set_equipped(0x02)
