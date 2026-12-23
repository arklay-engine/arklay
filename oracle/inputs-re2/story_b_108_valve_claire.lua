-- arklay's start for story_b_108_valve_claire: where `--start claire --no-enemies --warp 108:-11736:0:-16400:2496:4 --warp-from 109 --flag 1:1 --flag 4:179 --life 200 --give 2:50:1` leaves the player.
local api = ...
api:set_player_pos(-11736, 0, -16400)
api:set_player_angle(2496)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(4)
api:set_re2_var(27, 0x109)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 179)
api:set_item_slot(2, 50, 1)
