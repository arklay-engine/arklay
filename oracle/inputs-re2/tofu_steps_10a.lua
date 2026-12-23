-- arklay's start for tofu_steps_10a: the state the original has at its tick 344 after the record's
-- --warp 10A:-25854:0:-19443:4016:1 --warp-from 10F
-- with the mode's flags (`fg_system`'s 8, `fg_status`'s 0x2000000, `fg_system`'s 1 for To-fu) and its clock (`fg_status`'s 0x8000000):
-- TO-FU (`--var 32:13`) with its items and 400 life, at 10A's arrival from 10F.
local api = ...
api:set_health(400)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x10F)
api:set_re2_flag(0, 28)
api:set_re2_flag(1, 6)
api:set_re2_flag(1, 4)
-- the clock as the original's tick 343 has it (`clk`): the record's 340 seconds after the
-- passes before the start (the bit's first, and an arrival's in room 11C)
api:set_re2_var(35, 341)
api:set_re2_clock(0, 0)
api:set_re2_flag(0, 31)
api:set_item_slot(0, 0x01, 1)
api:set_item_slot(1, 0x26, 1)
api:set_item_slot(2, 0x26, 1)
api:set_item_slot(3, 0x28, 1)
-- `--equip-load 1`: the knife in hand, as `Stage_init_item` equips the row's first item
api:set_equipped(0x01)
api:set_player_pos(-25854, 0, -19443)
api:set_player_angle(4016)
api:set_room_camera(1)
api:re2_change_player(13)
