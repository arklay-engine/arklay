-- arklay's start for mrx_wall_117: Claire in scenario B at room 117's door to room 112, where
-- --start claire --warp 117:-26500:-14400:-692:2048 --flag 1:1 --flag 4:55 leaves her. 4:55 is what room 111 sets
-- before she comes this way: the room then has Mr. X wait over the corridor's wall for her to try the door.
local api = ...
api:set_player_pos(-26399, -14400, -692)
api:set_player_angle(2048)
api:set_health(200)
api:set_re2_rnd(6114)
api:set_room_camera(0)
api:set_re2_flag(1, 1)
api:set_re2_flag(4, 55)
