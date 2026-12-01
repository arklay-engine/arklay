-- arklay's start for room 20D's Mr. X in scenario B (oracle/re2-regress.d/mrx.toml): where
-- --warp 20D:-26510:0:-24891:3752 --flag 1:1 --flag 4:78 --life 200 leaves the player, at room 20C's door. 1:1 is
-- scenario B, and 4:78 says he has already come through this room's wall, so the room places him on the floor.
local api = ...
api:set_player_pos(-26510, 0, -24891)
api:set_player_angle(3752)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 78)
