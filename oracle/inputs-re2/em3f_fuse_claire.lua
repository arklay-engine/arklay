-- arklay's start for Claire's `fuse` run of room 608 (oracle/re2-regress.d/em3f.toml): where
-- --warp ROOM:-8895:0:-7650:1024:7 --give 2:76:1 leaves Claire, pushed out of
-- the machine's box into its area, with the main fuse in slot 2.
local api = ...
api:set_player_pos(-8878, 0, -7301)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(4)
api:set_item_slot(2, 76, 1)
-- `Life`, which the machine's init doesn't set, as its work's memory held it
-- (its script's var 0).
api:set_re2_enemy_var("608:0", 0, 17677)
api:set_re2_enemy_var("611:0", 0, 17677)
