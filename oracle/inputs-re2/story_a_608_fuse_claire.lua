-- arklay's start for story_a_608_fuse_claire: where `--start claire --warp 608:-9000:0:6500:1024:0 --warp-from 607 --flag 4:130 --life 200 --give 2:76:1` leaves the player.
local api = ...
api:set_player_pos(-9000, 0, 6500)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x607)
api:set_re2_flag(4, 130)
api:set_item_slot(2, 76, 1)
-- `Life`, which the machine's init does not set, as its work's memory held it.
api:set_re2_enemy_var("608:0", 0, 17677)
