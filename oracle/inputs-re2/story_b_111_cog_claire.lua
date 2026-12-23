-- arklay's start for story_b_111_cog_claire: where `--start claire --warp 111:-19900:-5400:-23000:1024:4 --flag 1:1 --life 200 --give 2:74:1` leaves the player.
local api = ...
api:set_player_pos(-19900, -5400, -23000)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(4)
api:set_re2_flag(1, 1)
api:set_item_slot(2, 74, 1)
