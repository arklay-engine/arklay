-- arklay's start for story_route_606_claire_b: where `--start claire --no-enemies --keep-enemy-in 608:0 --keep-enemy-in 60D:0 --keep-enemy-in 603:0 --keep-enemy-in 612:0 --keep-enemy-in 612:1 --keep-enemy-in 608:1 --keep-enemy-in 604:0 --keep-enemy-in 604:1 --keep-enemy-in 701:0 --keep-enemy-in 702:0 --keep-enemy-in 703:0 --keep-enemy-in 703:1 --keep-enemy-in 703:2 --keep-enemy-in 703:3 --keep-enemy-in 703:4 --keep-enemy-in 704:0 --keep-enemy-in 704:1 --keep-enemy-in 704:2 --keep-enemy-in 704:3 --keep-enemy-in 704:4 --warp 606:13050:-1800:-16579:288:8 --warp-from 505 --flag 1:1 --life 2000 --give 0:12:200 --give 1:3:13 --equip-load 3` leaves the player.
local api = ...
api:set_player_pos(13050, -1800, -16579)
api:set_player_angle(288)
api:set_health(2000)
api:set_re2_rnd(6114)
api:set_room_camera(8)
api:set_re2_var(27, 0x505)
api:set_re2_flag(1, 1)
api:set_item_slot(0, 12, 200)
api:set_item_slot(1, 3, 13)
api:set_equipped(3)
-- `Life`, which neither the arm's init nor the machine's sets, as their work's memory held it: once for each visit.
api:set_re2_enemy_var("60D:0", 0, 108)
for _ = 1, 4 do api:set_re2_enemy_var("608:0", 0, 17677) end
-- What the arm in 603 and G's fifth form found in their works' memory: their inits set none of it.
api:set_re2_enemy_var("603:0", 0, -7172)
api:set_re2_enemy_var("603:0", 1, 3)
api:set_re2_enemy_var("603:0", 2, 174)
api:set_re2_enemy_var("704:0", 6, 0xF3)
api:set_re2_enemy_var("704:0", 24, 0xF212)
api:set_re2_enemy_speed("704:0", -12013, -1557, 11559)
api:set_re2_enemy_speed("704:1", 10794, 0, 7724)
api:set_re2_enemy_speed("704:2", 2404, 0, 7784)
api:set_re2_enemy_speed("704:3", -27243, -27243, -27243)
api:set_re2_enemy_speed("704:4", 24672, 24672, 24672)
api:set_re2_play_clock(6, 35)
