-- G1, William Birkin's first form, `Em_30` (entity id 0x30).
--
-- `Em_30` runs `Routine_0` from `funcs_48A474` (`0x52a248`): 0 is the
-- init (`FUN_0048a540`), 1 the move (`FUN_0048ab30`), 2 the hit
-- (`FUN_0048dc70`) and 3 the death (`FUN_0048f050`). The move runs by
-- `Type & 0x3f`: 0 to 4 run `funcs_48AB5B` before the clip and
-- `funcs_48AB72` after it, by `Routine_1`, and 5 runs `FUN_0048ff00`. Of
-- those, routine 10 is the first encounter's scene in room 303 (`Type` 0),
-- where it waits until the room's event raises `Sce_free0`, then changes and
-- goes on to routine 1, the fight's walk, which chooses its attacks: the
-- lunge and slash (2 and 7), with the pull from a wall (6) and the rearing up
-- (8), the step in (3), the charge (4) and the back off (5). Routine 9 is
-- where it limps away after its death, and falls.
--
-- Everything that lasts past a tick lives on the entity: `e:var` and
-- `e:set_var` are the fields of the original's work that the engine doesn't
-- read.

local eyes = require("/lib/eyes")

local CNT_218 <const> = 0 -- `+0x218`, which counts down from 15 while `FLAGS`' 2.
local CNT_219 <const> = 1 -- `+0x219`, how many times `+0x218` runs out before `FLAGS`' 2 clears.
local CNT_21A <const> = 2 -- `+0x21a`.
local FLAGS <const> = 3 -- `+0x21c`: 0x40 keeps `Em_seq_sound` quiet.
local WAVE <const> = 4 -- `+0x21e`: a count of ticks, mod 64, that the parts' swell reads.
local CNT_22C <const> = 5 -- `+0x22c`: the ticks before a flame's hit bleeds again (`FUN_0048e060`).
local FACE_WAIT <const> = 6 -- `+0x224`: the ticks part 3's texture holds its frame for (`FUN_0048fba0`).
-- `Root_ck`'s target while `FLAGS`' 8: the point of `ESCAPE`. `Em_30` reads
-- it from its table; the engine reads these two fields (`src/zombie2.rs`).
local ROOT_X <const> = 7
local ROOT_Z <const> = 8
local ESCAPE <const> = 9 -- `+0x21b`: routine 9's nearest point.
local HURT <const> = 10 -- `+0x220`: 1 hit, 2 dead; `+0x221` goes to 0 with it.
local HURT_221 <const> = 11
local SPURT <const> = 12 -- `+0x227`: a magnum's spurt of blood, 1 to start and 2 while it runs.
local SPURT_N <const> = 13 -- `+0x228`: the spurt's drops so far.
local SPURT_DIR <const> = 14 -- `+0x22a`: the way it spurts.
-- The eye's swell (`Em30_core_me_sa`): part 4's scale (its `pSa_dat_head`'s
-- word at 4), `+0x222` and `+0x21f`.
local EYE <const> = 15
local EYE_STEP <const> = 16
local EYE_COUNT <const> = 17
-- Routine 11's (room 219's landing): part 0x12's `Timer0` to `Timer3` and
-- `Size_x` (`FUN_0048d4a0`), which the init doesn't clear, and the dropped
-- part 0x11's turn (`Cdir_x`) and its morph's two weights.
local SPRAY_T0 <const> = 18
local SPRAY_T1 <const> = 19
local SPRAY_T2 <const> = 20
local SPRAY_T3 <const> = 21
local SPRAY_SIZE <const> = 22
local DROP_TURN <const> = 23
local DROP_W3 <const> = 24
local DROP_W4 <const> = 25
-- The first weights (`pSa_dat_head`'s words at 3) of parts 1, 2, 4 and 5,
-- whose morphs place their children: the init sets them, routine 10 takes
-- them down over its scene, and routine 11 swells 1 and 2. Part 4's second
-- weight is `EYE`.
local W1 <const> = 26
local W2 <const> = 27
local W4 <const> = 28
local W5 <const> = 29
-- `Type` 5's part 0x12: its morph's first two weights (`pSa_dat_head`'s
-- words at 3 and 4), which its move (`FUN_0048ff00`) swells in turn.
local PULSE_W3 <const> = 30
local PULSE_W4 <const> = 31
-- The eye's pupil (`Em30_me_yoko` and the globals after it).
local PUPIL <const> = 32
-- Part 3's texture: `+0x225`, how far into its list it is, `+0x226`, the
-- frame it shows, and how far that has moved it.
local FACE_AT <const> = 32 + eyes.FIELDS
local FACE_FRAME <const> = FACE_AT + 1
local FACE_U <const> = FACE_AT + 2
local FACE_V <const> = FACE_AT + 3

-- Part 4, the eye, whose pupil is on these triangles and quads of it
-- (`Em30_core_me_mv`, `0x48f940`), and how far it looks: the most and the
-- least down, then across.
local EYE_PART <const> = 4
local PUPIL_TRIANGLES <const> = { 0x30, 0x37, 0x3B, 0x3E, 0x40, 0x4F }
local PUPIL_QUADS <const> = {
    0x13, 0x16, 0x18, 0x19, 0x1A, 0x1B, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2A, 0x32,
}
local PUPIL_EDGES <const> = { 20, -17, 20, -17 }

-- Part 3's polygons that `FUN_0048fba0` moves over the texture, and where
-- each of their three frames is, across and down.
local FACE_PART <const> = 3
local FACE_TRIANGLES <const> = { 0x20, 0x55, 0x5C, 0x68 }
local FACE_QUADS <const> = { 9, 0x16 }
local FACE_FRAMES <const> = { [0] = { 0, 0x2F }, { 0x3E, 0x43 }, { 0x5F, 0x43 } }
-- The frames in turn, each with the ticks it holds (`0x52a39c` and
-- `0x52a390`); the last one stays.
local FACE_CHANGES <const> = { { 0, 5 }, { 1, 4 }, { 2, 0x40 }, { 1, 4 }, { 0, 2 } }
local FACE_AFTER <const> = { { 0, 5 }, { 1, 4 }, { 2, 0x28 }, { 1, 4 }, { 0, 2 } }

-- The first sixteen parts but 1, 2 and 4 to 6, which the init draws smaller
-- (`Size_x` to `_z` with `Be_flg`'s `0x400`).
local SMALL_PARTS <const> = 0xFFFF & ~(1 << 1 | 1 << 2 | 1 << 4 | 1 << 5 | 1 << 6)

-- The arm, and the part, never drawn, whose mesh is the arm before it grows.
local ARM <const> = 6
local SPARE_ARM <const> = 0x10
-- Part 0x12, hung on `enemy_work[0]`'s part 8, which room 219's landing sprays.
local SPRAY_PART <const> = 0x12
-- Part 0x11, which hangs on the arm until room 219's landing drops it.
local DROP_PART <const> = 0x11

-- Part 0x11 on the arm, at its `Pos_x` to `_z` (`+0xb98`), turned by its
-- `Cdir_x` (`+0xbd4`).
local function hang_drop(e)
    e:hang_own_part(DROP_PART, ARM, 0xC, 0x86, 0x1E, e:var(DROP_TURN), 0, 0)
end

-- Its `Size_z` up by `by`.
local function deepen_drop(e, by)
    local x, y, z = e:part_size(DROP_PART)
    e:set_part_size(DROP_PART, x, y, z + by)
end

-- The init's life: normal, with `fg_system`'s `0x20`, and in hard mode.
local LIFE <const> = 500
local LIFE_EASY <const> = 400
local LIFE_HARD <const> = 800

-- `Type`'s bit that the first encounter's scene holds until it's done.
local TYPE_SCENE <const> = 0x4000

-- `Type`'s low bits, and the `Routine_1` the init starts each at.
local START <const> = { [1] = 1, [2] = 11, [3] = 12, [4] = 13, [5] = 0 }

local function i16(value)
    value = value & 0xFFFF
    return value >= 0x8000 and value - 0x10000 or value
end

-- `Sa_parts_allmv` on `part` with its first weight `first` (and its second
-- `second`), the others as the model's data holds them; then, with `all`,
-- `FUN_004e0070`, every part by the same weights.
local function part_weights(e, part, first, second)
    local weights = { e:morph_weights(part) }
    weights[1] = i16(first)
    if second then
        weights[2] = i16(second)
    end
    return weights
end

local function morph_part(e, part, first, second, all)
    local weights = part_weights(e, part, first, second)
    e:morph(part, table.unpack(weights))
    if all then
        e:morph_all(part, table.unpack(weights))
    end
end

-- Parts 1's and 2's morphs from `W1` and `W2`.
local function morph_body(e)
    morph_part(e, 1, e:var(W1))
    morph_part(e, 2, e:var(W2))
end

-- Where the pupil is to look (`Em30_me_yoko_a` and `Em30_me_tate_d`).
local function look(e, down, across)
    eyes.look(e, PUPIL, down, across)
end

-- `Sce_free0`'s bits 5 to 7, as routines 11 and 13 have them: the pupil goes
-- up to one side, up to the other, and back to the middle.
local function look_by_scene(e, free)
    if free & 0x20 ~= 0 then
        look(e, -10, 14)
    end
    if free & 0x40 ~= 0 then
        look(e, -10, -14)
    end
    if free & 0x80 ~= 0 then
        look(e, 0, 0)
    end
end

-- `FUN_0048fba0`: a tick of part 3's texture on the list `frames`.
local function face(e, frames)
    local at = e:var(FACE_AT)
    local next = frames[at + 1]
    if not next then
        return
    end
    if e:var(FACE_WAIT) ~= 0 then
        e:set_var(FACE_WAIT, e:var(FACE_WAIT) - 1)
        return
    end
    local from, to = FACE_FRAMES[e:var(FACE_FRAME)], FACE_FRAMES[next[1]]
    e:set_var(FACE_WAIT, next[2])
    e:set_var(FACE_AT, at + 1)
    e:set_var(FACE_FRAME, next[1])
    e:set_var(FACE_U, e:var(FACE_U) + to[1] - from[1])
    e:set_var(FACE_V, e:var(FACE_V) + to[2] - from[2])
    e:shift_texture(FACE_PART, FACE_TRIANGLES, FACE_QUADS, e:var(FACE_U), e:var(FACE_V))
end

-- A list is to start again: at the frame the texture has, or as if it were
-- at the first one (`first`).
local function restart_face(e, first)
    e:set_var(FACE_WAIT, 0)
    e:set_var(FACE_AT, 0)
    if first then
        e:set_var(FACE_FRAME, 0)
    end
end

-- `Timer2` as the original's `char`.
local function timer2_signed(e)
    local value = e:timer(2)
    return value >= 0x80 and value - 0x100 or value
end

-- `BYTE_0052a350`, by `+0x21e` (0 to 63): parts 1's and 2's swell.
local SWELL <const> = {
    [0] = 12, 23, 35, 43, 51, 60, 66, 71, 75, 79, 82, 86, 89, 92, 94, 96,
    97, 98, 99, 100, 99, 98, 97, 96, 94, 92, 89, 87, 85, 83, 80, 78,
    75, 72, 68, 65, 62, 58, 54, 49, 44, 39, 34, 29, 24, 19, 13, 7,
    0, -6, -15, -11, -26, -30, -32, -34, -35, -35, -34, -31, -25, -20, -10, 0,
}

local function count_down(e, index)
    local value = e:var(index)
    if value ~= 0 then
        e:set_var(index, value - 1)
    end
end

-- `Move_no`, `Move_cnt`, `Hokan_flg` and `Mplay_flg`, as the routines write
-- them: a clip from its start.
local function set_clip(e, clip)
    e:clip(clip, 0, 0x1F)
end

-- `Spd_get`, `Joint_move` with 0x80 and `Add_speedXZ`: whether the clip ended.
local function play(e)
    e:spd()
    local ended = e:joint(0x80)
    e:add_speed_xz()
    return ended
end

-- `Timer0`'s count down, as a word: whether it was 0, and what it is now.
local function timer0_down(e)
    local was = e:timer(0)
    e:set_timer(0, was - 1)
    return was == 0, i16(was - 1)
end

-- `Timer2` flips its sign, as a byte.
local function flip_timer2(e)
    e:set_timer(2, -e:timer(2))
end

-- `FUN_0048a540`.
local function init(e)
    e:routines(1, 0, 0, 0)
    e:set_damage_flg(0)
    e:set_sce_flg(0)
    e:set_damage_cnt(0)
    e:set_life(e:hard_mode() and LIFE_HARD or e:easy() and LIFE_EASY or LIFE)
    e:set_neck_flags(0)
    e:set_d_life(0x82)
    for index = CNT_218, EYE_COUNT do
        e:set_var(index, 0)
    end
    eyes.reset(e, PUPIL, true)
    -- `Atd[0]`: `W` and `D` 800, `Ofs_y` -1500, `At_w` and `At_d` 800 and
    -- `At_h` 1500.
    e:set_body_box(-1500, 800, 1500, 800)
    e:set_body_ofs_x(0)
    e:set_be_flg(e:be_flg() | 0xC000004)
    e:clip(0, 0, 0)
    e:joint(0x100)
    -- Every type: part 0x10 isn't drawn (`Be_flg`'s `0x4000`, `0x48a729`),
    -- and parts 0x11 and 0x12 are out of play (`Be_flg` 0, `0x48a73a` and
    -- `0x48a79b`), which only `Type` 2 and 5 change below.
    e:set_unseen_parts(e:unseen_parts() | 1 << 0x10)
    e:set_hidden_parts(e:hidden_parts() | 1 << DROP_PART | 1 << SPRAY_PART)
    local kind = e:kind()
    local low = kind & 0xFFF
    if low == 1 then
        e:set_routine(1, 1)
        return
    end
    if low == 3 then
        e:set_routine(1, 12)
        e:set_kind(kind & 0xF000)
        return
    end
    e:set_routine(1, 10)
    kind = kind | TYPE_SCENE
    e:set_kind(kind)
    -- The parts start smaller, and only routine 10 grows them.
    e:set_parts0_y(0xEB8)
    for part = 0, 15 do
        e:set_part_size(part, 0xC28, 0xEB8, 0xC28)
    end
    e:size_parts(0x400, SMALL_PARTS, true)
    -- The arm (part 6) and the spare part 0x10, which isn't drawn, have each
    -- other's meshes until routine 10's arm grows.
    e:draw_mesh(ARM, SPARE_ARM)
    -- Parts 1, 2, 4 (with `FUN_004e0070`, every part by 4's) and 5 on their
    -- first weights, 0x1000, and 4's second 0.
    for _, index in ipairs({ W1, W2, W4, W5 }) do
        e:set_var(index, 0x1000)
    end
    morph_body(e)
    morph_part(e, EYE_PART, 0x1000, 0, true)
    morph_part(e, 5, 0x1000)
    -- Part 0x12's `Be_flg` is 0 here, and only `Type` 2 (0x4401: in play,
    -- drawn at its size once it is shown) and 5 (1) put it in play: `Joint_trans2` composes no other
    -- type's. `Type` 2 puts part 0x11 in play too (`Be_flg` 1, then its
    -- `0x400`).
    local spray_in_play = low == 2 or low == 5
    if spray_in_play then
        e:set_hidden_parts(e:hidden_parts() & ~(1 << SPRAY_PART))
    end
    if low == 2 then
        e:set_hidden_parts(e:hidden_parts() & ~(1 << DROP_PART))
        e:set_unseen_parts(e:unseen_parts() | 1 << SPRAY_PART)
    end
    -- With `enemy_work[0]` in play, part 0x12 hangs on its part 8 (`+0xcac`
    -- and `+0xc8c`), at (0xeb, -0xb7, 0), or (0xf6, -0xfb, 0) on Ben (0x44):
    -- room 219's spray starts from Ben's chest. In 303 the G1 is slot 0
    -- and hangs it on its own part 8.
    if e:slot_in_play(0) then
        if e:slot_id(0) == 0x44 then
            e:hang_part(SPRAY_PART, 0, 8, 0xF6, -0xFB, 0, spray_in_play)
        else
            e:hang_part(SPRAY_PART, 0, 8, 0xEB, -0xB7, 0, spray_in_play)
        end
    end
    if START[low] then
        e:set_routine(1, START[low])
    end
    -- Room 219's landing (`Type` 2): routine 11 (`START`) starts on clip 20,
    -- played once from its start (the word write of `Move_no` clears
    -- `Move_cnt`, `Hokan_flg` and `Mplay_flg`), with `Timer3` 0. The part
    -- the landing drops hangs on the arm, turned back by 200 and with no
    -- depth yet (`Size_z` 0, which `Be_flg`'s `0x400` has the draw read).
    if low == 2 then
        e:set_var(DROP_TURN, -200)
        hang_drop(e)
        e:set_part_size(DROP_PART, 0x1000, 0x1000, 0)
        e:size_parts(0x400, 1 << DROP_PART, true)
        e:set_timer(3, 0)
        e:clip(0x14, 0, 0)
        e:joint(0x100)
        -- Part 0x12's `Size_x` (`+0xca4`).
        e:set_var(SPRAY_SIZE, 0x1000)
        e:size_parts(0x400, 1 << SPRAY_PART, true)
    end
    if low == 4 then
        e:set_kind(kind & 0xF000)
    end
    -- `Type` 5 hangs part 0x12 back on its own part 0 at (0, 0, 0), in play,
    -- on its first weights (0x1000 and 0), and its first sixteen parts
    -- aren't drawn (`0x4000`, `0x48aaf8`). Its shadow goes out (`pKage_work`'s
    -- `Be_flg` 0). Its `Be_flg |= 0xa` isn't ported: room 410's, the one
    -- `Type` 5 in the runs, stays out of sight.
    if low == 5 then
        e:set_unseen_parts(e:unseen_parts() | 0xFFFF)
        e:set_shadow_off()
        e:hang_part(SPRAY_PART, e:slot(), 0, 0, 0, 0, true)
        e:set_var(PULSE_W3, 0x1000)
        e:set_var(PULSE_W4, 0)
        morph_part(e, SPRAY_PART, 0x1000, 0)
    end
