-- arklay's start for extras_4th_216: the state the original has at its tick 344 after the record's
-- --warp 216:-20700:0:-3700:0:3 --warp-from 219
-- with the mode's flags (`fg_system`'s 8, `fg_status`'s 0x2000000) and its clock (`fg_status`'s 0x8000000):
-- HUNK (`--var 32:12`) with its items and 200 life, at 216's arrival from 219.
local api = ...
api:set_health(200)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x219)
api:set_re2_flag(0, 28)
api:set_re2_flag(1, 6)
api:set_re2_flag(1, 4)
-- the clock as the original's tick 343 has it (`clk`): the record's 140 seconds after the
-- passes before the start (the bit's first, and an arrival's in room 11C)
api:set_re2_var(35, 141)
api:set_re2_clock(0, 0)
api:set_item_slot(0, 0x02, 18)
api:set_item_slot(1, 0x07, 5)
api:set_item_slot(2, 0x05, 8)
api:set_item_slot(3, 0x14, 150)
api:set_item_slot(4, 0x15, 15)
api:set_item_slot(5, 0x16, 8)
api:set_item_slot(6, 0x2B, 1)
api:set_item_slot(7, 0x2B, 1)
-- the enemies' works as the load left them: `Dest` and the speeds are what the memory held
api:set_re2_enemy_dest("216:0", -65, -4172)
api:set_re2_enemy_dest("216:1", -22763, 128)
api:set_re2_enemy_dest("216:2", -11164, 0)
api:set_player_pos(-20700, 0, -3700)
api:set_player_angle(0)
api:set_room_camera(3)
api:re2_change_player(12)
