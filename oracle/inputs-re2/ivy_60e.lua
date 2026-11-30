-- arklay's start for room 60E's ivy (oracle/re2-regress.d/ivy_lab.toml): where
-- --warp 60E:-26256:-18000:-22254:115 --life 200 leaves the player, at room 60B's door, in cut 0, where the
-- room places the ivy (slot 7) and the six vines alone of its first set.
local api = ...
api:set_player_pos(-26256, -18000, -22254)
api:set_player_angle(115)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
