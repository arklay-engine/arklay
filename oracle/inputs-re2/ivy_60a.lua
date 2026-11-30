-- arklay's start for room 60A's vines alone (oracle/re2-regress.d/ivy_lab.toml): where
-- --warp 60A:-9505:0:-17209:2728 --life 200 leaves the player, at room 60B's door; the room places five vines
-- alone (`Em_2F` type 0x20) above the south wall while 4:131 is clear.
local api = ...
api:set_player_pos(-9505, 0, -17209)
api:set_player_angle(2728)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
