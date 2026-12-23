-- arklay's start for headless_219_a: where --start claire --warp 219:-11500:0:-14700:3072:3 leaves
-- the player with 8:119 set, with only the two bodies placed.
local api = ...
api:set_re2_no_enemies({"219:0", "219:1"})
api:set_player_pos(-11500, 0, -14663)
api:set_player_angle(3072)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(3)
api:set_re2_flag(8, 119)
