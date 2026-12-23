-- arklay's start for story_b_20d_lighter_claire: where `--start claire --no-enemies --warp 20D:-26510:0:-24891:3752:6 --warp-from 20C --flag 1:1 --flag 4:78 --flag 4:79 --life 200 --give 2:47:1` leaves the player.
local api = ...
api:set_player_pos(-26510, 0, -24891)
api:set_player_angle(3752)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(6)
api:set_re2_var(27, 0x20C)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 78)
api:set_re2_flag(4, 79)
api:set_item_slot(2, 47, 1)