end

-- The scene's blood at part 2 as its body bursts, at clip 15's frame 15: the
-- row, the size and the height of each. `blood_censor` is taken as off.
local SCENE_BLOOD <const> = {
    { 0, 0x1000, 0 },
    { 1, 0x1000, -200 },
    { 0, 0xC18, -400 },
    { 0, 0x830, -600 },
    { 1, 0x830, 200 },
}

-- Routine 10 (`0x48c470`): the first encounter's scene. It waits with clip
-- 14 until the room's event raises `Sce_free0`'s bit 0, plays clip 18, holds
-- clip 15's first frame for 90 ticks, plays it, holds clip 19's first frame
-- for 90 ticks and plays it, and goes on to routine 1.
local function scene(e)
    local sub = e:routine(2)
    -- Until it changes, parts 1 and 2 swell by `BYTE_0052a350`.
    if sub < 4 then
        local weight = 0x1000 - SWELL[e:var(WAVE)] * 5
        e:set_var(W1, weight)
        e:set_var(W2, weight)
        morph_body(e)
    end
    if sub == 0 then
        set_clip(e, 0xE)
        e:set_timer(0, 0x78)
        e:set_neck_flags(e:neck_flags() | 2)
        if e:sce_free(0) & 1 ~= 0 then
            e:set_routine(2, 1)
        end
    elseif sub == 1 then
        play(e)
        if timer0_down(e) then
            e:set_routine(2, 2)
            set_clip(e, 0x12)
            e:set_timer(3, 0)
            e:set_timer(0, 0x50)
            e:set_timer(1, 5)
            e:set_timer(2, 1)
        end
    elseif sub == 2 then
        e:spd()
        if e:joint(0x80) then
            e:set_routine(2, 3)
            set_clip(e, 0xF)
            e:set_timer(0, 0x5A)
            e:set_timer(1, 5)
            e:set_timer(2, 1)
        end
        e:add_speed_xz()
        if e:move_cnt() == 0x76 then
            e:draw_mesh(ARM, ARM)
        end
    elseif sub == 3 then
        local was_zero, now = timer0_down(e)
        if was_zero then
            e:set_routine(2, 4)
            restart_face(e, true)
        end
        if now < 0x28 then
            -- Its arm shakes, wider each tick.
            e:set_var(W2, i16(e:var(W2) + timer2_signed(e) * e:timer(1)))
            e:set_timer(1, e:timer(1) + 5)
            flip_timer2(e)
            morph_part(e, 2, e:var(W2))
        end
    elseif sub == 4 then
        e:set_parts0_y(0x1000)
        for part = 0, 15 do
            local x, y, z = e:part_size(part)
            x, y, z = i16(x + 0x1E), i16(y + 10), i16(z + 0x1E)
            e:set_part_size(part, x, y, z)
            if z > 0x1000 then
                e:size_parts(0x400, 1 << part, false)
            end
        end
        if e:move_cnt() == 0xF then
            local dir = i16(e:angle())
            for _, blood in ipairs(SCENE_BLOOD) do
                e:effect(0, blood[1], blood[2], dir, 2, 100, blood[3], -200)
            end
        end
        -- Its body's weights go down to rest, the eye's second to 0x1000.
        if e:move_cnt() > 0x14 then
            for _, index in ipairs({ W1, W2, W4 }) do
                e:set_var(index, i16(e:var(index) - 200))
                if index ~= W4 and e:var(index) < 0 then
                    e:set_var(index, 0)
                end
            end
            e:set_var(EYE, i16(e:var(EYE) + 200))
            if e:var(W4) < 0 then
                e:set_var(W4, 0)
                e:set_var(EYE, 0x1000)
            end
            morph_body(e)
            morph_part(e, EYE_PART, e:var(W4), e:var(EYE))
        end
        e:set_var(W2, i16(e:var(W2) + e:timer(1) * timer2_signed(e)))
        flip_timer2(e)
        morph_part(e, 2, e:var(W2))
        e:set_var(W5, i16(e:var(W5) - 100))
        if e:var(W5) < 0 then
            e:set_var(W5, 0)
        end
        morph_part(e, 5, e:var(W5), nil, true)
        e:spd()
        if e:joint(0x80) then
            e:set_routine(2, 5)
            set_clip(e, 0x13)
            e:set_timer(0, 0x5A)
            e:set_timer(3, 10)
            e:set_var(WAVE, 0)
            e:set_neck_flags(e:neck_flags() & 0xFD)
        end
        e:add_speed_xz()
        face(e, FACE_CHANGES)
    elseif sub == 5 then
        if timer0_down(e) then
            e:set_routine(2, 6)
            e:set_var(FLAGS, e:var(FLAGS) | 0x40)
            look(e, 0, 0)
            restart_face(e, true)
        end
        -- Parts 1 and 2 swell about rest now.
        local weight = -SWELL[e:var(WAVE)] * 5
        e:set_var(W1, weight)
        e:set_var(W2, weight)
        morph_body(e)
        if i16(e:timer(1)) > 0 then
            e:set_var(W2, i16(e:var(W2) + timer2_signed(e) * e:timer(1)))
            e:set_timer(1, e:timer(1) - 10)
            flip_timer2(e)
            morph_part(e, 2, e:var(W2))
        end
        if i16(e:timer(0)) < 0x46 then
            local eye_weight = i16(e:var(EYE) - e:timer(3) * 10)
            e:set_timer(3, e:timer(3) + 1)
            if eye_weight < 0 then
                eye_weight = 0
            end
            e:set_var(EYE, eye_weight)
            morph_part(e, EYE_PART, e:var(W4), eye_weight)
        end
        if e:timer(0) == 0x28 then
            look(e, -10, 14)
        elseif e:timer(0) == 10 then
            look(e, -10, -14)
        end
    elseif sub == 6 then
        e:spd()
        e:set_hokan(0x1C)
        e:joint(0x80)
        if e:move_cnt() == 0x32 then
            e:set_routine(2, 7)
            set_clip(e, 0x13)
            restart_face(e, false)
        end
        e:add_speed_xz()
        e:morph_all(5, table.unpack(part_weights(e, 5, e:var(W5))))
        face(e, FACE_AFTER)
    elseif sub == 7 then
        if play(e) then
            e:set_kind(e:kind() & ~TYPE_SCENE)
            e:set_var(FLAGS, e:var(FLAGS) & ~0x40)
            e:routines(1, 1, 0, 0)
        end
        e:morph_all(5, table.unpack(part_weights(e, 5, e:var(W5))))
        face(e, FACE_AFTER)
    end
