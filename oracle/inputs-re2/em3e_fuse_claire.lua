-- arklay's start for Claire in room 60D's fuse run (oracle/re2-regress.d/em3e.toml): where --warp
-- 60D:-19000:0:-19000:1024:0 --give 2:77:1 puts the player (the load then pushes them out of the machine into its
-- area), with the fuse case in slot 2.
local api = ...
api:set_player_pos(-19000, 0, -19000)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_item_slot(2, 77, 1)
-- `Life`, which the arm's init doesn't set, as its work's memory held it (its
-- script's var 0).
api:set_re2_enemy_var("60D:0", 0, 108)
