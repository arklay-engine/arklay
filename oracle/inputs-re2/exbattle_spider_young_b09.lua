-- arklay's start for exbattle_spider_young_b09: the state of the original's tick 344 after its record's warp into room B09 of
-- an Extreme Battle game: the mode's two flags (`fg_system`'s 0x1000000, `fg_status`'s 0x4000), Leon as its character
-- and level 1 (variables 30 and 31), with the magnum (8).
local api = ...
api:set_player_pos(-19000, 0, -23000)
api:set_player_angle(0)
api:set_health(1000)
api:set_re2_rnd(6114)
api:set_re2_flag(0, 7)
api:set_re2_flag(1, 17)
api:set_re2_var(30, 0)
api:set_re2_var(31, 1)
api:set_item_slot(0, 0x08, 200)
api:set_item_slot(1, 0x14, 60)
api:set_equipped(0x08)
