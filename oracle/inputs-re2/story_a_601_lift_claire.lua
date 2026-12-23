-- arklay's start for story_a_601_lift_claire: where `--start claire --warp 601:-21274:0:-23553:2064:0 --warp-from 606 --flag 4:130 --life 200` leaves the player.
local api = ...
api:set_player_pos(-21274, 0, -23553)
api:set_player_angle(2064)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x606)
api:set_re2_flag(4, 130)
