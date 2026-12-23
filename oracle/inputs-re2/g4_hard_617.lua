-- arklay's start for g4_hard_617: the state of the original's tick 344 after
-- --difficulty hard --warp 617:-9600:0:-5400:0:0 --life 2000, with the custom
-- magnum. HARD's title leaves `Rnd` at 58231 (oracle/re2.md, "G4").
local api = ...
api:set_player_pos(-9600, 0, -5400)
api:set_player_angle(0)
api:set_health(2000)
api:set_re2_rnd(58231)
api:set_room_camera(0)
api:set_item_slot(0, 0x06, 200)
api:set_item_slot(1, 0x02, 15)
api:set_equipped(0x06)
