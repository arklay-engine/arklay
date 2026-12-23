-- arklay's start for story_b_601_lift_leon: where `--warp 601:-23360:0:-22000:3072:0 --warp-from 607 --flag 1:1 --flag 4:130 --flag 3:193 --life 200 --give 2:98:1` leaves the player.
local api = ...
api:set_player_pos(-23360, 0, -22000)
api:set_player_angle(3072)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x607)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 130)
api:set_re2_flag(3, 193)
api:set_item_slot(2, 98, 1)
