-- arklay start for option_from_play_key_claire_201: where --start claire --warp 201:-14471:0:-24100:1024 leaves the player,
-- with the original's key repeat counter.
local api = ...
api:set_player_pos(-14901, 0, -23553)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_flag(9, 0, true)
api:set_re2_flag(35, 0, true)
-- the original's repeat counter at tick 343 (the trace's prep)
api:set_re2_pad_repeat(8)
