-- arklay's start for story_b_701_plugs_claire: where `--start claire --warp 701:-5875:0:-7964:2048:0 --warp-from 700 --flag 1:1 --flag 4:138 --flag 4:141 --flag 34:79 --life 200` leaves the player.
local api = ...
api:set_player_pos(-5875, 0, -7964)
api:set_player_angle(2048)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x700)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 138)
api:set_re2_flag(4, 141)
api:set_re2_flag(34, 79)
