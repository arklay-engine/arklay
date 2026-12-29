-- arklay's start for save_200_easy_claire: typewriter_200_ribbon.lua's on Claire's EASY, whose title leaves `Rnd` at 52295.
local api = ...
api:set_player_pos(-12200, -1800, -1900)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(52295)
api:set_room_camera(0)
api:set_re2_flag(4, 6)
api:set_item_slot(2, 0x1E, 3)
-- What the original's record keeps from its new game's start in room 100, which its saves hold.
api:set_re2_flag(9, 0)
api:set_re2_flag(35, 0)
api:set_re2_var(27, 0x100)