end

-- `Goto00_ck` toward the player: 0 once facing them within `rate`.
local function player_ck(e, rate)
    local x, _, z = e:player_pos()
    return e:goto_ck(x, z, rate)
end

-- Routine 1 before the clip (`0x48ae20`): the fight's choice of what to do
-- next, by the player's distance (`L_pl`) and whether it faces them. Close
-- and facing, it swipes (5) or, unless it has just attacked, may step in (3);
-- from 0x708 to 3000 it lunges (2), or with `FLAGS`' 1 or 0x20 slashes (7);
-- and while the player is hurt it goes for them (4).
local function fight_ck(e)
    local far = e:distance()
    player_ck(e, 0x5F4)
    local near = player_ck(e, 0x270)
    local ahead = player_ck(e, 0x338)
    if ahead == 0 and far < 0x5DC then
        e:routines(1, 5, 0, 0)
        if e:var(CNT_21A) < 10 and e:rnd() & 1 ~= 0 then
            e:routines(1, 3, 0, 0)
        end
    end
    if e:var(CNT_21A) == 0 and e:pl_damage_cnt() == 0 then
        if ahead == 0 and far < 3000 and far > 0x708 then
            e:routines(1, 2, 0, 0)
            if e:var(FLAGS) & 1 ~= 0 and e:rnd() & 3 ~= 0 then
                e:routines(1, 7, 0, 0)
            end
            if e:var(FLAGS) & 0x20 ~= 0 then
                e:routines(1, 7, 0, 0)
            end
        end
        if near == 0 and far < 0x9C4 and far > 0x708 and e:rnd() & 3 == 0 then
            e:routines(1, 7, 0, 0)
        end
        if ahead == 0 and far < 0x708 then
            e:routines(1, 3, 0, 0)
        end
    end
    if e:pl_damage_cnt() ~= 0 and far < 3000 then
        e:routines(1, 4, 0, 0)
    end
end

