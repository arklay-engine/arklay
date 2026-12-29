-- arklay's start for plant_110_custom: --warp 110:-13697:-7200:8942:3224:5 --flag 1:6 --life 200 --equip 6
-- --give 0:6:200 --give 1:0x14:60.
local api = ...
api:set_player_pos(-13697, -7200, 8942)
api:set_player_angle(3224)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(5)
api:set_re2_flag(1, 6)
api:set_item_slot(0, 0x06, 200)
api:set_item_slot(1, 0x14, 60)
api:set_equipped(0x06)
