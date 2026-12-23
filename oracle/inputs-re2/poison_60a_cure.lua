-- arklay's start for poison_60a_cure: the state the original has before its tick 344 after
-- --var=-9454:5400 --warp 60A:-12840:0:-12360:3255:1 --flag 4:131 --life 200.
-- The poison's first step, on the warp's load, took a life and started its timer at 30.
local api = ...
api:set_health(199)
api:set_re2_rnd(6114)
api:set_re2_flag(4, 131)
api:set_re2_poison(true, 30)
api:set_player_pos(-12840, 0, -12360)
api:set_player_angle(3255)
api:set_room_camera(1)
