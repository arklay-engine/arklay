-- arklay's start for story_a_60c_door_leon: where `--warp 60C:15109:0:-18578:722:5 --warp-from 608 --flag 4:106 --life 200 --give 2:97:2` leaves the player.
local api = ...
api:set_player_pos(15109, 0, -18578)
api:set_player_angle(722)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(5)
api:set_re2_var(27, 0x608)
api:set_re2_flag(4, 106)
api:set_item_slot(2, 97, 2)
