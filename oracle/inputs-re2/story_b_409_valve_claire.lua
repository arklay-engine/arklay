-- arklay's start for story_b_409_valve_claire: where `--start claire --no-enemies --warp 409:9167:-7200:-342:2680:3 --warp-from 40B --flag 1:1 --flag 4:30 --flag 4:31 --life 200 --give 2:50:1` leaves the player.
local api = ...
api:set_player_pos(9167, -7200, -342)
api:set_player_angle(2680)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(3)
api:set_re2_var(27, 0x40B)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 30)
api:set_re2_flag(4, 31)
api:set_item_slot(2, 50, 1)
