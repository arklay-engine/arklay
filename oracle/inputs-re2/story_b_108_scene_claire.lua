-- arklay's start for story_b_108_scene_claire: where `--start claire --warp 108:-4847:0:-2857:2016:0 --warp-from 107 --flag 1:1 --life 200` leaves the player.
local api = ...
api:set_player_pos(-4847, 0, -2857)
api:set_player_angle(2016)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x107)
api:set_re2_flag(1, 1)
