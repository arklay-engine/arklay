-- arklay's start for extras_tofu_20b: the state the original has at its tick 344 after the record's
-- --warp 20B:-1814:0:-12103:1064:0 --warp-from 20F
-- with the mode's flags (`fg_system`'s 8, `fg_status`'s 0x2000000, `fg_system`'s 1 for To-fu) and its clock (`fg_status`'s 0x8000000):
-- TO-FU (`--var 32:13`) with its items and 400 life, at 20B's arrival from 20F.
local api = ...
api:set_health(400)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x20F)
api:set_re2_flag(0, 28)
api:set_re2_flag(1, 6)
api:set_re2_flag(1, 4)
-- the clock as the original's tick 343 has it (`clk`): the record's 215 seconds after the
-- passes before the start (the bit's first, and an arrival's in room 11C)
api:set_re2_var(35, 216)
api:set_re2_clock(0, 0)
api:set_re2_flag(0, 31)
api:set_item_slot(0, 0x01, 1)
api:set_item_slot(1, 0x26, 1)
api:set_item_slot(2, 0x26, 1)
api:set_item_slot(3, 0x28, 1)
-- `--equip-load 1`: the knife in hand, as `Stage_init_item` equips the row's first item
api:set_equipped(0x01)
-- the enemies' works as the load left them: `Dest` and the speeds are what the memory held
api:set_re2_enemy_dest("20B:1", -5586, 128)
api:set_re2_enemy_dest("20B:2", 6425, 18761)
api:set_re2_enemy_dest("20B:3", 19532, 20044)
api:set_re2_enemy_dest("20B:4", 4234, 20649)
api:set_re2_enemy_dest("20B:5", 24686, 19808)
api:set_re2_enemy_dest("20B:6", 16448, 16448)
api:set_re2_enemy_speed("20B:0", -11264, -3598, 1)
api:set_re2_enemy_speed("20B:1", -22461, 0, -19391)
api:set_re2_enemy_speed("20B:2", 14105, 17737, 6425)
api:set_re2_enemy_speed("20B:3", 19534, 19534, 19531)
api:set_re2_enemy_speed("20B:4", 4137, 20496, 22874)
api:set_re2_enemy_speed("20B:5", 19256, 19296, 24638)
api:set_re2_enemy_speed("20B:6", 16448, 16448, 16448)
api:set_player_pos(-1814, 0, -12103)
api:set_player_angle(1064)
api:set_room_camera(0)
api:re2_change_player(13)
