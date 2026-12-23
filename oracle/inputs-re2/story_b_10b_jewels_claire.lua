-- arklay's start for story_b_10b_jewels_claire: where `--start claire --warp 10B:-18363:0:-13512:1039:0 --warp-from 10A --flag 1:1 --flag 4:171 --life 200 --give 2:51:1 --give 3:51:1` leaves the player.
local api = ...
api:set_player_pos(-18363, 0, -13512)
api:set_player_angle(1039)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x10A)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 171)
api:set_item_slot(2, 51, 1)
api:set_item_slot(3, 51, 1)
