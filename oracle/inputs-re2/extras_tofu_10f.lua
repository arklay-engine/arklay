-- arklay's start for extras_tofu_10f: the state the original has at its tick 344 after the record's
-- --warp 10F:-24013:0:-21286:0:1 --warp-from 110
-- with the mode's flags (`fg_system`'s 8, `fg_status`'s 0x2000000, `fg_system`'s 1 for To-fu) and its clock (`fg_status`'s 0x8000000):
-- TO-FU (`--var 32:13`) with its items and 400 life, at 10F's arrival from 110.
local api = ...
api:set_health(400)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x110)
api:set_re2_flag(0, 28)
api:set_re2_flag(1, 6)
api:set_re2_flag(1, 4)
-- the clock as the original's tick 343 has it (`clk`): the record's 315 seconds after the
-- passes before the start (the bit's first, and an arrival's in room 11C)
api:set_re2_var(35, 316)
api:set_re2_clock(0, 0)
api:set_re2_flag(0, 31)
api:set_item_slot(0, 0x01, 1)
api:set_item_slot(1, 0x26, 1)
api:set_item_slot(2, 0x26, 1)
api:set_item_slot(3, 0x28, 1)
-- `--equip-load 1`: the knife in hand, as `Stage_init_item` equips the row's first item
api:set_equipped(0x01)
-- the enemies' works as the load left them: `Dest` and the speeds are what the memory held
api:set_re2_enemy_dest("10F:0", -18120, -20265)
api:set_re2_enemy_dest("10F:1", -5586, 128)
api:set_re2_enemy_dest("10F:2", 17219, 17219)
api:set_re2_enemy_dest("10F:5", 9502, 13104)
api:set_re2_enemy_speed("10F:0", -15089, 1069, -3827)
api:set_re2_enemy_speed("10F:1", -22461, 0, -19391)
api:set_re2_enemy_speed("10F:2", 17475, 18243, 17475)
api:set_re2_enemy_speed("10F:3", 5397, 5397, 5397)
api:set_re2_enemy_speed("10F:5", 9509, 27440, 22873)
api:set_re2_enemy_speed("10F:6", 19018, 19018, 19018)
api:set_player_pos(-24013, 0, -21286)
api:set_player_angle(0)
api:set_room_camera(1)
api:re2_change_player(13)
