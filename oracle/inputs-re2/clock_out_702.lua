-- arklay's start for clock_out_702: where --warp 702:-10020:0:-13773:2068:0 --flag 1:1 --flag 1:4 --var 35:5 --life 200
-- leaves the player, at the door from room 701, in scenario B, with the clock running.
local api = ...
api:set_player_pos(-10020, 0, -13773)
api:set_player_angle(2068)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_flag(1, 1)
api:set_re2_flag(1, 4)
api:set_re2_var(35, 5)
