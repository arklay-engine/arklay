-- arklay's start for s5_claire_503_from_508: the state the original has at its tick 344 after --start claire --warp
-- 503:-24344:0:-25795:3904:0 --warp-from 508 --flag 1:3 --flag 4:103 --life 200. The room's first live tick leaves the
-- player at -24297, 0, -25729 facing 3904.
local api = ...
api:set_health(200)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x508)
api:set_re2_flag(1, 3)
api:set_re2_flag(4, 103)
api:set_player_pos(-24297, 0, -25729)
api:set_player_angle(3904)
api:set_room_camera(0)
