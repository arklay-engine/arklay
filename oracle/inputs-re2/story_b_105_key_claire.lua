-- arklay's start for story_b_105_key_claire: where `--start claire --no-enemies --warp 105:12210:0:-11899:1120:0 --warp-from 104 --flag 1:1 --life 200` leaves the player.
local api = ...
api:set_player_pos(12210, 0, -11899)
api:set_player_angle(1120)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x104)
api:set_re2_flag(1, 1)
