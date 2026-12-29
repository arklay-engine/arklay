-- What the original's memory held under some enemies of route_claire_b_game's rooms when they were placed there, which
-- arklay doesn't know in a game started from a save (oracle/re2-deviations.md, "What a zombie's slot held before"): the
-- values the reference shows. A slot's values go to its visits in order, so those arklay works out itself are here too
-- where a later visit's follows them.
local api = ...
-- The play clock as the title hands over: its count to the next second runs on from the original's boot, and arklay starts
-- at the title. `Title_game_init`'s last step then sets the seconds to 0.
api:set_re2_play_clock(32, 5)
-- `Dest`.
api:set_re2_enemy_dest("105:2", 4964, 16383)
api:set_re2_enemy_dest("211:2", 4173, 30784)
api:set_re2_enemy_dest("211:3", 26963, 0)
api:set_re2_enemy_dest("211:4", 4, 11)
api:set_re2_enemy_dest("20F:2", 4, 4)
api:set_re2_enemy_dest("20F:2", 32, 32)
api:set_re2_enemy_dest("508:3", 3341, 3341)
api:set_re2_enemy_dest("606:3", 513, 119)
api:set_re2_enemy_dest("606:4", 6368, 0)
-- 60B's vines, on both visits.
api:set_re2_enemy_dest("60B:3", -25203, -28528)
api:set_re2_enemy_dest("60B:4", 1427, -28528)
api:set_re2_enemy_dest("60B:5", -25453, -25546)
api:set_re2_enemy_dest("60B:6", 11405, -29296)
api:set_re2_enemy_dest("60B:7", -25955, -29299)
api:set_re2_enemy_dest("60B:8", -29296, 11405)
api:set_re2_enemy_dest("60B:3", 19970, 0)
api:set_re2_enemy_dest("60B:4", -13108, -13108)
api:set_re2_enemy_dest("60B:5", -5912, -7480)
api:set_re2_enemy_dest("60B:6", -14650, -6458)
api:set_re2_enemy_dest("60B:7", -14104, -14136)
api:set_re2_enemy_dest("60B:8", -13879, -13879)
-- `Life` of 608's power unit, on each of her four visits, and of 60D's arm, which neither's init sets.
for _ = 1, 4 do api:set_re2_enemy_var("608:0", 0, 17677) end
api:set_re2_enemy_var("60D:0", 0, 108)
-- `Life`, `Move_cnt` and `Hokan_flg` of the arm in 603, which its init doesn't set either: its `Joint_move` leaves the
-- last two at 4 and 173.
api:set_re2_enemy_var("603:0", 0, -7172)
api:set_re2_enemy_var("603:0", 1, 3)
api:set_re2_enemy_var("603:0", 2, 174)
-- G5's stagger (`+0x222`) and flags (`+0x226`), as in the warps to 704 (g5_acid_704.lua): with `F_BUSY` up no hit breaks
-- its moves until its first volley ends.
api:set_re2_enemy_var("704:0", 6, 0xF3)
api:set_re2_enemy_var("704:0", 24, 0xF212)
