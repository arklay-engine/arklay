-- arklay's start for story_b_407_medals_claire: where `--start claire --no-enemies --warp 407:-2700:0:-19832:2028:4 --warp-from 405 --flag 1:1 --life 200 --give 2:72:1 --give 3:73:1` leaves the player.
local api = ...
api:set_player_pos(-2700, 0, -19832)
api:set_player_angle(2028)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(4)
api:set_re2_var(27, 0x405)
api:set_re2_flag(1, 1)
api:set_item_slot(2, 72, 1)
api:set_item_slot(3, 73, 1)
