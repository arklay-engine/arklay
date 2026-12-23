-- arklay's start for story_route_606_claire: where `--start claire --no-enemies --keep-enemy-in 608:0 --keep-enemy-in 60D:0 --keep-enemy-in 614:0 --keep-enemy-in 614:1 --keep-enemy-in 617:0 --keep-enemy-in 617:1 --warp 606:13050:-1800:-16579:288:8 --warp-from 505 --flag 4:101 --flag 4:98 --flag 34:44 --life 2000 --give 0:9:200 --give 1:3:13 --equip 9` leaves the player.
local api = ...
api:set_player_pos(13050, -1800, -16579)
api:set_player_angle(288)
api:set_health(2000)
api:set_re2_rnd(6114)
api:set_room_camera(8)
api:set_re2_var(27, 0x505)
api:set_re2_flag(4, 101)
api:set_re2_flag(4, 98)
api:set_re2_flag(34, 44)
api:set_item_slot(0, 9, 200)
api:set_item_slot(1, 3, 13)
api:set_equipped(9)
-- `Life`, which neither the arm's init nor the machine's sets, as their work's memory held it: once for each visit.
api:set_re2_enemy_var("60D:0", 0, 108)
for _ = 1, 4 do api:set_re2_enemy_var("608:0", 0, 17677) end
api:set_re2_play_clock(6, 35)
