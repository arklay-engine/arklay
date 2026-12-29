-- arklay's start for question_208_costumes: where --warp
-- 208:-19900:0:-15500:3072 --life 200 --flag 4:175 --give 0:15:255 --equip 15
-- puts the player, facing the costume locker (aot 5), open (4:175), with a
-- sub-machine gun that never runs out in hand.
local api = ...
api:set_player_pos(-19900, 0, -15500)
api:set_player_angle(3072)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_item_slot(0, 15, 255)
api:set_equipped(15)
api:set_re2_flag(4, 175, true)
-- Room 100's visited and floor bits from the original's new game there
-- (oracle/re2.md, "MAP floors"); the room's own bits come from its load.
api:set_re2_flag(9, 0, true)
api:set_re2_flag(35, 0, true)
