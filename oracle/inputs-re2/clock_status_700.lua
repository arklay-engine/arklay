-- arklay's start for clock_status_700: where --warp 700:-4500:0:-4900:0 --flag 1:4 --var 35:66 --life 200 leaves the
-- player, at the area with the room's message 0, with the clock running.
local api = ...
api:set_player_pos(-4500, 0, -4900)
api:set_player_angle(0)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_flag(1, 4)
api:set_re2_var(35, 66)
