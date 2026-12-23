-- arklay's start for story_b_604_key_leon: where `--warp 604:-25346:-18000:-14052:0:0 --warp-from 603 --flag 1:1 --flag 4:92 --life 200` leaves the player.
local api = ...
api:set_player_pos(-25346, -18000, -14052)
api:set_player_angle(0)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x603)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 92)