-- Routine 1 after the clip (`0x48af70`): the walk to `Dest`, which
-- `Root_ck` sets, turning faster while it doesn't face it. Its stride is
-- halved while the clip blends in, and longer while it's out of the cut's
-- view. A step's end sometimes groans (`Snd_se_enem` 7).
local function walk(e)
    local sub = e:routine(2)
    if sub == 0 then
        e:clip(e:var(FLAGS) & 1 ~= 0 and 0xC or 1, 0, 0x1F)
        e:set_routine(2, 1)
    elseif sub ~= 1 then
        return
    end
    local x, z = e:dest()
    e:goto_point(x, z, 0x10)
    if e:goto_ck(x, z, 0x338) ~= 0 then
        e:goto_point(x, z, 0x20)
    end
    e:spd()
    if e:hokan() > 0xF then
        -- `SAR`: toward minus infinity.
        e:set_speed_x(e:speed_x() // 2)
    end
    if not e:in_cut_view() then
        e:set_speed_x(e:speed_x() + 0x28)
    end
    if e:joint(0x80) and e:rnd() & 3 == 0 then
        e:sound(7)
    end
    e:add_speed_xz()
end

-- The lunge's and the slash's clips (`0x48b080`'s tables), by `FLAGS`' 1:
-- `Move_no`, `Move_cnt`, `Hokan_flg`, and `Joint_move`'s rate.
local LUNGE <const> = { [0] = { 4, 0, 0xF, 0x100 }, { 4, 0x21, 3, 0x400 } }
local SLASH <const> = { [0] = { 0xB, 0, 0xF, 0x100 }, { 0xB, 0x11, 3, 0x400 } }
-- The frame before which each may break off: the lunge's and the slash's.
local BREAK_BEFORE <const> = { [0] = 0x1E, 0x14 }
-- The frame each swings again from (clip 8).
local AGAIN_AT <const> = { [0] = 0x2E, 0x1E }
-- The two points along part 6, the arm, that hit the player within 900, and
-- the one that strikes a wall (`Sca_ck_hit`, 400, mask `0x8000`, 0x96 lower).
local HIT_NEAR <const> = { 0x1F4, 0x183, 0 }
local HIT_FAR <const> = { 0x44C, 0x183, 0 }
local WALL <const> = { 0x320, 0x183, 0 }

-- A point along part 6 as `FUN_00490060` composes it, on this tick's pose,
-- facing and place.
local function arm_point(e, point)
    return e:part_point(ARM, point[1], point[2], point[3])
end

-- Four sparks where the arm strikes a wall (kind 1, row 6), from `WALL` on
-- this tick's pose of the arm, which it writes over the part's `Workm`. The
-- lunge and the slash have moved that pose to the point they tested (`at`) by
-- then, so theirs are twice as far on. A `Rnd` before each of the last three
-- moves the point on, along one axis.
local function wall_sparks(e, at)
    local dir = i16(e:angle())
    local x, y, z = table.unpack(WALL)
    e:effect_posed(1, 6, 0x1FA0, dir, ARM, ARM, x, y, z, at)
    x = x + 0x40 - (e:rnd() & 0x7F)
    e:effect_posed(1, 6, 0x1FA0, dir, ARM, ARM, x, y, z, at)
    y = y + 0x80 - e:rnd()
    e:effect_posed(1, 6, 0x1FA0, dir, ARM, ARM, x, y, z, at)
    z = z + 0x40 - (e:rnd() & 0x7F)
    e:effect_posed(1, 6, 0x1FA0, dir, ARM, ARM, x, y, z, at)
end

-- `L_pos_ckXZM` on part 6.
local function arm_reaches_within(e, point, within)
    local x, _, z = arm_point(e, point)
    if x == nil then
        return false
    end
    local px, _, pz = e:player_pos()
    return e:hypot(x - px, z - pz) < within
end

local function arm_reaches(e, point)
    return arm_reaches_within(e, point, 900)
end

-- The hit: 30 life (45 in hard mode) and a fall on G1's own clips, backwards
-- from in front (2,4), forwards from behind (2,5), or turned round first by a
-- slash from behind that hasn't swung again (2,5,1 on clip 5).
local function hit_player(e)
    local dir = (e:direction_to_player() - 0x400) & 0xFFFF
    local front = ((e:player_angle() - dir + 0x400) & 0xFFF) < 0x800
    local again = e:timer(3) ~= 0
    if again then
        front = not front
        dir = (dir - 0x800) & 0xFFFF
    end
    e:pl_life_down(e:hard_mode() and 0x2D or 0x1E, true)
    local one = front and 5 or 4
    e:pl_set_routine(2, one, 0, 0)
    local turn = not front
    if e:timer(2) ~= 0 and not again then
        turn = false
        if not front then
            e:pl_set_routine(2, 5, 1, 0)
            e:pl_set_motion(5, 5, 3, 0x96, 0, 0)
        end
    end
    if turn then
        e:set_player_angle(dir + 0x800)
    end
    e:pl_set_damage_cnt(e:pl_damage_cnt() | 0x80)
    e:pl_set_sub1()
    e:set_var(FLAGS, e:var(FLAGS) & 0xFFFE)
    e:set_timer(3, 1)
    e:sound(6)
    e:set_timer(1, 0xF)
end

-- Routines 2 and 7 (`0x48b080`): the lunge and the slash. It may break off
-- early if the player gets away or out of its arc, swings again once, and on
-- the clips' hit frames (`0x30000`) turns to the player and hits them with
-- its arm, or strikes a wall with it (routine 6).
local function swing(e)
    local sub = e:routine(2)
    local row = e:var(FLAGS) & 1
    if sub == 0 then
        local clip = LUNGE[row]
        e:clip(clip[1], clip[2], clip[3])
        if row ~= 0 then
            e:sound(3)
        end
        e:set_routine(2, 1)
        e:set_timer(2, 0)
        if e:routine(1) == 7 then
            e:set_timer(2, 1)
            clip = SLASH[row]
            e:clip(clip[1], clip[2], clip[3])
            e:set_var(FLAGS, e:var(FLAGS) & 0xFFDF)
        end
        e:spd()
        e:set_timer(3, 0)
        e:set_timer(1, 0)
    elseif sub ~= 1 then
        return
    end
    e:spd()
    if e:hokan() ~= 0 then
        local x, y, z = e:speed()
        e:set_speed(x // 2, y, z // 2)
    end
    if e:joint(LUNGE[row][4]) then
        e:routines(1, 1, 0, 0)
        e:set_var(CNT_21A, (e:timer(1) + 0x1E) & 0xFF)
    end
    e:add_speed_xz()
    local slash = e:timer(2)
    local count = e:move_cnt()
    if count > 5 and count < BREAK_BEFORE[slash] and e:timer(3) == 0 then
        e:goto_player(0x20)
        if e:distance() > 0xED8 or player_ck(e, 0x52C) ~= 0 then
            e:routines(1, 1, 0, 0)
            e:set_var(CNT_21A, 10)
            if e:rnd() & 3 == 0 then
                e:routines(1, 8, 0, 0)
            end
        end
    end
    if count == AGAIN_AT[slash] and (slash == 0 or e:timer(3) == 0) then
        if e:timer(3) == 0 or e:rnd() & 3 == 0 then
            e:clip(8, 0, LUNGE[e:var(FLAGS) & 1][3])
            e:set_timer(3, 1)
        end
    end
    if e:now_seq() & 0x30000 == 0 then
        return
    end
    e:goto_player(0x20)
    if e:timer(3) ~= 0 and player_ck(e, 0x400) ~= 0 then
        e:set_angle((e:angle() + 0x80) & 0xFFFF)
    end
    if (arm_reaches(e, HIT_NEAR) or arm_reaches(e, HIT_FAR)) and e:pl_damage_cnt() == 0 then
        hit_player(e)
    end
    local x, y, z = arm_point(e, WALL)
    if x ~= nil and e:sca_struck(x, y + 0x96, z, 400, 0x8000) then
        e:routines(1, 6, 0, 0)
        e:set_var(CNT_21A, 0x1E)
        wall_sparks(e, { x, y + 0x96, z })
    end
end

-- Routine 6 (`0x48c060`): the arm struck a wall, and it pulls it free
-- (clip 7), turning to the player; then it walks again, or one time in two
-- goes to routine 8, and one time in two, facing an unhurt player, to 4's
-- charge (`Routine_2` 2). `FLAGS`' 0x20 makes its next lunge a slash.
local function pull_free(e)
    local sub = e:routine(2)
    if sub == 0 then
        e:set_var(FLAGS, e:var(FLAGS) | 0x20)
        e:clip(7, 0, 2)
        e:set_routine(2, 1)
    elseif sub ~= 1 then
        return
    end
    e:goto_player(0x10)
    e:spd()
    if e:joint(0x400) then
        e:routines(1, 1, 0, 0)
        e:set_var(CNT_21A, 0x28)
        if e:rnd() & 1 == 0 then
            e:routines(1, 8, 0, 0)
        end
        if e:rnd() & 1 == 0 and e:pl_damage_cnt() == 0 and player_ck(e, 0x100) == 0 then
            e:routines(1, 4, 2, 0)
        end
    end
    e:add_speed_xz()
end

-- Routine 3 (`0x48b6d0`): the step in, a short swing (clip 2) turning to the
-- player. On its hit frames two points along part 6, as the last draw left
-- it, hit an unhurt player within 800: 15 life (20 in hard mode or
-- uncensored) and the fall forwards, turned round first (2,5,1 on clip 5).
local STEP_NEAR <const> = { 0x1F4, 0x183, 0 }
local STEP_FAR <const> = { 0x3E8, 0x183, 0 }

local function drawn_arm_reaches(e, point, within)
    local x, _, z = e:drawn_part_point(ARM, point[1], point[2], point[3])
    if x == nil then
        return false
    end
    local px, _, pz = e:player_pos()
    return e:hypot(x - px, z - pz) < within
end

local function step_in(e)
    local sub = e:routine(2)
    if sub == 0 then
        e:clip(2, e:var(FLAGS) & 1 ~= 0 and 10 or 0, 0xF)
        e:spd()
        e:set_routine(2, 1)
    elseif sub ~= 1 then
        return
    end
    e:goto_player(8)
    e:spd()
    if e:joint(0x100) then
        e:routines(1, 1, 0, 0)
        e:set_var(CNT_21A, 0xF)
    end
    e:add_speed_xz()
    if e:now_seq() & 0x30000 == 0 then
        return
    end
    e:goto_player(0x10)
    if not (drawn_arm_reaches(e, STEP_NEAR, 800) or drawn_arm_reaches(e, STEP_FAR, 800)) then
        return
    end
    if e:pl_damage_cnt() ~= 0 then
        return
    end
    e:pl_life_down((e:hard_mode() or e:censorship_off()) and 0x14 or 0xF, true)
    e:pl_set_motion(5, 5, 3, 0x96, 0, 0, 0x12)
    e:pl_set_damage_cnt(e:pl_damage_cnt() | 0x80)
    e:pl_set_routine(2, 5, 1, 0)
    e:pl_set_sub1()
    e:set_var(FLAGS, e:var(FLAGS) & 0xFFFE)
    e:sound(6)
end

-- Routine 4 (the original's `0x48b8c0`): the charge. It closes in, walking
-- backwards on its clip (1, or 12 with `FLAGS`' 1) at half speed past 0x960;
-- from 0x7d1 to 0xce4 away and facing the player, its swing (clip 6) comes
-- when `Timer0` runs out, or when `Timer1` does once it has faced them in
-- that range, else it walks again (or rears up). On the swing's hit frames
-- its arm strikes a wall (radius 200, at the arm's origin, on the frames with
-- `0x10000`), which sends it to routine 6, or two points along the arm kill
-- a player within 600 (`Pl_life_down` 500, the player to 6,0,0,0 on G1's
-- clips). After a kill it waits, swings again over the body, and walks off.
local CHARGE_NEAR <const> = { 0x12C, 0x183, 0 }
local CHARGE_FAR <const> = { 0x44C, 0x183, 0 }

local function charge_swing(e)
    e:spd()
    if e:joint(0x100) then
        e:set_routine(2, 4)
        if e:timer(3) == 0 then
            e:routines(1, 1, 0, 0)
            e:set_var(CNT_21A, 10)
            if e:rnd() & 1 == 0 then
                e:routines(1, 8, 0, 0)
            end
        end
    end
    e:add_speed_xz()
    local seq = e:now_seq()
    if seq & 0x30000 == 0 then
        return
    end
    if seq & 0x10000 ~= 0 then
        local x, y, z = e:part_point(ARM, 0, 0, 0)
        if x ~= nil and e:sca_struck(x, y, z, 200, 0x8000) then
            e:routines(1, 6, 0, 0)
            e:set_var(CNT_21A, 0x1E)
            wall_sparks(e)
            return
        end
    end
    if not (arm_reaches_within(e, CHARGE_NEAR, 600) or arm_reaches_within(e, CHARGE_FAR, 600)) then
        return
    end
    if e:player_life() < 0 then
        return
    end
    -- `fg_system`'s `0x100` goes with the player's `MODE_HELD_DIE`.
    e:pl_life_down(500, false)
    e:pl_set_damage_cnt(e:pl_damage_cnt() | 0x80)
    e:pl_set_routine(6, 0, 0, 0)
    e:pl_hold()
    e:pl_set_sub1()
    e:set_var(FLAGS, e:var(FLAGS) & 0xFFFE)
    e:set_timer(3, 1)
    e:sound(1)
end

local function charge(e)
    local sub = e:routine(2)
    if sub == 0 then
        e:clip(e:var(FLAGS) & 1 ~= 0 and 0xC or 1, 0, 0x1F)
        e:set_routine(2, 1)
        e:set_timer(0, 0x3C)
        e:set_timer(1, 0x5A)
        e:set_timer(3, 0)
        sub = 1
    end
    if sub == 1 then
        e:goto_player(0x20)
        e:spd_reversed()
        if e:hokan() > 0x14 then
            e:set_speed_x(e:speed_x() // 2)
        end
        e:joint(0x80, true)
        local far = e:distance()
        if far > 0x960 then
            e:set_speed_x(e:speed_x() // 2)
        end
        if e:timer(0) ~= 0 then
            e:set_timer(0, e:timer(0) - 1)
        end
        local skip = false
        if e:timer(0) == 0 then
            if far < 0x7D1 then
                skip = true
            elseif far < 0xCE4 and player_ck(e, 0x100) == 0 then
                e:set_routine(2, 2)
            end
        end
        if not skip and far > 2000 and far < 0xCE4 and player_ck(e, 0x100) == 0 then
            e:set_timer(3, 1)
        end
        local was = e:timer(1)
        e:set_timer(1, was - 1)
        if was == 0 then
            if e:timer(3) == 0 then
                e:routines(1, 1, 0, 0)
                if e:rnd() & 1 == 0 then
                    e:routines(1, 8, 0, 0)
                end
            else
                e:set_routine(2, 2)
            end
            e:set_var(CNT_21A, 10)
        end
        e:add_speed_xz()
    elseif sub == 2 or sub == 3 then
        if sub == 2 then
            e:clip(6, e:var(FLAGS) & 1 ~= 0 and 10 or 0, 0xF)
            e:spd()
            e:set_routine(2, 3)
            e:set_timer(3, 0)
        end
        charge_swing(e)
    elseif sub == 4 or sub == 5 then
        if sub == 4 then
            e:clip(1, 0, 0x1F)
            e:set_routine(2, 5)
            e:set_timer(0, 0x3C)
        end
        e:goto_player(0x20)
        e:spd_reversed()
        if e:hokan() > 0x14 then
            e:set_speed_x(e:speed_x() // 2)
        end
        e:joint(0x80, true)
        local was = e:timer(0)
        e:set_timer(0, was - 1)
        if was == 0 then
            e:set_routine(2, 6)
        end
        e:add_speed_xz()
    elseif sub == 6 or sub == 7 then
        if sub == 6 then
            e:clip(6, 0, 0xF)
            e:set_routine(2, 7)
            e:set_timer(3, 0)
        end
        e:spd()
        if e:joint(0x100) then
            e:set_routine(2, 8)
        end
        if e:now_seq() & 0x20000 ~= 0 and e:timer(3) == 0 then
            e:sound(1)
            e:set_timer(3, 1)
            local dir = i16(e:angle())
            e:player_part_effect(0, 2, 0x1000, dir, 0, 0, 0, 0)
            e:player_part_effect(0, 2, 0x1000, dir, 8, 0, 0, 0)
        end
        e:add_speed_xz()
    elseif sub == 8 or sub == 9 then
        if sub == 8 then
            e:set_routine(2, 9)
            e:clip(0x13, 0, 0x1F)
        end
        e:spd()
        e:set_hokan(0x1C)
        if e:joint(0x80) then
            e:set_routine(2, e:routine(2) + 1)
        end
        e:add_speed_xz()
    elseif sub == 10 or sub == 11 then
        if sub == 10 then
            e:clip(1, 0, 0x1F)
            e:set_routine(2, 0xB)
        end
        local x, z = e:dest()
        e:goto_point(x, z, -0x20)
        e:spd()
        e:joint(0x80)
        e:add_speed_xz()
    end
end

-- Routine 8 (`0x48c130`): it rears up (clip 17), turned toward the player,
-- and raises `FLAGS`' 1, which plays its walk and its swings from their
-- faster clips and frames; then it walks again.
local function rear(e)
    local sub = e:routine(2)
    if sub == 0 then
        e:clip(0x11, 0, 7)
        e:set_routine(2, 1)
        e:goto_player(0x40)
        e:set_var(FLAGS, e:var(FLAGS) | 1)
    elseif sub ~= 1 then
        return
    end
    e:spd()
    if e:joint(0x200) then
        e:set_var(FLAGS, e:var(FLAGS) | 1)
        e:routines(1, 1, 0, 0)
        e:set_var(CNT_21A, 10)
    end
    e:add_speed_xz()
end

-- `FUN_0048ab30`, which the hit runs when it doesn't flinch.
local move

-- Routine 5 before the clip (`0x48bf30`): it gives up backing off once the
-- player is more than 2500 away and it faces them.
local function back_off_ck(e)
    local far = e:distance()
    player_ck(e, 0x5F4)
    player_ck(e, 0x338)
    if player_ck(e, 0x400) == 0 and far > 0x9C4 then
        e:routines(1, 1, 0, 0)
    end
end

-- Routine 5 after the clip (`0x48bfa0`): for 60 ticks it backs off on its
-- walk played backwards, turned to the player, at half speed while the clip
-- blends in; then it walks again.
local function back_off(e)
    local sub = e:routine(2)
    if sub == 0 then
        e:clip(e:var(FLAGS) & 1 ~= 0 and 0xC or 1, 0, 0x1F)
        e:set_routine(2, 1)
        e:set_timer(0, 0x3C)
    elseif sub ~= 1 then
        return
    end
    e:goto_player(0x20)
    e:spd_reversed()
    if e:hokan() > 0x14 then
        e:set_speed_x(e:speed_x() // 2)
    end
    e:joint(0x80, true)
    e:add_speed_xz()
    if timer0_down(e) then
        e:routines(1, 1, 0, 0)
    end
end

-- Routine 9's points, where `Root_ck` sends it, and the areas (`Hani_ck`: `x`,
-- `z`, width, depth) where it turns to each one's heading and falls once it
-- meets a wall: room 303's (`scd_var_room` 3, `0x52a270` and `0x52a294`), and
-- the others' (`0x52a268` and `0x52a284`), which are 309's.
local ESCAPE_POINTS_303 <const> = {
    [0] = { -25000, -25400 },
    { -12200, -25300 },
    { -17800, -19700 },
    { -23600, -14500 },
    { -12300, -14500 },
}
local ESCAPE_AREAS_303 <const> = {
    [0] = { -25500, -26500, 4100, 2700, 0xC00 },
    { -14100, -26600, 3000, 2500, 0xC00 },
    { -19200, -21400, 2700, 3800, 0 },
    { -25300, -15600, 3900, 2400, 0x400 },
    { -14500, -15600, 3400, 2700, 0x400 },
}
local ESCAPE_POINTS <const> = { [0] = { -8800, -8000 }, { -8800, 1200 } }
-- Their headings (`0x689634`) are memory nothing in the original writes.
local ESCAPE_AREAS <const> = {
    [0] = { -12000, -17000, 6200, 19400, 0 },
    { -18100, -1400, 5200, 6300, 0 },
}

local function in_area(x, z, area)
    -- Unsigned, so a point below the corner is out too.
    return (x - area[1]) & 0xFFFFFFFF <= area[3] and (z - area[2]) & 0xFFFFFFFF <= area[4]
end

-- Routine 9 (`0x48c1c0`): after its death it limps (clip 14) toward the
-- nearest point, and in one of the areas it turns to the area's heading and
-- walks on; when it faces that way and a wall stops it (`Sca_info`'s 1), and
-- outside 303 it is at -0x2133 or above on x, it falls (clip 16) and its life
-- goes to -1. Its life stays 0 until then.
local function escape(e)
    local sub = e:routine(2)
    local room3 = e:room_code() & 0xFF == 3
    if sub == 0 then
        e:clip(0xE, 0, 0x1F)
        e:set_routine(2, 1)
        local points = room3 and ESCAPE_POINTS_303 or ESCAPE_POINTS
        local x, _, z = e:pos()
        local best = 0x7FFFFFFF
        for index = #points, 0, -1 do
            local point = points[index]
            local far = e:hypot(x - point[1], z - point[2])
            if far < best then
                e:set_var(ESCAPE, index)
                best = far
            end
        end
        local point = points[e:var(ESCAPE) & 0xF]
        e:set_var(ROOT_X, point[1])
        e:set_var(ROOT_Z, point[2])
        e:set_var(FLAGS, e:var(FLAGS) | 8)
        sub = 1
    end
    if sub == 1 then
        local areas = room3 and ESCAPE_AREAS_303 or ESCAPE_AREAS
        local x, _, z = e:pos()
        for index = #areas, 0, -1 do
            local area = areas[index]
            if in_area(x, z, area) then
                e:set_routine(2, 2)
                e:set_timer(1, area[5])
            end
        end
        local to_x, to_z = e:dest()
        e:goto_point(to_x, to_z, 0x10)
        play(e)
        e:set_life(0)
    elseif sub == 2 then
        local heading = e:timer(1)
        e:goto_angle(heading, 0x20)
        -- `Goto01_ck`: whether it faces the heading within 0x10.
        local off = ((heading - e:angle()) + 0x10) & 0xFFF
        if off < 0x20 and e:sca_info() & 1 ~= 0 and (room3 or e:pos() >= -0x2133) then
            e:set_routine(2, 3)
            e:set_be_flg(e:be_flg() | 8)
        end
        play(e)
        e:set_life(0)
    elseif sub == 3 or sub == 4 then
        if sub == 3 then
            e:clip(0x10, 0, 0x1F)
            e:set_routine(2, 4)
            e:set_life(-1)
        end
        e:spd()
        if e:joint(0x80) then
            e:set_routine(2, 5)
        end
        e:add_speed_xz()
    end
end

-- The blood of a hit (`FUN_0048dc70`'s and `FUN_0048f050`'s start): two
-- drops beside part 1, turned toward the player, higher for a shot at the
-- head, and `Snd_se_enem` 8. A magnum's starts its spurt.
-- The flamethrower's (0x10) draws the place's `Rnd`s but makes no drops.
local function hit_blood(e, weapon)
    local dir = e:direction_to_player()
    local vy = i16(0x100 - e:rnd() * 2)
    local vz = 0x80 - e:rnd()
    if e:damage_no() % 3 == 0 then
        vy = i16(0x3BC - e:rnd() * 2)
    end
    local x, y, z = e:rot_apply(0, dir, 0, 100, vy, vz)
    local px, py, pz = e:drawn_part_point(1, 0, 0, 0)
    if px == nil then
        px, py, pz = e:pos()
    end
    x, y, z = i16(x + px), i16(y + py), i16(z + pz)
    if weapon ~= 0x10 then
        e:call_effect(0, 1, e:rnd() * 8 + 0x17D0, i16(dir), x, y, z)
        y = i16(y + 0x40 - (e:rnd() & 0x3F))
        e:call_effect(0, 0, e:rnd() * 8 + 0x17D0, i16(dir), x, y, z)
        if weapon ~= 1 then
            e:sound(8)
        end
    end
    if weapon == 5 or weapon == 6 then
        e:set_var(SPURT, 1)
    end
end

-- What the launchers' rounds and the flamethrower set off on it: effects on
-- the parts' `Workm`s, each its part, kind, row and size, to which a `Rnd`
-- adds up to 0x3fc.
local WEAPON_EFFECTS <const> = {
    -- `FUN_0048e2f0`: a grenade.
    [9] = {
        { 2, 5, 4, 0x1000 }, { 0, 5, 4, 0x13E8 }, { 15, 5, 4, 0x830 },
        { 2, 4, 0xF, 0x1000 }, { 0, 4, 0xF, 0x830 }, { 15, 4, 0xF, 0x448 },
    },
    -- `FUN_0048e060`: a flame round, and the flamethrower (0x10).
    [0xA] = { { 2, 5, 4, 0x17D0 }, { 0, 5, 4, 0x1FA0 }, { 5, 5, 4, 0x1000 }, { 15, 5, 4, 0x1000 } },
    -- `FUN_0048e140`: an acid round.
    [0xB] = {
        { 2, 4, 0xF, 0x17D0 }, { 0, 4, 0xF, 0x1FA0 }, { 5, 4, 0xF, 0x1000 },
        { 15, 4, 0xF, 0x1000 }, { 10, 4, 0xF, 0x17D0 }, { 3, 4, 0xF, 0x1000 },
        { 3, 4, 0xF, 0x1000 }, { 7, 4, 0xF, 0x1000 },
    },
    -- `FUN_0048e430`: a rocket.
    [0x11] = {
        { 2, 5, 4, 0x3AF8 }, { 0, 5, 4, 0x2770 }, { 1, 5, 4, 0x1FA0 }, { 3, 5, 4, 0x1FA0 },
        { 5, 5, 4, 0x1FA0 }, { 8, 5, 4, 0x1FA0 }, { 2, 4, 0xF, 0x17D0 }, { 0, 4, 0xF, 0x17D0 },
    },
}

local function weapon_effects(e, weapon)
    local dir = i16(e:angle())
    for _, effect in ipairs(WEAPON_EFFECTS[weapon] or {}) do
        e:effect(effect[2], effect[3], e:rnd() * 4 + effect[4], dir, effect[1], 0, 0, 0)
    end
end

-- A launcher's round sets its off in the first band only (`Damage_no` below
-- 3), as it hits and as it kills.
local function round_effects(e, weapon)
    if e:damage_no() < 3 then
        weapon_effects(e, weapon)
    end
end

local function flame_blood(e)
    weapon_effects(e, 0xA)
end

-- `FUN_0048e5e0`, the spark shot's (0xE) sparks, turned as G1 faces: seven
-- of kind 6 on parts 2, 2, 0, 1, 13, 7 and 4 (`+0x1a0`, `+0x48`, `+0xf4`,
-- `+0x904`, `+0x4fc` and `+0x2f8` into the parts), each at `0x80 - Rnd` on x,
-- y and z (the first's y `-Rnd - 0x1d8`) and sized `Rnd * 8` over its base;
-- then three of kind 4, row 0xF on parts 1, 10 and 4 with no offset, sized
-- `Rnd * 4 + 0x1000`.
local SPARK_PARTS <const> = {
    { 2, 0x17D0 }, { 2, 0x17D0 }, { 0, 0x1BB8 }, { 1, 0x1BB8 },
    { 13, 0x13E8 }, { 7, 0x13E8 }, { 4, 0x13E8 },
}

local function sparks(e)
    local dir = i16(e:angle())
    for index, part in ipairs(SPARK_PARTS) do
        local x = 0x80 - e:rnd()
        local y = index == 1 and -e:rnd() - 0x1D8 or 0x80 - e:rnd()
        local z = 0x80 - e:rnd()
        e:effect(6, 0, e:rnd() * 8 + part[2], dir, part[1], x, y, z)
    end
    for _, part in ipairs({ 1, 10, 4 }) do
        e:effect(4, 0xF, e:rnd() * 4 + 0x1000, dir, part, 0, 0, 0)
    end
end

-- `FUN_0048e9f0`: a magnum's spurt of blood out of the far side, eight drops
-- a tick in a line away from the player, for three ticks.
local function spurt(e)
    local state = e:var(SPURT)
    if state == 1 then
        e:set_var(SPURT, 2)
        e:set_var(SPURT_N, 0)
        e:set_var(SPURT_DIR, e:direction_to_player())
    elseif state ~= 2 then
        return
    end
    local dir = e:var(SPURT_DIR)
    local count = e:var(SPURT_N)
    local ox, oy, oz = e:rot_apply(0, dir, 0, i16(count * -100), 200, 0)
    local sx, sz
    if e:damage_no() % 3 == 0 then
        sx, _, sz = e:rot_apply(0, dir, 0, -100, 500, 0)
    else
        sx, _, sz = e:rot_apply(0, dir, 0, -100, -500, 0)
    end
    local bx, _, bz = e:pos()
    local _, part_y = e:drawn_part_point(2, 0, 0, 0)
    local y = i16((part_y or 0) + oy)
    local function drop(x, z, step)
        local size = (0x65C - step * count) - e:rnd()
        e:call_effect(0, 1, size & 0xFFFF, i16(dir), i16(x), y, i16(z))
        count = count + 1
    end
    local function wide_drop(x_at, z_at, step)
        local x = bx - e:rnd() + x_at + 0x80 + ox
        local z = bz - e:rnd() + z_at + 0x80 + oz
        local size = (0x65C - step * count) - e:rnd()
        local row = e:rnd() & 1 == 0 and 1 or 0
        e:call_effect(0, row, size & 0xFFFF, i16(dir), i16(x), y, i16(z))
        if count == 1 then
            e:call_effect(0, 2, 0x17D0, i16(dir + 0x800), i16(x), y, i16(z))
            e:call_effect(0, 2, 0xC18, i16(dir + 0x800), i16(x), y, i16(z))
        end
        count = count + 1
    end
    drop(bx + ox, bz + oz, 0x24)
    wide_drop(sx, sz, 0x24)
    drop(sx * 2 + bx + ox, sz * 2 + bz + oz, 0x24)
    wide_drop(sx * 3, sz * 3, 0x24)
    drop(sx * 4 + bx + ox, sz * 4 + bz + oz, 0x24)
    wide_drop(sx * 5, sz * 5, 0x24)
    drop(sx * 6 + bx + ox, sz * 6 + bz + oz, 0x24)
    local last = count
    wide_drop(sx * 7, sz * 7, 0x1E)
    e:set_var(SPURT_N, count)
    if last > 0x10 then
        e:set_var(SPURT, 0)
    end
end

-- `Sa_parts_allmv` on part 4, the eye: its child, part 5, which carries the
-- arm, moves toward its place under the swollen eye by the eye's weight (the
-- second of its three targets), which shortens the arm's reach.

local function eye_morph(e, weight)
    e:morph(EYE_PART, 0, weight, 0)
end

-- `Em30_core_me_sa`: the eye swells after a hit (`HURT` 1) until its scale
-- passes 0x1000, then shrinks back and stops; once G1 is dead (`HURT` 2) it
-- swells to 0xc00 and throbs, 500 a tick for four ticks each way. Each tick
-- but those of a hit's swell and shrink draws two `Rnd`s, for where the
-- pupil is to look (`Em30_me_tate_d`, `Em30_me_yoko_a`).
local function eye(e)
    local state = e:var(HURT)
    if state == 0 then
        return
    end
    local sub = e:var(HURT_221)
    local scale = e:var(EYE)
    local step = e:var(EYE_STEP)
    local count = e:var(EYE_COUNT)
    local jitter = true
    if state == 1 then
        jitter = false
        if sub == 0 then
            scale = i16(scale + 0x400)
            if scale > 0x1000 then
                scale = 0x1000
                sub = 1
                step = 0
                jitter = true
            end
        elseif sub == 1 then
            scale = i16(scale - step)
            step = i16(step + 100)
            if scale < 0 then
                scale = 0
                e:set_var(HURT, 0)
                sub = 0
                look(e, 0, 0)
            end
        end
    elseif sub == 0 then
        scale = i16(scale + 0x400)
        if scale >= 0xC01 then
            scale = 0xC00
            step = 0
            sub = 1
            count = 3
        end
    elseif sub == 1 or sub == 2 then
        local way = sub == 1 and -1 or 1
        scale = i16(scale + way * 500)
        step = i16(step - way * 100)
        local was = count
        count = (count - 1) & 0xFF
        if was == 0 then
            sub = 3 - sub
            count = 3
        end
    end
    if jitter then
        local across = 14 - e:rnd() % 28
        look(e, 14 - e:rnd() % 28, across)
    end
    eye_morph(e, scale)
    e:set_var(HURT_221, sub)
    e:set_var(EYE, scale)
    e:set_var(EYE_STEP, step)
    e:set_var(EYE_COUNT, count)
end

-- `FUN_0048dfb0`: the flinch, backwards or forwards by whether it faces the
-- way the player does (clip 10 or 9); then it rears up (routine 8).
local function flinch(e)
    local sub = e:routine(2)
    if sub == 0 then
        local same = e:cdir_player()
        e:set_var(FLAGS, e:var(FLAGS) | 0x80)
        e:clip(same and 9 or 10, 0, 3)
        e:set_routine(2, 1)
        if e:routine(1) == 0xB then
            e:sound(0)
        end
    elseif sub ~= 1 then
        return
    end
    e:spd()
    if e:joint(0x400) then
        e:set_var(FLAGS, e:var(FLAGS) & ~0x80)
        e:routines(1, 8, 0, 0)
        e:set_damage_cnt(e:damage_cnt() & 0x7F)
        e:sound(7)
    end
    e:add_speed_xz()
end

-- `0x52a3b3`: what each weapon adds to `CNT_219`, which flinches it at 12.
local FLINCH_ADD <const> = {
    [0] = 0, 1, 4, 4, 4, 10, 20, 6, 7, 10, 10, 20, 6, 4, 20, 1, 0, 20, 2,
    0, -- 0x13 (`0x52a3c6`): the Beretta adds nothing.
}

-- Routine 0 2 (`FUN_0048dc70`): a hit. Below 200 life (350 in hard mode)
-- it raises `FLAGS`' 4 (and from the next tick its fast clips) and starts
-- `CNT_219` at 0x32. Each hit adds the weapon's share to `CNT_219`, which `CNT_218` takes down by one
-- every 15 ticks; at 12 or more it flinches, and otherwise it goes on with
-- what it was doing on this tick. A hit during the flinch goes on with it.
local function hurt(e)
    if e:routine(2) ~= 0 then
        flinch(e)
        return
    end
    local weapon = e:routine(1)
    hit_blood(e, weapon)
    e:set_var(HURT, 1)
    e:set_var(HURT_221, 0)
    round_effects(e, weapon)
    -- A flame bleeds at most once in 0x2d ticks (`+0x22c`).
    if weapon == 0x10 and e:var(CNT_22C) == 0 then
        flame_blood(e)
        e:set_var(CNT_22C, 0x2D)
    end
    if weapon == 0xE then
        sparks(e)
    end
    local flags = e:var(FLAGS)
    if flags & 4 == 0 and e:life() < (e:hard_mode() and 350 or 200) then
        e:set_var(CNT_219, 0x32)
        flags = flags | 4
        e:set_var(FLAGS, flags)
    end
    if flags & 0x80 ~= 0 then
        e:restore_routine()
        flinch(e)
        return
    end
    if flags & 1 == 0 then
        local add = FLINCH_ADD[weapon] or 0
        local count = e:var(CNT_219)
        if weapon == 9 then
            count = count + (add >> 1)
            if e:damage_no() < 3 then
                count = count + (add >> 1)
            end
        else
            count = count + add
        end
        e:set_var(CNT_219, count & 0xFF)
        if flags & 2 == 0 then
            e:set_var(CNT_218, 0xF)
            e:set_var(FLAGS, flags | 2)
        end
    end
    if e:var(CNT_219) < 0xC then
        e:restore_routine()
        move(e)
        return
    end
    e:set_var(FLAGS, e:var(FLAGS) & 0xFFFD)
    e:set_var(CNT_219, 0)
    e:set_var(CNT_218, 0)
    flinch(e)
end

-- The two points along the arm that hit the player as it rises from its
-- death, within 900.
local RISE_NEAR <const> = { 500, 0x183, 0 }
local RISE_FAR <const> = { 0x44C, 0x183, 0 }

-- The rise's blow: 30 life (45 in hard mode) and a fall on G1's clips,
-- forwards from behind (2,5) or backwards from in front (2,4), turned to it
-- first unless it swung again.
local function rise_hit(e)
    local to = e:direction_to_player()
    local dir = (to - 0x400) & 0xFFFF
    local front = ((e:player_angle() - dir + 0x400) & 0xFFF) < 0x800
    if e:timer(3) ~= 0 then
        front = not front
        dir = (to - 0xC00) & 0xFFFF
    end
    e:pl_life_down(e:hard_mode() and 0x2D or 0x1E, true)
    e:pl_set_routine(2, front and 5 or 4, 0, 0)
    if not front then
        e:set_player_angle((dir + 0x800) & 0xFFFF)
    end
    e:pl_set_damage_cnt(e:pl_damage_cnt() | 0x80)
    e:pl_set_sub1()
    e:sound(6)
end

-- `FUN_0048f2b0`: the death. It falls back or forwards (clip 10 or 9),
-- raises its dead flag and `FLAGS`' 0x11, lies (clip 17), gets up toward the
-- player (clip 4 from frame 0x21), may swing again (clip 8) and on the hit
-- frames hits a player within reach; then it limps away (routine 9). Its
-- life stays 0 throughout.
local function death(e)
    e:set_life(0)
    local sub = e:routine(2)
    if sub == 0 then
        local same = e:cdir_player()
        e:set_damage_cnt(e:damage_cnt() | 0x80)
        e:set_var(FLAGS, e:var(FLAGS) | 0x11)
        e:clip(same and 9 or 10, 0, 3)
        e:set_routine(2, 1)
        e:set_var(HURT, 2)
        e:set_var(HURT_221, 0)
        e:set_died()
        local weapon = e:routine(1)
        round_effects(e, weapon)
        if weapon == 0xE then
            sparks(e)
        end
        if weapon == 5 or weapon == 6 then
            e:set_var(SPURT, 1)
        end
        sub = 1
    end
    if sub == 1 then
        e:spd()
        if e:joint(0x400) then
            e:clip(0x11, 0, 7)
            e:set_routine(2, 2)
            e:set_damage_cnt(e:damage_cnt() & 0x7F)
        end
        e:add_speed_xz()
    elseif sub == 2 then
        e:goto_player(0x10)
        e:spd()
        e:add_speed_xz()
        if e:joint(0x200) then
            e:clip(4, 0x21, 3)
            e:set_routine(2, 3)
            e:spd()
            e:set_timer(3, 0)
            e:sound(3)
        end
    elseif sub == 3 then
        e:spd()
        if e:joint(0x400) then
            e:routines(1, 9, 0, 0)
        end
        e:add_speed_xz()
        if e:move_cnt() == 0x2E and e:timer(3) == 0 then
            e:clip(8, 0, 3)
            e:set_timer(3, 1)
        end
        if e:now_seq() & 0x30000 ~= 0 then
            e:goto_player(0x10)
            if e:timer(3) ~= 0 and player_ck(e, 0x400) ~= 0 then
                e:set_angle((e:angle() + 0x80) & 0xFFFF)
            end
            if (arm_reaches(e, RISE_NEAR) or arm_reaches(e, RISE_FAR)) and e:pl_damage_cnt() == 0 then
                rise_hit(e)
            end
        end
    end
end

-- Routine 0 3 (`FUN_0048f050`): a shot that takes its life below zero. Shot
-- again once dead (`FLAGS`' 0x10), it bleeds and goes on where it was, in
-- its death or limping away.
local function dying(e)
    if e:var(FLAGS) & 0x10 ~= 0 and e:routine(2) == 0 then
        local weapon = e:routine(1)
        hit_blood(e, weapon)
        round_effects(e, weapon)
        if weapon == 0xE then
            sparks(e)
        end
        -- A flame's blood here isn't held back by `+0x22c`.
        if weapon == 0x10 then
            flame_blood(e)
        end
        e:restore_routine()
        if e:routine(0) == 1 and e:routine(1) == 9 then
            escape(e)
            return
        end
    end
    death(e)
end

-- The part routine 11 morphs, by `pSa_dat_head`'s words at 3 and 4.
local function drop_morph(e)
    e:morph(DROP_PART, i16(e:var(DROP_W3)), i16(e:var(DROP_W4)))
end

-- `FUN_0048d4a0`: part 0x12, which routine 11 shows once its case 5 has set
-- `+0x218` to 1: it swells and shrinks between 0 and 0x1000 by 0x400 a tick,
-- turning back after one to four ticks (`Rnd & 3`) or at either end, with a
-- drop of blood (`Esp_call` kind 0, row 0x14, at (0x10, 0x70, 0) on it as it
-- hangs on `enemy_work[0]`'s part 8, sized `Rnd + 0xddc`) at each turn; after 30 ticks it narrows by 0x14 a tick for
-- 60 more, then by 0x200 until its width is gone, and hides. Its hides and
-- its show are the part's `0x4000` (not drawn); it stays in play.
local function spray(e)
    local state = e:var(CNT_218)
    if state == 0 then
        e:set_unseen_parts(e:unseen_parts() | 1 << SPRAY_PART)
        return
    elseif state == 2 then
        return
    end
    local step = e:var(CNT_219)
    if step == 0 then
        e:set_var(SPRAY_T0, 0x1000)
        e:set_var(CNT_219, 1)
        e:set_var(SPRAY_T2, 1)
        e:set_var(SPRAY_T1, 0x1E)
        e:set_var(SPRAY_T3, (e:rnd() & 3) + 1)
        e:set_unseen_parts(e:unseen_parts() & ~(1 << SPRAY_PART))
        step = 1
    end
    if step == 1 then
        local was = e:var(SPRAY_T1)
        e:set_var(SPRAY_T1, (was - 1) & 0xFF)
        if was == 0 then
            e:set_var(CNT_219, 2)
            e:set_var(SPRAY_T1, 0x3C)
        end
    elseif step == 2 then
        local was = e:var(SPRAY_T1)
        e:set_var(SPRAY_SIZE, i16(e:var(SPRAY_SIZE) - 0x14))
        e:set_var(SPRAY_T1, (was - 1) & 0xFF)
        if was == 0 then
            e:set_var(CNT_219, 3)
        end
    elseif step == 3 then
        local size = i16(e:var(SPRAY_SIZE) - 0x200)
        e:set_var(SPRAY_SIZE, size)
        if size < 0 then
            e:set_var(CNT_219, 4)
            e:set_unseen_parts(e:unseen_parts() | 1 << SPRAY_PART)
        end
    end
    e:set_part_size(SPRAY_PART, e:var(SPRAY_SIZE), 0x1000, 0x1000)
    local weight = e:var(SPRAY_T0)
    e:morph(SPRAY_PART, i16(0x1000 - weight), i16(weight))
    local function turn()
        e:set_var(SPRAY_T3, (e:rnd() & 3) + 1)
        e:effect(0, 0x14, e:rnd() + 0xDDC, 0, SPRAY_PART, 0x10, 0x70, 0)
    end
    e:set_var(SPRAY_T0, i16(weight + e:var(SPRAY_T2) * 0x400))
    if e:var(CNT_219) >= 4 then
        return
    end
    local count = e:var(SPRAY_T3)
    e:set_var(SPRAY_T3, i16(count - 1))
    if count == 0 then
        e:set_var(SPRAY_T2, -e:var(SPRAY_T2))
        turn()
    end
    if e:var(SPRAY_T0) < 0 then
        e:set_var(SPRAY_T2, 1)
        e:set_var(SPRAY_T0, i16(e:var(SPRAY_T0) + 0x400))
        turn()
    end
    if e:var(SPRAY_T0) > 0x1000 then
        e:set_var(SPRAY_T2, -1)
        e:set_var(SPRAY_T0, i16(e:var(SPRAY_T0) - 0x400))
        turn()
    end
end

-- Case 0 of routines 11 and 13: of the first sixteen parts only 4 to 6 and 10
-- to 15 are drawn (the rest have `0x4000`: posed, not drawn), and the eye is
-- swollen to 0x1000 (words 3 and 4 only: the model's word 5 stays).
local LANDING_HIDDEN <const> = 0xFFFF & ~(0x70 | 0xFC00)
local function show_arm_and_eye(e)
    e:set_unseen_parts(e:unseen_parts() & ~0xFFFF | LANDING_HIDDEN)
    e:set_var(W4, 0)
    e:set_var(EYE, 0x1000)
    morph_part(e, EYE_PART, 0, 0x1000)
end

-- `Sce_free0`'s bit 1 in routine 11 and 3 in 13: the eye shrinks by 10 more
-- each tick (`Timer3`), up to 900, to nothing.
local function shrink_eye(e)
    local count = e:timer(3)
    local weight = i16(e:var(EYE) - count * 10)
    if count < 0x5A then
        e:set_timer(3, count + 1)
    end
    if weight < 0 then
        weight = 0
    end
    e:set_var(EYE, weight)
    eye_morph(e, weight)
end

-- `Sce_free0`'s bit 8 in both: it swells the same way (`Timer2`), to 0x1000.
local function swell_eye(e)
    local count = timer2_signed(e)
    local weight = i16(e:var(EYE) + count * 10)
    if count < 0x5A then
        e:set_timer(2, count + 1)
    end
    if weight > 0x1000 then
        weight = 0x1000
    end
    e:set_var(EYE, weight)
    eye_morph(e, weight)
end

-- Parts 1 and 2 swell by `BYTE_0052a350` on `+0x21e`'s count, as routines 11
-- to 13 end.
local function swell_body(e)
    local weight = 0x1000 - SWELL[e:var(WAVE)] * 5
    e:set_var(W1, weight)
    e:set_var(W2, weight)
    morph_body(e)
end

-- Routine 11 (`0x48ccb0`): room 219's landing (`Type` 2), which the room's
-- script drives through `Sce_free0`. It holds clip 20's first frame until
-- bit 0 (with `Spd_x` at `Timer2 >> 2`, which nothing adds), plays the clip
-- once, shakes part 0x11
-- loose and drops it (it falls from as high as it was last drawn, over Ben,
-- and bounces four times on the floor at 0; or from 2000 higher elsewhere, on
-- a floor at 0x96, while slot 0 isn't Ben, id 0x44), then holds clip 1, nodding part 0x11, and plays it while bit 2.
-- Bits 1 and 8 shrink and swell the eye (part 4), and 5 to 7 move its pupil.
-- Every tick ends with part 0x12 (`FUN_0048d4a0`).
local function landing(e)
    local sub = e:routine(2)
    local free = e:sce_free(0)
    if sub == 0 then
        e:clip(0x14, 0, 0)
        e:set_timer(2, 0x3C)
        e:set_routine(2, 1)
        e:set_var(CNT_218, 0)
        e:set_var(CNT_219, 0)
        e:set_var(SPRAY_T0, 0)
        e:set_var(SPRAY_T1, 0)
        show_arm_and_eye(e)
        sub = 1
    end
    if sub == 1 then
        e:set_speed_z(0)
        e:set_speed_x(timer2_signed(e) // 4)
        if free & 1 ~= 0 then
            e:set_routine(2, 2)
            e:set_timer(3, 1)
        end
    elseif sub == 2 then
        if e:joint(0x100) then
            e:set_routine(2, 3)
        end
        deepen_drop(e, 0x199)
        local shake = e:timer(3)
        e:set_var(DROP_W3, i16(0x1000 - shake * 0x1000))
        e:set_var(DROP_W4, i16(shake * 0x1000))
        drop_morph(e)
        e:set_timer(3, (shake - 1) & 1)
    elseif sub == 3 or sub == 4 then
        if sub == 3 then
            e:set_routine(2, 4)
            e:set_timer(1, 0x80)
            e:set_timer(2, 6)
            e:set_timer(0, 0)
        end
        e:set_var(DROP_W3, i16(e:var(DROP_W3) - e:timer(1)))
        drop_morph(e)
        local count = e:timer(2)
        e:set_timer(2, count - 1)
        if count == 0 then
            e:set_timer(2, 6)
            e:set_timer(1, -i16(e:timer(1)))
        end
        if timer0_down(e) then
            e:set_routine(2, 5)
            e:set_timer(0, 0)
        end
    elseif sub == 5 then
        if i16(e:timer(0)) < 0x10 then
            e:set_var(DROP_W3, i16(e:var(DROP_W3) + 0x100))
            deepen_drop(e, -0x14)
        else
            deepen_drop(e, 0x14)
            e:set_var(DROP_W3, i16(e:var(DROP_W3) - 0x200))
        end
        drop_morph(e)
        if timer0_down(e) then
            e:set_routine(2, 6)
            e:set_timer(0, 0x1E)
            e:set_timer(1, 0)
            e:set_var(CNT_218, 1)
            e:set_var(CNT_219, 0)
            e:set_var(SPRAY_T0, 0)
            e:set_var(SPRAY_T1, 0)
        end
    elseif sub == 6 then
        e:set_var(DROP_W4, i16(e:var(DROP_W4) + 0x100))
        drop_morph(e)
        e:set_var(DROP_TURN, i16(e:var(DROP_TURN) + e:timer(1)))
        hang_drop(e)
        e:set_timer(1, e:timer(1) + 3)
        if i16(e:timer(0)) < 5 then
            e:set_timer(1, e:timer(1) - 6)
        end
        if timer0_down(e) then
            -- The part comes loose as high as the last draw left it, turned on
            -- from there, over Ben or where he isn't, and is drawn by its own
            -- place from now on (`Be_flg |= 0x8040`).
            local _, y = e:loose_part(DROP_PART)
            e:spin_loose_part(DROP_PART, 600, 0, 0x400, false)
            e:view_parts_alone(1 << DROP_PART)
            local hung = e:slot_id(0) ~= 0x44
            e:set_timer(3, hung and 1 or 0)
            e:set_routine(2, 7)
            e:set_timer(0, 0x1E)
            e:set_timer(2, 3)
            e:clip(0, 0, 0x1F)
            if hung then
                e:move_loose_part(DROP_PART, -0x3543, y - 2000, -0x4450)
            else
                e:move_loose_part(DROP_PART, -0x51BA, y, -0x61BC)
            end
        end
    elseif sub == 7 then
        e:joint(0x80)
        e:spin_loose_part(DROP_PART, i16(e:timer(1)), 0, 0, true)
        e:set_timer(1, e:timer(1) - 2)
        local x, y, z = e:loose_part(DROP_PART)
        y = y + i16(e:timer(0))
        e:set_timer(0, e:timer(0) + 9)
        local floor = e:timer(3) ~= 0 and 0x96 or 0
        if y > floor then
            y = floor
            local bounces = e:timer(2)
            e:set_timer(0, -(i16(e:timer(0)) // 8))
            e:set_timer(2, bounces - 1)
            if bounces == 0 then
                e:clip(1, 0, 0x1F)
                e:set_routine(2, 8)
                e:set_timer(0, 8)
                e:set_timer(3, 0)
                e:set_timer(2, 0)
            end
            e:set_var(DROP_W4, i16(e:var(DROP_W4) - 0x100))
        end
        e:move_loose_part(DROP_PART, x, y, z)
        e:set_var(DROP_W4, i16(e:var(DROP_W4) - 0x100))
        drop_morph(e)
        e:set_speed_x(-20)
        e:set_speed_z(0)
        e:add_speed_xz()
    elseif sub == 8 or sub == 9 then
        local was = e:timer(0)
        e:set_timer(0, was - 1)
        if was == 0 then
            e:set_routine(2, sub == 8 and 9 or 8)
            e:set_timer(0, 8)
        end
        e:set_var(DROP_W4, i16(e:var(DROP_W4) + (sub == 8 and 0x40 or -0x40)))
        drop_morph(e)
        if free & 2 ~= 0 then
            shrink_eye(e)
        end
        if free & 4 ~= 0 then
            play(e)
        end
    end
    look_by_scene(e, free)
    if free & 0x100 ~= 0 then
        swell_eye(e)
    end
    spray(e)
    swell_body(e)
end

-- Routine 12 (`0x48d710`): room 30A's lift (`Type` 3), as the room's script
-- leads it with `Sce_free0`. It holds clip 1 (from its start, with `Timer0`
-- 60 and the neck's flags cleared) until bit 0, plays clip 1 until bit 1,
-- then plays the room's own clip 0 until bit 2, and from then on plays clip 1
-- again. Every tick parts 1 and 2 swell by `BYTE_0052a350` on `+0x21e`'s
-- count.
local function lift(e)
    local sub = e:routine(2)
    local bit
    if sub == 0 then
        set_clip(e, 1)
        e:set_timer(0, 0x3C)
        e:set_neck_flags(0)
        bit = 1
    elseif sub == 1 then
        play(e)
        bit = 2
    elseif sub == 2 or sub == 3 then
        if sub == 2 then
            set_clip(e, 0)
            e:set_routine(2, 3)
        end
        e:spd_bank(2)
        e:joint_bank(2, 0x80)
        e:add_speed_xz()
        bit = 4
    elseif sub == 4 or sub == 5 then
        if sub == 4 then
            set_clip(e, 1)
            e:set_timer(0, 0x3C)
            e:set_routine(2, 5)
        end
        play(e)
    end
    if bit and e:sce_free(0) & bit ~= 0 then
        e:set_routine(2, bit)
    end
    swell_body(e)
end

-- Routine 13 (`0x48d890`): Ben's death in room 219 in scenario B (`Type` 4),
-- as the room's script leads it with `Sce_free0`. It holds clip 1 until bit 0,
-- plays it until bit 1, plays the room's own clip 0 once, holds clip 1 until
-- bit 2, plays it until bit 4 and then holds clip 0's first frame. Bits 3 and
-- 8 shrink and swell the eye, and 5 to 7 move its pupil.
local function murder(e)
    local sub = e:routine(2)
    local free = e:sce_free(0)
    if sub == 0 then
        set_clip(e, 1)
        e:set_timer(0, 0x3C)
        e:set_neck_flags(0)
        e:set_timer(3, 0)
        e:set_timer(2, 0)
        if free & 1 ~= 0 then
            e:set_routine(2, 1)
        end
        show_arm_and_eye(e)
    elseif sub == 1 then
        play(e)
        if free & 2 ~= 0 then
            e:set_routine(2, 2)
        end
    elseif sub == 2 or sub == 3 then
        if sub == 2 then
            set_clip(e, 0)
            e:set_routine(2, 3)
        end
        e:spd_bank(2)
        if e:joint_bank(2, 0x80) then
            e:set_routine(2, 4)
        end
        e:add_speed_xz()
    elseif sub == 4 then
        set_clip(e, 1)
        e:set_timer(0, 0x3C)
        if free & 4 ~= 0 then
            e:set_routine(2, 5)
        end
    elseif sub == 5 then
        play(e)
        if free & 0x10 ~= 0 then
            e:set_routine(2, 6)
            e:clip(0, 0, 0)
            e:joint(0x80)
        end
    end
    if free & 8 ~= 0 then
        shrink_eye(e)
    end
    look_by_scene(e, free)
    if free & 0x100 ~= 0 then
        swell_eye(e)
    end
    swell_body(e)
end

-- `funcs_48AB5B` (before the clip) and `funcs_48AB72` (after it), by
-- `Routine_1`.
local BEFORE <const> = { [1] = fight_ck, [5] = back_off_ck }
local AFTER <const> = {
    [1] = walk,
    [2] = swing,
    [3] = step_in,
    [4] = charge,
    [5] = back_off,
    [6] = pull_free,
    [7] = swing,
    [8] = rear,
    [9] = escape,
    [10] = scene,
    [11] = landing,
    [12] = lift,
    [13] = murder,
}

-- `FUN_0048ff00`, `Type` 5's move: part 0x12 swells and shrinks by its two
-- weights, `Timer0` the step. `Routine_1` 0 starts it at 0x200 and goes on as
-- 1 in the same pass; 1 moves the second weight up until it passes 0x625 and
-- the step falls under 0xc0, then 2 moves it back down until it's under 0x200
-- and the step under 0x90. Room 410's G1, out of sight while Sherry's scene
-- runs, is one.
local function pulse(e)
    local sub = e:routine(1)
    local step = i16(e:timer(0))
    local w3, w4 = e:var(PULSE_W3), e:var(PULSE_W4)
    local function done(r1, t0)
        if r1 then
            e:set_routine(1, r1)
        end
        e:set_timer(0, t0 & 0xFFFF)
        e:set_var(PULSE_W3, w3)
        e:set_var(PULSE_W4, w4)
        morph_part(e, SPRAY_PART, w3, w4)
    end
    if sub == 0 then
        step = 0x200
        sub = 1
        e:set_routine(1, 1)
    end
    if sub == 1 then
        w3 = i16(w3 - step)
        w4 = i16(w4 + step)
        if w4 < 0x625 then
            step = step + 0x40
            if step > 0x180 then
                step = 0x180
            end
        else
            step = step - 0x40
            if step < 0xC0 then
                return done(2, 0xC0)
            end
        end
    elseif sub == 2 then
        w3 = i16(w3 + step)
        w4 = i16(w4 - step)
        if w4 < 0x200 then
            step = step - 0x30
            if step < 0x90 then
                return done(1, 0x100)
            end
        else
            step = step + 0x30
            if step > 0x100 then
                step = 0x100
            end
        end
    end
    done(nil, step)
end

-- `FUN_0048ab30`.
function move(e)
    local low = e:kind() & 0x3F
    if low == 5 then
        pulse(e)
        return
    end
    if low > 4 then
        return
    end
    local before = BEFORE[e:routine(1)]
    if before then
        before(e)
    end
    -- The choice may have changed `Routine_1`, which the second table reads.
    local after = AFTER[e:routine(1)]
    if after then
        after(e)
    end
end

function update(e)
    local flags = e:var(FLAGS)
    if flags & 2 ~= 0 then
        local count = e:var(CNT_218)
        e:set_var(CNT_218, (count - 1) & 0xFF)
        if count == 0 then
            local times = e:var(CNT_219)
            if times ~= 0 then
                times = times - 1
                e:set_var(CNT_219, times)
            end
            e:set_var(CNT_218, 0xF)
            if times == 0 then
                flags = flags & 0xFFFD
            end
        end
    end
    if flags & 4 ~= 0 then
        flags = flags | 1
    end
    e:set_var(FLAGS, flags)
    count_down(e, CNT_21A)
    count_down(e, CNT_22C)
    e:set_var(WAVE, (e:var(WAVE) + 1) & 0x3F)
    local zero = e:routine(0)
    if zero == 0 then
        init(e)
    elseif zero == 1 then
        move(e)
    elseif zero == 2 then
        hurt(e)
    elseif zero == 3 then
        dying(e)
    end
    spurt(e)
    e:rot_neck_part(3, 0x20, 0x264, true)
    eyes.move(e, PUPIL, EYE_PART, PUPIL_TRIANGLES, PUPIL_QUADS, PUPIL_EDGES)
    eye(e)
    if e:var(FLAGS) & 0x40 == 0 then
        e:seq_sound()
    end
end
