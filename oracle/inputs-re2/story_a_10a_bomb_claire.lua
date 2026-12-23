-- arklay's start for story_a_10a_bomb_claire: where `--start claire --no-enemies --warp 10A:-25854:0:-19443:4016:1 --warp-from 10F --flag 4:0 --life 200 --give 2:66:1` leaves the player.
local api = ...
api:set_player_pos(-25854, 0, -19443)
api:set_player_angle(4016)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(1)
api:set_re2_var(27, 0x10F)
api:set_re2_flag(4, 0)
api:set_item_slot(2, 66, 1)
