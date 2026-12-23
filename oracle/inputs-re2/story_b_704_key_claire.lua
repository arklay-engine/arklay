-- arklay's start for story_b_704_key_claire: where `--start claire --warp 704:20066:0:-23376:2120:12 --warp-from 703 --flag 1:1 --flag 4:138 --flag 4:141 --life 200` leaves the player.
local api = ...
api:set_player_pos(20066, 0, -23376)
api:set_player_angle(2120)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(12)
api:set_re2_var(27, 0x703)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 138)
api:set_re2_flag(4, 141)
