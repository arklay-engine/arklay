-- arklay's start for story_b_615_key_claire: where `--start claire --no-enemies --warp 615:-25600:0:-12110:0:0 --warp-from 614 --flag 1:1 --life 200` leaves the player.
local api = ...
api:set_player_pos(-25600, 0, -12110)
api:set_player_angle(0)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x614)
api:set_re2_flag(1, 1)
