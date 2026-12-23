-- arklay's start for item_spend_401_slot: the state the original has before its tick 344 after
-- --warp 401:-12480:-7200:-18600:3990:2 --life 200 --equip-load 2 --give 0:0x1F:1 --give 1:2:18 --give 2:1:1.
local api = ...
api:set_health(200)
api:set_re2_rnd(6114)
api:set_item_slot(0, 0x1F, 1)
api:set_item_slot(1, 0x02, 18)
api:set_item_slot(2, 0x01, 1)
api:set_equipped(0x02)
api:set_player_pos(-12480, -7200, -18600)
api:set_player_angle(3990)
api:set_room_camera(2)
