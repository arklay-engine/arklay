-- arklay's start for room 610's ivies in scenario B (oracle/re2-regress.d/ivy_lab.toml): where
-- --warp 610:-24424:0:-14288:4017 --flag 1:1 --life 200 leaves the player, at room 60C's door, with the room's two
-- kind 16 ivies placed.
local api = ...
api:set_player_pos(-24424, 0, -14288)
api:set_player_angle(4017)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_flag(1, 1)
