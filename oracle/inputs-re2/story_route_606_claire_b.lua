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
api:set_re2_play_clock(6, 35)
