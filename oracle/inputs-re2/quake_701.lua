-- arklay's start for quake_701: where --warp 701:-12000:0:-7000:0 --life 200 leaves the player, west of the area that
-- starts the scene.
local api = ...
api:set_player_pos(-12000, 0, -7000)
api:set_player_angle(0)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(1)
