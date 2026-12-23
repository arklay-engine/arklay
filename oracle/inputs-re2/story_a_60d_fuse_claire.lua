-- arklay's start for story_a_60d_fuse_claire: where `--start claire --warp 60D:-20729:0:-24149:2160:0 --warp-from 60C --life 200 --give 2:77:1` leaves the player.
local api = ...
api:set_player_pos(-20729, 0, -24149)
api:set_player_angle(2160)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x60C)
api:set_item_slot(2, 77, 1)
-- `Life`, which the arm's init does not set, as its work's memory held it.
api:set_re2_enemy_var("60D:0", 0, 108)
