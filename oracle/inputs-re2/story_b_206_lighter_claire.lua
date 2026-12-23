-- arklay's start for story_b_206_lighter_claire: where `--start claire --warp 206:-22150:0:-8680:1024:0 --warp-from 205 --flag 1:1 --life 200 --give 2:47:1` leaves the player.
local api = ...
api:set_player_pos(-22150, 0, -8680)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x205)
api:set_re2_flag(1, 1)
api:set_item_slot(2, 47, 1)
