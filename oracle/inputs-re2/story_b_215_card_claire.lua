-- arklay's start for story_b_215_card_claire: where `--start claire --no-enemies --warp 215:-22727:0:-11215:1128:0 --warp-from 211 --flag 1:1 --life 200` leaves the player.
local api = ...
api:set_player_pos(-22727, 0, -11215)
api:set_player_angle(1128)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_var(27, 0x211)
api:set_re2_flag(1, 1)
