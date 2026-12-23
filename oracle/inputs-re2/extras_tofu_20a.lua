-- arklay's start for extras_tofu_20a: the state the original has at its tick 344 after the record's
-- --warp 20A:-13128:0:-9826:2177:0 --warp-from 20B
-- with the mode's flags (`fg_system`'s 8, `fg_status`'s 0x2000000, `fg_system`'s 1 for To-fu) and its clock (`fg_status`'s 0x8000000):
-- TO-FU (`--var 32:13`) with its items and 400 life, at 20A's arrival from 20B.
local api = ...
api:set_health(400)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x20B)
api:set_re2_flag(0, 28)
api:set_re2_flag(1, 6)
api:set_re2_flag(1, 4)
-- the clock as the original's tick 343 has it (`clk`): the record's 240 seconds after the
-- passes before the start (the bit's first, and an arrival's in room 11C)
api:set_re2_var(35, 241)
api:set_re2_clock(0, 0)
api:set_re2_flag(0, 31)
api:set_item_slot(0, 0x01, 1)
api:set_item_slot(1, 0x26, 1)
api:set_item_slot(2, 0x26, 1)
api:set_item_slot(3, 0x28, 1)
-- `--equip-load 1`: the knife in hand, as `Stage_init_item` equips the row's first item
api:set_equipped(0x01)
-- the enemies' works as the load left them: `Dest` and the speeds are what the memory held
api:set_re2_enemy_speed("20A:0", -272, -11488, 8240)
api:set_re2_enemy_speed("20A:1", -22461, 0, -19391)
api:set_re2_enemy_speed("20A:2", 22688, 146, 0)
api:set_re2_enemy_speed("20A:3", 26196, 146, 2048)
api:set_re2_enemy_speed("20A:4", 29704, 146, 5120)
api:set_re2_enemy_speed("20A:5", -32324, 146, 0)
api:set_player_pos(-13128, 0, -9826)
api:set_player_angle(2177)
api:set_room_camera(0)
api:re2_change_player(13)
