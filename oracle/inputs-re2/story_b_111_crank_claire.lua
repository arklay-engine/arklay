-- arklay's start for story_b_111_crank_claire: where `--start claire --warp 111:-19575:0:-22685:2056:1 --warp-from 117 --flag 1:1 --life 200 --give 2:67:1` leaves the player.
local api = ...
api:set_player_pos(-19575, 0, -22685)
api:set_player_angle(2056)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(1)
api:set_re2_var(27, 0x117)
api:set_re2_flag(1, 1)
api:set_item_slot(2, 67, 1)
