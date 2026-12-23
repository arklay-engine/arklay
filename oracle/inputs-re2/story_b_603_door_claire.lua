-- arklay's start for story_b_603_door_claire: where `--start claire --warp 603:-6000:-5400:-4440:0:6 --warp-from 602 --flag 1:1 --life 200 --give 2:95:1` leaves the player.
local api = ...
api:set_player_pos(-6000, -5400, -4440)
api:set_player_angle(0)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(6)
api:set_re2_var(27, 0x602)
api:set_re2_flag(1, 1)
api:set_item_slot(2, 95, 1)
