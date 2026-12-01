-- arklay's start for room 603's arm out of the pool (oracle/re2-regress.d/em2c_603.toml):
-- where --warp 603:-2814:-5400:-4592:1968:6 leaves the player, at the door from
-- room 604, in scenario B (1:1) after room 604's scene (4:92), with the radio
-- call that follows the arm's scene already heard (4:108).
local api = ...
api:set_player_pos(-2814, -5400, -4592)
api:set_player_angle(1968)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(6)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 92)
api:set_re2_flag(4, 108)
-- What the arm's work held where its init sets nothing (its script's
-- first three vars): `Life`, `Move_cnt` and `Hokan_flg`, which the init's
-- `Joint_move` leaves at 4 and 173.
api:set_re2_enemy_var("603:0", 0, -7172)
api:set_re2_enemy_var("603:0", 1, 3)
api:set_re2_enemy_var("603:0", 2, 174)
-- The dead zombie's `Dest`, the same.
api:set_re2_enemy_dest("603:1", -19091, 0)
