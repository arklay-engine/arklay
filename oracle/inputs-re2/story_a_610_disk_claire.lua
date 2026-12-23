-- arklay's start for story_a_610_disk_claire: where `--start claire --no-enemies --warp 610:-24424:0:-14288:4017:0 --warp-from 60C --flag 4:106 --life 200` leaves the player.
local api = ...
api:set_player_pos(-24424, 0, -14288)
api:set_player_angle(4017)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x60C)
api:set_re2_flag(4, 106)
