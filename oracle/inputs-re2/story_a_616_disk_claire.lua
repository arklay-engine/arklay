-- arklay's start for story_a_616_disk_claire: where `--start claire --no-enemies --warp 616:-14434:0:3227:1008:6 --warp-from 612 --life 200 --give 2:96:1` leaves the player.
local api = ...
api:set_player_pos(-14434, 0, 3227)
api:set_player_angle(1008)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(6)
api:set_re2_var(27, 0x612)
api:set_item_slot(2, 96, 1)
