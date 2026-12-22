-- arklay's start for s5_leon_505_after: the state the original has at its tick 344 after --warp
-- 505:-12007:0:-25230:2040:0 --warp-from 509 --flag 1:3 --flag 3:192 --flag 4:103 --flag 4:101 --flag 4:99 --flag 4:97
-- --flag 7:23 --life 200. The player starts at the warp's own place, which the scene moves them from: the partner's
-- follow point stays where the load took it.
local api = ...
api:set_health(200)
api:set_re2_rnd(6114)
api:set_re2_var(27, 0x509)
api:set_re2_flag(1, 3)
api:set_re2_flag(3, 192)
api:set_re2_flag(4, 103)
api:set_re2_flag(4, 101)
api:set_re2_flag(4, 99)
api:set_re2_flag(4, 97)
api:set_re2_flag(7, 23)
api:set_player_pos(-12007, 0, -25230)
api:set_player_angle(2040)
api:set_room_camera(0)
