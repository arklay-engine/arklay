-- arklay's start for poison_408_claire_cure: the state the original has before its tick 344 after
-- --start claire --var=-9454:5400 --warp 408:-720:-1800:12240:2021:0 --life 200.
-- The poison's first step, on the warp's load, took a life and started its timer at 30.
local api = ...
api:set_health(199)
api:set_re2_rnd(6114)
api:set_re2_poison(true, 30)
api:set_player_pos(-720, -1800, 12240)
api:set_player_angle(2021)
api:set_room_camera(0)
