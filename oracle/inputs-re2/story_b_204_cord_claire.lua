-- arklay's start for story_b_204_cord_claire: where `--start claire --warp 204:-14423:0:-7289:2024:4 --warp-from 203 --flag 1:1 --life 200 --give 2:86:1` leaves the player.
local api = ...
api:set_player_pos(-14423, 0, -7289)
api:set_player_angle(2024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(4)
api:set_re2_var(27, 0x203)
api:set_re2_flag(1, 1)
api:set_item_slot(2, 86, 1)
