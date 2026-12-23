-- arklay's start for story_b_115_diamond_claire: where `--start claire --no-enemies --warp 115:-26470:0:-18700:0:2 --warp-from 114 --flag 1:1 --flag 4:15 --life 200` leaves the player.
local api = ...
api:set_player_pos(-26470, 0, -18700)
api:set_player_angle(0)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(2)
api:set_re2_var(27, 0x114)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 15)
