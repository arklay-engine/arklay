-- arklay's start for story_b_606_door_leon: where `--no-enemies --warp 606:-20920:0:-18400:0:6 --warp-from 601 --flag 1:1 --life 200 --give 2:98:1` leaves the player.
local api = ...
api:set_player_pos(-20920, 0, -18400)
api:set_player_angle(0)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(6)
api:set_re2_var(27, 0x601)
api:set_re2_flag(1, 1)
api:set_item_slot(2, 98, 1)
