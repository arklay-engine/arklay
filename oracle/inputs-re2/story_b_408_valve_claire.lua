-- arklay's start for story_b_408_valve_claire: where `--start claire --no-enemies --warp 408:451:-1800:12611:896:0 --warp-from 407 --flag 1:1 --flag 4:31 --life 200 --give 2:50:1` leaves the player.
local api = ...
api:set_player_pos(451, -1800, 12611)
api:set_player_angle(896)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x407)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 31)
api:set_item_slot(2, 50, 1)
