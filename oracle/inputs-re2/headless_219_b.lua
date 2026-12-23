-- arklay's start for headless_219_b: where --start claire --warp 219:1425:0:-21914:3072:1 leaves
-- the player with 8:119 set, with only the two bodies placed.
local api = ...
api:set_re2_no_enemies({"219:0", "219:1"})
api:set_player_pos(1425, 0, -21914)
api:set_player_angle(3072)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(1)
api:set_re2_flag(8, 119)
