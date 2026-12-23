-- arklay's start for story_b_200_medal_claire: where `--start claire --warp 200:-24654:0:-17018:4040:2 --warp-from 201 --flag 1:1 --flag 4:6 --life 200 --give 2:71:1` leaves the player.
local api = ...
api:set_player_pos(-24654, 0, -17018)
api:set_player_angle(4040)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(2)
api:set_re2_var(27, 0x201)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 6)
api:set_item_slot(2, 71, 1)
