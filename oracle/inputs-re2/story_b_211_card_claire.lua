-- arklay's start for story_b_211_card_claire: where `--start claire --no-enemies --warp 211:-12865:0:-13165:1024:7 --warp-from 213 --flag 1:1 --flag 4:60 --life 200 --give 2:52:1` leaves the player.
local api = ...
api:set_player_pos(-12865, 0, -13165)
api:set_player_angle(1024)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(7)
api:set_re2_var(27, 0x213)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 60)
api:set_item_slot(2, 52, 1)
