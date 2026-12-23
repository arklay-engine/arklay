-- arklay's start for exrbj_final_c01_claire: the state of the original's tick 344 after its record's warp into room C01 of an
-- Extreme Battle game: the mode's two flags (`fg_system`'s 0x1000000, `fg_status`'s 0x4000), Claire as its
-- character and level 1 (variables 30 and 31) (oracle/re2.md, "Extreme Battle's room motions").
local api = ...
api:set_player_pos(-16600, 0, -24998)
api:set_player_angle(3072)
api:set_health(200)
api:set_re2_rnd(6114)
-- the play clock a tick before: the record's boot and its warp took 6 seconds and 37 sixtieths to tick 344
api:set_re2_play_clock(6, 35)
api:set_re2_flag(0, 7)
api:set_re2_flag(1, 17)
api:set_re2_var(30, 1)
api:set_re2_var(31, 1)
-- Seven of the eight bomb places' flags: the room's own (8:255) is the last.
api:set_re2_flag(8, 248)
api:set_re2_flag(8, 249)
api:set_re2_flag(8, 250)
api:set_re2_flag(8, 251)
api:set_re2_flag(8, 252)
api:set_re2_flag(8, 253)
api:set_re2_flag(8, 254)
-- `Door_snd_trans` at the warp's door: seven flags are up, so `fg_common`'s 0xFC is too.
api:set_re2_flag(4, 252)
