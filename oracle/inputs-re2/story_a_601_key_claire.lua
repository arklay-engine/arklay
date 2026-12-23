-- arklay's start for story_a_601_key_claire: where `--start claire --warp 601:-21274:0:-23553:2064:0 --warp-from 606 --flag 4:130 --flag 4:133 --life 200 --give 2:98:1` leaves the player.
local api = ...
api:set_player_pos(-21274, 0, -23553)
api:set_player_angle(2064)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x606)
api:set_re2_flag(4, 130)
api:set_re2_flag(4, 133)
api:set_item_slot(2, 98, 1)
