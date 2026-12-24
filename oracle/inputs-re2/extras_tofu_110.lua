-- arklay's start for extras_tofu_110: the state the original has at its tick 344 after the record's
-- --warp 110:-13697:-7200:8942:3224:5 --warp-from 200
-- with the mode's flags (`fg_system`'s 8, `fg_status`'s 0x2000000, `fg_system`'s 1 for To-fu) and its clock (`fg_status`'s 0x8000000):
-- TO-FU (`--var 32:13`) with its items and 400 life, at 110's arrival from 200.
local api = ...
api:set_health(400)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x200)
api:set_re2_flag(0, 28)
api:set_re2_flag(1, 6)
api:set_re2_flag(1, 4)
-- the clock as the original's tick 343 has it (`clk`): the record's 290 seconds after the
-- passes before the start (the bit's first, and an arrival's in room 11C)
api:set_re2_var(35, 291)
api:set_re2_clock(0, 0)
api:set_re2_flag(0, 31)
api:set_item_slot(0, 0x01, 1)
api:set_item_slot(1, 0x26, 1)
api:set_item_slot(2, 0x26, 1)
api:set_item_slot(3, 0x28, 1)
-- `--equip-load 1`: the knife in hand, as `Stage_init_item` equips the row's first item
api:set_equipped(0x01)
-- the enemies' works as the load left them: `Dest` and the speeds are what the memory held
api:set_re2_enemy_dest("110:0", 8675, 4355)
api:set_re2_enemy_dest("110:1", 6948, 30720)
api:set_re2_enemy_dest("110:2", 7433, 6343)
api:set_re2_enemy_dest("110:3", -14407, -14393)
api:set_re2_enemy_dest("110:4", -14142, -13879)
api:set_re2_enemy_dest("110:5", -13847, -13879)
api:set_re2_enemy_dest("110:6", -11309, -13869)
api:set_re2_enemy_dest("110:7", -13365, -14361)
api:set_re2_enemy_dest("110:8", -11320, -6200)
api:set_re2_enemy_speed("110:2", 9515, 9515, 9515)
api:set_re2_enemy_speed("110:3", -14393, -14393, -13880)
api:set_re2_enemy_speed("110:4", -14142, -13879, -13111)
api:set_re2_enemy_speed("110:5", -13876, -13879, -13111)
api:set_re2_enemy_speed("110:6", -11319, -13879, -13879)
api:set_re2_enemy_speed("110:7", -13365, -14389, -14137)
api:set_re2_enemy_speed("110:8", -13880, -14392, -13365)
api:set_player_pos(-13697, -7200, 8942)
api:set_player_angle(3224)
api:set_room_camera(5)
api:re2_change_player(13)
