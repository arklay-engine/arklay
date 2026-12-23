-- arklay's start for story_b_700_entry_claire: where `--start claire --warp 700:-1430:0:-6160:1024:5 --warp-from 601 --flag 1:1 --life 200` leaves the player.
local api = ...
api:set_player_pos(-1430, 0, -6160)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(5)
api:set_re2_var(27, 0x601)
api:set_re2_flag(1, 1)
