-- arklay's start for story_route_606_leon_a: where `--no-enemies --keep-enemy-in 608:0 --keep-enemy-in 60D:0 --keep-enemy-in 614:0 --keep-enemy-in 614:1 --keep-enemy-in 617:0 --keep-enemy-in 617:1 --keep-enemy-in 611:0 --warp 606:13050:-1800:-16579:288:8 --warp-from 505 --life 2000 --give 0:5:200 --give 1:3:13 --equip-load 5` leaves the player.
local api = ...
api:set_player_pos(13050, -1800, -16579)
api:set_player_angle(288)
api:set_health(2000)
api:set_re2_rnd(6114)
api:set_room_camera(8)
api:set_re2_var(27, 0x505)
api:set_item_slot(0, 5, 200)
api:set_item_slot(1, 3, 13)
api:set_equipped(5)
-- `Life`, which neither the arm's init nor the machines' sets, as their work's memory held it: once for each visit.
api:set_re2_enemy_var("60D:0", 0, 108)
for _ = 1, 3 do api:set_re2_enemy_var("608:0", 0, 17677) end
api:set_re2_enemy_var("611:0", 0, 17677)
api:set_re2_play_clock(6, 35)
