-- arklay's start for story_a_610_vaccine_claire: where `--start claire --no-enemies --warp 610:-24424:0:-14288:4017:0 --warp-from 60C --flag 4:106 --flag 4:100 --flag 34:14 --life 200 --give 2:79:1` leaves the player.
local api = ...
api:set_player_pos(-24424, 0, -14288)
api:set_player_angle(4017)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x60C)
api:set_re2_flag(4, 106)
api:set_re2_flag(4, 100)
api:set_re2_flag(34, 14)
api:set_item_slot(2, 79, 1)
