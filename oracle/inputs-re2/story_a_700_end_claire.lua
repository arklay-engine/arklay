-- arklay's start for story_a_700_end_claire: where `--start claire --warp 700:6132:0:28085:1024:0 --warp-from 617 --flag 1:4 --flag 4:149 --var 35:200 --life 200` leaves the player.
local api = ...
api:set_player_pos(6132, 0, 28085)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x617)
api:set_re2_flag(1, 4)
api:set_re2_flag(4, 149)
api:set_re2_var(35, 200)
api:set_re2_play_clock(6, 35)
