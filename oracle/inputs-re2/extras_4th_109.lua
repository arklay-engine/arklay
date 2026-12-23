-- arklay's start for extras_4th_109: the state the original has at its tick 344 after the record's
-- --warp 109:-26505:0:-24896:0:6 --warp-from 10A
-- with the mode's flags (`fg_system`'s 8, `fg_status`'s 0x2000000) and its clock (`fg_status`'s 0x8000000):
-- HUNK (`--var 32:12`) with its items and 200 life, at 109's arrival from 10A.
local api = ...
api:set_health(200)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x10A)
api:set_re2_flag(0, 28)
api:set_re2_flag(1, 6)
api:set_re2_flag(1, 4)
-- the clock as the original's tick 343 has it (`clk`): the record's 365 seconds after the
-- passes before the start (the bit's first, and an arrival's in room 11C)
api:set_re2_var(35, 366)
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
api:set_re2_enemy_dest("109:0", -1750, -10600)
api:set_re2_enemy_speed("109:0", 13295, -2, -8401)
api:set_player_pos(-26505, 0, -24896)
api:set_player_angle(0)
api:set_room_camera(6)
api:re2_change_player(12)
