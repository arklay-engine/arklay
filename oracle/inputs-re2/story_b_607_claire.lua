-- arklay's start for story_b_607_claire: where `--start claire --warp 607:-21312:0:-23195:2048:0 --warp-from 606 --flag 1:1 --flag 4:92 --flag 3:13 --flag 34:29 --flag 1:3 --life 200 --give 2:98:1` leaves the player.
local api = ...
api:set_player_pos(-21312, 0, -23195)
api:set_player_angle(2048)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x606)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 92)
api:set_re2_flag(3, 13)
api:set_re2_flag(34, 29)
api:set_re2_flag(1, 3)
api:set_item_slot(2, 98, 1)
