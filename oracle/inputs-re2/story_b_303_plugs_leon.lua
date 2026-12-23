-- arklay's start for story_b_303_plugs_leon: where `--no-enemies --warp 303:-24972:-5400:-13739:552:5 --warp-from 304 --flag 1:1 --life 200 --give 2:59:1 --give 3:60:1 --give 4:61:1 --give 5:62:1` leaves the player.
local api = ...
api:set_player_pos(-24972, -5400, -13739)
api:set_player_angle(552)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(5)
api:set_re2_var(27, 0x304)
api:set_re2_flag(1, 1)
api:set_item_slot(2, 59, 1)
api:set_item_slot(3, 60, 1)
api:set_item_slot(4, 61, 1)
api:set_item_slot(5, 62, 1)
