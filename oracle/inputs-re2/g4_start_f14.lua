-- arklay's start for the runs of G4's second form in room F14: the state of the original's tick 344 after
-- --flag 0:7 --flag 1:17 --var 30:0 --var 31:3 --flag 4:13 --warp F14:-23462:0:-3720:1024:5 --life 2000 --equip 5
-- --give 0:5:200: an Extreme Battle game (`fg_system`'s 0x1000000, `fg_status`'s 0x4000) at level 3 with Leon, and the
-- flag that puts G4 in the room in place of its zombies (oracle/re2.md, "G4").
local api = ...
api:set_player_pos(-23462, 0, -3720)
api:set_player_angle(1024)
api:set_health(2000)
api:set_re2_rnd(6114)
api:set_room_camera(5)
api:set_re2_flag(0, 7)
api:set_re2_flag(1, 17)
api:set_re2_var(30, 0)
api:set_re2_var(31, 3)
api:set_re2_flag(4, 13)
api:set_item_slot(0, 0x05, 200)
api:set_equipped(0x05)
