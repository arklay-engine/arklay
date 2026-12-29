//! RE2's script characters: `_Spl`, which runs ids 0x40 to 0x5B in the enemy
//! slots. Only `Spl_Scenario` is here so far, the routine scripts steer with.

use crate::enemy::EntityModelCache;
use crate::game::GameState;
use crate::hair2::Hair;
use crate::model::{Clip, Emd, Keyframe};
use crate::pack::Pack;
use crate::player2::{self, Banks, Tick};
use crate::scd2::host::{Arms, Character, EsprCall, NO_ENEMY_FLAG, SPLAYER_SLOT};
use crate::state::RoomState;

/// `Game_loop`'s pass over the enemy slots, for the characters `_Spl` runs.
pub fn tick(
    game: &mut GameState,
    room: &RoomState,
    pack: &Pack,
    npc_models: &mut EntityModelCache,
    mut lua: Option<&mut crate::enemy::LuaEnemyHost>,
) {
    init(game, room, pack, npc_models, lua.as_deref_mut());
    // `Pad_set` writes `Key` afresh each frame: what an enemy wrote to it
    // lasts until this frame's `Player_move`, taken or not.
    game.re2.player.key_or = 0;
    game.re2.player.key_clear = 0;
    // A door's load ends behind its animation, and `fg_stop` stays up a tick more.
    if std::mem::take(&mut game.re2.door_stop) {
        run_load_stop(game, room, pack, npc_models, lua.as_deref_mut());
        return;
    }
    let scenario = game.id.player_flag & 1;
    for slot in run_order() {
        if slot == SPLAYER_SLOT {
            partner_root_ck_sys(game, room, false);
        } else {
            enemy_spl_root_ck_sys(game, room, slot, false);
        }
        // `Game_loop` still calls a stopped enemy, which does its `Root_ck` first.
        let stopped = game.re2.character_stopped(slot);
        let zombie = game
            .re2
            .characters
            .0
            .get(slot)
            .is_some_and(|character| character.as_deref().is_some_and(|c| c.zombie.is_some()));
        let Some(mut character) = game.re2.characters.0.get_mut(slot).and_then(Option::take) else {
            continue;
        };
        if !stopped && moves(&character) {
            game.re2_heap.moves(slot);
        }
        if stopped && !zombie {
            // The pass a script's door stops still ends in the draw.
            match npc_models.get(pack, character.model, scenario) {
                Some(model) => draw_held(room, game, &mut character, slot, &model),
                None => draw_stopped(&mut character),
            }
            game.re2.characters.0[slot] = Some(character);
            continue;
        }
        if moves(&character) {
            let (dx, dz) = (
                character.body.pos[0] - game.entities[0].pos[0],
                character.body.pos[2] - game.entities[0].pos[2],
            );
            character.distance =
                crate::sca::square_root0(dz.wrapping_mul(dz).wrapping_add(dx.wrapping_mul(dx)))
                    as u32;
        }
        let model = npc_models.get(pack, character.model, scenario);
        if let Some(mut zombie) = character.zombie.take() {
            // Its parts as the last frame drew them, for a work that reads
            // them through its `pSin_parts_ptr` after this one's tick.
            character.work.drawn_parts.clone_from(&zombie.drawn);
            let mut sent = Vec::new();
            if let Some(model) = model.as_deref().filter(|_| !moves(&character)) {
                keep_part_places(&character, &mut zombie, model);
            }
            if let Some(model) = model.filter(|_| moves(&character)) {
                sent = run_zombie(
                    game,
                    room,
                    pack,
                    lua.as_deref_mut(),
                    &mut character,
                    &mut zombie,
                    slot,
                    &model,
                    false,
                    false,
                );
            }
            character.zombie = Some(zombie);
            game.re2.characters.0[slot] = Some(character);
            run_spawned(game, room, pack, npc_models, lua.as_deref_mut(), sent);
            continue;
        }
        if let Some(model) = model.as_deref().filter(|_| !moves(&character)) {
            draw_held(room, game, &mut character, slot, model);
        }
        if let Some(model) = model.filter(|_| moves(&character)) {
            let held = character.held_bank.clone();
            let mut bodies = vec![player_oba(game)];
            bodies.extend(first_boxes(game));
            let objects = game.objects.records.clone();
            let tick = Tick {
                bodies: &bodies,
                ..tick_of(
                    room,
                    game,
                    &character,
                    slot,
                    &model,
                    held.as_deref(),
                    &objects,
                    false,
                )
            };
            let old = character.body.pos;
            character.work.drawn_parts.clone_from(&character.work.parts);
            let arrived = if player2::in_special(&character.work) {
                spl_sp_move(game, &mut character, &tick, slot);
                spl_by_id(game, &mut character, &tick);
                None
            } else {
                spl(game, &mut character, &tick)
            };
            if let Some(flag) = arrived {
                game.re2.raise_room_flag(flag);
            }
            spl_after_routine(game, &mut character, slot, old);
            game.re2
                .sounds
                .extend(footfall_sounds(room, &mut character));
            spl_sca_ck_em(room, &mut character);
            player2::latch_drawn(&mut character.work, &mut character.body, &tick);
        }
        game.re2.characters.0[slot] = Some(character);
    }
}

/// [`draw_stopped`] with the body's model at hand: the draw poses it from its
/// clip, so one that has had no draw gets its parts, and its head and its
/// `M`'s turn are where the body stands too, for what follows them (an effect
/// on a part, a work hung on one) and for whoever looks at its head
/// (`Rot_neck` reads the part's `Workm.t`).
fn draw_held(
    room: &RoomState,
    game: &GameState,
    character: &mut Character,
    slot: usize,
    model: &Emd,
) {
    if character.be_flg & 1 == 0 {
        return;
    }
    let held = character.held_bank.clone();
    let objects = &game.objects.records;
    let tick = tick_of(
        room,
        game,
        character,
        slot,
        model,
        held.as_deref(),
        objects,
        false,
    );
    character.work.drawn_parts.clone_from(&character.work.parts);
    player2::place_neck(&mut character.work, &mut character.body, &tick);
    player2::latch_drawn(&mut character.work, &mut character.body, &tick);
}

/// The player's `Atd[0]` at `pos`, as `Oba_set_ofs` leaves it.
fn player_atd(game: &GameState, pos: [i32; 3]) -> crate::zombie2::Atd {
    let width = player_width(game.re2.pl_id);
    let height = player_height(game.re2.pl_id);
    crate::zombie2::Atd {
        ofs_x: 0,
        ofs_y: -(height as i16),
        at_w: width,
        at_h: height,
        w: width,
        at: [pos[0], pos[1] - i32::from(height), pos[2]],
    }
}

/// The player's `Atd[0]` before any `Oba_ck_em2` has placed it. `Pl_init`
/// writes its sizes, and neither it, `Player_set`, `Set_room` nor `Set_door`
/// its `X`, `Y` and `Z`: they hold what the work's memory did, which for a
/// game the title starts is nothing (`Init_global`, `0x4C4D70`, clears the
/// work before every one). The first to place it is the last stopped pass's
/// `Oba_ck_em2`, or a later one for a player whose `Type` has 0x8000, whom
/// `Game_loop` gives none. Until then the other bodies check the box there
/// and not on the player: a zombie whose box the door's place is in stays
/// put through the load, the pass's `Oba_ck_em2` pushes the player out of
/// it, and the zombie's own `Oba_ck_em` pushes it out of the player on its
/// first live tick.
fn unplaced_player_atd(game: &GameState) -> crate::zombie2::Atd {
    crate::zombie2::Atd {
        at: [0; 3],
        ..player_atd(game, [0; 3])
    }
}

/// `Pl_init`'s `Atd[0]`: the sizes of the player it makes (`Ofs_y`, `At_w`,
/// `At_h`, `W`), at the place the last room left the box, which it doesn't
/// write. With none before (a new game, a load, a warp) there is none to
/// keep ([`unplaced_player_atd`]).
pub(crate) fn pl_init_atd(game: &mut GameState) {
    let Some(kept) = game.re2.player.atd else {
        return;
    };
    let sized = player_atd(game, [0; 3]);
    game.re2.player.atd = Some(crate::zombie2::Atd {
        at: kept.at,
        ..sized
    });
}

/// A character's `Atd[0]`: a zombie's own, as its `Oba_set_ofs` and pushes
/// left it, else a box of its height and radius on its position.
pub(crate) fn body_atd(character: &Character) -> crate::zombie2::Atd {
    if let Some(zombie) = character.zombie.as_ref() {
        return zombie.atd;
    }
    let height = player2::character_height(character.id);
    let pos = character.body.pos;
    crate::zombie2::Atd {
        ofs_x: 0,
        ofs_y: -(height as i16),
        at_w: character.body.radius as u16,
        at_h: height,
        w: character.body.radius as u16,
        at: [pos[0], pos[1] - i32::from(height), pos[2]],
    }
}

/// `Game_loop`'s draw, for `Om_move`'s next tick: the player and each
/// character in play, stopped or not, keep their box as `Old_x2`, `Old_y2`
/// and `Old_z2`.
pub fn keep_old_boxes(game: &mut GameState, player_pos: [i32; 3]) {
    game.re2.player.old_box = Some(player_atd(game, player_pos).at);
    for character in game.re2.characters.0.iter_mut().flatten() {
        if character.be_flg & 1 != 0 {
            character.work.old_box = Some(body_atd(character).at);
        }
    }
}

/// What the slots in play show `Oba_ck_hit`, in `player_work`'s order.
fn slot_bodies(game: &GameState) -> Vec<crate::zombie2::Oba> {
    re2_slot_bodies(&game.re2)
}

/// [`slot_bodies`] of the RE 2 state alone. `player_work`'s order is the
/// player, `splayer_work` and then `enemy_work`'s slots, so the partner's
/// box comes before the enemies': a body in both her and an enemy is
/// pushed out of her first, and out of the enemy from where that left it.
pub(crate) fn re2_slot_bodies(re2: &crate::scd2::host::Re2State) -> Vec<crate::zombie2::Oba> {
    let in_play = run_order().filter_map(|slot| Some((slot, re2.characters.0.get(slot)?)));
    in_play
        .filter_map(|(slot, other)| Some((slot, other.as_deref()?)))
        .filter(|(_, other)| other.be_flg & 1 != 0)
        // `nOba` 0: no box to push the others out of.
        .filter(|(_, other)| !other.zombie.as_ref().is_some_and(|z| z.no_oba))
        .flat_map(|(slot, other)| {
            let atd = body_atd(other);
            // A licker has a second box for its head and, on a wall or
            // ceiling, a third for its back.
            let licker = other.zombie.as_ref().and_then(|z| z.licker.as_ref());
            let head = licker.map(|licker| licker.head);
            let back = licker.and_then(|licker| licker.back);
            let more = other
                .zombie
                .as_ref()
                .map(|z| z.more_atd.clone())
                .unwrap_or_default();
            std::iter::once(atd)
                .chain(head)
                .chain(back)
                .chain(more)
                .map(move |atd| crate::zombie2::Oba {
                    slot: slot as u8,
                    be_flg: other.be_flg,
                    atd,
                    pos: other.body.pos,
                })
        })
        .collect()
}

/// What `Oma_obj_ck_all` looks at: the first box (`Atd[0]`) of each slot in
/// play, `nOba` or not. The slot whose character is moving is empty.
pub(crate) fn first_boxes(game: &GameState) -> Vec<crate::zombie2::Oba> {
    run_order()
        .filter_map(|slot| Some((slot, game.re2.characters.0.get(slot)?.as_deref()?)))
        .filter(|(_, other)| other.be_flg & 1 != 0)
        .map(|(slot, other)| crate::zombie2::Oba {
            slot: slot as u8,
            be_flg: other.be_flg,
            atd: body_atd(other),
            pos: other.body.pos,
        })
        .collect()
}

/// The player's body as its last `Oba_ck_em2` left its box, or with the box
/// where none has placed it yet ([`unplaced_player_atd`]).
fn player_oba(game: &GameState) -> crate::zombie2::Oba {
    let player = game.entities.first().map_or([0; 3], |p| p.pos);
    crate::zombie2::Oba {
        slot: crate::zombie2::PLAYER_BODY,
        be_flg: game.re2.player.be_flg,
        atd: game
            .re2
            .player
            .atd
            .unwrap_or_else(|| unplaced_player_atd(game)),
        pos: player,
    }
}

/// `Oba_ck_em2`: the player's push out of the bodies in play, after `Player_move`.
///
/// `old` is where the player ended the last tick: `Old_x`, `Old_y` and `Old_z`.
pub fn oba_ck_em2(game: &mut GameState, player: &mut crate::player::PlayerState, old: [i32; 3]) {
    let mut atd = player_atd(game, player.pos);
    let be_flg = game.re2.player.be_flg;
    let mut touching = 0;
    for other in slot_bodies(game) {
        if crate::zombie2::oba_hit(&other, be_flg, &mut atd, &mut player.pos, Some(old)) {
            touching |= player2::at_em_bit(usize::from(other.slot));
        }
    }
    game.re2.player.at_em_flg = touching;
    game.re2.player.atd = Some(atd);
    game.re2.player.old = Some(old);
    game.re2.player.oba_ran = true;
}

/// The end of `Game_loop`'s pass over the works: `Player_move` and
/// `Oba_ck_em2` run on every tick of it, a stopped one too (`fg_stop` holds
/// the moves, not the push), unless the player's `Type` has 0x8000. Where the
/// player's own tick didn't run (a door's stop, a scene's hold), the push
/// runs here from where the player stands, and `Atd[0]` follows it: room
/// 21A's sleeping dog, pushed on the load's pass out of where Leon stood at
/// 219's door 2, isn't pushed out of it again on its first live tick.
pub fn oba_ck_em2_unmoved(game: &mut GameState, player: &mut crate::player::PlayerState) {
    if std::mem::take(&mut game.re2.player.oba_ran) {
        return;
    }
    if game.re2.player.kind & player2::KIND_NOT_MOVED != 0 {
        return;
    }
    // `Game_loop`'s draw pass sets `Old_x` to `Pos_x` at the end of every
    // tick, so a player held still has its old place where it stands.
    let at = player.pos;
    oba_ck_em2(game, player, at);
    // The flag marks the player's own move; the next tick starts clear.
    game.re2.player.oba_ran = false;
}

/// `Em10` throws a zombie back (`Routine` `0x901`), if it can be.
fn knock(game: &mut GameState, slot: usize, back: bool) -> bool {
    let Some(Some(other)) = game.re2.characters.0.get_mut(slot) else {
        return false;
    };
    let Some(zombie) = other.zombie.as_mut() else {
        return false;
    };
    if other.id & 0x10 != 0x10 || !zombie.can_be_knocked(other.work.kind) {
        return false;
    }
    other.work.routine = [1, 9, 0, 0];
    zombie.knocked(back);
    true
}

/// Where `enemy_work[0]` stands: G5's body, which a blow of one of its
/// tentacles knocks the player towards.
fn work0_place(characters: &[Option<Box<Character>>]) -> [i32; 3] {
    characters
        .first()
        .and_then(|character| character.as_deref())
        .map_or([0; 3], |character| character.body.pos)
}

/// `Player_move` while an enemy holds the player. `FUN_0045a880`'s shove throws
/// back the slots the player touched.
pub fn player_held(
    game: &mut GameState,
    player: &mut crate::player::PlayerState,
    tick: &player2::Tick<'_>,
) {
    let slot = game.re2.player.held_by.unwrap_or(usize::MAX);
    let holder_slot = u8::try_from(slot).ok();
    let holder = game
        .re2
        .characters
        .0
        .get(slot)
        .and_then(|character| character.as_deref())
        .map_or(player.pos, |character| character.body.pos);
    let holder_id = game
        .re2
        .characters
        .0
        .get(slot)
        .and_then(|character| character.as_deref())
        .map_or(0, |character| character.id);
    let holder_angle = game
        .re2
        .characters
        .0
        .get(slot)
        .and_then(|character| character.as_deref())
        .map_or(0, |character| character.body.angle);
    let holder_aim = game
        .re2
        .characters
        .0
        .get(slot)
        .and_then(|character| character.as_deref())
        .map_or(0, crate::zombie2::plant_aim);
    let holder_move_cnt = game
        .re2
        .characters
        .0
        .get(slot)
        .and_then(|character| character.as_deref())
        .map_or(0, |character| character.work.move_cnt);
    let holder_grip = game
        .re2
        .characters
        .0
        .get(slot)
        .and_then(|character| character.as_deref())
        .filter(|character| character.id == crate::zombie2::G3_ID)
        .and_then(|character| character.zombie.as_ref())
        .and_then(|zombie| zombie.g3_grip());
    let work0 = work0_place(&game.re2.characters.0);
    let splayer = splayer_place(&game.re2);
    let re2 = &mut game.re2;
    let mut held = player2::Held {
        holder,
        holder_angle,
        holder_aim,
        holder_id,
        holder_slot,
        holder_move_cnt,
        holder_grip,
        work0,
        splayer,
        draw_buffer: re2.draw_buffer,
        rnd: &mut re2.rnd,
        life: &mut game.entities[0].health,
        released: false,
        die: false,
        knocks: 0,
    };
    player2::player_held(&mut re2.player, player, tick, &mut held);
    let (released, knocks, die) = (held.released, held.knocks, held.die);
    game.re2.player.die_start |= die;
    if released && let Some(Some(character)) = game.re2.characters.0.get_mut(slot) {
        character.be_flg &= !0x1004;
    }
    for other in 0..game.re2.characters.0.len().min(32) {
        if knocks & (1 << other) == 0 {
            continue;
        }
        // `~Cdir_ck2`: the shove comes from in front of it, or behind.
        let front = game.re2.characters.0[other]
            .as_deref()
            .is_some_and(|other| {
                let to = player2::direction_ck(
                    player.pos[0],
                    player.pos[2],
                    other.body.pos[0],
                    other.body.pos[2],
                );
                other.body.angle.wrapping_sub(to).wrapping_add(0x400) & 0xFFF < 0x800
            });
        knock(game, other, !front);
    }
}

/// `G_rot` and `Gat_rot`, `Player_move`'s calls after `pl_bow`: the held
/// weapon's barrel turns.
pub fn turn_barrel(game: &mut GameState) {
    let weapon = game.equipped_weapon_id;
    let re2 = &mut game.re2;
    let held = re2.player.barrel.take();
    let mut barrel = crate::barrel2::Barrel::held(held, re2.pl_id, weapon);
    if let Some(barrel) = &mut barrel {
        barrel.turn();
    }
    re2.player.barrel = barrel;
}

/// The draw's `CompM` of the bolts stuck in bodies, on a tick `Player_move`
/// doesn't run.
pub fn hang_bolts(game: &mut GameState) {
    if game.re2.player.quiver.is_some() {
        let bodies = bow_bodies(&game.re2);
        if let Some(quiver) = &mut game.re2.player.quiver {
            quiver.hang(&bodies);
        }
    }
}

/// `Player_move`'s last call: the dropped magazine falls, and sounds as it bounces.
pub fn mag_down(game: &mut GameState, player: &mut crate::player::PlayerState) {
    let re2 = &mut game.re2;
    if let Some(at) = re2.player.mag_down(&mut re2.rnd) {
        player.queue_sound_at(MAGAZINE_SOUND, at);
    }
}

/// `Snd_se_on(0x10e0001)`.
const MAGAZINE_SOUND: u16 = 0xE;

/// The bodies as the player's bolts find them: where their run has put them
/// this tick, with the parts still as the last draw left them, but for those
/// the run composed itself ([`crate::zombie2::Zombie::write_workm`]).
fn bow_bodies(re2: &crate::scd2::host::Re2State) -> Vec<crate::bow2::Body> {
    let body = |target: crate::weapon2::Target| {
        let zombie = re2.characters.0[target.slot]
            .as_deref()
            .and_then(|character| character.zombie.as_ref());
        let parts = crate::bow2::aim_parts(target.id).map(|part| {
            let matrix = zombie.and_then(|zombie| zombie.aimed_part(usize::from(part)));
            matrix.map(|matrix| (part, matrix))
        });
        crate::bow2::Body { target, parts }
    };
    targets_of(re2).into_iter().map(body).collect()
}

/// `pl_bow`, `Player_move`'s call after `Rot_neck` while the bowgun is held:
/// its bolts fly, and what they hit takes it at once. The move has made its
/// own effects by then. Any other weapon puts the bolts away, for
/// `Plw_init_tbl` to set up again.
pub fn pl_bow(game: &mut GameState, sca: Option<&crate::state::Sca>) {
    if game.equipped_weapon_id != crate::bow2::BOW {
        game.re2.player.quiver = None;
        return;
    }
    let calls = std::mem::take(&mut game.re2.player.effects);
    esp_calls(game, calls, crate::esp2::Body::Player);
    let water = water_areas(game);
    let origin = game.origin();
    // `scd_var_stage` (from 0) and `scd_var_room` 4 and 9.
    let shaft = (origin.re2_stage(), origin.room) == (5, 9);
    let re2 = &mut game.re2;
    let mut bodies = bow_bodies(re2);
    let quiver = re2.player.quiver.get_or_insert_with(Default::default);
    let mut world = crate::bow2::World {
        bodies: &mut bodies,
        sca,
        objects: &game.objects.records,
        water: &water,
        rnd: &mut re2.rnd,
        shaft,
        calls: Vec::new(),
    };
    crate::bow2::pl_bow(quiver, &mut world);
    for call in world.calls {
        match call {
            crate::bow2::Call::Effect(call) => {
                re2.effects
                    .call(call.kind, call.row, call.size, call.dir, call.at, false);
            }
            crate::bow2::Call::EffectOn { call, slot } => match call.on {
                Some((part, matrix, point)) => {
                    let anchor = crate::esp2::Anchor {
                        body: crate::esp2::Body::Enemy(slot as u8),
                        part,
                    };
                    re2.effects.call_on_part(
                        call.kind, call.row, call.size, call.dir, anchor, matrix, point,
                    );
                }
                None => {
                    re2.effects
                        .call(call.kind, call.row, call.size, call.dir, call.at, false);
                }
            },
            crate::bow2::Call::Sound(id, pos) => {
                if let Some(id) = crate::se2::SoundId::decode(id) {
                    re2.sounds
                        .push(crate::scd2::host::SoundRequest::new(id, pos));
                }
            }
            crate::bow2::Call::Blast(blast) => {
                let slot = match blast {
                    crate::weapon2::BlastEffect::Tested(slot) => slot,
                    crate::weapon2::BlastEffect::Hit(hit) => hit.slot,
                };
                if let Some(character) = re2.characters.0.get_mut(slot).and_then(Option::as_mut)
                    && let Some(mut zombie) = character.zombie.take()
                {
                    crate::zombie2::take_blast(character, &mut zombie, &blast);
                    character.zombie = Some(zombie);
                }
            }
            crate::bow2::Call::Stuck {
                slot,
                part,
                yaw,
                step,
            } => {
                if let Some(character) = re2.characters.0.get_mut(slot).and_then(Option::as_mut)
                    && let Some(zombie) = &mut character.zombie
                {
                    zombie.bolt_part = part;
                    zombie.bolt_yaw = yaw;
                    // Its `Spd` too, if it is a crow, which the shot throws.
                    if character.id == crate::zombie2::CROW_ID {
                        character.work.spd = step;
                    }
                }
            }
        }
    }
}

/// What the player's routine sees of the slots, in `enemy_work`'s order.
pub fn targets(game: &GameState) -> Vec<crate::weapon2::Target> {
    targets_of(&game.re2)
}

/// `+0x1EE` (`Eff_at_r`), which widens a shot's first box (`Weapon_at_ck`)
/// and a blast's (`FUN_004d7e30`) by a quarter of it: each kind's init
/// (`enemy_init_table`, `Em_move_tbl_set`) writes it, and both lickers'
/// box sets (`Em22_Atd_set_1`, `Em22_Atd_set_2`, which 0x24's `0x46cfa0`
/// and `0x46e350` call too) by the surface.
fn eff_at_r(id: u8, kind: u16, licker: Option<&crate::zombie2::licker::Licker>) -> u16 {
    use crate::zombie2 as z;
    if let Some(licker) = licker {
        return licker.widen();
    }
    match id {
        // `Em20_Init`.
        z::DOG_ID => 600,
        // `FUN_0045fd50`.
        z::CROW_ID => 300,
        // `FUN_00468a10`.
        z::ALLIGATOR_ID => 0x44C,
        // `FUN_0046f0c0`.
        z::SPIDER_ID => 800,
        // `FUN_004736a0`.
        z::YOUNG_ID => 0x14,
        // `FUN_004742e0`, for every `Type`.
        z::EMBRYO_ID => 300,
        // `FUN_004771d0`.
        z::ADULT_ID => 800,
        // `FUN_0047c0e0`.
        z::ROACH_ID => 800,
        // `MrX_init`.
        z::MRX_ID => 800,
        // `FUN_00480ad0`.
        z::TYRANT_ID => 800,
        // `FUN_00483eb0`.
        z::EM2D_ID => 800,
        // `FUN_00484c90`, which `Em_2E` runs for the poison ivy (0x39) too.
        z::IVY_ID | z::POISON_IVY_ID => 800,
        // `FUN_00488a70`.
        z::VINE_ID => 0x4B0,
        // `FUN_004903f0`.
        z::G2_ID => 800,
        // `FUN_00496a80`.
        z::G3_ID => 900,
        // `FUN_0049b920`.
        z::G4_ID => 800,
        // `Em36_Init`.
        z::G5_ID => 0x1644,
        // `Em37_Init`.
        z::G5_ARM_ID => 800,
        // `FUN_004acd70`.
        z::MOTH_ID => 0x384,
        // `FUN_004b0660`, for `Type` 0x2003 to 0x2006, on a wall.
        z::LARVA_ID if (0x2003..=0x2006).contains(&kind) => 400,
        // `FUN_004b03d0`.
        z::LARVA_ID => 200,
        // `Em10_Init`'s, and G1's (`FUN_0048a540`).
        _ => 500,
    }
}

/// [`targets`], from the RE 2 state alone.
pub fn targets_of(re2: &crate::scd2::host::Re2State) -> Vec<crate::weapon2::Target> {
    let characters = re2.characters.0.iter().enumerate();
    characters
        .filter(|(slot, _)| *slot != SPLAYER_SLOT)
        .filter_map(|(slot, character)| {
            let character = character.as_deref()?;
            let zombie = character.zombie.as_ref()?;
            let pos = character.body.pos;
            let neck = zombie.neck_no(character.id, character.work.kind);
            let neck_y = zombie.shot_part(neck).map_or(pos[1], |part| part[1]);
            Some(crate::weapon2::Target {
                slot,
                id: character.id,
                be_flg: character.be_flg,
                kind: character.work.kind,
                life: zombie.life,
                damage_cnt: zombie.damage_cnt,
                pos,
                at: [zombie.atd.at[0], zombie.atd.at[2]],
                at_y: zombie.atd.at[1],
                at_w: zombie.atd.at_w,
                widen: eff_at_r(character.id, character.work.kind, zombie.licker.as_deref()),
                neck_y,
                part8_y: zombie
                    .shot_part(crate::player2::NECK_JOINT)
                    .map_or(neck_y, |part| part[1]),
                ofs_y: zombie.atd.ofs_y,
                at_h: zombie.atd.at_h,
                angle: character.body.angle,
            })
        })
        .collect()
}

/// The `Rnd` the player's move drew, in `pl_mv05_w1_t2`'s order:
/// `Shoot_camera`'s on the shot's first tick, `Weapon_at_ck`'s for the body it
/// found (the Beretta's roll and `hard_mode`'s), then the splashes'. The
/// move's own `Esp_call`s follow `Shoot_camera`'s ([`take_hit`]).
pub fn shot_draws(game: &mut GameState, cut: Option<&crate::state::Cut>) {
    shoot_camera(game, cut);
    let room_code = game.origin().re2_room_code();
    let re2 = &mut game.re2;
    let hard = re2.difficulty().hard;
    re2.player.shot_draws(&mut re2.rnd, hard, room_code);
}

/// `pl_mv05_w1_t2`'s call of `Shoot_camera`: with few enemies about, a gun
/// fired along the camera's view throws sparks at the lens.
fn shoot_camera(game: &mut GameState, cut: Option<&crate::state::Cut>) {
    let Some(line) = game.re2.player.shot_line.take() else {
        return;
    };
    let Some(cut) = cut else {
        return;
    };
    let weapon = game.re2_weapon();
    if usize::from(game.re2.enemies) >= crate::weapon2::SHOOT_CAMERA_ENEMIES {
        return;
    }
    let at = crate::weapon2::shoot_camera(weapon.id, line, cut.pos, cut.look_at, &mut game.re2.rnd);
    for at in at {
        game.re2.effects.call(7, 0, 0x2C8, 0, at, false);
    }
}

/// A move's `Esp_call`s, in the order it made them, those on a part on
/// `body`'s.
fn esp_calls(game: &mut GameState, calls: Vec<player2::EffectCall>, body: crate::esp2::Body) {
    for call in calls {
        let effects = &mut game.re2.effects;
        let index = match call.on {
            Some((part, matrix, point)) => {
                let anchor = crate::esp2::Anchor { body, part };
                effects.call_on_part(
                    call.kind, call.row, call.size, call.dir, anchor, matrix, point,
                )
            }
            None => effects.call(call.kind, call.row, call.size, call.dir, call.at, false),
        };
        if let (Some(index), Some(motion)) = (index, call.motion) {
            game.re2.effects.launch(index, motion);
        }
        if let (Some(index), Some(turn)) = (index, call.turn) {
            game.re2.effects.turn(index, turn);
        }
        if let (Some(index), Some(generation)) = (index, call.generation) {
            game.re2.effects.set_generation(index, generation);
        }
    }
}

/// What the player's tick asked of the effects and the slots: the shot's
/// `Esp_call`s, and what it found goes to who it hit.
pub fn take_hit(game: &mut GameState) {
    for sound in std::mem::take(&mut game.re2.player.sounds) {
        if let Some(id) = crate::se2::SoundId::decode(sound.word) {
            game.re2
                .sounds
                .push(crate::scd2::host::SoundRequest::new(id, sound.pos));
        }
    }
    let calls = std::mem::take(&mut game.re2.player.effects);
    esp_calls(game, calls, crate::esp2::Body::Player);
    take_slash(game);
    let Some(hit) = game.re2.player.hit.take() else {
        return;
    };
    let from = game.entities[0].pos;
    let Some(character) = game
        .re2
        .characters
        .0
        .get_mut(hit.slot)
        .and_then(Option::as_mut)
    else {
        return;
    };
    if let Some(mut zombie) = character.zombie.take() {
        crate::zombie2::take_hit(character, &mut zombie, &hit, from);
        character.zombie = Some(zombie);
    }
}

/// What the knife's search did to the bodies it tested and hit.
fn take_slash(game: &mut GameState) {
    use crate::weapon2::BlastEffect;
    let re2 = &mut game.re2;
    let slash = std::mem::take(&mut re2.player.slash);
    for mut effect in slash.effects {
        let slot = match &effect {
            BlastEffect::Tested(slot) => *slot,
            BlastEffect::Hit(hit) => hit.slot,
        };
        let Some(character) = re2.characters.0.get_mut(slot).and_then(Option::as_mut) else {
            continue;
        };
        let Some(mut zombie) = character.zombie.take() else {
            continue;
        };
        if let BlastEffect::Hit(hit) = &mut effect
            && slash.low
            && zombie.floor == re2.player.floor
        {
            hit.damage_no = 0;
        }
        crate::zombie2::take_blast(character, &mut zombie, &effect);
        character.zombie = Some(zombie);
    }
}

/// What the partner's shot (`Aida_mv05_w1_t2`'s `Weapon_at_ck`) does to
/// the body it found, there and then, before the enemy slots run. `from`
/// is where she stands.
fn partner_hit(game: &mut GameState, hit: &crate::weapon2::Hit, from: [i32; 3]) {
    let Some(character) = game
        .re2
        .characters
        .0
        .get_mut(hit.slot)
        .and_then(Option::as_mut)
    else {
        return;
    };
    if let Some(mut zombie) = character.zombie.take() {
        crate::zombie2::take_hit(character, &mut zombie, hit, from);
        character.zombie = Some(zombie);
    }
}

/// Where each room object's twinkle sits on it now (`Sce_kirakira_set`'s
/// point on the object's matrix), for the twinkles that follow their object.
pub(crate) fn twinkle_points(game: &GameState) -> Vec<Option<[i16; 3]>> {
    game.objects
        .records
        .iter()
        .map(|record| crate::objects::twinkle(record).map(|(_, at)| at))
        .collect()
}

/// Each room object's `Work_m` (`+0x54`), by slot, for the effects started on
/// one ([`crate::objects::ObjectRecord::work_m`]).
pub(crate) fn object_worlds(game: &GameState) -> Vec<player2::Matrix> {
    let records = game.objects.records.iter();
    records.map(|record| record.work_m).collect()
}

/// The water areas (`aot_set` kind 7) in `aot_table`'s order, for `Water_ck`.
pub(crate) fn water_areas(game: &GameState) -> Vec<crate::zombie2::WaterArea> {
    game.room_actions
        .iter()
        .enumerate()
        .filter_map(|(slot, action)| {
            let action = action.as_ref()?;
            (action.sce == crate::scd2::host::SCE_WATER).then(|| crate::zombie2::WaterArea {
                zone: action.zone,
                quad: game.re2.gates.get(slot).and_then(|gate| gate.quad),
                level: i16::from_le_bytes([action.params[0], action.params[1]]),
            })
        })
        .collect()
}

/// Where `player_work[index]` stands, for a script's `Sce_free3` and `Sce_85`.
pub(crate) fn body_of(game: &GameState, index: i16) -> Option<[i32; 3]> {
    let slot = match index {
        0 => return Some(game.entities[0].pos),
        1 => SPLAYER_SLOT,
        _ => usize::try_from(i32::from(index) - 2).ok()?,
    };
    let character = game.re2.characters.0.get(slot)?.as_deref()?;
    Some(character.body.pos)
}

/// The end of `FUN_00459ef0`'s grab: the body named goes to `FUN_004f6800` on
/// the zombie's own clips, from the zombie's base.
fn grab(game: &mut GameState, index: i16, base: [i16; 3], model: &Emd) {
    let slot = match index {
        1 => SPLAYER_SLOT,
        _ => match usize::try_from(i32::from(index) - 2) {
            Ok(slot) => slot,
            Err(_) => return,
        },
    };
    let (Some(Some(character)), Some(bank)) =
        (game.re2.characters.0.get_mut(slot), model.banks.get(1))
    else {
        return;
    };
    character.work.base = base;
    character.work.routine = [player2::MODE_SCENARIO, 0x20, 0, 0];
    character.be_flg |= crate::zombie2::BE_HOLDING;
    character.held_bank = Some(std::sync::Arc::new(crate::game::PlayerDamageBank {
        keyframes: std::sync::Arc::new(bank.keyframes.clone()),
        clips: std::sync::Arc::new(bank.clips.clone()),
    }));
}

/// `Sce_espr_on`'s `Esp_call`s on someone's matrix: what the scripts just asked.
pub(crate) fn run_esprs(
    game: &mut GameState,
    room: &RoomState,
    pack: &Pack,
    npc_models: &mut EntityModelCache,
    player_parts: &[(usize, player2::Matrix)],
) {
    let pending = std::mem::take(&mut game.re2.pending_esprs);
    let count = pending.len();
    // What each call made, and how many calls the pass had asked for when a
    // kill took it: it goes then, so the calls after it find its slots free.
    let mut made: Vec<(Vec<usize>, Option<usize>)> = Vec::new();
    for (index, pending) in pending.into_iter().enumerate() {
        kill_made(&mut game.re2.effects, &made, index);
        let args = (room, pack, &mut *npc_models, player_parts);
        let first = run_espr(game, args, pending.call, pending.matrix, pending.root);
        let slots = first.map_or(Vec::new(), |first| game.re2.effects.made_by(first));
        made.push((slots, pending.killed_at));
    }
    kill_made(&mut game.re2.effects, &made, count);
}

/// The kills of [`run_esprs`]'s calls that came when `asked` were waiting.
fn kill_made(
    effects: &mut crate::esp2::Effects,
    made: &[(Vec<usize>, Option<usize>)],
    asked: usize,
) {
    for (slots, killed_at) in made {
        if *killed_at == Some(asked) {
            effects.kill_slots(slots);
        }
    }
}

/// One of [`run_esprs`]'s calls: the first slot it made.
fn run_espr(
    game: &mut GameState,
    (room, pack, npc_models, player_parts): (
        &RoomState,
        &Pack,
        &mut EntityModelCache,
        &[(usize, player2::Matrix)],
    ),
    call: EsprCall,
    matrix: Option<crate::scd2::host::EsprMatrix>,
    root: Option<player2::Matrix>,
) -> Option<usize> {
    let scenario = game.id.player_flag & 1;
    {
        // The world's and an object's, which waited behind a character's.
        let matrix = match matrix {
            None => return game.re2.effects.call_placed(call),
            Some(crate::scd2::host::EsprMatrix {
                object: Some(object),
                ..
            }) => {
                let world = root?;
                return game.re2.effects.call_placed_on_object(call, object, world);
            }
            Some(matrix) => matrix,
        };
        let world = match matrix.slot {
            None => matrix.part.and_then(|part| {
                player_parts
                    .iter()
                    .find(|(at, _)| *at == part)
                    .map(|(_, world)| *world)
            }),
            Some(slot) => game
                .re2
                .characters
                .0
                .get_mut(slot)
                .and_then(Option::take)
                .map(|mut character| {
                    // `Workm` is the last draw's, where the body stood
                    // then: a `pos_set` earlier in the pass hasn't moved it.
                    let drawn = matrix.part.and_then(|part| match &character.zombie {
                        Some(zombie) => zombie.drawn_part(part),
                        None => character.work.workm(part),
                    });
                    let model = match drawn {
                        Some(_) => None,
                        None => npc_models.get(pack, character.model, scenario),
                    };
                    let world = model.zip(matrix.part).and_then(|(model, part)| {
                        let held = character.held_bank.clone();
                        let tick = tick_of(
                            room,
                            game,
                            &character,
                            slot,
                            &model,
                            held.as_deref(),
                            &[],
                            false,
                        );
                        let character = &mut *character;
                        player2::part_world(&mut character.work, &mut character.body, &tick, part)
                    });
                    let root = (character.body.pos, character.body.angle);
                    game.re2.characters.0[slot] = Some(character);
                    drawn
                        .or(world)
                        .unwrap_or_else(|| root_matrix(root.0, root.1))
                }),
        };
        // A body's `M` as the opcode read it, not where the pass left it.
        let world = root.or(world).unwrap_or_else(|| {
            let player = &game.entities[0];
            root_matrix(player.pos, player.angle)
        });
        // The slot keeps the pointer to the part's `Workm` or the body's `M`,
        // and one that follows it reads this tick's draw.
        let body = match matrix.slot {
            None => crate::esp2::Body::Player,
            Some(crate::scd2::host::SPLAYER_SLOT) => crate::esp2::Body::Partner,
            Some(slot) => crate::esp2::Body::Enemy(slot as u8),
        };
        let anchor = crate::esp2::Anchor {
            body,
            part: matrix.part.map_or(crate::esp2::OWN_M, |part| part as u8),
        };
        game.re2.effects.call_placed_on_part(call, anchor, world)
    }
}

pub(crate) fn root_matrix(pos: [i32; 3], angle: u16) -> player2::Matrix {
    player2::Matrix {
        m: player2::rot_matrix([0, angle as i16, 0]),
        t: pos,
    }
}

/// A body's own `M` before its draw: where it is now, turned as the last
/// draw's `RotMatrix` left it.
pub(crate) fn own_matrix(character: &Character) -> player2::Matrix {
    let work = &character.work;
    let last = character
        .zombie
        .as_ref()
        .and_then(crate::zombie2::Zombie::last_turn);
    player2::Matrix {
        m: last
            .or(work.drawn_turn)
            .unwrap_or_else(|| work.body_rotation(character.body.angle)),
        t: character.body.pos,
    }
}

/// `FUN_004f6800`'s `Esp_call`s on the `Workm` of the head (part 8) of the
/// character in `slot`, on the `Rnd` it had no hold of.
fn sce_blood(game: &mut GameState, character: &mut Character, slot: usize) {
    const HEAD: u8 = 8;
    let Some(spray) = character.work.sce_blood.take() else {
        return;
    };
    let head = (character.work.drawn_parts.get(usize::from(HEAD)).copied()).flatten();
    let rnd = &mut game.re2.rnd;
    let drop = |size, dir| player2::EffectCall {
        kind: 0,
        row: 0,
        size,
        dir,
        at: character.body.pos.map(|v| v as i16),
        on: head.map(|matrix| (HEAD, matrix, [0; 3])),
        motion: None,
        turn: None,
        generation: None,
    };
    let dir = i16::from(rnd.draw()) << 4;
    let calls = if spray {
        vec![drop(0x1000, dir), drop(0x1400, i16::from(rnd.draw()) << 4)]
    } else {
        vec![drop(u16::from(rnd.draw()) * 8 + 0x400, dir)]
    };
    esp_calls(game, calls, spl_body(slot));
}

/// Whose parts an effect of a character `_Spl` runs in `slot` is on.
fn spl_body(slot: usize) -> crate::esp2::Body {
    match slot {
        SPLAYER_SLOT => crate::esp2::Body::Partner,
        slot => crate::esp2::Body::Enemy(slot as u8),
    }
}

/// `Game_loop`'s call of `Em_Zombie`, with its view of the rest of the game.
/// It gives back the slots `Set_enemy_work` gave out whose routine runs at
/// once (`Spawn::run_now`).
#[allow(clippy::too_many_arguments)]
#[must_use]
fn run_zombie(
    game: &mut GameState,
    room: &RoomState,
    pack: &Pack,
    lua: Option<&mut crate::enemy::LuaEnemyHost>,
    character: &mut Character,
    zombie: &mut crate::zombie2::Zombie,
    slot: usize,
    model: &Emd,
    loading: bool,
    pending_place: bool,
) -> Vec<usize> {
    let records = game.objects.records.clone();
    let tick = tick_of(
        room,
        game,
        character,
        slot,
        model,
        None,
        &records,
        pending_place,
    );
    zombie.parts_num = parts_num(model);
    let (player, player_angle) = player_at(game, pending_place);
    let scene_target = body_of(game, character.work.sce_free[3]).unwrap_or(character.body.pos);
    let mut bodies = vec![crate::zombie2::Oba {
        slot: crate::zombie2::PLAYER_BODY,
        be_flg: game.re2.player.be_flg,
        atd: game
            .re2
            .player
            .atd
            .unwrap_or_else(|| unplaced_player_atd(game)),
        pos: player,
    }];
    bodies.extend(slot_bodies(game));
    let sca = room
        .sca
        .as_ref()
        .map_or(&[][..], |sca| sca.records.as_slice());
    let partner = game
        .re2
        .characters
        .0
        .get(SPLAYER_SLOT)
        .is_some_and(|other| other.as_deref().is_some_and(|other| other.be_flg & 1 != 0));
    let root_target = zombie_root_target(game, room, character, pending_place);
    let splayer = splayer_work(&game.re2);
    let stopped = game.re2.character_stopped(slot);
    let easy = game.re2.flag(0, FG_SYSTEM_EASY);
    let difficulty = game.re2.difficulty();
    let enemies = game.re2.enemies;
    let noise = game.re2.player.noise;
    let player_floor = game.re2.player.floor;
    let player_neck = game.re2.player.neck.position;
    let origin = game.origin();
    let xa_stage = origin.re2_stage();
    let room_code = origin.re2_room_code();
    let player_id = game.re2.pl_id;
    let weapon = game.re2_weapon().id;
    let loaded = game.re2_weapon().loaded;
    let endless = game.re2_weapon().endless_flag();
    let common_a4 = game.re2.flag(FG_COMMON, FG_COMMON_LICKER);
    let claire = game.re2.flag(
        crate::scd2::host::STATUS_BANK,
        crate::scd2::host::STATUS_PLAYER,
    );
    let water = if matches!(
        character.id,
        crate::zombie2::SPIDER_ID | crate::zombie2::YOUNG_ID
    ) {
        water_areas(game)
    } else {
        Vec::new()
    };
    let alligator = character.id == crate::zombie2::ALLIGATOR_ID;
    // `scd_var_cut` (the alligator's tests at `0x469D94` and `0x469EE4`),
    // not the live cut a zone may have moved this tick.
    let camera_cut = game.re2.scd_var_cut();
    let objects = if alligator {
        game.objects
            .records
            .iter()
            .map(|object| crate::zombie2::RoomObject {
                pos: object.pos,
                rotation: object.rotation,
                parent: object.super_parent,
                work_m: object.work_m,
                blown_up: object.blown_up.is_some(),
            })
            .collect()
    } else {
        Vec::new()
    };
    let re2 = &mut game.re2;
    // The alligator's scene flags, an ivy shut in until flag 4:95 lets it
    // out (state 11, `0x486ee0`), the Super Tyrant's test of the rocket
    // launcher held up (`fg_status`'s `0x40000`), a giant spider's of Extreme
    // Battle (`fg_system`'s `0x1000000`), and a larva's of `fg_room`'s 31
    // (`0x4b0710`).
    let reads_flags = alligator
        || matches!(
            character.id,
            crate::zombie2::IVY_ID
                | crate::zombie2::POISON_IVY_ID
                | crate::zombie2::TYRANT_ID
                | crate::zombie2::SPIDER_ID
                | crate::zombie2::LARVA_ID
        );
    let banks = if reads_flags {
        re2.banks.to_vec()
    } else {
        Vec::new()
    };
    let key_trg = re2.key_trg;
    // `Key` as the enemies before this one left it.
    let key = (re2.key | re2.player.key_or) & !re2.player.key_clear;
    let root_stack = re2.root_stack;
    let gacha = key_trg & 0x34F != 0;
    let same_id = re2
        .characters
        .0
        .iter()
        .flatten()
        .filter(|other| other.be_flg & 1 != 0 && other.id == character.id)
        .count() as u8;
    let parent = zombie
        .parent
        .and_then(|parent| re2.characters.0.get(usize::from(parent))?.as_deref())
        .and_then(|parent| {
            let z = parent.zombie.as_ref()?;
            Some(crate::zombie2::ParentView {
                ground: parent.work.ground,
                vars: z.vars(),
                pos: parent.body.pos,
                angle: parent.body.angle,
                life: z.life,
                kind: parent.work.kind,
                routine: parent.work.routine,
                parts: z.parts.clone(),
                rotations: z.rotations.clone(),
                be_flg: parent.be_flg,
            })
        });
    let hung_on = zombie
        .hung
        .and_then(|hung| hung_on(&re2.characters.0, slot, hung));
    // The G embryo rides on `enemy_work[0]` (Ben in 301): its parts as the
    // last frame's `Joint_trans2` left them (Ben has moved this tick), and
    // its facing now.
    let rides_work0 = matches!(
        character.id,
        crate::zombie2::EMBRYO_ID | crate::zombie2::G5_ARM_ID
    );
    let work0 = (rides_work0 && slot != 0)
        .then(|| re2.characters.0.first().and_then(Option::as_deref))
        .flatten()
        .map(|other| crate::zombie2::Work0View {
            parts: other.work.drawn_parts.clone(),
            angle: other.body.angle,
            pos: other.body.pos,
            life: other.zombie.as_ref().map_or(0, |zombie| zombie.life),
        });
    let works = (0..SPLAYER_SLOT)
        .map(|other| {
            if other == slot {
                return (other, Some(character.id), character.be_flg & 1 != 0);
            }
            match re2.characters.0.get(other).and_then(Option::as_deref) {
                Some(other_character) => (
                    other,
                    Some(other_character.id),
                    other_character.be_flg & 1 != 0,
                ),
                None => (other, None, false),
            }
        })
        .collect();
    let effects = &mut re2.effects;
    let player_life = &mut game.entities[0].health;
    let mut world = crate::zombie2::World {
        slot,
        same_id,
        room_enemy: &mut re2.room_enemy,
        vine_hits: &mut re2.vine_hits,
        turn_player: None,
        pl: &mut re2.player,
        player_angle,
        player_life,
        gacha,
        key_trg,
        pad_trg: game.pad_repeat.trigger,
        key,
        player_id,
        knocks: Vec::new(),
        player,
        player_neck,
        player_floor,
        noise: u16::from(noise),
        rnd: &mut re2.rnd,
        partner,
        easy,
        difficulty,
        enemies,
        stopped,
        bodies: &bodies,
        guides: &room.guides,
        guides_past: &room.guides_past,
        root_stack,
        sca,
        effects,
        weapon,
        claire,
        kin: Vec::new(),
        tongue_owner: &mut re2.tongue_owner,
        tongue_weights: &mut re2.tongue_weights,
        em2d_groan: &mut re2.em2d_groan,
        swarm: &mut re2.swarm,
        common_a4,
        shown_cut: (re2.view_cut).unwrap_or(usize::from(re2.shown_cut)),
        draw_buffer: re2.draw_buffer,
        room_code,
        player_moved: false,
        player_lifted: false,
        key_or: 0,
        key_clear: 0,
        loaded,
        endless,
        xa: None,
        status_or: 0,
        scene_target,
        pack,
        lua,
        parent,
        hung_on,
        work0,
        work0_routines: None,
        slot_writes: Vec::new(),
        works,
        spawns: Vec::new(),
        freed: Vec::new(),
        killed: false,
        kills: 0,
        water,
        banks,
        flag_ops: Vec::new(),
        status_and_not: 0,
        slow_frames: None,
        cut: None,
        cut_load: false,
        lights: Vec::new(),
        objects,
        sub1: false,
        camera_cut,
        hidden_objects: Vec::new(),
        root_target,
        l_spl: character.l_spl,
        dir_spl: character.dir_spl,
        splayer: splayer.clone(),
    };
    crate::zombie2::em_zombie(character, zombie, &tick, &mut world);
    let spawns = std::mem::take(&mut world.spawns);
    let freed = std::mem::take(&mut world.freed);
    let killed = world.killed;
    let kills = world.kills;
    let moved = world.player_moved.then_some(world.player);
    let lifted = world.player_lifted;
    let (key_or, key_clear) = (world.key_or, world.key_clear);
    let xa = world.xa;
    let status_or = world.status_or;
    let status_and_not = world.status_and_not;
    let flag_ops = std::mem::take(&mut world.flag_ops);
    let cut = world.cut;
    let cut_load = world.cut_load;
    let slow_frames = world.slow_frames;
    let lights = std::mem::take(&mut world.lights);
    let sub1 = world.sub1;
    let objects = std::mem::take(&mut world.objects);
    let hidden_objects = std::mem::take(&mut world.hidden_objects);
    let knocks = std::mem::take(&mut world.knocks);
    let kin = std::mem::take(&mut world.kin);
    let work0_routines = world.work0_routines.take();
    let slot_writes = std::mem::take(&mut world.slot_writes);
    let splayer_now = world.splayer.take();
    if let Some(angle) = world.turn_player {
        re2.player.turn_to = Some(angle);
    }
    if let Some([x, y, z]) = moved {
        game.entities[0].pos[0] = x;
        game.entities[0].pos[2] = z;
        re2.player.move_to = Some([x, z]);
        if lifted {
            game.entities[0].pos[1] = y;
            re2.player.lift_to = Some(y);
        }
    }
    re2.player.key_or = (re2.player.key_or | key_or) & !key_clear;
    re2.player.key_clear = (re2.player.key_clear | key_clear) & !key_or;
    if let Some(no) = xa {
        re2.xa_play(xa_stage, no);
    }
    for bit in (0..32u8).filter(|bit| status_or & (0x8000_0000u32 >> bit) != 0) {
        re2.set_flag(crate::scd2::host::STATUS_BANK, bit, 1);
    }
    for bit in (0..32u8).filter(|bit| status_and_not & (0x8000_0000u32 >> bit) != 0) {
        re2.set_flag(crate::scd2::host::STATUS_BANK, bit, 0);
    }
    for (bank, index, op) in flag_ops {
        re2.set_flag(bank, index, op);
    }
    re2.slow_frames = slow_frames.unwrap_or(re2.slow_frames);
    re2.kills = re2.kills.wrapping_add(kills);
    // The alligator moves the gas tank it bites and takes it in its jaws
    // (`FUN_004697f0`).
    for (record, object) in game.objects.records.iter_mut().zip(objects) {
        record.pos = object.pos;
        record.rotation = object.rotation;
        if record.super_parent != object.parent {
            record.set_super_parent(object.parent);
        }
        if object.blown_up && record.blown_up.is_none() {
            record.blown_up = Some(crate::objects::BlownUp::default());
        }
    }
    // The alligator's `DAT_0098a814 = 0`: the tank's whole `Be_flg` goes.
    for index in hidden_objects {
        if let Some(record) = game.objects.record_mut(index) {
            record.be_flg = 0;
            record.sync_active_from_be_flg();
        }
    }
    if let Some(cut) = cut {
        // `Cut_change`: the cut changes, and the zones carry on from it.
        game.set_camera_cut(usize::from(cut & 0x7F));
    }
    // `Bg_loadPC` moves `scd_var_cut` between two ticks, so the first frame
    // of a cut has the light its enemy wrote there on that tick. The live
    // cut is on screen a tick sooner here.
    let live = game.camera.current_cut as u8;
    let cuts = [Some(camera_cut), (live != camera_cut).then_some(live)];
    for cut in cuts.into_iter().flatten() {
        let edits = lights
            .iter()
            .map(|&(index, change)| crate::scd2::host::CutEdit::Light { cut, index, change });
        game.re2.pending_cuts.extend(edits);
    }
    if cut_load {
        game.re2.bg_load = true;
    }
    if let Some(now) = splayer_now.filter(|now| Some(now) != splayer.as_ref()) {
        put_splayer_work(&mut game.re2, &now);
    }
    // `fg_status`'s `0x100` is the camera's lock, which `Cut_check` obeys.
    if status_or & 0x100 != 0 {
        game.camera.locked = true;
    } else if status_and_not & 0x100 != 0 {
        game.camera.locked = false;
    }
    let re2 = &mut game.re2;
    for call in &kin {
        for other in re2.characters.0.iter_mut().flatten() {
            if other.id == character.id
                && let Some(other) = other.zombie.as_mut()
            {
                other.hear(call);
            }
        }
    }
    if killed {
        re2.enemies = re2.enemies.wrapping_sub(1);
    }
    // A work the script took out of play outright: it counts out of the room
    // (`Set_enemy_work` counts a taken one back in).
    for freed in freed {
        if let Some(other) = re2.characters.0.get_mut(freed).and_then(Option::as_mut) {
            other.be_flg = 0;
            re2.enemies = re2.enemies.wrapping_sub(1);
        }
    }
    if let Some(routines) = work0_routines {
        // `enemy_work[0]`, which is this work when it runs in slot 0.
        let work0 = if slot == 0 {
            Some(&mut character.work)
        } else {
            re2.characters
                .0
                .first_mut()
                .and_then(Option::as_mut)
                .map(|other| &mut other.work)
        };
        if let Some(work0) = work0 {
            work0.routine[..3].copy_from_slice(&routines);
        }
    }
    for write in slot_writes {
        if write.slot() == slot {
            write.apply(&mut character.be_flg, &mut character.work, zombie);
        } else if let Some(other) = re2
            .characters
            .0
            .get_mut(write.slot())
            .and_then(Option::as_deref_mut)
        {
            let Character {
                work,
                zombie,
                be_flg,
                ..
            } = other;
            if let Some(zombie) = zombie.as_mut() {
                write.apply(be_flg, work, zombie);
            }
        }
    }
    if loading && let Some(licker) = zombie.licker.as_mut() {
        licker.not_drawn();
    }
    let mut run_now = Vec::new();
    // The room's own name, as a setup gives it.
    let room = u16::from(game.id.stage) << 8 | u16::from(game.id.room);
    for mut spawn in spawns {
        if spawn.run_now {
            run_now.push(spawn.slot);
        }
        let mut held = crate::heap2::Held::default();
        if !spawn.reused {
            held = game.re2_heap.grow(spawn.slot, spawn.id, slot, loading);
            // Under what its maker writes in it.
            let given = &mut game.re2_enemy_vars;
            let given = crate::scd2::host::take_enemy_vars(given, room, spawn.slot);
            let vars = crate::zombie2::vine_held_vars(spawn.id, held.vine_turn)
                .chain(crate::zombie2::held_vars(spawn.id, &held))
                .chain(given);
            spawn.vars.splice(0..0, vars);
        }
        let given = (
            &mut game.re2_enemy_dest,
            &mut game.re2_enemy_speed,
            &mut game.re2_enemy_spl,
        );
        spawn_on_memory(re2, character, slot, spawn, loading, room, held, given);
    }
    if player2::is_held(&re2.player)
        && re2.player.held_by == Some(slot)
        && re2.player.routine[2] == 0
        && let Some(bank) = model.banks.get(1)
    {
        game.player_damage = Some(std::sync::Arc::new(crate::game::PlayerDamageBank {
            keyframes: std::sync::Arc::new(bank.keyframes.clone()),
            clips: std::sync::Arc::new(bank.clips.clone()),
        }));
    }
    if sub1 && let Some(bank) = model.banks.get(1) {
        game.player_damage = Some(std::sync::Arc::new(crate::game::PlayerDamageBank {
            keyframes: std::sync::Arc::new(bank.keyframes.clone()),
            clips: std::sync::Arc::new(bank.clips.clone()),
        }));
    }
    if let Some(base) = zombie.grabbed.take() {
        grab(game, character.work.sce_free[3], base, model);
    }
    let mine = character.body.angle;
    for (other, sound) in knocks.into_iter().rev() {
        let other = usize::from(other);
        // `Cdir_ck`.
        let behind = game.re2.characters.0.get(other).is_some_and(|target| {
            target.as_deref().is_some_and(|target| {
                target.body.angle.wrapping_sub(mine).wrapping_add(0x400) & 0xFFF < 0x800
            })
        });
        // The knock's sound is among the tick's others, where it was called.
        if !knock(game, other, behind) {
            zombie.sounds.remove(sound);
        }
    }
    let re2 = &mut game.re2;
    if std::mem::take(&mut zombie.died) && zombie.dead_flag != NO_ENEMY_FLAG {
        let bank = re2.enemy_flag_bank(origin.re2_stage());
        re2.set_flag(bank, zombie.dead_flag, 1);
    }
    // `Snd_se_enem`, always in 3D.
    let enemy_sound = |slot: u8| crate::se2::SoundId::decode(3 << 24 | u32::from(slot) << 16 | 1);
    // Each pans from where the body was at its call, before the tick's pushes.
    for (sound, pos) in zombie.sounds.drain(..) {
        if let Some(id) = enemy_sound(sound) {
            re2.sounds
                .push(crate::scd2::host::SoundRequest::enemy(id, pos));
        }
    }
    for (word, pos) in zombie.se_on.drain(..) {
        if let Some(id) = crate::se2::SoundId::decode(word) {
            re2.sounds
                .push(crate::scd2::host::SoundRequest::new(id, pos));
        }
    }
    run_now
}

/// The routine's run on each work `Set_enemy_work` gave out that runs at once,
/// in the order they were given.
fn run_spawned(
    game: &mut GameState,
    room: &RoomState,
    pack: &Pack,
    npc_models: &mut EntityModelCache,
    mut lua: Option<&mut crate::enemy::LuaEnemyHost>,
    slots: Vec<usize>,
) {
    let scenario = game.id.player_flag & 1;
    for slot in slots {
        let Some(mut character) = game.re2.characters.0.get_mut(slot).and_then(Option::take) else {
            continue;
        };
        if let Some(mut zombie) = character.zombie.take() {
            if let Some(model) = npc_models.get(pack, character.model, scenario) {
                // It sends nothing on itself.
                let _ = run_zombie(
                    game,
                    room,
                    pack,
                    lua.as_deref_mut(),
                    &mut character,
                    &mut zombie,
                    slot,
                    &model,
                    false,
                    false,
                );
            }
            character.zombie = Some(zombie);
        }
        game.re2.characters.0[slot] = Some(character);
    }
}

/// What a setup script gives the works of a room's slots.
type Given<T> = Vec<(u16, usize, T)>;

/// A setup script's `Dest`s, speeds, and `L_spl`s with their `Dir_spl`s.
type GivenWords<'a> = (
    &'a mut Given<[i16; 2]>,
    &'a mut Given<[i16; 3]>,
    &'a mut Given<(u32, u16)>,
);

/// A setup script's words for the enemy work in `slot` of `room`, used once.
fn take_given<T>(given: &mut Given<T>, room: u16, slot: usize) -> Option<T> {
    let index = given.iter().position(|&(r, s, _)| (r, s) == (room, slot))?;
    Some(given.remove(index).2)
}

/// [`set_enemy_work`], and what the new work's memory held: it is put at
/// `Mem_top` with neither its `Dest` nor its speeds set, as `Sce_em_set`
/// doesn't, so they are what was there (`held`, where it's known) or what a
/// setup script hands over (`given`) for its slot in `room`. A dead work taken
/// back stays where it is, with its own.
#[allow(clippy::too_many_arguments)]
fn spawn_on_memory(
    re2: &mut crate::scd2::host::Re2State,
    parent: &Character,
    parent_slot: usize,
    spawn: crate::zombie2::Spawn,
    loading: bool,
    room: u16,
    held: crate::heap2::Held,
    given: GivenWords<'_>,
) {
    let (slot, reused) = (spawn.slot, spawn.reused);
    set_enemy_work(re2, parent, parent_slot, spawn, loading);
    if reused {
        return;
    }
    let dest = take_given(given.0, room, slot).or(held.dest);
    let spd = take_given(given.1, room, slot);
    let (l_spl, dir_spl) = take_given(given.2, room, slot).unwrap_or((
        held.l_spl.unwrap_or_default(),
        held.dir_spl.unwrap_or_default(),
    ));
    if let Some(new) = re2.characters.0.get_mut(slot).and_then(Option::as_mut) {
        new.work.dest = dest.unwrap_or(new.work.dest);
        new.work.spd = spd.unwrap_or(held.speed_over(new.work.spd));
        // The last of its id's aren't copied.
        (new.l_spl, new.dir_spl) = (l_spl, dir_spl);
    }
}

/// What `Set_enemy_work` leaves in the work it gave `spawn`: a dead one of the
/// id back in play, or a copy of the last of the id. `parent` is the script's
/// own work, which it runs from (`pEnemy_ptr`).
fn set_enemy_work(
    re2: &mut crate::scd2::host::Re2State,
    parent: &Character,
    parent_slot: usize,
    spawn: crate::zombie2::Spawn,
    loading: bool,
) {
    re2.enemies = re2.enemies.wrapping_add(1);
    let characters = &mut re2.characters.0;
    characters.resize_with(crate::scd2::host::CHARACTER_SLOTS, || None);
    let template = (0..SPLAYER_SLOT)
        .rev()
        .find_map(|other| {
            if other == parent_slot {
                return (parent.id == spawn.id).then_some(parent);
            }
            characters[other]
                .as_deref()
                .filter(|other| other.id == spawn.id)
        })
        .cloned();
    let Some(template) = template else {
        return;
    };
    let mut character = if spawn.reused {
        match characters[spawn.slot].take() {
            Some(mut character) => {
                character.be_flg |= 1;
                character.work.routine = [0; 4];
                // `Init_Parts_work` (`0x4C1500`): every part back in play
                // (`Be_flg` 1, so drawn too) and unlit, whatever the work's
                // last life left them.
                character.work.hidden_parts = 0;
                character.work.unseen_parts = 0;
                character.work.own_view_parts = 0;
                character.work.own_light_parts = 0;
                character.work.part_rgb = [player2::DEFAULT_PART_RGB; 32];
                character.work.added_parts = 0;
                character.work.held_turns.clear();
                character.work.lean = [0; 3];
                character.kage = None;
                // Its `M`s are the identity, and no joint is turned.
                if let Some(parts) = &mut character.work.jseq2 {
                    parts.clear();
                }
                character.work.neck.turn = [0; 2];
                // The init that follows gives the head its rate and limit.
                character.work.neck.fixed = false;
                if let Some(turn) = &mut character.work.neck.turn_two {
                    *turn = 0;
                }
                character.work.parts_restarted = true;
                if let Some(zombie) = character.zombie.as_mut() {
                    zombie.start_parts_again();
                }
                *character
            }
            None => return,
        }
    } else {
        let mut character = template;
        let model = character.zombie.take();
        let mut work = player2::Work::default();
        work.routine = [0; 4];
        work.kind = character.work.kind;
        work.floor = character.work.floor;
        work.ground = character.work.ground;
        if spawn.id == crate::zombie2::YOUNG_ID {
            // The original doesn't write `Water`: a new young has what its
            // memory held until the areas set it, which isn't followed.
            work.water = character.work.water;
        }
        character.work = work;
        character.body.angle = 0;
        character.be_flg = 1;
        let floor = model.as_ref().map_or(0, |z| z.floor);
        let model_type = model.as_ref().map_or(0, |z| z.model_type);
        let mut zombie = crate::zombie2::spawned(spawn.slot as u8, floor, model_type);
        if let Some(model) = &model {
            zombie.link_parts(model);
            // The copy's box, where the last of the id's stands, until its init.
            if !model.no_oba {
                zombie.atd = model.atd;
            }
        }
        zombie.set_sight_turn(re2.enemies & 7);
        character.zombie = Some(zombie);
        character
    };
    // Either way every part is at rest, which a first clip that blends (a
    // young spider's) starts from.
    character.body.anim.set_applied_pose(None);
    character.work.spawned = true;
    character.work.rest_turns.clear();
    // `Em_init_move`'s pass goes up the slots once, after the partner's work
    // (`0x4DF1B0`): a work grown under its maker's has missed it, and starts
    // in the first live tick.
    character.with_room = loading && (parent_slot == SPLAYER_SLOT || spawn.slot > parent_slot);
    character.work.kind = spawn.kind;
    character.kind = spawn.kind;
    character.be_flg |= spawn.be_flg;
    if let Some(floor) = spawn.floor {
        character.work.floor = floor;
        if let Some(zombie) = character.zombie.as_mut() {
            zombie.floor = floor;
        }
    }
    if let Some((pos, angle)) = spawn.place {
        character.body.pos = pos;
        character.body.angle = angle;
        character.body.collision_mirror = [pos[0], pos[2]];
    }
    if let Some(zombie) = character.zombie.as_mut() {
        zombie.parent = Some(parent_slot as u8);
        for (index, value) in spawn.vars {
            zombie.set_var(index, value);
        }
    }
    characters[spawn.slot] = Some(Box::new(character));
}

/// The player's `Atd[0]` width, `At_w` and `W`, by `pPl.Id`: `Player_set`'s
/// 450, which `Pl_init` makes 350 for Claire's bodies and Ada and 250 for
/// Sherry, as it does the radius the room's collision pushes with.
pub fn player_width(id: u8) -> u16 {
    crate::sca::player_radius(id) as u16
}
/// The player's `At_h`, and how far its box's `Ofs_y` lifts it, as
/// `Player_set` (0x4D93A0) leaves them.
pub const PLAYER_HEIGHT: u16 = 0x5FA;
/// `Pl_init` (0x4D9940) lowers the box of Claire's bodies and Sherry (ids 1, 3,
/// 5, 7, 9 and 0xE) to an `At_h` and `Ofs_y` of 0x546, and id 0xF's to 0x32A.
/// `Oba_ck_hit` (0x4CC150) reads it: a crow flying low over Claire (room 109)
/// clears her head where it would touch Leon's.
pub fn player_height(id: u8) -> u16 {
    match id {
        1 | 3 | 5 | 7 | 9 | 0xE => 0x546,
        0xF => 0x32A,
        _ => PLAYER_HEIGHT,
    }
}
/// `fg_system`'s `0x20`, easy mode's bit.
const FG_SYSTEM_EASY: u8 = 26;
/// `fg_common`'s `0xa4`, which `Em22_Init` reads.
const FG_COMMON: u8 = 4;
const FG_COMMON_LICKER: u8 = 0xA4;

/// The mask `Game_loop` finds a body's `Ground` with, `Sc_id << 8`:
/// `Sce_em_set` gives every id from 0x40 the player's 0x80 and the ones below
/// 4, and nothing changes it. (`FUN_0046f0c0`'s 8 for the giant spider is in
/// `+0x221`, a field of its own.)
pub fn ground_mask(id: u8) -> u16 {
    match id {
        0x40.. => crate::sca::PLAYER_MASK,
        _ => crate::zombie2::MASK,
    }
}

/// `Sca_ck_em`'s mask: the children's is lower, and a zombie's its own.
pub fn sca_mask(id: u8) -> u16 {
    if (0x10..=0x22).contains(&id) || id == 0x24 {
        crate::zombie2::MASK
    } else if matches!(id, 0x45 | 0x4F) {
        crate::sca::CHARACTER_MASK_LOW
    } else {
        crate::sca::CHARACTER_MASK
    }
}

/// `Game_loop` runs what's in play, unless its `Type` says not to: how a script
/// sends a character away for good.
fn moves(character: &Character) -> bool {
    character.be_flg & 1 != 0 && character.work.kind & player2::KIND_NOT_MOVED == 0
}

/// A body `Game_loop` doesn't run still has its parts where `Sce_em_set`
/// or its last run left them, and is drawn there while it's in play: at rest
/// if it has never run. Keep the places the trace's `zo` lists
/// ([`crate::zombie2::places_own_parts`]), which its routine would.
fn keep_part_places(character: &Character, zombie: &mut crate::zombie2::Zombie, model: &Emd) {
    if character.be_flg & 1 != 0 {
        zombie.rest_on(&model.skeleton);
    }
    if crate::zombie2::places_own_parts(character.id) {
        zombie.part_places =
            player2::part_places(&model.skeleton.relative, &character.work.joint_offsets);
    }
}

/// `Em_init_move`, the room load's first run of the characters it placed. It
/// waits for the room and the pack, which the scripts' first pass hasn't got,
/// so it's here for whatever needs a pose or a position first.
///
/// Its end in the original (`0x4DF252`) takes an enemy or two out of rooms 100
/// and 101 when more than four are placed (`0x53AB64`). It waits for 2 in
/// the byte at `0x680595`, which nothing sets: the one write to it is a 0, as
/// the configuration is read (`0x50AF42`).
pub fn init(
    game: &mut GameState,
    room: &RoomState,
    pack: &Pack,
    npc_models: &mut EntityModelCache,
    mut lua: Option<&mut crate::enemy::LuaEnemyHost>,
) {
    let scenario = game.id.player_flag & 1;
    init_with(game, room, pack, lua.as_deref_mut(), |model| {
        npc_models.get(pack, model, scenario)
    });
    // The pass of `Game_loop` that ends a load runs `pTbefore_func` and `Esp_move`,
    // and little else.
    if std::mem::take(&mut game.re2.load_pass) {
        draw_scene_characters(game, room, pack, npc_models);
        game.re2.tick_before();
        game.re2.effects.water = water_areas(game);
        game.re2.effects.objects = twinkle_points(game);
        game.re2.effects.object_worlds = object_worlds(game);
        game.re2.set_shown_view(room);
        game.re2
            .effects
            .object_records
            .clone_from(&game.objects.records);
        game.re2.effects.weapon = game.equipped_weapon_id;
        let player = game
            .entities
            .first_mut()
            .map(|player| (player.pos, player.angle, &mut player.health));
        game.re2.tick_effects(room.sca.as_ref(), player);
        game.draw_re2_water(room);
        game.re2.draw_effects(room);
        run_load_stop(game, room, pack, npc_models, lua);
    }
}

/// `fg_stop`'s bit that holds the enemies' moves.
const ENEMY_STOP: u32 = 0x2000_0000;

/// [`init`]'s `Em_init_move`, with each character's model from `model`.
fn init_with(
    game: &mut GameState,
    room: &RoomState,
    pack: &Pack,
    mut lua: Option<&mut crate::enemy::LuaEnemyHost>,
    mut model: impl FnMut(u8) -> Option<std::sync::Arc<Emd>>,
) {
    // It takes `fg_stop`'s 0x20000000 down for the inits: a scene the load's
    // scripts start (room 609's from room 60A) has raised it by then. No
    // script lowers it, so `door_stops_lowered` isn't told.
    let held = *game.re2.fg_stop_mut() & ENEMY_STOP;
    *game.re2.fg_stop_mut() &= !ENEMY_STOP;
    for slot in run_order() {
        let Some(mut character) = game.re2.characters.0.get_mut(slot).and_then(Option::take) else {
            continue;
        };
        if character.with_room
            && let Some(model) = model(character.model)
        {
            if let Some(mut zombie) = character.zombie.take() {
                character.with_room = false;
                let held = character.work.kind & player2::KIND_NOT_MOVED;
                character.work.kind &= !player2::KIND_NOT_MOVED;
                // No shot lands in the load, so it sends nothing.
                let _ = run_zombie(
                    game,
                    room,
                    pack,
                    lua.as_deref_mut(),
                    &mut character,
                    &mut zombie,
                    slot,
                    &model,
                    true,
                    true,
                );
                let (start, flags) = character.start;
                if start != 0 {
                    player2::spl_start(&mut character.work, start, flags);
                    let _ = run_zombie(
                        game,
                        room,
                        pack,
                        lua.as_deref_mut(),
                        &mut character,
                        &mut zombie,
                        slot,
                        &model,
                        true,
                        true,
                    );
                }
                character.work.kind |= held;
                character.zombie = Some(zombie);
                game.re2.characters.0[slot] = Some(character);
                continue;
            }
            let mut bodies = vec![player_oba(game)];
            bodies.extend(first_boxes(game));
            let objects = game.objects.records.clone();
            let tick = Tick {
                bodies: &bodies,
                ..tick_of(room, game, &character, slot, &model, None, &objects, true)
            };
            let arrived = em_init_move(game, room, &mut character, &tick);
            if let Some(flag) = arrived {
                game.re2.raise_room_flag(flag);
            }
        }
        game.re2.characters.0[slot] = Some(character);
    }
    *game.re2.fg_stop_mut() |= held;
    game.re2_heap.after_inits();
}

/// A zombie's first run is a script, and a frame has no VM to run it with.
pub fn awaits_script(character: &Character) -> bool {
    character.with_room && character.zombie.is_some()
}

/// [`init`] for a frame drawn before its tick. With a zombie still to start, it
/// leaves the whole pass to the tick, so that it runs in its one order.
pub fn init_for_draw(
    game: &mut GameState,
    room: &RoomState,
    pack: &Pack,
    npc_models: &mut EntityModelCache,
) {
    let characters = &game.re2.characters.0;
    if !characters.iter().flatten().any(|c| awaits_script(c)) {
        init(game, room, pack, npc_models, None);
    }
}

/// Marvin's id: his init (`0x4f00e0`) gives his arms two sets of meshes.
pub(crate) const MARVIN: u8 = 0x4A;

/// Ada's ids, which `Spl_Init`'s table (`0x53cbc8`) gives `Spl_in41`.
pub(crate) const ADA_IDS: [u8; 2] = [0x41, 0x43];

/// Ada's right hand and the part that holds its other mesh, which
/// `Spl_in41` swaps (`Type`'s `0x800`).
const ADA_HAND: usize = 11;
const ADA_SPARE_HAND: usize = 15;

/// Ada's pendant, which `Spl_in41` puts on only with scenario flag 80
/// (`fg_scenario`'s `0x50`), hung from part 0
/// ([`crate::hair2::hang_pendant`]).
pub(crate) const ADA_PENDANT: usize = 16;
const ADA_PENDANT_FLAG: u8 = 0x50;

/// `Spl_in41` (`0x4efc70`), after `Spl_Init`'s bits: the partner (`Type`'s
/// `0x400`) takes `0x800`, and `0x800` swaps the hand's meshes with the spare
/// part's and goes. The spare part is always off, part 16 is off but for
/// scenario flag 80 (`flag_80`), and `0x80` marks the work as set up. Its
/// partner's words are `Spl_in45`'s, and its partner gets `Spl_Auto`'s
/// routine whatever `Type`'s `0x4000` chose.
///
/// Not ported: part 0's `Be_flg` `0x4000`. Its `Aida_before`, `Aida_Jh_move` (`0x4b4680`), is the draw's
/// ([`crate::joint_skin`]).
fn spl_in41(character: &mut Character, flag_80: bool) {
    if character.kind & 0x400 != 0 {
        character.kind |= 0x800;
    }
    character.work.hidden_parts |= 1 << ADA_SPARE_HAND;
    if flag_80 {
        character.work.hidden_parts &= !(1 << ADA_PENDANT);
    } else {
        character.work.hidden_parts |= 1 << ADA_PENDANT;
    }
    swap_ada_hand(character);
    character.kind |= 0x80;
}

/// With `Type`'s `0x800` up, Ada's hand and the spare part trade meshes and
/// the bit goes.
fn swap_ada_hand(character: &mut Character) {
    if type_bits(character) & 0x800 != 0 {
        clear_kind(character, 0x800);
        character.arms.swapped = !character.arms.swapped;
        character.work.hidden_parts &= !(1 << ADA_HAND);
        character.work.hidden_parts |= 1 << ADA_SPARE_HAND;
    }
}

/// `Spl_mv41` (`0x4ef1e0`), Ada's call by `Id` after her routine: a script's
/// `0x800` swaps her hand on that tick. `Spl_chenge09` and `Spl_chenge10` take
/// `0x100` and `0x200` down, and the texture moves they were for are stubs in
/// this build (`MarniOut`), so nothing shows.
fn spl_mv41(character: &mut Character) {
    swap_ada_hand(character);
    clear_kind(character, 0x300);
}

/// The part pairs Marvin's init swaps (`0x53cb20`): each arm joint and the
/// spare part that holds its other mesh.
const MARVIN_ARMS: [(usize, usize); 7] = [
    (8, 17),
    (12, 18),
    (13, 15),
    (14, 19),
    (9, 20),
    (10, 21),
    (11, 22),
];

/// The mesh Marvin's right hand takes with `Type`'s `0x800`: the one with the
/// gun.
const MARVIN_GUN_HAND: usize = 23;

/// The ticks `Spl_chenge00` takes: the first part's `Poly_rgb` climbs a step a
/// tick to `0x40`, where the meshes swap, and takes its first step back in the
/// same call.
const MARVIN_FADE_TICKS: u8 = 0x40 * 2 - 1;

/// A scene character's right hand, and the part that holds its other mesh,
/// with a gun in it: `Type`'s `0x800` has the hand draw it.
const GUN_HAND: usize = 11;
const SPARE_HAND: usize = 15;

/// The parts of the texture a wounded character's `Spl_chenge` moves to its
/// page 2 (`Texture_Move` with `Tpage + 2`), a bit each, by `Id`.
fn wounded_parts(id: u8) -> u32 {
    let parts: &[u32] = match id {
        // `Spl_chenge08` and `Spl_chenge04`.
        IRONS | IRONS_CUT => &[0, 9, 10, 12, 13],
        // `Spl_chenge05`.
        BEN | BEN_ALT => &[0, 9, 12],
        // `Spl_chenge06`.
        0x47 => &[9, 12],
        // `Spl_chenge02`.
        0x48 => &[0, 1, 2, 3, 5, 6, 9, 10, 12, 13],
        // `Spl_chenge07`.
        0x49 => &[1, 9, 10, 12, 13],
        // `Spl_mv50`.
        0x50 | 0x52 | 0x54 | 0x56 | 0x58 | 0x5A => &[0],
        _ => &[],
    };
    parts.iter().fold(0, |bits, part| bits | 1 << part)
}

/// `Texture_Move` of the `parts` to page 2, for the draw.
fn wound(character: &mut Character, parts: u32) {
    if character.arms.wounded & parts != parts {
        character.arms.wounded |= parts;
        // The mesh a morph keeps has the parts' old textures.
        character.work.morphed = std::sync::OnceLock::new();
    }
}

/// The part whose place is part 0's, with what shows of a body the G embryo
/// has torn open: Irons's 16 (`Spl_in40`) and Ben's 15 (`Spl_in44`). It has no
/// joint: `Spl_mv40` and `Spl_mv44` copy part 0's matrix to it.
fn twin(id: u8) -> Option<u8> {
    match id {
        IRONS => Some(16),
        BEN | BEN_ALT => Some(15),
        _ => None,
    }
}

/// The weights of a part's morph that are `weight` where the death of
/// `character` moves it: Irons's second target (`pSa_dat_head`'s word 4) and
/// Ben's only one.
fn swell(character: &mut Character, morphs: &[crate::model::PartMorph], weight: i16) {
    let weights: &[i16] = if character.id == IRONS {
        &[0, weight]
    } else {
        &[weight]
    };
    let parts = [Some(0), twin(character.id)];
    for part in parts.into_iter().flatten() {
        character.work.sa_parts_allmv(morphs, part, weights);
    }
}

/// `joints` with the place of the twin of part 0 at its mesh's, when it is on.
pub fn place_twin(character: &Character, joints: &mut Vec<crate::anim::Mat4x3>, meshes: usize) {
    let Some(part) = twin(character.model).map(usize::from) else {
        return;
    };
    if part < meshes && joints.len() <= part && character.work.hidden_parts & (1 << part) == 0 {
        joints.resize(part, crate::anim::Mat4x3::default());
        joints.push(joints[0]);
    }
}

/// `Spl_in40`, `Spl_in42` and `Spl_in44`, by the character's `Id`, after
/// `Spl_Init`. All of them turn off the spare part, and `Type`'s `0x800` puts
/// its mesh, the hand with the gun, on Irons's and Annette's right hand. The
/// twin of part 0 is off, but `Type`'s `0x200` places the character torn open
/// already: the twin on, the morphs whole, and the wounds.
fn spl_in40(character: &mut Character, morphs: &[crate::model::PartMorph]) {
    let hand = match character.id {
        IRONS | IRONS_CUT | 0x47 | 0x49 => true,
        BEN | BEN_ALT => false,
        _ => return,
    };
    character.work.hidden_parts |= 1 << SPARE_HAND;
    character.arms.swapped = hand && type_bits(character) & 0x800 != 0;
    let Some(twin) = twin(character.id) else {
        return;
    };
    character.work.hidden_parts |= 1 << twin;
    if type_bits(character) & 0x200 != 0 {
        character.work.hidden_parts &= !(1 << twin);
        swell(character, morphs, 0x1000);
        if character.id == IRONS {
            wound(character, wounded_parts(IRONS));
        } else {
            character.kind |= 0x100;
        }
    }
}

/// `Spl_mv42` to `Spl_mv50`, by the character's `Id`: with `Type`'s `0x100`,
/// which goes, the character is wounded from here on. Of Irons cut in two
/// (0x42), the legs and part 16 go, and part 1 draws part 16's mesh
/// ([`joint_meshes`]). The even ids from 0x50 wait while either of
/// `fg_zapping`'s 5 and 15 (`zapping`) is up.
fn spl_change(character: &mut Character, zapping: bool) {
    let id = character.id;
    let parts = wounded_parts(id);
    // `Spl_mv40` leaves the bit.
    if parts == 0 || id == IRONS || type_bits(character) & 0x100 == 0 || (id >= 0x50 && zapping) {
        return;
    }
    clear_kind(character, 0x100);
    wound(character, parts);
    if id == IRONS_CUT {
        for part in (2..=7).chain([16]) {
            player2::set_part_flags(&mut character.work, part, 0);
        }
    }
}

/// `Type`: a script reads and writes the work's, `sce_em_set` gave the rest.
fn type_bits(character: &Character) -> u16 {
    character.kind | character.work.kind
}

fn clear_kind(character: &mut Character, bits: u16) {
    character.kind &= !bits;
    character.work.kind &= !bits;
}

/// `Spl_in4a`, after `Spl_Init`. With `Type`'s `0x300` up, the joints take the
/// other set of arms at once and the bits go. Otherwise the arms wait for
/// `Spl_chenge00`.
fn spl_in4a(character: &mut Character) {
    character.work.hidden_parts |= 1 << MARVIN_GUN_HAND;
    if type_bits(character) & 0x300 != 0 {
        character.arms.swapped = true;
        hide_spare_arms(character, false);
        clear_kind(character, 0x300);
    } else {
        character.arms.fade = 0;
    }
}

/// The body on Irons's desk in room 21B, one part with one clip.
const DESK_BODY: u8 = 0x4B;

/// `Spl_Scenario`'s routine `0x14`, `nullsub_1`: the body stays as it is.
const SCE_STILL: u8 = 0x14;

/// `Spl_in4b` (`0x4f02b0`), after `Spl_Init`: the part keeps the clip's first
/// frame but for its height, which goes to 0, and the routine does nothing
/// from then on. `Neck_flg`'s 1 holds the head (`Rot_neck`) and `Neck_no` 0
/// makes the one part the head, and `Be_flg`'s 8 keeps it out of
/// `Sca_ck_em`.
fn spl_in4b(character: &mut Character) {
    character.work.part0_y = Some(0);
    character.work.neck.flags = 1;
    character.work.neck.joint = Some(0);
    character.be_flg |= 0xA;
    character.work.routine = [player2::MODE_SCENARIO, SCE_STILL, 0, 0];
}

/// `Spl_mv4a`'s `Spl_chenge00`: with `Type`'s `0x200`, the fade to the other
/// set of arms, which clears the bit at its end. Room 202's script waits for
/// that before it makes Marvin a zombie. A fade that has run doesn't run again.
/// [`marvin_fade`] is what it draws.
fn spl_mv4a(character: &mut Character) {
    if type_bits(character) & 0x200 == 0 || character.arms.faded {
        return;
    }
    character.arms.fade += 1;
    if character.arms.fade == MARVIN_FADE_TICKS {
        character.arms = Arms {
            swapped: true,
            fade: 0,
            faded: true,
            ..character.arms
        };
        hide_spare_arms(character, true);
        clear_kind(character, 0x200);
    }
}

/// What the draw makes of `Spl_chenge00`'s fade: each arm joint has two parts
/// at its place, one solid and one semi-transparent, which Marni adds to it
/// (`MarniSortEmdGallery`'s `0x200000`). Their `Poly_rgb`s always make `0x80`
/// between them, so his face and arms turn from one set of meshes to the
/// other. The solid one is the brighter: the two trade meshes half way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarvinFade {
    /// Whether the solid parts have the zombie's meshes, and the added ones
    /// his own.
    pub turned: bool,
    /// The solid parts' `Poly_rgb`.
    pub solid: u32,
    /// The added parts'.
    pub added: u32,
}

/// [`MarvinFade`] while it runs.
pub fn marvin_fade(character: &Character) -> Option<MarvinFade> {
    let step = u32::from(character.arms.fade);
    if character.model != MARVIN || character.arms.swapped || step == 0 {
        return None;
    }
    let turned = step >= 0x40;
    // The tick that trades the meshes also takes the second half's first step.
    let solid = if turned { step + 1 } else { 0x80 - step };
    Some(MarvinFade {
        turned,
        solid: solid * 0x01_0101,
        added: (0x80 - solid) * 0x01_0101,
    })
}

/// The joints [`marvin_fade`] draws twice, each with its two meshes: his own
/// and the zombie's.
pub fn marvin_fade_joints(character: &Character) -> [(usize, usize, usize); 7] {
    let armed = type_bits(character) & 0x800 != 0;
    MARVIN_ARMS.map(|(joint, spare)| match joint {
        11 if armed => (joint, MARVIN_GUN_HAND, spare),
        _ => (joint, joint, spare),
    })
}

/// Once the arms swap, the spare parts are off (`Be_flg` bit 0 clear), as the
/// gun hand has been since `Spl_in4a`: as a zombie his parts are 15 to 23
/// hidden. `black`: the fade's end also leaves the spares black (the
/// original's `zp`, `ff8000,808080,8888880`); `Type`'s `0x300` at init leaves
/// them at their 0x808080. The joints draw the spares' meshes, so this only
/// changes the parts' state, not the draw (`joint_meshes` reads it by joint).
fn hide_spare_arms(character: &mut Character, black: bool) {
    for (_, spare) in MARVIN_ARMS {
        character.work.hidden_parts |= 1 << spare;
        if black {
            character.work.part_rgb[spare] = 0;
        }
    }
}

/// Which mesh each joint draws, where that isn't its own. Marvin's init gives
/// every arm joint a spare part with the same matrix. Until his arms swap the
/// spare draws the joint's own mesh (the hand's from mesh 23 with `Type`'s
/// `0x800`), and the joint draws the other mesh, black and translucent, so
/// that only the spare shows. Once they swap, the joint takes the other mesh.
/// The model decides, not `Id`: as a zombie he keeps his arms. Ada's, Irons's
/// and Annette's right hands take their spare part's mesh (`Arms::swapped`),
/// and Irons cut in two (`Spl_chenge04`) has part 16's on part 1.
pub fn joint_meshes(character: &Character, joints: usize, meshes: usize) -> Option<Vec<usize>> {
    if ADA_IDS.contains(&character.model) {
        if !character.arms.swapped || joints <= ADA_HAND || meshes <= ADA_SPARE_HAND {
            return None;
        }
        let mut joint_meshes: Vec<usize> = (0..joints).collect();
        joint_meshes[ADA_HAND] = ADA_SPARE_HAND;
        // Before her pendant the spare part has a place in the list too.
        if let Some(spare) = joint_meshes.get_mut(ADA_SPARE_HAND) {
            *spare = ADA_HAND;
        }
        return Some(joint_meshes);
    }
    if matches!(character.model, IRONS | IRONS_CUT | 0x47 | 0x49) {
        let cut = character.model == IRONS_CUT && character.arms.wounded != 0 && meshes > 16;
        let armed = character.arms.swapped && joints > GUN_HAND && meshes > SPARE_HAND;
        if !cut && !armed {
            return None;
        }
        let mut joint_meshes: Vec<usize> = (0..joints).collect();
        if armed {
            joint_meshes[GUN_HAND] = SPARE_HAND;
            // Behind Irons's twin the spare part has a place in the list too.
            if let Some(spare) = joint_meshes.get_mut(SPARE_HAND) {
                *spare = GUN_HAND;
            }
        }
        if cut && joints > 1 {
            joint_meshes[1] = 16;
        }
        return Some(joint_meshes);
    }
    if character.model != MARVIN || joints <= 14 || meshes <= MARVIN_GUN_HAND {
        return None;
    }
    let mut joint_meshes: Vec<usize> = (0..joints).collect();
    if character.arms.swapped || marvin_fade(character).is_some_and(|fade| fade.turned) {
        for (joint, spare) in MARVIN_ARMS {
            joint_meshes[joint] = spare;
        }
    } else if type_bits(character) & 0x800 != 0 {
        joint_meshes[11] = MARVIN_GUN_HAND;
    }
    Some(joint_meshes)
}

/// A `Game_loop` pass under `fg_stop` outside the room's own tick (the
/// get-item window's, the status screen's and the item box's open and
/// close, the typewriter's open): each enemy does its `Root_ck` and nothing
/// else.
pub fn tick_stopped(
    game: &mut GameState,
    room: &RoomState,
    pack: &Pack,
    npc_models: &mut EntityModelCache,
    lua: Option<&mut crate::enemy::LuaEnemyHost>,
) {
    run_load_stop(game, room, pack, npc_models, lua);
}

/// The tick the load's `fg_stop` ends: the enemies do no more than a `Root_ck`.
fn run_load_stop(
    game: &mut GameState,
    room: &RoomState,
    pack: &Pack,
    npc_models: &mut EntityModelCache,
    lua: Option<&mut crate::enemy::LuaEnemyHost>,
) {
    let scenario = game.id.player_flag & 1;
    run_load_stop_with(game, room, pack, lua, |model| {
        npc_models.get(pack, model, scenario)
    });
}

/// [`run_load_stop`] with each character's model from `model`.
fn run_load_stop_with(
    game: &mut GameState,
    room: &RoomState,
    pack: &Pack,
    mut lua: Option<&mut crate::enemy::LuaEnemyHost>,
    mut model: impl FnMut(u8) -> Option<std::sync::Arc<Emd>>,
) {
    let was_stopped = game.re2.enemies_stopped();
    game.re2.set_enemies_stopped(true);
    for slot in run_order() {
        if slot == SPLAYER_SLOT {
            // A position a door or a script gave is still pending in the
            // load's last pass.
            partner_root_ck_sys(game, room, true);
        } else {
            enemy_spl_root_ck_sys(game, room, slot, true);
        }
        let Some(mut character) = game.re2.characters.0.get_mut(slot).and_then(Option::take) else {
            continue;
        };
        if !moves(&character)
            && let Some(mut zombie) = character.zombie.take()
        {
            if let Some(model) = model(character.model) {
                keep_part_places(&character, &mut zombie, &model);
            }
            character.zombie = Some(zombie);
        }
        if moves(&character)
            && let Some(mut zombie) = character.zombie.take()
        {
            if let Some(model) = model(character.model) {
                // A stopped enemy only does its `Root_ck`, and sends nothing.
                let _ = run_zombie(
                    game,
                    room,
                    pack,
                    lua.as_deref_mut(),
                    &mut character,
                    &mut zombie,
                    slot,
                    &model,
                    false,
                    // The load's place for the player is still pending here.
                    true,
                );
            }
            character.zombie = Some(zombie);
        } else if character.zombie.is_none() {
            match model(character.model) {
                Some(model) => draw_held(room, game, &mut character, slot, &model),
                None => draw_stopped(&mut character),
            }
        }
        game.re2.characters.0[slot] = Some(character);
    }
    game.re2.set_enemies_stopped(was_stopped);
}

/// `Joint_trans2` of the scene characters on a tick that doesn't run them
/// (START's, and one past the self-destruct's time): their parts go where the
/// tick's scripts put the body.
pub fn draw_scene_characters(
    game: &mut GameState,
    room: &RoomState,
    pack: &Pack,
    npc_models: &mut EntityModelCache,
) {
    let scenario = game.id.player_flag & 1;
    draw_placed(game, room, |model| npc_models.get(pack, model, scenario));
}

/// The draw of the scene characters of a pass that hasn't run them: a load's
/// is their first, which gives them their parts.
fn draw_placed(
    game: &mut GameState,
    room: &RoomState,
    mut model: impl FnMut(u8) -> Option<std::sync::Arc<Emd>>,
) {
    for slot in run_order() {
        let Some(mut character) = game.re2.characters.0.get_mut(slot).and_then(Option::take) else {
            continue;
        };
        if character.zombie.is_none() {
            match model(character.model) {
                Some(model) => draw_held(room, game, &mut character, slot, &model),
                None => draw_stopped(&mut character),
            }
        }
        game.re2.characters.0[slot] = Some(character);
    }
}

/// The part a hung part of the body in `slot` hangs on, another work's, as
/// the frame draws it: a zombie's `drawn`, a scene character's `Workm`
/// (`Work::parts`, latched after its move and the pushes). `None` for its
/// own part, which [`crate::zombie2::Zombie::draw_hung`] takes from its own.
fn hung_on(
    characters: &[Option<Box<Character>>],
    slot: usize,
    hung: crate::zombie2::Hung,
) -> Option<player2::Matrix> {
    if usize::from(hung.on_slot) == slot {
        return None;
    }
    let other = characters.get(usize::from(hung.on_slot))?.as_deref()?;
    let part = usize::from(hung.on_part);
    match &other.zombie {
        Some(z) => z.drawn.get(part).copied().flatten(),
        None => other.work.parts.get(part).copied().flatten(),
    }
}

/// The draw of the player with a part hung on an enemy's ([`player2::hang_part`]).
pub(crate) fn hang_player_part(game: &mut GameState) {
    let re2 = &mut game.re2;
    let Some(hung) = re2.player.hung else {
        return;
    };
    let on = re2.characters.0.get(usize::from(hung.on_slot));
    let on = on.and_then(|on| {
        let drawn = &on.as_deref()?.work.drawn_parts;
        *drawn.get(usize::from(hung.on_part))?
    });
    player2::hang_part(&mut re2.player, on);
}

/// Ben's ids, whose `Spl_Sp_Move` is his death in room 301: 0x44 and the
/// other Ben, 0x46, which `_Spl`'s tables run alike.
const BEN: u8 = 0x44;
const BEN_ALT: u8 = 0x46;
/// Irons's id, whose `Spl_Sp_Move` is his death in room 300.
const IRONS: u8 = 0x40;
/// Irons's other id, whose `Spl_chenge04` cuts him in two.
const IRONS_CUT: u8 = 0x42;

/// The words of whoever has `splayer_work` hold its `Timer0` and `Timer1`
/// (`+0x158`, `+0x15A`), which a scene's states and `Spl_Sp_Move`'s count in
/// too: into the work before one of them runs.
fn timers_from_partner(character: &mut Character) {
    if let Some(words) = character.partner.as_deref() {
        character
            .work
            .set_scene_timers([words.timer0, words.timer1]);
    }
}

/// And back from the work after it ([`timers_from_partner`]).
fn timers_to_partner(character: &mut Character) {
    if let Some(words) = character.partner.as_deref_mut() {
        [words.timer0, words.timer1] = character.work.scene_timers();
    }
}

/// `Spl_Sp_Move` (`0x4f6e50`, `_Spl`'s `Routine_0` 8): a character's own
/// scene, from the table at `0x53d6e8` by `Id` and `Routine_1`. Only `Routine_1`
/// 0 has entries: 0x40's (Irons's death, `Spl_sp40_00`) and Ben's, 0x44's and
/// 0x46's (`Spl_sp44_00`). Anyone else stands still.
fn spl_sp_move(game: &mut GameState, character: &mut Character, tick: &Tick<'_>, slot: usize) {
    if character.work.routine[1] != 0 || !matches!(character.id, IRONS | BEN | BEN_ALT) {
        return;
    }
    let irons = character.id == IRONS;
    timers_from_partner(character);
    let effects = player2::spl_special(&mut character.work, &mut character.body, tick, |mover| {
        if irons {
            spl_sp40_00(mover)
        } else {
            spl_sp44_00(mover)
        }
    });
    timers_to_partner(character);
    if effects.shown
        && let Some(twin) = twin(character.id)
    {
        character.work.hidden_parts &= !(1 << twin);
    }
    if let Some(weight) = effects.weight {
        swell(character, tick.morphs, weight);
    }
    wound(character, effects.wounded);
    let anchor = crate::esp2::Anchor {
        body: crate::esp2::Body::Enemy(slot as u8),
        part: 0,
    };
    for (kind, row, size, dir, matrix, point) in effects.calls {
        game.re2
            .effects
            .call_on_part(kind, row, size, dir, anchor, matrix, point);
    }
    if let Some(embryo) = game.re2.characters.0.get_mut(1).and_then(Option::as_mut) {
        let step = &mut embryo.work.routine[2];
        if effects.burst {
            *step = 5;
        }
        *step = step.wrapping_add(effects.embryo_steps);
    }
}

/// What a death in `Spl_Sp_Move` did this tick: the `Esp_call`s on the
/// body's part 0 (kind, row, size, direction, the part's `Workm` as the last
/// draw left it, and the point on it), whether it let the embryo out
/// (`enemy_work[1]`'s `Routine_2` 5), and how many times Irons's step 3
/// moved that `Routine_2` on by one.
#[derive(Debug, Default)]
struct SpDeath {
    calls: Vec<(u8, u8, u16, i16, player2::Matrix, [i16; 3])>,
    burst: bool,
    embryo_steps: u8,
    /// Step 0 turns on the twin of part 0.
    shown: bool,
    /// The weight part 0 and its twin swell by, where the step set it.
    weight: Option<i16>,
    /// The parts whose textures move to the page with the wounds.
    wounded: u32,
}

/// `Spl_sp44_00` (`0x4f7690`): Ben's death, which the G embryo in him starts
/// (`FUN_00474b80` sets his routines to 8, 0, 0). See [`spl_sp_death`];
/// his step 3 does nothing.
fn spl_sp44_00(mover: &mut player2::Mover<'_, '_>) -> SpDeath {
    spl_sp_death(mover, false)
}

/// `Spl_sp40_00` (`0x4f6e70`): Irons's death in room 300, which the G embryo
/// in him starts as Ben's does. Steps 0 to 2 are Ben's (see
/// [`spl_sp_death`]); step 2 falls into 3, which counts `Timer0` (`+0x158`)
/// down from 0x96: at 0x82 it moves the embryo's `Routine_2` on one, from
/// 0x81 to 0x61 it swells and shrinks part 0, from 0x8b to 0x74 it bleeds
/// kind 0 row 2 (0xfa0) on part 0 every eighth count, and on the tick it
/// counts from 0 it goes on to step 4 (nothing) and moves the embryo's
/// `Routine_2` on again.
fn spl_sp40_00(mover: &mut player2::Mover<'_, '_>) -> SpDeath {
    spl_sp_death(mover, true)
}

/// Steps 0 to 3 of `Spl_sp44_00` and `Spl_sp40_00`, alike but for what they
/// draw and Irons's step 3. Clip 0 plays once, through `Hokan_flg` 0xf, with
/// blood on part 0: two drops at the start, two every fourth frame below
/// 0x2a further down the body each time (`Timer0`, `+0x158`), and kind 0
/// row 2 every fourth frame from 0x24 to 0x36; on frame 0x46 the embryo
/// comes out (`enemy_work[1]`'s `Routine_2` 5). Step 0 turns on part 0's twin,
/// which swells with it, and the textures of the wounds come on frames 0x28
/// and 0x32. It also has Irons's parts 9 to 11, an arm, drawn only where they
/// are in the cut's view (`Be_flg`'s 0x8000).
fn spl_sp_death(mover: &mut player2::Mover<'_, '_>, irons: bool) -> SpDeath {
    let mut out = SpDeath::default();
    let dir = mover.player.angle as i16;
    let part0 = mover.work.workm(0);
    let call = |out: &mut SpDeath, row: u8, size: u16, dir: i16, point: [i16; 3]| {
        if let Some(matrix) = part0 {
            out.calls.push((0, row, size, dir, matrix, point));
        }
    };
    let work = &mut *mover.work;
    let step = work.routine[2];
    if step == 0 {
        // `+0x14c`'s dword: clip 0 from its start, `Hokan_flg` 0xf, of the
        // room's bank (`pRoom_kan_t_ptr`, `Joint_move`'s).
        work.bank = player2::Bank::Room;
        work.move_no = 0;
        work.move_cnt = 0;
        work.hokan = 0xF;
        work.routine[2] = 1;
        call(&mut out, 0, 0x1770, dir, [200, -400, -200]);
        call(
            &mut out,
            0,
            0x1770,
            dir.wrapping_add(0x800),
            [0x96, -0x15E, -200],
        );
        work.timers[0] = 0;
        work.timers[2] = 5;
        work.sp_timer3 = 0;
        work.sp_weight = 0x200;
        if irons {
            work.own_view_parts |= 0b111 << 9;
        }
        out.shown = true;
    }
    match work.routine[2] {
        1 => {
            let frame = work.move_cnt;
            if frame < 0x2A && frame & 3 == 0 {
                let count = work.timers[0] as i16;
                call(
                    &mut out,
                    1,
                    0xBB8,
                    dir,
                    [
                        200,
                        count.wrapping_mul(0x1E).wrapping_sub(400),
                        count.wrapping_mul(0xF).wrapping_sub(200),
                    ],
                );
                call(
                    &mut out,
                    0,
                    0x1388,
                    dir.wrapping_add(0x800),
                    [
                        100,
                        count.wrapping_mul(5).wrapping_sub(0x46).wrapping_mul(5),
                        count.wrapping_mul(0xF).wrapping_sub(200),
                    ],
                );
                work.timers[0] = count.wrapping_add(1) as u16;
            }
            // Below 0x2a part 0 shrinks by 0x50 while `Timer2` (a signed
            // byte, 5 down to 0 and round) is under 4, else swells by 200;
            // past 0x32 it swells by 200 to 0x1000, which sets `Timer3`.
            if frame < 0x2A {
                let count = work.timers[2] as u8 as i8;
                work.sp_weight = work
                    .sp_weight
                    .wrapping_add(if count < 4 { -0x50 } else { 200 });
                work.timers[2] = if count == 0 {
                    5
                } else {
                    u16::from(count.wrapping_sub(1) as u8)
                };
            }
            out.wounded = match (frame, irons) {
                (0x28, false) => 1 | 1 << 9,
                (0x32, false) => 1 << 12,
                (0x28, true) => 1,
                (0x32, true) => 1 << 9 | 1 << 10 | 1 << 12 | 1 << 13,
                _ => 0,
            };
            if frame > 0x32 && work.sp_timer3 == 0 {
                work.sp_weight = work.sp_weight.wrapping_add(200);
                if work.sp_weight > 0x1000 {
                    work.sp_weight = 0x1000;
                    work.sp_timer3 = 1;
                }
            }
            if frame > 0x23 && frame < 0x37 && frame & 3 == 0 {
                call(&mut out, 2, 0x1770, dir, [0; 3]);
            }
            if frame == 0x46 {
                out.burst = true;
            }
            if mover.joint_move_late(0x100) {
                mover.work.routine[2] += 1;
            }
        }
        2 => {
            work.timers[0] = 0x96;
            work.routine[2] = 3;
            if irons {
                spl_sp40_step_3(work, &mut out, |out| call(out, 2, 0xFA0, dir, [0; 3]));
            }
        }
        3 if irons => {
            spl_sp40_step_3(work, &mut out, |out| call(out, 2, 0xFA0, dir, [0; 3]));
        }
        _ => {}
    }
    if step < 4 {
        out.weight = Some(mover.work.sp_weight);
    }
    out
}

/// `Spl_sp40_00`'s step 3, by `Timer0` (`+0x158`, signed): see
/// [`spl_sp40_00`]. `bleed` is its `Esp_call(0x20fa0)` on part 0.
fn spl_sp40_step_3(work: &mut player2::Work, out: &mut SpDeath, bleed: impl Fn(&mut SpDeath)) {
    let count = work.timers[0] as i16;
    if count == 0x82 {
        out.embryo_steps = out.embryo_steps.wrapping_add(1);
    }
    let swell = match count {
        0x78..=0x81 => 100,
        0x72..=0x76 => -200,
        0x67..=0x70 => 0x50,
        0x61..=0x65 => -0xA0,
        _ => 0,
    };
    work.sp_weight = work.sp_weight.wrapping_add(swell);
    if count > 0x73 && count < 0x8C && count & 7 == 0 {
        bleed(out);
    }
    work.timers[0] = count.wrapping_sub(1) as u16;
    if count == 0 {
        work.routine[2] = 4;
        out.embryo_steps = out.embryo_steps.wrapping_add(1);
    }
}

/// `Game_loop` and `Em_init_move` start at `splayer_work`.
fn run_order() -> impl Iterator<Item = usize> {
    std::iter::once(SPLAYER_SLOT).chain(0..SPLAYER_SLOT)
}

/// `_Spl`'s routine: `Spl_Init` for one no script has given a routine,
/// `Spl_Auto` for Sherry or Ada as the partner (`partner2`), and
/// `Spl_Scenario`. Anyone else's `Spl_Auto` isn't ported: they stand still.
fn spl(game: &mut GameState, character: &mut Character, tick: &Tick<'_>) -> Option<u8> {
    let sherry = matches!(character.id, 0x45 | 0x4F);
    let ada = ADA_IDS.contains(&character.id);
    let arrived = if player2::uninitialised(&character.work) {
        // `Spl_Init`: `Type`'s `0x400` makes the partner, and the scene's
        // Ada or Sherry stops being one.
        let partner = character.kind & SPL_AUTO != 0;
        // Everyone takes `Type`'s 0x1000; a scene character also takes
        // 0x4000, which sends it to `Spl_Scenario`, and the partner drops
        // 0x1000 again.
        character.kind |= 0x1000;
        if partner {
            character.kind &= !0x1000;
            game.re2.set_partner_bit(true);
        } else {
            character.kind |= 0x4000;
            if matches!(character.id, 0x41 | 0x43 | 0x45 | 0x4F) {
                game.re2.set_partner_bit(false);
            }
        }
        if ada {
            spl_in41(character, game.re2.flag(3, ADA_PENDANT_FLAG));
        }
        let partner = partner && (sherry || ada) && character.partner.is_some();
        player2::spl_init(
            &mut character.work,
            &mut character.body,
            tick,
            character.kind,
            partner,
        );
        // `Spl_in41`, `Spl_in45` and `Spl_in5a` clear what the work's memory
        // held; the other inits leave it.
        if matches!(character.id, 0x41 | 0x43 | 0x45 | 0x4F | 0x5A) {
            character.work.d_life_u = 0;
        }
        // `Spl_in41` and `Spl_in45` (from `Spl_Init`'s table) send the
        // partner to `Spl_Auto` whatever 0x4000 chose.
        if (ada || sherry) && game.re2.partner_bit() {
            character.work.routine = [1, 0, 0, 0];
        }
        if character.id == MARVIN {
            spl_in4a(character);
        }
        if character.id == DESK_BODY {
            spl_in4b(character);
        }
        spl_in40(character, tick.morphs);
        // `Spl_in41` ends as `Spl_in45` does.
        if (sherry || ada)
            && let Some(words) = character.partner.as_deref_mut()
        {
            words.spl_in45(game.re2.partner_bit(), game.re2.partner_life);
        }
        None
    } else if player2::in_scenario(&character.work) {
        timers_from_partner(character);
        // A scene's Sherry or Ada climbs and jumps down on her own words,
        // which only `splayer_work` has, so the original's test for the
        // scene's routines (the partner bit clear or another work) is the
        // partner bit. With it set, `Oma_Spl_updown_ck` would take
        // `Spl_Auto`'s routine 8; that way into it isn't ported, nor is
        // anyone else's check.
        let arrived = match character.partner.as_deref_mut() {
            Some(words) if (sherry || ada) && !game.re2.partner_bit() => {
                // Neither the check, the climb nor the jump draws `Rnd` or
                // reads the enemy list or the timer.
                let mut timer = game.re2.spl_pos_ck_timer;
                let mut spare = game.re2.rnd;
                let mut world = crate::partner2::PartnerWorld {
                    player: [0; 3],
                    player_angle: 0,
                    player_routine: game.re2.player.routine[1],
                    distance: character.distance,
                    nearest: [None; 3],
                    nearest_dist: game.re2.nearest_dist,
                    rnd: &mut spare,
                    pos_ck_timer: &mut timer,
                    ground: character.work.ground,
                    be_flg: character.be_flg,
                    noise: 0,
                    player_noise: game.re2.player.noise,
                    player_spd_x: game.re2.player.spd[0],
                    poisoned: game.re2.partner_poisoned,
                    targets: &[],
                    listed: [None; 3],
                    player_target: None,
                    sca: &[],
                    enemies: 0,
                    hard: false,
                    room_code: 0,
                    hit: None,
                };
                let mut climb = crate::partner2::SceneClimb {
                    partner: words,
                    kind: &mut character.kind,
                    world: &mut world,
                };
                let arrived = player2::player_move_with(
                    &mut character.work,
                    &mut character.body,
                    tick,
                    &mut game.re2.rnd,
                    Some(&mut climb),
                );
                character.be_flg = world.be_flg;
                game.re2.player.noise |= world.noise;
                arrived
            }
            _ => player2::player_move(
                &mut character.work,
                &mut character.body,
                tick,
                &mut game.re2.rnd,
            ),
        };
        timers_to_partner(character);
        arrived
    } else if player2::in_auto(&character.work)
        && (sherry || ada)
        && let Some(words) = character.partner.as_deref_mut()
    {
        let (player, player_angle) = game
            .entities
            .first()
            .map_or(([0; 3], 0), |p| (p.pos, p.angle));
        let nearest = spl_enemy_ck(game, tick, character.body.pos, character.work.neck.drawn());
        let targets = targets_of(&game.re2);
        let sca = tick
            .room
            .sca
            .as_ref()
            .map_or(&[][..], |sca| sca.records.as_slice());
        let room_code = game.origin().re2_room_code();
        let hard = game.re2.difficulty().hard;
        let mut timer = game.re2.spl_pos_ck_timer;
        let mut world = crate::partner2::PartnerWorld {
            player,
            player_angle,
            player_routine: game.re2.player.routine[1],
            distance: character.distance,
            nearest,
            nearest_dist: game.re2.nearest_dist,
            rnd: &mut game.re2.rnd,
            pos_ck_timer: &mut timer,
            ground: character.work.ground,
            be_flg: character.be_flg,
            noise: 0,
            player_noise: game.re2.player.noise,
            player_spd_x: game.re2.player.spd[0],
            poisoned: game.re2.partner_poisoned,
            targets: &targets,
            listed: game.re2.nearest_slots,
            player_target: game.re2.player.aim_target,
            sca,
            enemies: game.re2.enemies,
            hard,
            room_code,
            hit: None,
        };
        let kind = &mut character.kind;
        player2::spl_auto(&mut character.work, &mut character.body, tick, |mover| {
            crate::partner2::spl_auto(mover, words, kind, &mut world, ada);
        });
        character.be_flg = world.be_flg;
        let hit = world.hit.take();
        game.re2.player.noise |= world.noise;
        game.re2.spl_pos_ck_timer = timer;
        if let Some(hit) = hit {
            partner_hit(game, &hit, character.body.pos);
        }
        None
    } else if player2::in_death(&character.work) {
        let mut started = false;
        let before = character.body.pos;
        player2::spl_auto(&mut character.work, &mut character.body, tick, |mover| {
            started = mover.spl_die();
        });
        if started {
            // `fg_system`'s `0x4000000`: `Game_loop` starts `Die` on it, as
            // for the player's own death.
            spl_cry(game, character.be_flg, 3, before);
            game.re2.player.die_start = true;
        }
        None
    } else if player2::in_dead_body(&character.work) {
        // `Spl_Dead` does nothing; `_Spl`'s `Rot_neck` runs all the same.
        player2::spl_auto(&mut character.work, &mut character.body, tick, |_| {});
        None
    } else if player2::in_damage(&character.work) && (sherry || ada) && character.partner.is_some()
    {
        let mut started = false;
        // The sound pans from where she stood before the stagger's step.
        let before = character.body.pos;
        player2::spl_auto(&mut character.work, &mut character.body, tick, |mover| {
            started = mover.spl_damage();
        });
        if started {
            // `Snd_se_enem(0)`, then `Be_flg`'s 4 cleared.
            spl_cry(game, character.be_flg, 0, before);
            character.be_flg &= !4;
        }
        None
    } else {
        None
    };
    spl_by_id(game, character, tick);
    arrived
}

/// The table at `0x53CB58`.
fn spl_by_id(game: &mut GameState, character: &mut Character, tick: &Tick<'_>) {
    // `_Spl`'s call by `Id`, after the routine.
    match character.id {
        id if ADA_IDS.contains(&id) => spl_mv41(character),
        MARVIN => spl_mv4a(character),
        _ => {}
    }
    let zapping = game.re2.flag(29, 5) || game.re2.flag(29, 15);
    spl_change(character, zapping);
    let hair = hair_of(character.id, game);
    player2::swing_character_hair(&mut character.work, &mut character.body, tick, hair);
    if hair.is_some() {
        game.re2.player.kami_rot05 = true;
    }
}

/// `Snd_se_enem(sound, w)` (`0x4EDE30`) for a character: the enemy bank's
/// `sound`, 0x10 further on under `Be_flg`'s 0x2000, panned from `at`.
fn spl_cry(game: &mut GameState, be_flg: u32, sound: u32, at: [i32; 3]) {
    let slot = sound | if be_flg & 0x2000 != 0 { 0x10 } else { 0 };
    if let Some(id) = crate::se2::SoundId::decode(3 << 24 | slot << 16 | 1) {
        game.re2
            .sounds
            .push(crate::scd2::host::SoundRequest::enemy(id, at));
    }
}

/// The hair `_Spl`'s call by `Id` swings with `Kami_rot05`, which also
/// composes the player's head ([`player2::kami_rot05_neck`]).
fn hair_of(id: u8, game: &GameState) -> Option<Hair> {
    Hair::of_character(id, game.re2.flag(crate::scd2::host::COMMON_BANK, 0xFF))
}

/// `Game_loop`'s draw of a character it doesn't run, `fg_stop` or its `Type`
/// holding it (the draw tests `Be_flg`'s bit 0 alone): the parts go to the
/// body, which a script may have moved since.
fn draw_stopped(character: &mut Character) {
    if character.be_flg & 1 == 0 {
        return;
    }
    let work = &mut character.work;
    work.drawn_parts.clone_from(&work.parts);
    player2::move_parts(work, character.body.pos, character.body.angle);
}

/// `splayer_work` for an enemy's tick, with a character in it.
fn splayer_work(re2: &crate::scd2::host::Re2State) -> Option<crate::zombie2::Splayer> {
    let partner = re2.characters.0.get(SPLAYER_SLOT)?.as_deref()?;
    Some(crate::zombie2::Splayer {
        with_player: re2.partner_bit(),
        pos: partner.body.pos,
        angle: partner.body.angle,
        floor: partner.work.floor,
        at_w: body_atd(partner).at_w,
        be_flg: partner.be_flg,
        routine: partner.work.routine,
        damage_cnt: partner.work.damage_cnt,
        life: partner.partner.as_deref().map_or(0, |words| words.life),
        saved_life: re2.partner_life,
    })
}

/// `splayer_work`'s `Pos_x` and `Pos_z`. With nobody in it `Set_room` has it
/// at a work of its own (`0x98E544`), which stands at 0, 0.
fn splayer_place(re2: &crate::scd2::host::Re2State) -> [i32; 2] {
    splayer_work(re2).map_or([0; 2], |partner| [partner.pos[0], partner.pos[2]])
}

/// What an enemy's tick left in `splayer_work` goes back to it.
fn put_splayer_work(re2: &mut crate::scd2::host::Re2State, now: &crate::zombie2::Splayer) {
    let partner = re2.characters.0.get_mut(SPLAYER_SLOT);
    let Some(partner) = partner.and_then(Option::as_deref_mut) else {
        return;
    };
    re2.partner_life = now.saved_life;
    partner.body.angle = now.angle;
    partner.be_flg = now.be_flg;
    partner.work.routine = now.routine;
    partner.work.damage_cnt = now.damage_cnt;
    if let Some(words) = partner.partner.as_deref_mut() {
        words.life = now.life;
    }
}

/// `Em_Zombie`'s `Root_ck` target: the partner, when she has this zombie
/// first on her list and stands in a guide area, else the player.
fn zombie_root_target(
    game: &GameState,
    room: &RoomState,
    character: &Character,
    pending_place: bool,
) -> [i32; 3] {
    let (player, _) = player_at(game, pending_place);
    if !game.re2.partner_bit() || character.l_spl & crate::partner2::L_SPL_LISTED != 1 << 30 {
        return player;
    }
    let Some(partner) = game
        .re2
        .characters
        .0
        .get(SPLAYER_SLOT)
        .and_then(Option::as_deref)
    else {
        return player;
    };
    let [x, _, z] = partner.body.pos;
    match crate::zombie2::guide_check(&room.guides, x as i16, z as i16) {
        Some(_) => partner.body.pos,
        None => player,
    }
}

/// `Sherry_move`'s first call, `Spl_enemy_ck`, over the enemy slots: it
/// writes each enemy's `L_spl` and `Dir_spl` and the nearest-enemy cache, and
/// answers where the listed enemies stand.
fn spl_enemy_ck(
    game: &mut GameState,
    tick: &Tick<'_>,
    body: [i32; 3],
    neck: Option<[i32; 3]>,
) -> [Option<[i32; 3]>; 3] {
    let re2 = &mut game.re2;
    let slots: Vec<usize> = (0..SPLAYER_SLOT)
        .filter(|&slot| re2.characters.0.get(slot).is_some_and(Option::is_some))
        .collect();
    let mut views: Vec<crate::partner2::EnemyView> = slots
        .iter()
        .filter_map(|&slot| re2.characters.0[slot].as_deref())
        .map(|enemy| {
            let (kind, life) = match enemy.zombie.as_ref() {
                Some(zombie) => (enemy.work.kind, zombie.life),
                // A script character's `Life` is -1.
                None => (enemy.kind, -1),
            };
            crate::partner2::EnemyView {
                be_flg: enemy.be_flg,
                kind,
                life,
                pos: enemy.body.pos,
                neck: enemy.neck_place().unwrap_or(enemy.body.pos),
                l_spl: enemy.l_spl,
                dir_spl: enemy.dir_spl,
            }
        })
        .collect();
    let sca = tick
        .room
        .sca
        .as_ref()
        .map_or(&[][..], |sca| sca.records.as_slice());
    let listed = crate::partner2::spl_enemy_ck(
        &mut views,
        re2.enemies,
        body,
        neck,
        sca,
        &mut re2.nearest_dist,
    );
    for (&slot, view) in slots.iter().zip(&views) {
        if let Some(enemy) = re2.characters.0[slot].as_deref_mut() {
            enemy.l_spl = view.l_spl;
            enemy.dir_spl = view.dir_spl;
        }
    }
    re2.nearest_slots = listed.map(|index| index.map(|index| slots[index]));
    listed.map(|index| index.map(|index| views[index].pos))
}

/// `Type`'s bit that gives a character to `Spl_Auto`.
const SPL_AUTO: u16 = 0x400;

/// `_Spl`'s `Spl_Root_ck_sys` for `splayer_work`, which runs before the stop
/// test: on a stopped tick it is all `_Spl` does.
fn partner_root_ck_sys(game: &mut GameState, room: &RoomState, loading: bool) {
    let Some(mut character) = game
        .re2
        .characters
        .0
        .get_mut(SPLAYER_SLOT)
        .and_then(Option::take)
    else {
        return;
    };
    if moves(&character) && character.zombie.is_none() {
        root_ck_sys(game, room, &mut character, loading);
    }
    game.re2.characters.0[SPLAYER_SLOT] = Some(character);
}

/// `Root_ck`'s count of its turn: 7 again after 0.
pub(crate) fn count_root_turn(turn: &mut u8) {
    if *turn & 0x7F == 0 {
        *turn |= 7;
    }
    *turn = turn.wrapping_sub(1);
}

/// `_Spl`'s `Spl_Root_ck_sys` for a scene character in an enemy slot, which
/// runs before the stop test as the partner's does.
fn enemy_spl_root_ck_sys(game: &mut GameState, room: &RoomState, slot: usize, loading: bool) {
    let Some(mut character) = game.re2.characters.0.get_mut(slot).and_then(Option::take) else {
        return;
    };
    if moves(&character) && character.zombie.is_none() {
        root_ck_sys(game, room, &mut character, loading);
    }
    game.re2.characters.0[slot] = Some(character);
}

/// The player's position and facing as an enemy's pass sees them. In the
/// room's load and its last pass (`pending_place`) the player is already where
/// the door, a script's `pos_set` or a driver's warp put them, which the port
/// applies only once the scripts' pass ends.
///
/// An enemy that turns the player (a hold's `DAT_00989f66 = Cdir_y + 0x800`)
/// writes the player's `Cdir_y` at once, and `Game_loop` runs the bodies in
/// slot order with the player last: a body in a later slot reads the new
/// angle on the same tick. The port keeps that turn in `turn_to` until every
/// body has run, so it is the facing from the write on, over a placing's too.
fn player_at(game: &GameState, pending_place: bool) -> ([i32; 3], u16) {
    let (player, player_angle) = game
        .entities
        .first()
        .map_or(([0; 3], 0), |p| (p.pos, p.angle));
    let turned = game.re2.player.turn_to;
    if !pending_place {
        return (player, turned.unwrap_or(player_angle));
    }
    let pending = &game.re2.pending_player;
    (
        pending.pos.unwrap_or(player),
        turned.or(pending.angle).unwrap_or(player_angle),
    )
}

/// `Snd_se_walk` (`0x4EDF40`) for the footfalls of a character's own walk.
/// Its `Floor_check` takes the work's `nFloor` (`+0x106`), not the step's
/// height, and `_Spl` (`0x4EF110`) runs the walk before `Sca_ck_em` steps
/// that floor on a slope: half way up one the walker still sounds the floor
/// it came from.
fn footfall_sounds(
    room: &RoomState,
    character: &mut Character,
) -> Vec<crate::scd2::host::SoundRequest> {
    let floor = character.work.floor;
    character
        .body
        .take_footsteps()
        .into_iter()
        .map(|step| {
            crate::scd2::host::SoundRequest::new(
                crate::se2::footstep_sound(&room.footstep_zones, &step, floor, false, character.id),
                step.pos,
            )
        })
        .collect()
}

/// `loading`: the room's load (see [`player_at`]).
fn root_ck_sys(game: &GameState, room: &RoomState, character: &mut Character, loading: bool) {
    let Some(partner) = character.partner.as_deref_mut() else {
        // Anyone else's `Type` has `0x1000`: its turn counts, and its
        // `Dest` is its `Sce_free2` and `Sce_free3`.
        count_root_turn(&mut character.work.root_turn);
        crate::partner2::scene_dest(&mut character.work, character.kind);
        return;
    };
    let sca = room
        .sca
        .as_ref()
        .map_or(&[][..], |sca| sca.records.as_slice());
    let (player, player_angle) = player_at(game, loading);
    let world = crate::partner2::RootSys {
        guides: &room.guides,
        guides_past: &room.guides_past,
        sca,
        player,
        player_angle,
        player_neck: game.re2.player.neck.position,
        partner: game.re2.partner_bit(),
        root_stack: game.re2.root_stack,
    };
    crate::partner2::root_ck_sys(
        partner,
        &mut character.work,
        character.body.pos,
        character.id,
        character.kind,
        &world,
    );
}

/// What `_Spl` does after a character's routine, whoever it is: the
/// ripples of its footfalls in water (`Snd_se_walk`), its push out of the
/// bodies ([`spl_oba_ck_em`]) and the scene's blood.
fn spl_after_routine(game: &mut GameState, character: &mut Character, slot: usize, old: [i32; 3]) {
    let calls = std::mem::take(&mut character.work.effects);
    esp_calls(game, calls, spl_body(slot));
    spl_oba_ck_em(game, character, old);
    sce_blood(game, character, slot);
}

/// `_Spl`'s `Oba_ck_em`, after the routine of every character it runs, the
/// partner or not: pushed out of the player's box as the player's last
/// `Oba_ck_em2` left it, then out of the bodies in the enemy slots. It leaves
/// `At_em_flg` alone. As `Game_loop` runs the enemy slots before
/// `Player_move`, a character that lands on the player is pushed off it, and
/// the player's own push then finds no body there: room 404's thrown Annette
/// (`main_18`) lands beside Ada.
pub(crate) fn spl_oba_ck_em(game: &GameState, character: &mut Character, old: [i32; 3]) {
    let height = player2::character_height(character.id);
    let width = character.body.radius as u16;
    let pos = character.body.pos;
    let mut atd = crate::zombie2::Atd {
        ofs_x: 0,
        ofs_y: -(height as i16),
        at_w: width,
        at_h: height,
        w: width,
        at: [pos[0], pos[1] - i32::from(height), pos[2]],
    };
    let mut bodies = vec![player_oba(game)];
    bodies.extend(slot_bodies(game));
    // `Op_PartsSort05` has made the head's `Workm` this tick.
    if hair_of(character.id, game) == Some(Hair::Ponytail) {
        character.work.neck.workm = character.work.neck.position;
    }
    character.work.neck.body = Some(pos);
    for other in &bodies {
        crate::zombie2::oba_hit(
            other,
            character.be_flg,
            &mut atd,
            &mut character.body.pos,
            Some(old),
        );
    }
    // The draw after the pushes leaves the head's `Workm` on the pushed body,
    // where her `Spl_enemy_ck` looks from on the next tick.
    player2::follow_pushes(&mut character.work, character.body.pos);
}

/// `_Spl`'s `Sca_ck_em` (`0x4CC730`), after its routine. A `Be_flg` with 8
/// skips the walls, as a zombie's does: room 301's `main_00` sets it on
/// Ben, placed in his bunk, who stays there (`leon_a_219_301`). The mirror
/// takes the place either way.
fn spl_sca_ck_em(room: &RoomState, character: &mut Character) {
    if let Some(partner) = character.partner.as_deref_mut() {
        partner.sca_hit = false;
    }
    let body = &mut character.body;
    let sca = room
        .sca
        .as_ref()
        .filter(|_| character.be_flg & crate::zombie2::BE_NO_SCA == 0);
    let Some(sca) = sca else {
        if room.sca.is_some() {
            body.collision_mirror = [body.pos[0], body.pos[2]];
        }
        return;
    };
    let [old_x, old_z] = body.collision_mirror;
    let prev = [old_x, body.pos[1], old_z];
    let mask = sca_mask(character.id);
    // `1 << (nFloor & 0x1F)`: the floor `Sce_em_set` was given, whatever the
    // body's height. Room 408's `main` places character 0x47 on floor 31,
    // whose bit no wall there has, so its scene can stand the body inside one.
    let floor = character.work.floor;
    let resolved = crate::sca::resolve_on_floor(sca, mask, prev, body.pos, body.radius, floor);
    character.work.neck.body = Some(body.pos);
    body.pos = resolved.pos;
    body.collision_mirror = [body.pos[0], body.pos[2]];
    player2::follow_pushes(&mut character.work, resolved.pos);
    // `Sca_hit_slope` (`0x4E24C0`) writes the checked work's `nFloor`: a
    // partner walking a slope steps hers with the height, as room 409's ramp
    // shows (the trace's `spc`).
    if let Some(floor) = resolved.floor {
        character.work.floor = floor;
    }
    if let Some(partner) = character.partner.as_deref_mut() {
        partner.sca_hit = resolved.hit;
    }
}

/// `Em_init_move`'s `_Spl` calls for a character the room places, each with
/// its `Sca_ck_em`: room 202's Marvin, placed in the wall at the desks'
/// corner, is pushed out while the room loads.
fn em_init_move(
    game: &mut GameState,
    room: &RoomState,
    character: &mut Character,
    tick: &Tick<'_>,
) -> Option<u8> {
    character.with_room = false;
    // `_Spl`'s `Spl_Root_ck_sys` runs before `Spl_Init`, on what the work's
    // memory held, the follow point's kind among it (`heap2::Held::follow`).
    // The second call runs it again, and each counts the turn: room 202's
    // Marvin, whom `Sce_em_set` starts at 2 in slot 0, ends the load at 0, and
    // room 505's Sherry in the train's scene, from 1, at 6.
    root_ck_sys(game, room, character, true);
    let arrived = spl(game, character, tick);
    spl_sca_ck_em(room, character);
    let (start, flags) = character.start;
    if start == 0 {
        return arrived;
    }
    player2::spl_start(&mut character.work, start, flags);
    root_ck_sys(game, room, character, true);
    let arrived = spl(game, character, tick).or(arrived);
    spl_sca_ck_em(room, character);
    arrived
}

/// `PartsWork_set`'s `Parts_num`: the model's mesh objects, which can be more
/// than its skeleton's joints (a zombie's 17 parts on 15 joints, parts 15
/// and 16 hidden by `Em10_Init`; a licker's 23 with its tongue).
pub fn parts_num(model: &Emd) -> u8 {
    model.mesh.objects.len().min(32) as u8
}

/// The tick a character's `_Spl` sees: its own model's banks, the room's
/// animations for its slot, the room's objects (none where nothing moves),
/// and the player's facing (`player_at`).
#[allow(clippy::too_many_arguments)]
pub fn tick_of<'a>(
    room: &'a RoomState,
    game: &GameState,
    character: &Character,
    slot: usize,
    model: &'a Emd,
    held: Option<&'a crate::game::PlayerDamageBank>,
    objects: &'a [crate::objects::ObjectRecord],
    pending_place: bool,
) -> Tick<'a> {
    let empty: (&[Clip], &[Keyframe]) = (&[], &[]);
    let room_anim = room
        .character_anims
        .iter()
        .find(|(anims_slot, _)| usize::from(*anims_slot) == slot)
        .map(|(_, anim)| anim);
    let main = (&model.clips[..], &model.keyframes[..]);
    let sub0 = model
        .banks
        .first()
        .map_or(empty, |bank| (&bank.clips[..], &bank.keyframes[..]));
    // `MrX_init` swaps its main and first sub banks, but for the one `Type`.
    let swapped = character.id == crate::zombie2::MRX_ID && character.work.kind & 0xF != 7;
    let (pld, weapon) = if swapped { (sub0, main) } else { (main, sub0) };
    Tick {
        room,
        skeleton: &model.skeleton,
        morphs: &model.morphs,
        banks: Banks {
            pld,
            weapon,
            room: room_anim.map_or(empty, |anim| (&anim.clips, &anim.keyframes)),
            held: held.map_or(empty, |bank| {
                (bank.clips.as_slice(), bank.keyframes.as_slice())
            }),
        },
        input: Default::default(),
        options: game.player_options,
        id: character.id,
        life: i32::from(i16::MAX),
        poisoned: false,
        stopped: false,
        weapon: Default::default(),
        necks: game.re2.necks(),
        targets: &[],
        neck_targets: &[],
        enemies: 0,
        pushing: false,
        objects,
        bodies: &[],
        key_trg: 0,
        player_angle: Some(player_at(game, pending_place).1),
    }
}

/// `Joint_trans2`'s parts for a character: the pose its banks show, with
/// its work's height and head, composed on its body's matrix (turned by a
/// surface's `super_matrix` when it has one). Returns the parts' world
/// matrices and the pose, or `None` when no pose is up.
pub fn pose_joints(
    room: &RoomState,
    game: &GameState,
    character: &Character,
    slot: usize,
    model: &Emd,
) -> Option<(Vec<crate::anim::Mat4x3>, Keyframe)> {
    let tick = tick_of(
        room,
        game,
        character,
        slot,
        model,
        character.held_bank.as_deref(),
        &[],
        false,
    );
    let mut keyframe = character.work.pose(&character.body.anim, &tick)?;
    character
        .work
        .apply_to_pose(&character.body.anim, &mut keyframe);
    // `Joint_trans2` (`0x4C0CE0`) turns a body by `Cdir_x`, `Cdir_y` and
    // `Cdir_z`: an enemy's pair is its own, and a scene character's is the
    // work's, which a script sets (members 0x0E and 0x10).
    let [pitch, roll] = character.zombie.as_ref().map_or_else(
        || character.work.tilt.map(|axis| axis as u16),
        |zombie| zombie.tilt,
    );
    let arithmetic = crate::anim::Arithmetic::Re2;
    let on_part = character
        .work
        .super_part
        .and_then(|part| game.joint_worlds[0].get(usize::from(part)));
    if let Some(part) = on_part {
        // `pSuper` is a part of the player's: `Cdir` turns on it, and `Pos`
        // is already the place in the world ([`on_player_parts`]).
        let [x, z] = character.work.tilt;
        let local = crate::anim::Mat4x3 {
            r: arithmetic.rotation([x, character.body.angle as i16, z]),
            t: [0; 3],
        };
        let mut matrix = arithmetic.compose(part, &local);
        matrix.t = character.body.pos;
        let mut local = arithmetic.joint_locals(&model.skeleton, &keyframe);
        character.work.pose_locals(&mut local);
        if let Some(zombie) = &character.zombie {
            zombie.stretch_locals(&model.skeleton.children, &mut local);
        }
        let joints = arithmetic.joint_worlds(&model.skeleton, &local, &matrix, &[]);
        return Some((joints, keyframe));
    }
    let mut turn =
        player2::rot_matrix([pitch, character.body.angle, roll].map(|angle| angle as i16));
    if let Some(surface) = &character.work.super_matrix {
        turn = player2::mul_matrix(surface, &turn);
    }
    let mut matrix = player2::Matrix {
        m: turn,
        t: character.body.pos,
    }
    .drawn();
    if let Some(size) = character.zombie.as_ref().and_then(|zombie| zombie.size) {
        let scale = |value: i32| value * i32::from(size) / 0x1000;
        matrix.r = matrix.r.map(|row| row.map(scale));
    }
    let mut local = arithmetic.joint_locals(&model.skeleton, &keyframe);
    character.work.pose_locals(&mut local);
    if let Some(zombie) = &character.zombie {
        zombie.stretch_locals(&model.skeleton.children, &mut local);
    }
    let joints = arithmetic.joint_worlds(&model.skeleton, &local, &matrix, &[]);
    Some((joints, keyframe))
}

/// `Joint_trans2` for every character in play, before `Om_trans`: keep each
/// slot's parts' world matrices
/// ([`crate::scd2::host::Re2State::character_joints`]), which an object
/// hung on a character's joint composes on.
pub fn keep_joints(
    game: &mut GameState,
    room: &RoomState,
    pack: &Pack,
    npc_models: &mut EntityModelCache,
) {
    keep_joints_with(game, room, |character| {
        let skin = crate::enemy::Skin::of(character);
        npc_models.get_skinned(pack, character.model, room.player_flag & 1, skin)
    });
}

/// `Joint_trans2`'s `CompM(pSuper, ...)` for a body hung on a part of the
/// player's (`Be_flg`'s `0x3000000`): `M.t` is `Pos`, so the body's place
/// becomes the one in the world, on the player's pose this tick. The local
/// one is kept for `Em_29` to put back.
pub(crate) fn on_player_parts(game: &mut GameState) {
    let parts = &game.re2.player.parts;
    for character in game.re2.characters.0.iter_mut().flatten() {
        if character.be_flg & 0x300_0000 != 0x300_0000 {
            character.work.super_local = None;
            continue;
        }
        if character.be_flg & 1 == 0 {
            continue;
        }
        let Some(part) = character.work.super_part else {
            continue;
        };
        let Some(Some(matrix)) = parts.get(usize::from(part)) else {
            continue;
        };
        let on_part = |local: [i32; 3]| -> [i32; 3] {
            std::array::from_fn(|axis| {
                let turned: i32 = (0..3)
                    .map(|index| i32::from(matrix.m[axis][index]) * local[index])
                    .sum();
                matrix.t[axis] + (turned >> 12)
            })
        };
        let local = character.body.pos;
        // A draw no move of its came before (START's) composes the place in
        // the world again: the local one stays the first draw's.
        character.work.super_local.get_or_insert(local);
        let pos = on_part(local);
        character.body.pos = pos;
        // Its parts are composed on that `M`.
        let turn = player2::mul_matrix(
            &matrix.m,
            &character.work.body_rotation(character.body.angle),
        );
        if let Some(zombie) = character.zombie.as_mut() {
            zombie.pose_tree.place(turn, pos);
        }
    }
}

/// The parts of a character that this draw sends to `MarniSortEmdGallery`, by
/// bit (`Joint_trans2`, `ko_joint_trans2`): where cut `cut` has its place in
/// view and `Be_flg`'s `0x80000` is down, all of them, else those with `0x1000`
/// or `0x8000`; one with `0x8000` goes by its own place, which has to be in view
/// itself. None out of play or with `0x4000`. `places` is each part's, `None`
/// for one no draw has placed.
fn parts_sent(
    character: &Character,
    room: &RoomState,
    cut: usize,
    places: &[Option<[i32; 3]>],
) -> u32 {
    let work = &character.work;
    let in_view = |[x, _, z]: [i32; 3]| room.in_view_of_cut(cut, x, z).unwrap_or(true);
    let whole = character.be_flg & 0x80000 == 0 && in_view(character.body.pos);
    (places.iter().enumerate().take(32))
        .filter(|&(part, place)| {
            let own = work.own_view_parts & 1 << part != 0;
            if own {
                place.is_some_and(in_view)
            } else {
                whole || work.own_light_parts & 1 << part != 0
            }
        })
        .fold(0, |sent, (part, _)| sent | 1 << part)
        & !(work.hidden_parts | work.unseen_parts)
}

/// Where a character's `count` parts are for [`parts_sent`]: on the skeleton's
/// `joints`, but for those hung on them or off the body.
fn part_places(
    character: &Character,
    joints: &[crate::anim::Mat4x3],
    count: usize,
) -> Vec<Option<[i32; 3]>> {
    let mut places: Vec<_> = joints.iter().map(|joint| Some(joint.t)).collect();
    places.resize(count.max(joints.len()), None);
    if let Some(zombie) = &character.zombie {
        let off = zombie.detached().chain(zombie.loose_parts());
        let off: Vec<_> = off.map(|(part, at)| (usize::from(part), at.t)).collect();
        for (part, place) in places.iter_mut().enumerate() {
            if let Some(&(_, at)) = off.iter().find(|&&(other, _)| other == part) {
                *place = Some(at);
            } else if part >= joints.len()
                || zombie
                    .hung
                    .is_some_and(|hung| usize::from(hung.part) == part)
            {
                *place = zombie.drawn_part(part).map(|matrix| matrix.drawn().t);
            }
        }
    }
    places
}

/// [`keep_joints`] with each character's model from `model`: the slots of
/// the characters the draw poses (in play, and not a zombie waiting for the
/// room's scripts), the others empty.
fn keep_joints_with(
    game: &mut GameState,
    room: &RoomState,
    mut model: impl FnMut(&Character) -> Option<std::sync::Arc<Emd>>,
) {
    on_player_parts(game);
    let cut = game.re2.drawn_cut();
    let characters = &game.re2.characters.0;
    let mut kept = vec![Vec::new(); characters.len()];
    let mut sent = vec![0; characters.len()];
    for (slot, character) in characters.iter().enumerate() {
        let Some(character) = character
            .as_deref()
            .filter(|c| c.be_flg & 1 != 0 && !awaits_script(c))
        else {
            continue;
        };
        let Some(model) = model(character) else {
            continue;
        };
        if let Some((joints, _)) = pose_joints(room, game, character, slot, &model) {
            let places = part_places(character, &joints, model.mesh.objects.len());
            sent[slot] = parts_sent(character, room, cut, &places);
            kept[slot] = joints;
        }
    }
    game.re2.character_joints = kept;
    for (character, sent) in game.re2.characters.0.iter_mut().zip(sent) {
        if let Some(zombie) = character.as_mut().and_then(|c| c.zombie.as_mut()) {
            zombie.sent_parts |= sent;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::state::RoomId;

    /// A script's `Sce_free3` names a body by its `player_work` index: 0 the
    /// player, 2 on the enemy slots. Any other word names nobody, the
    /// lowest one included.
    #[test]
    fn a_scene_word_that_names_no_body_finds_none() {
        let mut game = GameState::default();
        game.entities[0].pos = [1, 2, 3];
        assert_eq!(body_of(&game, 0), Some([1, 2, 3]));
        for index in [2, -1, i16::MIN, i16::MAX] {
            assert_eq!(body_of(&game, index), None);
        }
    }

    /// Room 304's `sce_espr_on` on the player's part 8, at a vector off
    /// it: the effect starts on the part's `Workm` as the last tick left
    /// it (the neck's turn and all), the vector turned with the part.
    #[test]
    fn a_player_parts_effect_turns_its_vector_with_the_parts_workm() {
        let turned = player2::Matrix {
            m: player2::rot_matrix([0, 1024, 0]),
            t: [100, -1500, 200],
        };
        let mut work = player2::Work::default();
        assert_eq!(work.workm(8), None, "no tick has left one");
        work.parts = vec![None; 9];
        work.parts[8] = Some(turned);
        let world = work.workm(8).unwrap();
        assert_eq!(world, turned);
        assert_eq!(
            crate::esp2::apply_matrix(&world, [0, 0, 100]),
            [200, -1500, 200]
        );
        assert_eq!(
            crate::esp2::apply_matrix(&world, [100, 0, 0]),
            [100, -1500, 100]
        );
    }

    /// `pl_mv05_w1_t2` calls `Shoot_camera` on the shot's first tick, before
    /// `Weapon_at_ck`: a handgun fired past the camera draws the spark's
    /// three `Rnd`s, and `hard_mode`'s roll for the body it hit takes the two
    /// after them (#500). The roll reads `hard_mode` and the room, and in
    /// room 103 it is drawn and changes nothing.
    #[test]
    fn a_shots_draws_are_the_cameras_and_then_the_hard_mode_hits() {
        use crate::zombie2::Rnd;
        // `weapon2`'s own test of `Shoot_camera`: Leon's hand along -X, and a
        // camera on its line.
        let line = crate::weapon2::ShotLine {
            from: [18162, -2505, -2675],
            matrix: [[1, -4094, 11], [-4097, -4, 8], [-10, -10, -4094]],
        };
        let cut = crate::state::Cut {
            pos: [15164, -2388, -2682],
            look_at: [22356, -2466, 522],
            ..Default::default()
        };
        let hit = crate::weapon2::Hit {
            slot: 1,
            id: 0x10,
            weapon: 2,
            high: false,
            band: 1,
            region: 2,
            damage: 15,
            stun: 2,
            count: 5,
            flags: 0x12,
        };
        let after = |seed: u16, draws: usize| {
            let mut rnd = Rnd(seed);
            for _ in 0..draws {
                rnd.draw();
            }
            rnd.0
        };
        let roll = |seed: u16| {
            let mut rnd = Rnd(seed);
            let shift = rnd.draw() & 3;
            (rnd.draw() >> shift) & 0xF == 0
        };
        // A roll that comes up after the camera's three draws, and wouldn't
        // have before them.
        let seed = (0..=u16::MAX)
            .find(|&seed| !roll(seed) && roll(after(seed, 3)))
            .unwrap();
        let shoot = |room: &str, hard: bool, camera: bool| {
            let mut game = GameState::default();
            game.id = RoomId::parse(room).unwrap();
            game.re2.hard_mode = hard;
            game.equipped_weapon_id = 2;
            game.re2.rnd = Rnd(seed);
            game.re2.player.shot_line = camera.then_some(line);
            game.re2.player.hit = Some(hit);
            shot_draws(&mut game, Some(&cut));
            let hit = game.re2.player.hit.unwrap();
            (hit.weapon, hit.damage, game.re2.rnd.0)
        };
        assert_eq!(shoot("1180", true, true), (6, 900, after(seed, 5)));
        assert_eq!(shoot("1180", true, false), (2, 15, after(seed, 2)));
        assert_eq!(shoot("1180", false, true), (2, 15, after(seed, 3)));
        assert_eq!(shoot("1030", true, true), (2, 15, after(seed, 5)));
        assert_eq!(shoot("a030", true, true), (2, 15, after(seed, 5)));
        assert_eq!(shoot("2030", true, true), (6, 900, after(seed, 5)));
    }

    /// `_Spl`'s per-Id table: the odd ids from 0x51 to 0x5B reach
    /// `Op_PartsSort05`, and 0x45 and 0x4F reach it only under 4:255.
    #[test]
    fn the_npcs_that_write_the_players_head_on_load() {
        let mut game = GameState::default();
        assert_eq!(hair_of(0x51, &game), Some(Hair::Ponytail));
        assert_eq!(hair_of(0x5B, &game), Some(Hair::Ponytail));
        assert_eq!(hair_of(0x50, &game), None);
        assert_eq!(hair_of(0x5C, &game), None);
        assert_eq!(hair_of(0x45, &game), None);
        assert_eq!(hair_of(0x4F, &game), None);
        game.re2.set_flag(crate::scd2::host::COMMON_BANK, 0xFF, 1);
        assert_eq!(hair_of(0x45, &game), Some(Hair::Waist));
        assert_eq!(hair_of(0x4F, &game), Some(Hair::Waist));
        assert_eq!(hair_of(0x47, &game), None);
    }

    #[test]
    fn parts_num_counts_the_meshs_parts_not_the_skeletons_joints() {
        use crate::model::{Skeleton, Texture8, Tmd, TmdObject};
        // A zombie's model: 15 joints, 17 parts. `Em10_Init` hides parts 15
        // and 16, which the original's `Parts_num` (17 in room 204's body)
        // still counts.
        let model = Emd {
            skeleton: Skeleton {
                relative: vec![[0; 3]; 15],
                children: vec![Vec::new(); 15],
            },
            keyframes: Vec::new(),
            clips: Vec::new(),
            damage_clips: Vec::new(),
            damage_keyframes: Vec::new(),
            banks: Vec::new(),
            mesh: Tmd {
                objects: vec![TmdObject::default(); 17],
            },
            texture: Texture8 {
                width: 0,
                height: 0,
                indices: Vec::new(),
                palettes: Vec::new(),
                stp: Vec::new(),
            },
            morphs: Vec::new(),
            triangles: Vec::new(),
            marni: None,
        };
        assert_eq!(parts_num(&model), 17);
    }

    /// The alligator's neck, boxes and reach go by its parts as the last draw
    /// left them, which its blast shrinks (`Size`): the neck of
    /// `alligator_blast_40a` turns on after it, and comes to rest at tick 1401.
    #[test]
    fn the_alligators_parts_are_kept_at_the_size_they_are_drawn() {
        let model = posable_model();
        for size in ["", "e:set_size(0x800)"] {
            let mut writer = crate::pack::PackWriter::new();
            let script = format!("function update(e) e:clip(0, 0, 0) e:joint(0x100) {size} end");
            writer
                .add("enemy/23/enemy.lua", script.into_bytes())
                .unwrap();
            let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
            let mut lua = crate::enemy::LuaEnemyHost::new();
            let mut body = sherry(0);
            body.id = crate::zombie2::ALLIGATOR_ID;
            body.model = body.id;
            body.partner = None;
            body.body.pos = [-16205, 0, -24000];
            body.body.angle = 0x200;
            body.work.routine = [1, 0, 0, 0];
            let mut zombie = crate::zombie2::Zombie::default();
            let mut tick = |body: &mut Character, zombie: &mut crate::zombie2::Zombie| {
                let _ = run_zombie(
                    &mut GameState::default(),
                    &RoomState::default(),
                    &pack,
                    Some(&mut lua),
                    body,
                    zombie,
                    0,
                    &model,
                    false,
                    false,
                );
            };
            tick(&mut body, &mut zombie);
            assert!(zombie.drawn.iter().any(Option::is_some));
            assert_eq!(zombie.parts, zombie.drawn, "{size}");
            // The head that the blast blew off stays, for the boxes, where it
            // was last drawn.
            let head = player2::Matrix {
                m: player2::rot_matrix([0; 3]),
                t: [5000, -3000, 9000],
            };
            zombie.drawn[7] = Some(head);
            body.work.hidden_parts |= 1 << 7;
            tick(&mut body, &mut zombie);
            assert_eq!(zombie.atd.at, [8000, -3000, 9000], "{size}");
        }
    }

    /// A model of 15 joints with one clip of one keyframe, at rest.
    pub(crate) fn posable_model() -> Emd {
        use crate::model::{Clip, ClipFrame, Skeleton, Texture8, Tmd, TmdObject};
        Emd {
            skeleton: Skeleton {
                relative: vec![[0, -100, 0]; 15],
                children: (0..15)
                    .map(|joint| {
                        if joint < 14 {
                            vec![joint + 1]
                        } else {
                            Vec::new()
                        }
                    })
                    .collect(),
            },
            keyframes: vec![Keyframe {
                offset: [0; 3],
                vertex: [0; 3],
                rotations: vec![[0; 3]; 15],
            }],
            clips: vec![Clip {
                frames: vec![ClipFrame::default()],
            }],
            damage_clips: Vec::new(),
            damage_keyframes: Vec::new(),
            banks: Vec::new(),
            mesh: Tmd {
                objects: vec![TmdObject::default(); 15],
            },
            texture: Texture8 {
                width: 0,
                height: 0,
                indices: Vec::new(),
                palettes: Vec::new(),
                stp: Vec::new(),
            },
            morphs: Vec::new(),
            triangles: Vec::new(),
            marni: None,
        }
    }

    /// `Game_loop`'s pass under `fg_stop` outside the room's own tick (the
    /// status screen's and the item box's open and close, the get-item
    /// window's): a stopped zombie does its `Root_ck`, which counts its turn
    /// (`+0x150`) down, 7 again after 0, and nothing else: it doesn't move,
    /// its routine and damage count hold, and the room's own stop is left
    /// as it was.
    #[test]
    fn a_stopped_pass_counts_a_zombies_turn_and_nothing_else() {
        let model = std::sync::Arc::new(posable_model());
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.set_sight_turn(3);
        zombie.damage_cnt = 2;
        let mut character = sherry(0);
        character.id = 0x10;
        character.model = 0x10;
        character.partner = None;
        character.body.pos = [1000, 0, 2000];
        character.body.angle = 0x400;
        character.work.routine = [1, 0, 0, 0];
        character.zombie = Some(zombie);
        let mut game = GameState::default();
        game.re2.characters.0 = vec![Some(Box::new(character))];
        let mut turns = Vec::new();
        for _ in 0..5 {
            run_load_stop_with(&mut game, &RoomState::default(), &pack, None, |_| {
                Some(model.clone())
            });
            let character = game.re2.characters.0[0].as_deref().unwrap();
            let zombie = character.zombie.as_ref().unwrap();
            turns.push(zombie.sight_turn());
            assert_eq!(character.body.pos, [1000, 0, 2000], "no move");
            assert_eq!(character.body.angle, 0x400, "no turn");
            assert_eq!(character.work.routine, [1, 0, 0, 0], "its routine holds");
            assert_eq!(zombie.damage_cnt, 2, "its damage count holds");
        }
        assert_eq!(turns, [2, 1, 0, 6, 5], "Root_ck's turn");
        assert!(!game.re2.enemies_stopped(), "the room's stop as it was");
    }

    /// A pack with G5's two scripts.
    fn g5_pack() -> Pack {
        let mut writer = crate::pack::PackWriter::new();
        for (id, script) in [
            ("36", include_str!("../games/re2/enemy/36/enemy.lua")),
            ("37", include_str!("../games/re2/enemy/37/enemy.lua")),
        ] {
            let path = format!("enemy/{id}/enemy.lua");
            writer.add(&path, script.as_bytes().to_vec()).unwrap();
        }
        let eyes = include_bytes!("../games/re2/lib/eyes.lua");
        writer.add("lib/eyes.lua", eyes.to_vec()).unwrap();
        Pack::from_bytes(writer.to_bytes().unwrap()).unwrap()
    }

    /// `Em_init_move` takes `fg_stop`'s 0x20000000 down for the inits and puts
    /// it back: room 609's lickers start under the scene that stops them.
    #[test]
    fn the_loads_inits_run_under_the_enemies_stop() {
        use crate::zombie2::{G5_ID, Zombie};
        let model = std::sync::Arc::new(posable_model());
        let mut body = sherry(0);
        body.id = G5_ID;
        body.model = G5_ID;
        body.partner = None;
        body.with_room = true;
        body.zombie = Some(Zombie::default());
        for stopped in [true, false] {
            let mut lua = crate::enemy::LuaEnemyHost::new();
            let mut game = GameState::default();
            game.re2.characters.0 = vec![Some(Box::new(body.clone()))];
            game.re2.set_enemies_stopped(stopped);
            game.re2.door_stops_lowered = 0;
            let room = RoomState::default();
            init_with(&mut game, &room, &g5_pack(), Some(&mut lua), |_| {
                Some(model.clone())
            });
            let started = game.re2.characters.0[0].as_deref().unwrap();
            assert_eq!(started.work.routine, [1, 2, 0, 0], "{stopped}");
            assert!(!started.with_room);
            assert_eq!(game.re2.enemies_stopped(), stopped);
            // A door a script opens still holds them.
            assert_eq!(game.re2.door_stops_lowered, 0);
        }
    }

    /// The core's lunge through the script's own calls: as it shoots out, a
    /// player within 1500 of the point 900 ahead of the core's box, where
    /// the last tick left it, is struck for 40, which their life above 120
    /// makes 60, and staggers; the body goes an eighth as fast as the core.
    /// One further off isn't touched.
    #[test]
    fn g5s_lunge_bites_a_player_ahead_of_the_cores_box() {
        use crate::zombie2::{G5_ID, Zombie};
        let model = posable_model();
        let pack = g5_pack();
        let room = RoomState::default();
        for (player_x, bitten) in [(4300 + 1400, true), (4300 + 1600, false)] {
            let mut lua = crate::enemy::LuaEnemyHost::new();
            let mut body = sherry(0);
            body.id = G5_ID;
            body.model = G5_ID;
            body.partner = None;
            body.body.pos = [1160, 0, -23400];
            body.body.angle = 0;
            let mut zombie = Zombie::default();
            let mut game = GameState::default();
            game.re2.characters.0 = vec![None; 5];
            game.entities[0].pos = [player_x, 0, -23400];
            game.entities[0].health = 200;
            let mut tick = |game: &mut GameState, body: &mut Character, zombie: &mut Zombie| {
                let lua = Some(&mut lua);
                let _ = run_zombie(
                    game, &room, &pack, lua, body, zombie, 0, &model, false, false,
                );
            };
            // The init, which leaves the core's box 2200 ahead: its point
            // is at 1160 + 2200 + 900.
            tick(&mut game, &mut body, &mut zombie);
            assert_eq!(zombie.vars()[22], 1160 + 2200);
            // The lunge's second step, at a speed of 0x300.
            zombie.set_var(0, 1);
            zombie.set_var(1, 2);
            zombie.set_var(3, 0x300);
            tick(&mut game, &mut body, &mut zombie);
            assert_eq!(body.body.pos[0], 1160 + 0x60, "{player_x}");
            assert_eq!(zombie.vars()[21], 2200 + 500, "{player_x}");
            let player = &game.re2.player;
            if bitten {
                assert_eq!(game.entities[0].health, 140);
                assert_eq!(player.routine, [2, 2, 0, 0]);
                assert_eq!(zombie.vars()[2], 9, "the bite bleeds for ten ticks");
            } else {
                assert_eq!(game.entities[0].health, 200);
                assert_ne!(player.routine[0], 2);
                assert_eq!(zombie.vars()[2], 0);
            }
        }
    }

    /// The part G1's landing drops, through the script's own calls: the init
    /// hangs it on the arm with a turn (`0x48a540`); as `Timer0` runs out it
    /// comes loose from the last draw's `Workm`, turned on about its own axes
    /// (`MulMatrix`), and each tick after turns it on about the room's
    /// (`MulMatrix2`) by `Timer1` and moves it down by `Timer0` (`0x48ccb0`).
    #[test]
    fn g1s_landing_hangs_a_part_and_drops_it() {
        use crate::player2::{mul_matrix, rot_matrix};
        use crate::zombie2::{G1_ID, OwnHung, Zombie};
        let model = posable_model();
        let mut writer = crate::pack::PackWriter::new();
        let script = include_bytes!("../games/re2/enemy/30/enemy.lua");
        let path = "enemy/30/enemy.lua";
        writer.add(path, script.to_vec()).unwrap();
        let eyes = include_bytes!("../games/re2/lib/eyes.lua");
        writer.add("lib/eyes.lua", eyes.to_vec()).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let mut body = sherry(0);
        body.id = G1_ID;
        body.model = G1_ID;
        body.partner = None;
        body.work.kind = 2;
        body.body.angle = 0x400;
        let mut zombie = Zombie::default();
        let mut game = GameState::default();
        game.re2.characters.0 = vec![None; 2];
        let room = RoomState::default();
        let mut tick = |body: &mut Character, zombie: &mut Zombie| {
            let (game, lua) = (&mut game, Some(&mut lua));
            let _ = run_zombie(
                game, &room, &pack, lua, body, zombie, 1, &model, false, false,
            );
        };
        tick(&mut body, &mut zombie);
        assert_eq!(body.work.routine[1], 11);
        let hung = OwnHung {
            part: 0x11,
            on: 6,
            at: [0xC, 0x86, 0x1E],
            turn: [-200, 0, 0],
        };
        assert_eq!(zombie.own_hung, [hung]);
        let drawn = zombie.drawn_part(0x11).unwrap();
        let arm = zombie.drawn_part(6).unwrap();
        assert_eq!(drawn.m, mul_matrix(&arm.m, &rot_matrix(hung.turn)));
        assert!(zombie.loose.is_empty());

        body.work.routine = [1, 11, 6, 0];
        zombie.timers = (0, 20, 0, 0);
        tick(&mut body, &mut zombie);
        assert_eq!(body.work.routine[2], 7);
        assert_eq!(zombie.own_hung[0].turn, [-180, 0, 0]);
        let [loose] = zombie.loose[..] else {
            panic!("the part isn't loose");
        };
        let m = mul_matrix(&drawn.m, &rot_matrix([600, 0, 0x400]));
        assert_eq!((loose.part, loose.matrix.m), (0x11, m));
        assert_eq!(loose.matrix.t, [-0x3543, drawn.t[1] - 2000, -0x4450]);

        tick(&mut body, &mut zombie);
        // `Timer1` is 20, 3 more and, below `Timer0` 5, 6 less.
        let on = mul_matrix(&rot_matrix([17, 0, 0]), &m);
        assert_ne!(on, mul_matrix(&m, &rot_matrix([17, 0, 0])));
        assert_eq!(zombie.loose[0].matrix.m, on);
        assert_eq!(zombie.loose[0].matrix.t[1], drawn.t[1] - 2000 + 30);
    }

    /// `Em_36`'s tick with its own script: nothing while the room is stopped;
    /// otherwise `Damage_cnt` counts down, the script runs and `Oba_set_ofs`
    /// puts the box 2000 behind the body and 1500 up. What the script writes
    /// in the tentacles' works is done as its run ends: the one in play
    /// takes it, and a write to an empty work is dropped. A tentacle's init
    /// reads the body's place, and its quake's bit goes in the body's field.
    #[test]
    fn g5s_tick_places_its_box_and_writes_in_the_other_works() {
        use crate::zombie2::{G5_ARM_ID, G5_ID, Zombie};
        let model = posable_model();
        let pack = g5_pack();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let placed = |id: u8| {
            let mut character = sherry(0);
            character.id = id;
            character.model = id;
            character.partner = None;
            character
        };
        let room = RoomState::default();
        let mut body = placed(G5_ID);
        body.body.pos = [1160, 0, -23400];
        body.body.angle = 0;
        let mut zombie = Zombie::default();
        let mut arm = placed(G5_ARM_ID);
        arm.work.routine = [1, 8, 0, 0];
        let mut arm_zombie = Zombie::default();
        arm_zombie.set_var(4, 77);
        arm.zombie = Some(arm_zombie);
        let mut game = GameState::default();
        game.re2.characters.0 = vec![None, Some(Box::new(arm)), None, None, None];
        let mut tick = |game: &mut GameState, body: &mut Character, zombie: &mut Zombie| {
            let lua = Some(&mut lua);
            let _ = run_zombie(
                game, &room, &pack, lua, body, zombie, 0, &model, false, false,
            );
        };
        // Stopped, it doesn't run its init.
        game.re2.set_enemies_stopped(true);
        zombie.damage_cnt = 5;
        tick(&mut game, &mut body, &mut zombie);
        assert_eq!((body.work.routine, zombie.damage_cnt), ([0; 4], 5));
        assert_eq!(zombie.atd.at, [0; 3]);
        game.re2.set_enemies_stopped(false);
        // The init, and the box where `Oba_set_ofs` leaves it.
        tick(&mut game, &mut body, &mut zombie);
        assert_eq!((body.work.routine, zombie.life), ([1, 2, 0, 0], 600));
        assert_eq!(zombie.atd.at, [1160 - 2000, -1500, -23400]);
        // The parts `Em36_Init` takes off the skeleton and hangs on the
        // body's own: the core on part 0, and its three on the core.
        assert_eq!(
            zombie
                .own_hung
                .iter()
                .map(|hung| (hung.part, hung.on, hung.at))
                .collect::<Vec<_>>(),
            [
                (2, 0, [0x708, 0x1194, 0]),
                (3, 0, [800, 500, 0]),
                (4, 2, [0x6A2, -0x576, 0]),
                (5, 2, [0x598, -0xA83, 0x3FF]),
                (6, 2, [0x596, -0x8EC, -0x81E]),
            ]
        );
        // The core's box, 2200 ahead by the init, and where the script reads
        // it back; it follows the offset the script's lunge gives it.
        let core = |zombie: &Zombie| (zombie.more_atd[0].at, zombie.vars()[22], zombie.vars()[23]);
        assert_eq!(zombie.more_atd.len(), 1);
        assert_eq!(core(&zombie), ([1160 + 2200, -1500, -23400], 3360, -23400));
        zombie.set_var(21, 3700);
        tick(&mut game, &mut body, &mut zombie);
        assert_eq!(core(&zombie), ([1160 + 3700, -1500, -23400], 4860, -23400));
        zombie.set_var(21, 2200);
        zombie.damage_cnt = 5;
        tick(&mut game, &mut body, &mut zombie);
        assert_eq!(zombie.damage_cnt, 4);
        // The scene's step 1 starts the first tentacle's entrance on its
        // tick 10, and the third's, which isn't there, on 30.
        let arm_of = |game: &GameState| {
            let arm = game.re2.characters.0[1].as_deref().unwrap();
            (arm.work.routine, arm.zombie.as_ref().unwrap().vars()[4])
        };
        body.work.routine = [1, 2, 1, 0];
        for _ in 0..9 {
            tick(&mut game, &mut body, &mut zombie);
        }
        assert_eq!(arm_of(&game), ([1, 8, 0, 0], 77));
        tick(&mut game, &mut body, &mut zombie);
        assert_eq!(arm_of(&game), ([1, 8, 1, 0], 0));
        for _ in 0..25 {
            tick(&mut game, &mut body, &mut zombie);
        }
        assert_eq!(arm_of(&game), ([1, 8, 1, 0], 0));
        assert_eq!(body.work.routine, [1, 2, 1, 0]);
        // A tentacle in the second work: its init stands it at its root by
        // the body's place, and its quake raises its bit of the body's.
        let mut arm = game.re2.characters.0[1].take().unwrap();
        let mut arm_zombie = arm.zombie.take().unwrap();
        arm.work.routine = [0; 4];
        body.zombie = Some(zombie);
        game.re2.characters.0[0] = Some(Box::new(body));
        let mut tick = |game: &mut GameState, arm: &mut Character, zombie: &mut Zombie| {
            let lua = Some(&mut lua);
            let _ = run_zombie(
                game, &room, &pack, lua, arm, zombie, 1, &model, false, false,
            );
        };
        tick(&mut game, &mut arm, &mut arm_zombie);
        assert_eq!(arm.work.routine, [1, 8, 0, 0]);
        assert_eq!(arm.body.pos, [1160 + 965, -2243, -23400 - 1933]);
        // Its parts' sizes scale the next part's place in the draw: all of
        // it is in its root while it waits, and at its whole length nothing
        // is scaled.
        let none = [0, 0x1000, 0x1000];
        assert_eq!(arm_zombie.stretch, [(1, none), (2, none), (3, none)]);
        arm.work.routine[1] = 5;
        arm_zombie.set_var(4, 0x1100);
        arm_zombie.set_var(15, 0x20);
        arm_zombie.set_var(16, 0x10);
        tick(&mut game, &mut arm, &mut arm_zombie);
        assert_eq!(
            arm_zombie.stretch,
            [
                (1, [0x1100, 0xFE0, 0x1010]),
                (2, [0x1100, 0x1000, 0x1000]),
                (3, [0x1100, 0x1000, 0x1000]),
            ]
        );
        arm_zombie.set_var(4, 0x1000);
        arm_zombie.set_var(15, 0);
        arm_zombie.set_var(16, 0);
        tick(&mut game, &mut arm, &mut arm_zombie);
        assert_eq!(arm_zombie.stretch, []);
        arm.work.routine[1] = 8;
        let quake = |game: &GameState| {
            let body = game.re2.characters.0[0].as_deref().unwrap();
            body.zombie.as_ref().unwrap().vars()[7]
        };
        assert_eq!(quake(&game), 0);
        arm_zombie.set_var(3, 2);
        tick(&mut game, &mut arm, &mut arm_zombie);
        assert_eq!((quake(&game), arm_zombie.vars()[3]), (2, 1));
        tick(&mut game, &mut arm, &mut arm_zombie);
        tick(&mut game, &mut arm, &mut arm_zombie);
        assert_eq!((quake(&game), arm_zombie.vars()[3]), (0, 0));
    }

    /// A tentacle's init makes a second work in the first free slot, an
    /// `Em_37` of `Type` 8 in play with `Be_flg`'s 8, where the tentacle
    /// stands, and keeps its slot. That work's run (`Em37_ob_at1`) puts its
    /// four boxes where the tentacle said its parts are, pushes the player
    /// out of each in turn (by no more than 100 a box with `Be_flg`'s
    /// 0x100000), raises `+0x220`'s 2 and 4 in the tentacle for a touch and
    /// drops them for none, and takes itself out of play. Its `Damage_cnt`
    /// doesn't count down as a tentacle's does.
    #[test]
    fn g5s_tentacle_makes_a_work_whose_boxes_push_the_player() {
        use crate::zombie2::{G5_ARM_ID, G5_ID, Zombie};
        let model = posable_model();
        let pack = g5_pack();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let placed = |id: u8| {
            let mut character = sherry(0);
            character.id = id;
            character.model = id;
            character.partner = None;
            character.zombie = Some(Zombie::default());
            character
        };
        let room = RoomState::default();
        let mut body = placed(G5_ID);
        body.body.pos = [1160, 0, -23400];
        let mut game = GameState::default();
        game.re2.characters.0 = vec![Some(Box::new(body)), None];
        for _ in 2..=4 {
            game.re2
                .characters
                .0
                .push(Some(Box::new(placed(G5_ARM_ID))));
        }
        let mut tick = |game: &mut GameState, character: &mut Character, slot: usize| {
            let mut zombie = character.zombie.take().unwrap();
            let lua = Some(&mut lua);
            let _ = run_zombie(
                game,
                &room,
                &pack,
                lua,
                character,
                &mut zombie,
                slot,
                &model,
                false,
                false,
            );
            character.zombie = Some(zombie);
        };
        let mut arm = placed(G5_ARM_ID);
        tick(&mut game, &mut arm, 1);
        let at = arm.body.pos;
        assert_eq!(at, [1160 + 965, -2243, -23400 - 1933]);
        assert_eq!(arm.zombie.as_ref().unwrap().vars()[6], 5);
        arm.zombie.as_mut().unwrap().damage_cnt = 5;
        tick(&mut game, &mut arm, 1);
        assert_eq!(arm.zombie.as_ref().unwrap().damage_cnt, 4);
        game.re2.characters.0[1] = Some(Box::new(arm));
        let mut boxes = game.re2.characters.0[5].take().expect("the work it made");
        assert_eq!((boxes.id, boxes.kind, boxes.be_flg), (G5_ARM_ID, 8, 9));
        assert_eq!(boxes.body.pos, at);
        assert_eq!(boxes.zombie.as_ref().unwrap().vars()[0], 0);
        // The tentacle's part 3 300 short of the player, at their middle's
        // height; parts 2 and 1 and the point between them far off.
        let stand = |game: &mut GameState| {
            let pos = [5000, 0, -23000];
            game.entities[0].pos = pos;
            game.re2.player.atd = Some(player_atd(game, pos));
            game.re2.player.old_box = Some(player_atd(game, pos).at);
        };
        let parts = [5300, -500, -23000, 0, 0, 0, 0, 0, 0];
        let tell = |boxes: &mut Character| {
            let zombie = boxes.zombie.as_mut().unwrap();
            for (index, value) in parts.into_iter().enumerate() {
                zombie.set_var(1 + index, value);
            }
        };
        let touch = |game: &GameState| {
            let arm = game.re2.characters.0[1].as_deref().unwrap();
            arm.zombie.as_ref().unwrap().vars()[2]
        };
        stand(&mut game);
        tell(&mut boxes);
        boxes.zombie.as_mut().unwrap().damage_cnt = 5;
        tick(&mut game, &mut boxes, 5);
        // 800 and 450 wide and 300 apart, as `SquareRoot0` measures it:
        // out by what they overlap, over the distance and one.
        let apart = crate::sca::square_root0(300 * 300);
        let pushed = 5000 - 300 * (800 + 450 - apart) / (apart + 1);
        assert_eq!(game.entities[0].pos, [pushed, 0, -23000]);
        assert_eq!(game.re2.player.move_to, Some([pushed, -23000]));
        assert_eq!(game.re2.player.atd.unwrap().at[0], pushed);
        assert_eq!(touch(&game), 6);
        let zombie = boxes.zombie.as_ref().unwrap();
        assert_eq!((boxes.be_flg, zombie.damage_cnt), (8, 5));
        assert_eq!((boxes.work.routine, zombie.life), ([1, 0, 0, 0], -1));
        assert_eq!(zombie.atd.at, [5300, -500, -23000]);
        assert_eq!((zombie.atd.at_w, zombie.atd.at_h), (800, 500));
        assert_eq!(zombie.more_atd.len(), 3);
        assert!(
            zombie
                .more_atd
                .iter()
                .all(|atd| (atd.at_w, atd.at_h) == (600, 500))
        );
        // Clear of them, nothing moves and the tentacle is told so.
        boxes.be_flg |= 1;
        tick(&mut game, &mut boxes, 5);
        assert_eq!(game.entities[0].pos, [pushed, 0, -23000]);
        assert_eq!(touch(&game), 0);
        // A stab's tentacle hands its work 0x100000: 100 at most.
        stand(&mut game);
        boxes.be_flg |= 0x10_0001;
        tick(&mut game, &mut boxes, 5);
        assert_eq!(game.entities[0].pos, [4900, 0, -23000]);
        assert_eq!((touch(&game), boxes.be_flg), (6, 0x10_0008));
        // With `Be_flg`'s 2 (the held tentacle's work) it pushes nothing.
        stand(&mut game);
        boxes.be_flg = 0xB;
        tick(&mut game, &mut boxes, 5);
        assert_eq!(game.entities[0].pos, [5000, 0, -23000]);
        assert_eq!((touch(&game), boxes.be_flg), (0, 0xA));
    }

    /// What a tentacle's script reads of its parts and writes of its boxes.
    /// `e:drawn_part_point` gives a part where the last draw left it, until
    /// `e:compose_parts` composes the parts whole from this tick's pose,
    /// which `e:turn_part`'s turn of a part bends and keeps bent while no
    /// frame writes the part. `e:set_box` puts a box at a place with its
    /// width and height, and makes the boxes up to it.
    #[test]
    fn a_tentacles_script_reads_its_drawn_parts_until_it_composes_them() {
        use crate::zombie2::{G5_ARM_ID, Zombie};
        let model = posable_model();
        let script = "
            function update(e)
                local step = e:var(0)
                if step == -1 then
                    e:clip(0, 0, 0)
                    e:joint(0x100)
                    return
                end
                if step == 2 then e:turn_part(1, 0, 0, 0x400) end
                if step >= 1 then e:compose_parts() end
                local x, y, z = e:drawn_part_point(2, 0, 0, 0)
                e:set_var(1, x) e:set_var(2, y) e:set_var(3, z)
                e:set_box(0, x, y, z, 500, 400)
                e:set_box(2, 1, 2, 3, 600, 700)
            end";
        let mut writer = crate::pack::PackWriter::new();
        writer
            .add("enemy/37/enemy.lua", script.as_bytes().to_vec())
            .unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let mut arm = sherry(0);
        arm.id = G5_ARM_ID;
        arm.model = G5_ARM_ID;
        arm.partner = None;
        arm.body.pos = [1000, 0, 2000];
        arm.body.angle = 0;
        arm.work.routine = [1, 0, 0, 0];
        let mut zombie = Zombie::default();
        let room = RoomState::default();
        let mut game = GameState::default();
        game.re2.characters.0 = vec![None, None];
        let mut read = |arm: &mut Character, zombie: &mut Zombie, step: i32| {
            zombie.set_var(0, step);
            let lua = Some(&mut lua);
            let _ = run_zombie(
                &mut game, &room, &pack, lua, arm, zombie, 1, &model, false, false,
            );
            [zombie.vars()[1], zombie.vars()[2], zombie.vars()[3]]
        };
        // Its clip's first frame poses it. Then it reads the parts as the
        // draw left them, wherever that was.
        read(&mut arm, &mut zombie, -1);
        zombie.drawn = (0..4)
            .map(|part| {
                Some(player2::Matrix {
                    m: player2::rot_matrix([0; 3]),
                    t: [5000 + part, -40, 60],
                })
            })
            .collect();
        assert_eq!(read(&mut arm, &mut zombie, 0), [5002, -40, 60]);
        assert_eq!(zombie.atd.at, [5002, -40, 60]);
        assert_eq!(
            (zombie.atd.at_w, zombie.atd.at_h, zombie.atd.w),
            (500, 400, 500)
        );
        assert_eq!(zombie.more_atd.len(), 2);
        let third = zombie.more_atd[1];
        assert_eq!((third.at, third.at_w, third.at_h), ([1, 2, 3], 600, 700));
        // Composed: straight up from where it stands, each part 100 on.
        let straight = read(&mut arm, &mut zombie, 1);
        assert_eq!((straight[0], straight[2]), (1000, 2000));
        assert!(straight[1] <= -200, "{straight:?}");
        // What comes after the body's run reads them there too.
        assert_eq!(zombie.shot_part(2), Some(straight));
        // Part 1 turned a quarter about z: part 2 is 100 to its side.
        let bent = read(&mut arm, &mut zombie, 2);
        assert_eq!(
            ((bent[0] - 1000).abs(), bent[1], bent[2]),
            (100, straight[1] + 100, 2000)
        );
        // The turn stays while no frame of a clip writes the part.
        assert_eq!(read(&mut arm, &mut zombie, 1), bent);
        // The tick's end leaves the parts for the draw as they are posed,
        // bend and all, which the next tick reads.
        assert_eq!(read(&mut arm, &mut zombie, 0), bent);
    }

    /// G5's body reads its parts where the last draw left them too, with the
    /// ones its own draw hangs outside the skeleton: a round's burst on it is
    /// placed from its part 2.
    #[test]
    fn g5s_script_reads_a_part_its_draw_hung() {
        use crate::zombie2::{G5_ID, Zombie};
        let model = posable_model();
        let hung = model.skeleton.relative.len();
        let script = "function update(e)
            local x, y, z = e:drawn_part_point(PART, 0, 0, 10)
            e:set_var(0, x) e:set_var(1, y) e:set_var(2, z)
        end";
        for part in [2, hung] {
            let mut writer = crate::pack::PackWriter::new();
            let script = script.replace("PART", &part.to_string());
            writer
                .add("enemy/36/enemy.lua", script.into_bytes())
                .unwrap();
            let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
            let mut lua = crate::enemy::LuaEnemyHost::new();
            let mut body = sherry(0);
            body.id = G5_ID;
            body.model = G5_ID;
            body.partner = None;
            body.work.routine = [1, 0, 0, 0];
            let mut zombie = Zombie::default();
            zombie.drawn = vec![None; hung + 1];
            zombie.drawn[part] = Some(player2::Matrix {
                m: player2::rot_matrix([0; 3]),
                t: [5000, -40, 60],
            });
            let mut game = GameState::default();
            game.re2.characters.0 = vec![None, None];
            let room = RoomState::default();
            let lua = Some(&mut lua);
            let _ = run_zombie(
                &mut game,
                &room,
                &pack,
                lua,
                &mut body,
                &mut zombie,
                1,
                &model,
                false,
                false,
            );
            assert_eq!(zombie.vars()[..3], [5000, -40, 70], "part {part}");
        }
    }

    /// A tentacle's script sees `enemy_work[0]`, G5's body, as it stands now:
    /// its place and its life, which a strike asks before it lands. The
    /// player's side reads that place too, whichever work holds them.
    #[test]
    fn a_tentacles_script_sees_the_bodys_place_and_life() {
        use crate::zombie2::{G5_ARM_ID, G5_ID, Zombie};
        let model = posable_model();
        let script = "
            function update(e)
                local x, y, z = e:work0_pos()
                e:set_var(1, x) e:set_var(2, y) e:set_var(3, z)
                e:set_var(4, e:work0_life())
            end";
        let mut writer = crate::pack::PackWriter::new();
        writer
            .add("enemy/37/enemy.lua", script.as_bytes().to_vec())
            .unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let placed = |id: u8, pos: [i32; 3]| {
            let mut character = sherry(0);
            character.id = id;
            character.model = id;
            character.partner = None;
            character.body.pos = pos;
            character.work.routine = [1, 0, 0, 0];
            character.zombie = Some(Zombie::default());
            character
        };
        let room = RoomState::default();
        let mut game = GameState::default();
        game.re2.characters.0 = vec![Some(Box::new(placed(G5_ID, [9172, 0, -23400]))), None];
        assert_eq!(work0_place(&game.re2.characters.0), [9172, 0, -23400]);
        assert_eq!(work0_place(&[]), [0; 3]);
        let mut arm = placed(G5_ARM_ID, [10137, -2243, -25333]);
        for life in [600, 0, -1] {
            let body = game.re2.characters.0[0].as_mut().unwrap();
            body.zombie.as_mut().unwrap().life = life;
            let mut zombie = arm.zombie.take().unwrap();
            let lua = Some(&mut lua);
            let _ = run_zombie(
                &mut game,
                &room,
                &pack,
                lua,
                &mut arm,
                &mut zombie,
                1,
                &model,
                false,
                false,
            );
            assert_eq!(zombie.vars()[1..5], [9172, 0, -23400, i32::from(life)]);
            arm.zombie = Some(zombie);
        }
    }

    /// The body runs before the player's bolts fly, and is drawn after: they
    /// have its place from this tick and its parts from the last, and before
    /// any draw at the room's origin.
    #[test]
    fn the_bolts_find_a_body_with_the_parts_of_its_last_draw() {
        let part = crate::bow2::aim_parts(0x1F)[0];
        let at = |x| player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [x, 0, 0],
        };
        let mut character = sherry(0);
        character.id = 0x1F;
        let mut game = GameState::default();
        let mut run = |character: &mut Character, x: i32, drawn: bool| {
            character.body.pos = [x, 0, 0];
            let zombie = character.zombie.get_or_insert_default();
            zombie.drawn = vec![Some(at(x)); usize::from(part) + 1];
            game.re2.characters.0 = vec![Some(Box::new(character.clone()))];
            let bodies = bow_bodies(&game.re2);
            if drawn {
                character.zombie.as_mut().unwrap().keep_draw();
            }
            (bodies[0].target.pos[0], bodies[0].parts[0])
        };
        let origin = Some((part, player2::Matrix::default()));
        assert_eq!(run(&mut character, 100, true), (100, origin), "not drawn");
        let first = Some((part, at(100)));
        assert_eq!(run(&mut character, 200, false), (200, first));
    }

    /// The enemies run before the player, whose switch of target looks at a
    /// body's part 8 where the last draw left it. Before the first, it is
    /// where the parts' setup puts it, at 0.
    #[test]
    fn the_target_switch_looks_at_part_8_where_the_last_draw_left_it() {
        let at = |y| player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [0, y, 0],
        };
        let part = player2::NECK_JOINT as u8;
        let height = |character: Character| {
            let mut game = GameState::default();
            game.re2.characters.0 = vec![Some(Box::new(character))];
            targets_of(&game.re2)[0].part8_y
        };
        let mut body = drawn_body(0x1F, part, at(-1500));
        let drawn = vec![Some(at(-300)); usize::from(part) + 1];
        body.zombie.as_mut().unwrap().drawn = drawn.clone();
        assert_eq!(height(body), -1500);
        let mut undrawn = sherry(0);
        undrawn.zombie.get_or_insert_default().drawn = drawn;
        assert_eq!(height(undrawn), 0);
    }

    /// A shot's line of sight goes to where the last draw left the neck (`Em_ck`
    /// and `Weapon_at_ck` read `Neck_no`'s `Workm`), whichever part that is of
    /// the kind, and not to where the body's run has put it since.
    #[test]
    fn a_shot_looks_at_the_neck_where_the_last_draw_left_it() {
        use crate::zombie2::*;
        let at = |y| {
            let m = player2::rot_matrix([0; 3]);
            Some(player2::Matrix { m, t: [0, y, 0] })
        };
        let height = |id: u8, kind: u16, neck_zero: i32, drawn: bool| {
            let mut body = sherry(0);
            body.id = id;
            body.work.kind = kind;
            body.work.neck.position = Some([0, -300, 0]);
            let zombie = body.zombie.get_or_insert_default();
            zombie.set_var(35, neck_zero);
            if drawn {
                zombie.drawn = (0..32).map(|part| at(-1000 - part)).collect();
                zombie.keep_draw();
            }
            zombie.drawn = vec![at(-300); 32];
            let mut game = GameState::default();
            game.re2.characters.0 = vec![Some(Box::new(body))];
            targets_of(&game.re2)[0].neck_y
        };
        for (id, neck) in [
            (0x1F, 8),
            (DOG_ID, 2),
            (CROW_ID, 8),
            (0x22, 8),
            (ALLIGATOR_ID, 6),
            (0x24, 8),
            (SPIDER_ID, 8),
            (YOUNG_ID, 0),
            (EMBRYO_ID, 0),
            (ADULT_ID, 4),
            (ROACH_ID, 0),
            (MRX_ID, 9),
            (TYRANT_ID, 5),
            (EM2C_ID, 0),
            (EM2D_ID, 1),
            (IVY_ID, 9),
            (VINE_ID, 0),
            (G1_ID, 3),
            (G2_ID, 3),
            (G3_ID, 3),
            (G4_ID, 0x1A),
            (G5_ID, 1),
            (G5_ARM_ID, 3),
            (POISON_IVY_ID, 9),
            (MOTH_ID, 0),
            (LARVA_ID, 0),
            (EM3E_ID, 0),
            (EM3F_ID, 0),
        ] {
            assert_eq!(height(id, 0, 0, true), -1000 - neck, "{id:#x}");
            assert_eq!(height(id, 0, 0, false), 0, "{id:#x} not drawn yet");
        }
        assert_eq!(height(EM2D_ID, 1, 0, true), -1008);
        assert_eq!(height(IVY_ID, 0, 1, true), -1000, "as it hangs");
        // A model without the part: the body's own height.
        let mut body = sherry(0);
        body.body.pos = [0, -70, 0];
        let zombie = body.zombie.get_or_insert_default();
        zombie.drawn = vec![at(-300); player2::NECK_JOINT];
        zombie.keep_draw();
        let mut game = GameState::default();
        game.re2.characters.0 = vec![Some(Box::new(body))];
        assert_eq!(targets_of(&game.re2)[0].neck_y, -70);
        // One drawn at rest: where that draw had it on the body, though its
        // first run has moved it since. A draw goes by one out of play.
        for (be_flg, neck) in [(1, -170), (0, 0)] {
            let mut body = sherry(0);
            body.id = YOUNG_ID;
            body.body.pos = [0, -70, 0];
            body.be_flg = be_flg;
            let zombie = body.zombie.get_or_insert_default();
            zombie.rest_on(&one_part(-100));
            zombie.start_parts_again();
            game.re2.characters.0 = vec![Some(Box::new(body))];
            game.re2.tick_parts_down(None);
            let body = game.re2.characters.0[0].as_deref_mut().unwrap();
            body.be_flg = 1;
            body.body.pos = [0, -2000, 0];
            body.zombie.as_mut().unwrap().drawn = vec![at(-2000)];
            assert_eq!(targets_of(&game.re2)[0].neck_y, neck, "{be_flg}");
        }
        // Out of play, it keeps the draw it had.
        let mut body = drawn_body(YOUNG_ID, 0, at(-300).unwrap());
        body.be_flg = 0;
        body.zombie.as_mut().unwrap().drawn = vec![at(-2000)];
        game.re2.characters.0 = vec![Some(Box::new(body))];
        game.re2.tick_parts_down(None);
        assert_eq!(targets_of(&game.re2)[0].neck_y, -300);
    }

    /// A model of one part, `up` on the body.
    fn one_part(up: i16) -> crate::model::Skeleton {
        crate::model::Skeleton {
            relative: vec![[0, up, 0]],
            children: vec![Vec::new()],
        }
    }

    /// A body in a work another has had doesn't have the other's last draw.
    #[test]
    fn a_reused_work_forgets_where_the_last_draw_left_the_neck() {
        let matrix = player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [0, -1500, 0],
        };
        let mut body = drawn_body(0x1F, 8, matrix);
        let zombie = body.zombie.as_mut().unwrap();
        zombie.old_drawn = Some([0, -70, 0]);
        zombie.start_parts_again();
        zombie.drawn = vec![Some(matrix); 9];
        let mut game = GameState::default();
        game.re2.characters.0 = vec![Some(Box::new(body))];
        let target = targets_of(&game.re2)[0];
        assert_eq!((target.neck_y, target.part8_y), (0, 0));
        // Nor has a bolt.
        let bodies = bow_bodies(&game.re2);
        let mut parts = bodies[0].parts.iter().flatten().peekable();
        assert!(parts.peek().is_some());
        assert!(parts.all(|(_, matrix)| *matrix == player2::Matrix::default()));
        // A draw before its first run has it at rest, not in the other's pose.
        let mut body = sherry(0);
        body.id = crate::zombie2::YOUNG_ID;
        body.body.pos = [0, -70, 0];
        body.be_flg = 1;
        let zombie = body.zombie.get_or_insert_default();
        zombie.pose_tree = player2::PoseTree::chain(1);
        zombie.pose_tree.hang(0, matrix);
        zombie.rest_on(&one_part(-100));
        zombie.start_parts_again();
        game.re2.characters.0 = vec![Some(Box::new(body))];
        game.re2.tick_parts_down(None);
        assert_eq!(targets_of(&game.re2)[0].neck_y, -170);
        // There for a bolt too (#1329).
        let bodies = bow_bodies(&game.re2);
        let mut parts = bodies[0].parts.iter().flatten().peekable();
        assert!(parts.peek().is_some());
        assert!(parts.all(|(_, matrix)| matrix.t == [0, -170, 0]));
    }

    /// `Foot_set_pl` reads the foot from its `Workm`, where the last draw left
    /// it, and puts the pose's foot back there: a zombie a script has moved
    /// since goes back. With no draw yet, the foot is the pose's and nothing
    /// moves.
    #[test]
    fn a_zombie_moved_since_its_draw_goes_back_to_its_planted_foot() {
        let script = "function update(e)
            local x, y, z = e:foot_position()
            e:foot_set(x, y, z)
            x, y, z = e:pos()
            e:set_var(1, x) e:set_var(2, z)
        end";
        let stands = |drawn: Option<[i32; 3]>| {
            let mut zombie = crate::zombie2::Zombie::default();
            let m = player2::rot_matrix([0; 3]);
            zombie.drawn = vec![drawn.map(|t| player2::Matrix { m, t }); 15];
            tick_of_id(0x10, script, &mut zombie);
            [zombie.vars()[1], zombie.vars()[2]]
        };
        assert_eq!(stands(Some([300, -800, -120])), [300, -120]);
        assert_eq!(stands(None), [0, 0]);
    }

    /// A leaping dog bites by part 4's `Workm` (`0x45F7F0`), where the last
    /// draw left it, the neck's turn in it. With no draw yet, it is the
    /// pose's.
    #[test]
    fn a_dogs_jaw_is_where_its_last_draw_left_it() {
        let script = "function update(e)
            local x, z = e:jaw()
            e:set_var(1, x) e:set_var(2, z)
        end";
        let jaw = |drawn: Option<[i32; 3]>| {
            let mut zombie = crate::zombie2::Zombie::default();
            let m = player2::rot_matrix([0; 3]);
            zombie.drawn = vec![drawn.map(|t| player2::Matrix { m, t }); 15];
            zombie.set_var(crate::zombie2::DOG_JAW, 7);
            zombie.set_var(crate::zombie2::DOG_JAW + 1, 7);
            tick_of_id(0x20, script, &mut zombie);
            [zombie.vars()[1], zombie.vars()[2]]
        };
        assert_eq!(jaw(Some([300, -800, -120])), [300, -120]);
        assert_eq!(jaw(None), [0, 0]);
    }

    /// An enemy whose last draw had `part` at `matrix`.
    pub(crate) fn drawn_body(id: u8, part: u8, matrix: player2::Matrix) -> Character {
        let mut character = sherry(0);
        character.id = id;
        let zombie = character.zombie.get_or_insert_default();
        zombie.drawn = vec![Some(matrix); usize::from(part) + 1];
        zombie.keep_draw();
        character
    }

    /// A tick `Player_move` doesn't run still draws a bolt stuck in a body on
    /// the part it is in, where the last draw left that; one that `Be_flg`'s
    /// 0x40 frees stays.
    #[test]
    fn a_stuck_bolt_hangs_from_its_part_under_a_stop() {
        let at = |x| player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [x, 0, 0],
        };
        let part = crate::bow2::aim_parts(0x1F)[1];
        let character = drawn_body(0x1F, part, at(700));
        let mut game = GameState::default();
        hang_bolts(&mut game);
        assert_eq!(game.re2.player.quiver, None);
        game.re2.characters.0 = vec![Some(Box::new(character))];
        let mut hung = |free: u32| {
            let mut quiver = crate::bow2::Quiver::test_stuck(0, part, at(50));
            quiver.bolts[0].flags |= free;
            game.re2.player.quiver = Some(quiver);
            hang_bolts(&mut game);
            game.re2.player.quiver.as_ref().unwrap().bolts[0].world.t[0]
        };
        assert_eq!(hung(0), 750);
        assert_eq!(hung(0x40), 50);
    }

    /// `pl_bow`'s hit gives a crow the step the bolt came by, 800 long, as its
    /// speed: `FUN_00461ff0` has it fall on by half of that. No other body has it.
    #[test]
    fn a_bolt_carries_the_crow_it_kills() {
        use crate::zombie2::{CROW_ID, DOG_ID};
        let hit = |id: u8| {
            let from = player2::Matrix {
                m: player2::rot_matrix([0, 0x180, 0x380]),
                t: [100, -2000, 300],
            };
            let mut game = GameState::default();
            game.equipped_weapon_id = crate::bow2::BOW;
            pl_bow(&mut game, None);
            let quiver = game.re2.player.quiver.as_mut().unwrap();
            quiver.bolts[0].state = 1;
            quiver.bolts[0].world = from;
            let there = from.comp(&player2::Matrix {
                m: player2::rot_matrix([0; 3]),
                t: [0, 800, 0],
            });
            let to = there.t;
            let mut body = drawn_body(id, crate::bow2::aim_parts(id)[0], there);
            body.be_flg = 1;
            body.body.pos = to;
            body.work.spd = [1, 2, 3];
            let zombie = body.zombie.as_mut().unwrap();
            (zombie.life, zombie.atd.at_h) = (10, 1000);
            zombie.atd.at = to;
            game.re2.characters.0 = vec![Some(Box::new(body))];
            pl_bow(&mut game, None);
            let quiver = game.re2.player.quiver.as_ref().unwrap();
            assert_eq!((quiver.bolts[0].state, quiver.bolts[0].world.t), (5, to));
            let body = game.re2.characters.0[0].as_deref().unwrap();
            let step: [_; 3] = std::array::from_fn(|axis| (to[axis] - from.t[axis]) as i16);
            (body.work.spd, step)
        };
        let (spd, step) = hit(CROW_ID);
        assert_eq!(spd, step);
        assert!(step[0] != 0 && step[2] != 0, "{step:?}");
        assert_eq!(hit(DOG_ID).0, [1, 2, 3]);
    }

    /// `Player_move` calls `pl_bow` last, so the move's own effects (its rings
    /// in water) take their slots ahead of the bolts'.
    #[test]
    fn the_moves_effects_come_before_the_bolts() {
        let mut game = GameState::default();
        game.re2.effects.test_enter_room_with(0x1A, 0);
        let ring = player2::EffectCall {
            kind: 0x1A,
            row: 0,
            size: 0x1000,
            dir: 0,
            at: [100, -180, 200],
            motion: None,
            on: None,
            turn: None,
            generation: None,
        };
        game.re2.player.effects.push(ring);
        game.equipped_weapon_id = crate::bow2::BOW;
        pl_bow(&mut game, None);
        assert!(game.re2.player.effects.is_empty());
        let made = game.re2.effects.trace_field();
        assert!(made.contains(",1a,0,"), "{made}");
    }

    /// `pl_bow`'s bolts ride up off the arena in room 509 alone, on whatever
    /// disc's stage the room is.
    #[test]
    fn room_509s_bolts_ride_up() {
        let rise = |stage, room| {
            let mut game = GameState::default();
            (game.id.stage, game.id.room) = (stage, room);
            game.equipped_weapon_id = crate::bow2::BOW;
            pl_bow(&mut game, None);
            let quiver = game.re2.player.quiver.as_mut().expect("the bowgun's");
            quiver.bolts[0].state = 3;
            quiver.bolts[0].world.t = [-9400, -3000, -15000];
            pl_bow(&mut game, None);
            game.re2.player.quiver.expect("the bowgun's").bolts[0]
                .world
                .t[1]
                + 3000
        };
        assert_eq!([rise(5, 9), rise(14, 9)], [-0xB4, -0xB4]);
        assert_eq!([rise(5, 8), rise(4, 9)], [0, 0]);
    }

    /// `FUN_00481f30`: the Super Tyrant's fire writes the third light of the
    /// camera in use, 4500 over it, by the draw buffer.
    #[test]
    fn the_super_tyrant_lights_its_cut() {
        use crate::scd2::host::{CutEdit, LightChange};
        use crate::zombie2::Zombie;
        let model = posable_model();
        let mut writer = crate::pack::PackWriter::new();
        let script = include_str!("../games/re2/enemy/2b/enemy.lua");
        let path = "enemy/2b/enemy.lua";
        writer.add(path, script.as_bytes().to_vec()).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let mut body = sherry(0);
        body.id = crate::zombie2::TYRANT_ID;
        body.model = body.id;
        body.partner = None;
        body.body.pos = [100, -200, 300];
        body.work.routine = [1, 8, 1, 0];
        let mut zombie = Zombie::default();
        let mut game = GameState::default();
        game.re2.var_cut = Some(4);
        let mut lit = |lights: i32, buffer: u8, live: usize| {
            game.camera.current_cut = live;
            zombie.set_var(12, lights);
            game.re2.draw_buffer = buffer;
            let (room, lua) = (RoomState::default(), Some(&mut lua));
            let (body, zombie) = (&mut body, &mut zombie);
            let _ = run_zombie(
                &mut game, &room, &pack, lua, body, zombie, 0, &model, false, false,
            );
            (std::mem::take(&mut game.re2.pending_cuts), body.body.pos)
        };
        let light = |cut, [x, y, z]: [i32; 3], radius, color| {
            let pos = |axis, value: i32| LightChange::Pos {
                axis,
                value: value as i16,
            };
            let changes = [
                pos(0, x),
                pos(1, y - 4500),
                pos(2, z),
                LightChange::Point,
                LightChange::Radius(radius),
                LightChange::Color(color),
            ];
            let index = 2;
            changes.map(|change| CutEdit::Light { cut, index, change })
        };
        assert_eq!(lit(0, 0, 4).0, []);
        let (dim, at) = lit(1, 0, 4);
        assert_eq!(dim, light(4, at, 7000, [0xAA, 0x46, 0]));
        // On a tick that changes the cut, the one that comes on screen too.
        let (bright, at) = lit(1, 1, 5);
        let on = |cut| light(cut, at, 10000, [200, 0x5F, 0]);
        assert_eq!(bright, [on(4), on(5)].concat());
    }

    /// G2's parts are kept where the draw's stretch puts them, which its neck
    /// aims from (`Workm.t` of part 3), and its turn is drawn folded.
    #[test]
    fn g2s_neck_turns_from_its_stretched_parts() {
        let mut writer = crate::pack::PackWriter::new();
        let script = b"function update(e)
            e:clip(0, 0, 0)
            e:joint(0x100)
            e:stretch_part(1, 0x800, 0x800, 0x800)
            e:rot_neck_part(3, 0x20, 0x264, true)
            e:set_added_parts(0x1E00)
        end";
        writer.add("enemy/31/enemy.lua", script.to_vec()).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let mut body = sherry(0);
        body.id = crate::zombie2::G2_ID;
        body.model = body.id;
        body.partner = None;
        body.work.routine = [1, 0, 0, 0];
        let mut zombie = crate::zombie2::Zombie::default();
        let _ = run_zombie(
            &mut GameState::default(),
            &RoomState::default(),
            &pack,
            Some(&mut lua),
            &mut body,
            &mut zombie,
            0,
            &posable_model(),
            false,
            false,
        );
        assert_eq!(zombie.stretch, [(1, [0x800; 3])]);
        assert_eq!(body.work.added_parts, 0x1E00);
        assert!(zombie.drawn.iter().any(Option::is_some));
        assert_eq!(zombie.parts, zombie.drawn);
        assert_eq!(
            (body.work.neck.joint, body.work.neck.folded),
            (Some(3), true)
        );
        // The draw stretches a body in the cut's view, and one out of it is
        // composed as its pose has it. Its next run reads the same parts.
        let whole = |parts: &[Option<player2::Matrix>]| {
            let y = |part: usize| parts[part].unwrap().t[1];
            y(1) - y(0)
        };
        assert_eq!(whole(&zombie.drawn), -50);
        body.zombie = Some(zombie);
        let mut game = GameState::default();
        game.re2.characters.0 = vec![Some(Box::new(body))];
        // The last draws the body as the one before it did, with the parts a
        // stopped tick kept from an earlier view.
        for (near, span) in [(-100, -50), (5000, -100), (-100, -50), (-100, -50)] {
            let far = near + 200;
            let body = game.re2.characters.0[0].as_deref_mut().unwrap();
            body.zombie.as_mut().unwrap().parts.clear();
            game.re2.shown_view = Some(crate::state::Zone {
                cam_to: 0,
                cam_from: 0,
                corners: [[near, near], [near, far], [far, far], [far, near]],
            });
            game.re2.tick_parts_down(None);
            let body = game.re2.characters.0[0].as_deref().unwrap();
            let zombie = body.zombie.as_ref().unwrap();
            assert_eq!(whole(&zombie.drawn), span, "view from {near}");
            assert_eq!(zombie.parts, zombie.drawn);
            assert_eq!(body.neck_place(), zombie.drawn[3].map(|neck| neck.t));
        }
    }

    /// `Em_30`, `Em_31` and `Em_33` set `Neck_no` to 3: another's look at one
    /// (30A's `plc_neck`s at G1, the player's `Pl_neck`) is at that part, where
    /// the last draw left it: this tick's draw comes after the player.
    #[test]
    fn a_g_forms_neck_is_its_part_3() {
        use crate::zombie2::{G1_ID, G2_ID, G3_ID};
        for (id, script) in [
            (G1_ID, "enemy/30/enemy.lua"),
            (G2_ID, "enemy/31/enemy.lua"),
            (G3_ID, "enemy/33/enemy.lua"),
        ] {
            let mut writer = crate::pack::PackWriter::new();
            let clip = b"function update(e) e:clip(0, 0, 0) e:joint(0x100) end";
            writer.add(script, clip.to_vec()).unwrap();
            let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
            let mut lua = crate::enemy::LuaEnemyHost::new();
            let last = player2::Matrix {
                m: player2::rot_matrix([0; 3]),
                t: [90, -7400, 310],
            };
            let mut body = drawn_body(id, 3, last);
            body.model = id;
            body.partner = None;
            body.work.routine = [1, 0, 0, 0];
            body.body.pos = [100, -7200, 300];
            let mut zombie = body.zombie.take().unwrap();
            let mut game = GameState::default();
            let _ = run_zombie(
                &mut game,
                &RoomState::default(),
                &pack,
                Some(&mut lua),
                &mut body,
                &mut zombie,
                0,
                &posable_model(),
                false,
                false,
            );
            // Parts 1 to 3 each hang 100 above the last, on part 0 at the body.
            let now = [100, -7500, 300];
            body.zombie = Some(zombie);
            game.re2.characters.0 = vec![Some(Box::new(body))];
            game.re2.enemies = 1;
            let looked_at =
                |game: &GameState| (game.re2.necks()[2], game.re2.neck_targets()[0].neck);
            assert_eq!(looked_at(&game), (Some(last.t), last.t), "{id:#x}");
            let body = game.re2.characters.0[0].as_deref_mut().unwrap();
            body.zombie.as_mut().unwrap().keep_draw();
            assert_eq!(looked_at(&game), (Some(now), now), "{id:#x}");
        }
    }

    /// `e:sca_ck_info` counts a circle by the body's `Atd[0]`, which is where
    /// the last push left it: neither the point asked nor `Pos`.
    #[test]
    fn a_scripts_sca_ck_info_counts_a_circle_by_the_bodys_box() {
        let model = posable_model();
        let mut writer = crate::pack::PackWriter::new();
        let script = b"function update(e)
            local flags, list = e:sca_ck_info(-21200, -23090, 0, 0x400, 800)
            e:set_var(0, flags) e:set_var(1, #list)
        end";
        writer.add("enemy/2b/enemy.lua", script.to_vec()).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        // Room 201's pillar, whose grown outline the point is in, off its
        // grown circle.
        let room = RoomState {
            sca: Some(crate::state::Sca {
                records: vec![crate::state::ScaRect {
                    x: -20510,
                    z: -22400,
                    width: 1762,
                    depth: 1762,
                    id: 0xFC06,
                    kind: 0xFFFF,
                    floor: 1,
                }],
                ..crate::state::Sca::default()
            }),
            ..RoomState::default()
        };
        let middle = [-19629, 0, -21519];
        let away = [-9000, 0, -9000];
        let mut asked = |pos, boxed| {
            let mut body = sherry(0);
            body.id = crate::zombie2::TYRANT_ID;
            body.model = body.id;
            body.partner = None;
            body.body.pos = pos;
            body.work.routine = [1, 0, 0, 0];
            let mut zombie = crate::zombie2::Zombie::default();
            zombie.atd.at = boxed;
            let mut game = GameState::default();
            let _ = run_zombie(
                &mut game,
                &room,
                &pack,
                Some(&mut lua),
                &mut body,
                &mut zombie,
                0,
                &model,
                false,
                false,
            );
            [zombie.vars()[0], zombie.vars()[1]]
        };
        assert_eq!(asked(away, middle), [1, 1]);
        assert_eq!(asked(middle, away), [0, 1]);
    }

    /// `FUN_004814b0`: the Super Tyrant's heart sets part 5's weight on each
    /// tick, and only the last one stays.
    #[test]
    fn the_super_tyrants_heart_sets_its_parts_weight() {
        let mut model = posable_model();
        model.morphs = vec![crate::model::PartMorph {
            part: 5,
            ..Default::default()
        }];
        let mut writer = crate::pack::PackWriter::new();
        let script = include_str!("../games/re2/enemy/2b/enemy.lua");
        let path = "enemy/2b/enemy.lua";
        writer.add(path, script.as_bytes().to_vec()).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let mut body = sherry(0);
        body.id = crate::zombie2::TYRANT_ID;
        body.model = body.id;
        body.partner = None;
        body.work.routine = [1, 8, 1, 0];
        let mut zombie = crate::zombie2::Zombie::default();
        let mut game = GameState::default();
        let room = RoomState::default();
        for count in 0..4 {
            let (lua, body) = (Some(&mut lua), &mut body);
            let _ = run_zombie(
                &mut game,
                &room,
                &pack,
                lua,
                body,
                &mut zombie,
                0,
                &model,
                false,
                false,
            );
            let weight = count * count * 0x800 / 100;
            assert_eq!(body.work.morphs, [(5, vec![weight])]);
        }
    }

    /// `Em_Zombie`'s kicked head: its first tick stores 1 in `Neck_flg`, over
    /// the 2 a held zombie's has, and each tick leaves the neck where the
    /// head flies, not on the body.
    #[test]
    fn a_zombies_tick_leaves_its_neck_with_the_kicked_head() {
        const HEAD_LEFT: u16 = 0x80;
        const HELD: u16 = 0x4000;
        let model = posable_model();
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let ticks = |flags: u16| {
            let mut body = sherry(0);
            body.id = 0x10;
            body.model = 0x10;
            body.partner = None;
            body.work.kind = HELD;
            body.work.routine = [1, 0, 0, 0];
            body.work.bank = player2::Bank::Pld;
            let mut zombie = crate::zombie2::Zombie::default();
            zombie.flags = flags;
            let mut game = GameState::default();
            [(); 3].map(|()| {
                let _ = run_zombie(
                    &mut game,
                    &RoomState::default(),
                    &pack,
                    None,
                    &mut body,
                    &mut zombie,
                    0,
                    &model,
                    false,
                    false,
                );
                zombie.redraw(0);
                zombie.keep_draw();
                let neck = zombie.shot_part(zombie.neck_no(body.id, HELD));
                (body.work.neck.flags, neck.unwrap())
            })
        };
        let on = ticks(0);
        assert_eq!(on.map(|(flags, _)| flags), [2; 3]);
        let off = ticks(HEAD_LEFT);
        assert_eq!(off.map(|(flags, _)| flags), [1, 3, 3]);
        for (tick, (_, neck)) in off.into_iter().enumerate() {
            assert_ne!(neck, on[tick].1, "tick {tick}");
        }
        assert_ne!(off[0].1, off[1].1, "it flies");
    }

    /// `FUN_00455170` starts a zombie again with every part's words cleared
    /// (`FUN_004c1620`), the head's turn, rate and limit (`+0x98` to `+0xA2`)
    /// among them, and no init gives them back: its head never turns again.
    #[test]
    fn a_zombie_started_again_keeps_its_head_still() {
        let script = "local ticks = 0 function update(e)
            ticks = ticks + 1
            if ticks == 2 then e:rest_parts() end
            e:routines(1, 0, 0, 0)
        end";
        let mut writer = crate::pack::PackWriter::new();
        let script = script.as_bytes().to_vec();
        writer.add("enemy/10/enemy.lua", script).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut game = GameState::default();
        game.re2.player.neck.position = Some([500, -1500, 3000]);
        let mut body = sherry(0);
        body.id = 0x10;
        body.model = 0x10;
        body.partner = None;
        body.work.bank = player2::Bank::Pld;
        let mut zombie = crate::zombie2::Zombie::default();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let model = posable_model();
        // Its routine is 1 from the first tick on, and 0 again on the last two,
        // as a script's `member_set` leaves it for `Em10_Init`.
        let turns = [1, 1, 1, 0, 0].map(|routine| {
            body.work.routine[0] = routine;
            let _ = run_zombie(
                &mut game,
                &RoomState::default(),
                &pack,
                Some(&mut lua),
                &mut body,
                &mut zombie,
                1,
                &model,
                false,
                false,
            );
            body.work.neck.turn[0]
        });
        assert_ne!(turns[0], 0);
        // The init starts from no turn, whatever the head had.
        assert_eq!(turns[1..], [0, 0, turns[0], turns[0]]);
    }

    /// A part that is out of play (`Be_flg`'s bit 0 clear) is skipped by
    /// `Joint_trans2`, whatever flags a shot gives it: it doesn't fall.
    #[test]
    fn a_part_that_is_gone_isnt_thrown() {
        let thrown = |hidden: u32| {
            let mut game = GameState::default();
            let mut zombie = crate::zombie2::Zombie::default();
            let script = format!(
                "function update(e) e:set_hidden_parts({hidden}) e:throw_part(1, 10, -200, 0x32) end"
            );
            let work = tick_on(&mut game, 0x10, &script, &mut zombie, &posable_model());
            (zombie.thrown.len(), work.hidden_parts)
        };
        assert_eq!(thrown(0), (1, 0));
        // The parts under it (2 to 14 here) go all the same.
        assert_eq!(thrown(1 << 1), (0, 0x7FFE));
    }

    /// `e:view_parts_alone` adds parts to those drawn by their own place, and
    /// `e:view_parts_with_body` takes only the parts it names from them.
    #[test]
    fn a_script_gives_and_takes_the_parts_drawn_by_their_own_place() {
        let script = b"function update(e)
            e:view_parts_alone(0x3)
            e:view_parts_alone(0xF0)
            e:view_parts_with_body(0x22)
        end";
        let mut writer = crate::pack::PackWriter::new();
        writer.add("enemy/23/enemy.lua", script.to_vec()).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut lua = crate::enemy::LuaEnemyHost::default();
        let mut body = sherry(0);
        body.id = 0x23;
        body.model = 0x23;
        body.partner = None;
        body.work.routine = [1, 0, 0, 0];
        let _ = run_zombie(
            &mut GameState::default(),
            &RoomState::default(),
            &pack,
            Some(&mut lua),
            &mut body,
            &mut crate::zombie2::Zombie::default(),
            0,
            &posable_model(),
            false,
            false,
        );
        assert_eq!(body.work.own_view_parts, 0xD1);
    }

    /// The kicked head (`FUN_0045b870`, `Be_flg |= 0x8040`) and the arm the
    /// player pulls off with the two parts below it (`FUN_0045bd20`,
    /// `0x9280` and `0x9200`) are drawn by their own place from the tick they
    /// leave the body on, wherever the body is, and the arm is lit from there.
    #[test]
    fn a_kicked_head_and_a_pulled_arm_draw_by_their_own_place() {
        let model = posable_model();
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let own = |zombie: &mut crate::zombie2::Zombie| {
            let mut body = sherry(0);
            body.id = 0x10;
            body.model = 0x10;
            body.partner = None;
            body.work.kind = 0x4000;
            body.work.routine = [1, 0, 0, 0];
            body.work.bank = player2::Bank::Pld;
            let mut game = GameState::default();
            game.re2.player.root = Some(player2::Matrix::default());
            let _ = run_zombie(
                &mut game,
                &RoomState::default(),
                &pack,
                None,
                &mut body,
                zombie,
                0,
                &model,
                false,
                false,
            );
            (body.work.own_view_parts, body.work.own_light_parts)
        };
        let mut zombie = crate::zombie2::Zombie::default();
        assert_eq!(own(&mut zombie), (0, 0));
        zombie.flags = 0x80;
        assert_eq!(own(&mut zombie), (1 << 8, 0));
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.test_pull(9, player2::Matrix::default());
        assert_eq!(own(&mut zombie), (0b111 << 9, 0b111 << 9));
    }

    /// `e:effect_posed` starts the effect where the routine moved the part's
    /// matrix, when it did, as G1's arm at a wall does.
    #[test]
    fn a_posed_effect_starts_where_its_matrix_was_moved() {
        let mut writer = crate::pack::PackWriter::new();
        let script = b"function update(e)
            e:clip(0, 0, 0)
            e:joint(0x100)
            e:effect_posed(1, 6, 0x1000, 0, 6, 6, 0, 0, 0, { 500, -600, 700 })
        end";
        writer.add("enemy/30/enemy.lua", script.to_vec()).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let mut body = sherry(0);
        body.id = crate::zombie2::G1_ID;
        body.model = body.id;
        body.partner = None;
        body.work.routine = [1, 0, 0, 0];
        let mut game = GameState::default();
        game.re2.effects.test_enter_room_with(1, 6);
        let mut zombie = crate::zombie2::Zombie::default();
        let _ = run_zombie(
            &mut game,
            &RoomState::default(),
            &pack,
            Some(&mut lua),
            &mut body,
            &mut zombie,
            0,
            &posable_model(),
            false,
            false,
        );
        game.re2.effects.tick(&mut Default::default(), None);
        let trace = game.re2.effects.trace_field();
        assert!(trace.ends_with(",500,-600,700"), "{trace}");
    }

    /// `e:in_cut_view` tests the view of the cut on screen, which on the tick
    /// the cut changes is still the old one, not the cut the room is in; a cut
    /// `cut_chg`'s bit 7 leaves on screen comes first.
    #[test]
    fn a_script_sees_the_view_of_the_cut_on_screen() {
        use crate::state::Zone;
        let model = posable_model();
        let mut writer = crate::pack::PackWriter::new();
        let script = b"function update(e) e:set_var(0, e:in_cut_view() and 1 or 2) end";
        writer.add("enemy/2b/enemy.lua", script.to_vec()).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let mut body = sherry(0);
        body.id = crate::zombie2::TYRANT_ID;
        body.model = body.id;
        body.partner = None;
        body.body.pos = [50, 0, 50];
        body.work.routine = [1, 0, 0, 0];
        let zone = |cam_from, far| Zone {
            cam_to: 0,
            cam_from,
            corners: [[0, 0], [0, far], [far, far], [far, 0]],
        };
        let mut seen = |shown: u8, view: Option<usize>, live: usize| {
            let mut game = GameState::default();
            game.re2.shown_cut = shown;
            game.re2.view_cut = view;
            game.camera.current_cut = live;
            let room = RoomState {
                zones: vec![zone(1, 10), zone(2, 100)],
                current_cut: live,
                ..Default::default()
            };
            let mut zombie = crate::zombie2::Zombie::default();
            let _ = run_zombie(
                &mut game,
                &room,
                &pack,
                Some(&mut lua),
                &mut body.clone(),
                &mut zombie,
                0,
                &model,
                false,
                false,
            );
            zombie.vars()[0] == 1
        };
        assert!(seen(2, None, 1), "the old cut's");
        assert!(!seen(1, None, 2), "not yet the new cut's");
        assert!(seen(1, Some(2), 1), "the cut left on screen");
    }

    /// `Em_33` counts the ticks a wall holds G3 (`+0x225`) from where the last
    /// draw left it (`Old_x` and `Old_z`): not from the mirror `Pos` is copied
    /// to, and a move by the room's script after the draw isn't held.
    #[test]
    fn g3_counts_the_ticks_a_wall_holds_it() {
        let model = posable_model();
        let room = RoomState {
            sca: Some(crate::state::Sca {
                records: vec![crate::state::ScaRect {
                    x: -19000,
                    z: -25000,
                    width: 2000,
                    depth: 2000,
                    id: 0xFC80,
                    kind: 0xF,
                    floor: 0xF,
                }],
                ..Default::default()
            }),
            ..RoomState::default()
        };
        let mut zombie = crate::zombie2::Zombie::default();
        let at = [-16205, 0, -24000];
        for (step, old, held) in [
            (0, None, 1),
            (0, Some(at), 2),
            (100, None, 0),
            (0, None, 1),
            (0, Some([-14000, 0, -24000]), 0),
        ] {
            zombie.old_drawn = old;
            let script = format!(
                "function update(e)
                    e:set_body_box(-1500, 800, 1500, 800)
                    local x, y, z = e:pos()
                    e:set_pos(x, y, z + {step})
                end"
            );
            let mut writer = crate::pack::PackWriter::new();
            writer
                .add("enemy/33/enemy.lua", script.into_bytes())
                .unwrap();
            let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
            let mut lua = crate::enemy::LuaEnemyHost::new();
            let mut body = sherry(0);
            body.id = crate::zombie2::G3_ID;
            body.model = body.id;
            body.partner = None;
            body.body.pos = at;
            body.body.collision_mirror = [-15000, -24000];
            body.work.routine = [1, 2, 0, 0];
            let _ = run_zombie(
                &mut GameState::default(),
                &room,
                &pack,
                Some(&mut lua),
                &mut body,
                &mut zombie,
                0,
                &model,
                false,
                false,
            );
            assert_eq!(
                zombie.vars()[crate::zombie2::G3_STUCK],
                held,
                "{step} {old:?}"
            );
        }
    }

    /// The moth's `Atd[0].D` is 1400 to its `W`'s 800 (`FUN_004b0310`), and
    /// `Sca_hit_box` takes it for clear of a box in z only from there: round
    /// the corner on room 613's table it's held in x and keeps its z, but
    /// a flat wall still stops it 800 away.
    #[test]
    fn the_moth_keeps_its_z_at_the_tables_corner() {
        let model = posable_model();
        let room = RoomState {
            sca: Some(crate::state::Sca {
                records: [(-16332, -18210, 6270, 800), (-10932, -18340, 1440, 2980)]
                    .map(|(x, z, width, depth)| crate::state::ScaRect {
                        x,
                        z,
                        width,
                        depth,
                        id: 0x400,
                        kind: 0xF,
                        floor: 1,
                    })
                    .to_vec(),
                ..Default::default()
            }),
            ..RoomState::default()
        };
        let moved = |depth: &str, from: [i32; 2], [x, z]: [i32; 2]| {
            let script = format!(
                "function update(e)
                    e:set_body_box(-800, 800, 1000, 800{depth})
                    e:set_pos({x}, 0, {z})
                end"
            );
            let mut writer = crate::pack::PackWriter::new();
            writer
                .add("enemy/3a/enemy.lua", script.into_bytes())
                .unwrap();
            let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
            let mut lua = crate::enemy::LuaEnemyHost::new();
            let mut body = sherry(0);
            body.id = crate::zombie2::MOTH_ID;
            body.model = body.id;
            body.partner = None;
            body.body.pos = [from[0], 0, from[1]];
            body.body.collision_mirror = from;
            body.work.routine = [1, 0, 0, 0];
            let _ = run_zombie(
                &mut GameState::default(),
                &room,
                &pack,
                Some(&mut lua),
                &mut body,
                &mut crate::zombie2::Zombie::default(),
                0,
                &model,
                false,
                false,
            );
            [body.body.pos[0], body.body.pos[2]]
        };
        let corner = ([-11746, -19168], [-11683, -19001]);
        assert_eq!(moved(", 1400", corner.0, corner.1), [-11733, -19011]);
        assert_eq!(moved("", corner.0, corner.1), [-11733, -19141]);
        for depth in [", 1400", ""] {
            assert_eq!(
                moved(depth, [-13000, -19100], [-13000, -18990]),
                [-13000, -19011],
                "{depth}"
            );
        }
    }

    /// `Em_2C` has no `fg_stop` test: on a stopped pass its script still runs
    /// (here the move, which starts its clip once `Sce_free0` is set), where a
    /// family that tests it (the ivy, `Em_3F` and `Em_3E`, each given the same
    /// script) holds.
    #[test]
    fn a_stopped_pass_still_runs_an_em2c() {
        let model = std::sync::Arc::new(posable_model());
        let script = include_str!("../games/re2/enemy/2c/enemy.lua");
        let mut writer = crate::pack::PackWriter::new();
        for id in ["2c", "2e", "3f", "3e"] {
            let path = format!("enemy/{id}/enemy.lua");
            writer.add(&path, script.as_bytes().to_vec()).unwrap();
        }
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let mut game = GameState::default();
        let placed = |id: u8| {
            let mut character = sherry(0x4000);
            character.id = id;
            character.model = id;
            character.partner = None;
            character.work.routine = [1, 0, 0, 0];
            character.work.sce_free[0] = 1;
            let mut zombie = crate::zombie2::Zombie::default();
            zombie.set_sight_turn(3);
            character.zombie = Some(zombie);
            Some(Box::new(character))
        };
        game.re2.characters.0 = vec![
            placed(crate::zombie2::EM2C_ID),
            placed(crate::zombie2::IVY_ID),
            placed(crate::zombie2::EM3F_ID),
            placed(crate::zombie2::EM3E_ID),
        ];
        run_load_stop_with(
            &mut game,
            &RoomState::default(),
            &pack,
            Some(&mut lua),
            |_| Some(model.clone()),
        );
        let routine = |slot: usize| game.re2.characters.0[slot].as_deref().unwrap().work.routine;
        assert_ne!(routine(0)[1], 0, "the arm started its clip");
        assert_eq!(routine(1), [1, 0, 0, 0], "the ivy held");
        assert_eq!(routine(2), [1, 0, 0, 0], "the machine held");
        assert_eq!(routine(3), [1, 0, 0, 0], "the arm of room 60D held");
        // None of the props has a `Root_ck`, stopped or not: its turn stays.
        for slot in [0, 2, 3] {
            let character = game.re2.characters.0[slot].as_deref().unwrap();
            let turn = character.zombie.as_ref().unwrap().sight_turn();
            assert_eq!(turn, 3, "slot {slot}");
        }
    }

    /// `Snd_se_walk` (`0x4EDF40`) asks `Floor_check` for the zone on the
    /// walker's `nFloor`, not on the floor of its height: on a slope
    /// (`Sca_hit_slope` keeps `nFloor` until the top) the upper half still
    /// sounds the lower floor's zone (#920).
    #[test]
    fn a_characters_footfall_sounds_its_floors_zone_not_its_heights() {
        let zone = |sound_data, flags| crate::state::FootstepZone {
            base_x: -1000i16 as u16,
            base_z: -1000i16 as u16,
            width: 2000,
            height: 2000,
            sound_data,
            flags,
        };
        let room = RoomState {
            footstep_zones: vec![zone(23, 0), zone(29, 1)],
            ..Default::default()
        };
        let mut character = sherry(0);
        character.body.pos = [0, -1000, 0];
        assert_eq!(crate::sca::floor_of(character.body.pos[1]), 1);
        character.work.floor = 0;
        character.body.emit_footstep(8, 0);
        let sounds = footfall_sounds(&room, &mut character);
        assert_eq!(sounds.len(), 1);
        assert_eq!(sounds[0].id.slot, 23, "floor 0's zone");
        assert_eq!(sounds[0].pos, [0, -1000, 0]);
        character.work.floor = 1;
        character.body.emit_footstep(8, 0);
        assert_eq!(footfall_sounds(&room, &mut character)[0].id.slot, 29);
    }

    /// A prop the room placed with `Type`'s not-moved bit is in play but
    /// never run: the trace's `zo` still lists its parts' places, the
    /// skeleton's and what its work holds, as the original's parts are there
    /// from `Sce_em_set` on.
    #[test]
    fn a_prop_that_isnt_run_still_has_its_parts_places() {
        let model = std::sync::Arc::new(posable_model());
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let mut character = sherry(0x4000);
        character.id = crate::zombie2::EM3F_ID;
        character.model = crate::zombie2::EM3F_ID;
        character.partner = None;
        character.work.kind |= player2::KIND_NOT_MOVED;
        character.work.joint_offsets = vec![(1, [5, 94, 6])];
        character.zombie = Some(crate::zombie2::Zombie::default());
        assert!(!moves(&character));
        let mut game = GameState::default();
        game.re2.characters.0 = vec![Some(Box::new(character))];
        assert_eq!(game.re2.zombie_offsets_trace(), "-");
        run_load_stop_with(&mut game, &RoomState::default(), &pack, None, |_| {
            Some(model.clone())
        });
        let row = game.re2.zombie_offsets_trace();
        let rest = ",0,-100,0".repeat(13);
        assert_eq!(row, format!("0:5,94,6{rest}"));
    }

    /// A body a script puts in the room with a `Type` that never runs is drawn
    /// where it stands with its parts at rest: a shot, a bolt and a look find
    /// them there, not at the room's origin (#1329).
    #[test]
    fn a_body_that_never_runs_is_drawn_at_rest_where_it_stands() {
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let mut character = sherry(0);
        character.id = crate::zombie2::EM3F_ID;
        character.model = crate::zombie2::EM3F_ID;
        character.partner = None;
        character.body.pos = [3000, -70, 500];
        character.work.kind |= player2::KIND_NOT_MOVED;
        character.zombie = Some(crate::zombie2::Zombie::default());
        assert!(!moves(&character));
        let mut game = GameState::default();
        game.re2.characters.0 = vec![Some(Box::new(character))];
        let room = RoomState::default();
        run_load_stop_with(&mut game, &room, &pack, None, |_| {
            Some(std::sync::Arc::new(posable_model()))
        });
        game.re2.tick_parts_down(None);
        let body = game.re2.characters.0[0].as_deref().unwrap();
        let part = |part| body.zombie.as_ref().unwrap().shot_part(part);
        assert_eq!(part(0), Some([3000, -170, 500]));
        assert_eq!(part(1), Some([3000, -270, 500]));
    }

    /// `Root_ck` looks for the player from part `Neck_no` of the enemy itself,
    /// where its last draw left it, whatever its work's own head says.
    #[test]
    fn an_enemys_own_look_is_from_the_part_its_last_draw_left() {
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        // A wall on the +z side.
        let room = RoomState {
            sca: Some(crate::state::Sca {
                records: vec![crate::state::ScaRect {
                    x: 400,
                    z: 100,
                    width: 100,
                    depth: 5000,
                    id: 0xFC80,
                    kind: 0x90C3,
                    floor: 0xF,
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let (clear, hidden) = ([1000, -1500, -500], [1000, -1500, 1000]);
        let sees = |drawn: [i32; 3], head: [i32; 3]| {
            let mut character = sherry(0);
            character.id = 0x10;
            character.model = 0x10;
            character.partner = None;
            character.work.routine = [1, 0, 0, 0];
            character.work.neck.position = Some(head);
            let mut zombie = crate::zombie2::Zombie::default();
            zombie.set_sight_turn(1);
            let m = player2::rot_matrix([0; 3]);
            zombie.drawn = vec![Some(player2::Matrix { m, t: drawn }); 15];
            zombie.keep_draw();
            character.zombie = Some(zombie);
            let mut game = GameState::default();
            game.re2.player.neck.position = Some([0, -1500, 0]);
            game.re2.characters.0 = vec![Some(Box::new(character))];
            run_load_stop_with(&mut game, &room, &pack, None, |_| {
                Some(std::sync::Arc::new(posable_model()))
            });
            let body = game.re2.characters.0[0].as_deref().unwrap();
            body.zombie.as_ref().unwrap().in_sight()
        };
        assert!(sees(clear, hidden));
        assert!(!sees(hidden, clear));
    }

    /// `Joint_trans2` (`0x4C0CE0`) turns a body by all of `Cdir`: a scene
    /// character a script has given a `Cdir_x` or `Cdir_z` (members 0x0E and
    /// 0x10) is drawn turned by them, as an enemy is by its own pair (#1105).
    #[test]
    fn the_draw_turns_a_scene_character_by_its_cdir_x_and_z() {
        let model = posable_model();
        let game = GameState::default();
        let room = RoomState::default();
        let mut character = sherry(0);
        character.partner = None;
        character.work.bank = player2::Bank::Pld;
        let (rest, _) = pose_joints(&room, &game, &character, 0, &model).unwrap();
        character.work.tilt = [0x400, 0];
        let (pitched, _) = pose_joints(&room, &game, &character, 0, &model).unwrap();
        assert_eq!(pitched[0].t, rest[0].t, "about its own place");
        assert_ne!(pitched[0].r, rest[0].r);
        let mut enemy = sherry(0);
        enemy.partner = None;
        enemy.work.bank = player2::Bank::Pld;
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.tilt = [0x400, 0];
        enemy.zombie = Some(zombie);
        let (as_enemy, _) = pose_joints(&room, &game, &enemy, 0, &model).unwrap();
        assert_eq!(pitched[0].r, as_enemy[0].r, "as an enemy's pair turns it");
    }

    /// `Joint_trans2`'s body matrix, to the bit, for one on the floor, on a
    /// surface (`Super_matrix`), scaled (`Be_flg`'s `0x800`) and on a part of
    /// the player's.
    #[test]
    fn the_draw_stands_a_body_on_the_originals_matrix() {
        use player2::{Matrix, mul_matrix, rot_matrix};
        let model = posable_model();
        let mut game = GameState::default();
        let room = RoomState::default();
        let mut body = sherry(0);
        body.partner = None;
        body.work.bank = player2::Bank::Pld;
        body.body.pos = [1234, -567, 8901];
        body.body.angle = 0x2A5;
        body.work.tilt = [0x111, 0xF22];
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.tilt = [0x111, 0xF22];
        body.zombie = Some(zombie);
        let first = Matrix {
            m: rot_matrix([0; 3]),
            t: model.keyframes[0].offset.map(i32::from),
        };
        let root = |game: &GameState, body: &Character| {
            pose_joints(&room, game, body, 0, &model).unwrap().0[0]
        };
        let turn = rot_matrix([0x111, 0x2A5, 0xF22]);
        let on = |m| {
            Matrix {
                m,
                t: body.body.pos,
            }
            .comp(&first)
            .drawn()
        };
        let (floor, surface) = (on(turn), rot_matrix([0x80, 0x700, 0x333]));
        let wall = on(mul_matrix(&surface, &turn));
        let scaled = on(turn.map(|row| row.map(|v| (i32::from(v) * 0xC00 / 0x1000) as i16)));
        assert_eq!(root(&game, &body), floor);
        body.work.super_matrix = Some(surface);
        assert_eq!(root(&game, &body), wall);
        body.work.super_matrix = None;
        body.zombie.as_mut().unwrap().size = Some(0xC00);
        assert_eq!(root(&game, &body), scaled);
        let hand = Matrix {
            m: surface,
            t: [9, 9, 9],
        };
        game.joint_worlds[0] = vec![hand.drawn(); 3];
        body.work.super_part = Some(2);
        assert_eq!(root(&game, &body), wall);
    }

    /// A body `Set_enemy_work` made after the slots' pass has gone by its slot
    /// (a nest's young in a dead work below its own) is drawn that tick
    /// without having run: with its parts at rest, not in its clip's frame.
    #[test]
    fn a_new_body_is_drawn_at_rest_until_it_plays() {
        let mut model = posable_model();
        for keyframe in &mut model.keyframes {
            keyframe.offset = [0, -1600, 0];
            keyframe.rotations.fill([0x100; 3]);
        }
        let game = GameState::default();
        let room = RoomState::default();
        let mut character = sherry(0);
        character.work.bank = player2::Bank::Pld;
        let pose = |character: &Character| {
            let (_, pose) = pose_joints(&room, &game, character, 0, &model).unwrap();
            (pose.offset[1], pose.rotations[1])
        };
        assert_eq!(pose(&character), (-1600, [0x100; 3]), "the room's own");
        character.work.spawned = true;
        let height = model.skeleton.relative[0][1];
        assert_ne!(height, -1600);
        assert_eq!(pose(&character), (height, [0; 3]));
        character.body.anim.update(&model.clips);
        assert_eq!(pose(&character), (-1600, [0x100; 3]), "its first frame");
    }

    /// One that does run, but plays no clip on its first tick (a young
    /// spider's init, a vine's), has its parts at rest wherever they are read:
    /// the `Workm`s its shadow, effects and thrown parts go by are the
    /// drawn ones, and a part its script turns starts from no turn.
    #[test]
    fn a_new_body_that_plays_nothing_is_at_rest_for_every_reader() {
        let mut model = posable_model();
        for keyframe in &mut model.keyframes {
            keyframe.offset = [0, -1600, 0];
            keyframe.rotations.fill([0x100; 3]);
        }
        for turn in [0, 0x40] {
            let mut writer = crate::pack::PackWriter::new();
            let script = format!(
                "function update(e)
                    local x, y, z = e:part_rot(2)
                    e:set_var(0, x + y + z)
                    if {turn} ~= 0 then e:set_part_rot(1, {turn}, 0, 0) end
                end"
            );
            writer
                .add("enemy/26/enemy.lua", script.into_bytes())
                .unwrap();
            let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
            let mut lua = crate::enemy::LuaEnemyHost::new();
            let mut body = sherry(0);
            body.id = crate::zombie2::YOUNG_ID;
            body.model = body.id;
            body.partner = None;
            body.work.routine = [1, 0, 0, 0];
            body.work.bank = player2::Bank::Pld;
            body.work.spawned = true;
            let mut zombie = crate::zombie2::Zombie::default();
            zombie.set_var(0, 7);
            let game = GameState::default();
            let room = RoomState::default();
            let _ = run_zombie(
                &mut GameState::default(),
                &room,
                &pack,
                Some(&mut lua),
                &mut body,
                &mut zombie,
                0,
                &model,
                false,
                false,
            );
            assert_eq!(zombie.vars()[0], 0, "the turn its script reads");
            let (joints, pose) = pose_joints(&room, &game, &body, 0, &model).unwrap();
            assert_eq!(pose.offset, [0, -100, 0]);
            assert_eq!(pose.rotations[1], [turn, 0, 0]);
            assert_eq!(pose.rotations[2], [0; 3]);
            // The draw poses the very `Workm`s the simulation has.
            assert_eq!(zombie.drawn.len(), joints.len());
            for (part, (drawn, posed)) in zombie.drawn.iter().zip(&joints).enumerate() {
                assert_eq!(drawn.unwrap().drawn(), *posed, "part {part}");
            }
        }
    }

    /// The draw's pose of a body composes a part, and the parts under it,
    /// from where the work has put it under its parent (`Em_3F`'s parts as
    /// it shuts), not from the model's skeleton.
    #[test]
    fn the_draw_poses_a_part_where_the_work_has_put_it() {
        let model = posable_model();
        let game = GameState::default();
        let mut character = sherry(0);
        character.work.bank = player2::Bank::Pld;
        let room = RoomState::default();
        let (rest, _) = pose_joints(&room, &game, &character, 0, &model).unwrap();
        character.work.joint_offsets = vec![(2, [0, -250, 0])];
        let (moved, _) = pose_joints(&room, &game, &character, 0, &model).unwrap();
        assert_eq!(moved[..2], rest[..2], "the parts above it stay");
        let by = |part: usize| -> [i32; 3] {
            std::array::from_fn(|axis| moved[part].t[axis] - rest[part].t[axis])
        };
        assert_ne!(by(2), [0; 3]);
        assert_eq!(
            by(2).map(i32::abs).iter().sum::<i32>(),
            150,
            "250 under its parent in place of the skeleton's 100"
        );
        for part in 3..15 {
            assert_eq!(by(part), by(2), "part {part} hangs under it");
        }
    }

    /// An enemy's routine reads the `Ground` the last draw found, with the
    /// room's objects: a dog's under `Pos`, a zombie's under part 0 as the
    /// draw before had left it, at the room's origin before any draw.
    #[test]
    fn an_enemys_tick_reads_the_last_draws_ground() {
        let model = posable_model();
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let mut game = GameState::default();
        let mut box_ = crate::objects::ObjectRecord {
            pos: [1500, 0, 1500],
            be_flg: 1,
            atd2: crate::objects::ObjectAtd {
                ofs: [0, 0, 0],
                at_w: 300,
                at_h: 900,
                at_d: 300,
            },
            ..Default::default()
        };
        box_.set_ofs();
        let top = crate::objects::object_top(&box_);
        assert_ne!(top, 0);
        game.objects.records = vec![box_];
        game.re2.effects.object_records = vec![box_];
        let room = RoomState {
            sca: Some(crate::state::Sca::default()),
            ..RoomState::default()
        };
        let on = player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [1500, top, 1500],
        };
        for (id, drawn, found) in [(0x20, false, top), (0x10, false, 0), (0x10, true, top)] {
            let mut body = sherry(0);
            body.id = id;
            body.model = id;
            body.partner = None;
            body.body.pos = [1500, top, 1500];
            body.work.routine = [1, 0, 0, 0];
            let mut zombie = crate::zombie2::Zombie::default();
            if drawn {
                zombie.drawn = vec![Some(on)];
                zombie.keep_draw();
            }
            body.zombie = Some(zombie);
            game.re2.characters.0 = vec![Some(Box::new(body))];
            game.re2.draw_works(room.sca.as_ref(), None);
            let mut body = game.re2.characters.0[0].take().unwrap();
            let mut zombie = body.zombie.take().unwrap();
            let _ = run_zombie(
                &mut game,
                &room,
                &pack,
                None,
                &mut body,
                &mut zombie,
                0,
                &model,
                false,
                false,
            );
            let ground = zombie.vars()[crate::zombie2::DOG_GROUND];
            assert_eq!(ground, found, "{id:#x} drawn {drawn}");
        }
    }

    /// A crow's init (`FUN_0045fd50`) finds its own `Ground` before any draw,
    /// under the body and 250 around it.
    #[test]
    fn a_crows_init_finds_its_own_ground() {
        let model = posable_model();
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let mut game = GameState::default();
        let mut box_ = crate::objects::ObjectRecord {
            pos: [1500, 0, 1500],
            be_flg: 1,
            atd2: crate::objects::ObjectAtd {
                ofs: [0, 0, 0],
                at_w: 300,
                at_h: 900,
                at_d: 300,
            },
            ..Default::default()
        };
        box_.set_ofs();
        let top = crate::objects::object_top(&box_);
        game.objects.records = vec![box_];
        let room = RoomState {
            sca: Some(crate::state::Sca::default()),
            ..RoomState::default()
        };
        let mut ground = |x: i32, routine: u8| {
            let mut body = sherry(0);
            (body.id, body.model) = (0x21, 0x21);
            body.partner = None;
            body.body.pos = [x, top - 100, 1500];
            body.work.routine = [routine, 0, 0, 0];
            body.work.ground = 77;
            let mut zombie = crate::zombie2::Zombie::default();
            let _ = run_zombie(
                &mut game,
                &room,
                &pack,
                None,
                &mut body,
                &mut zombie,
                0,
                &model,
                true,
                false,
            );
            zombie.vars()[crate::zombie2::DOG_GROUND]
        };
        assert_eq!(ground(1500, 0), top);
        assert_eq!(ground(1500 + 300 + 200, 0), top, "within its reach");
        assert_ne!(ground(1500 + 300 + 300, 0), top, "past it");
        assert_eq!(ground(1500, 1), 77, "the last draw's after that");
    }

    /// A scene character with no model to pose has its parts moved with it by
    /// a pass that doesn't run it.
    #[test]
    fn a_character_without_a_model_is_drawn_where_it_stands() {
        let mut body = ada(0);
        body.be_flg = 1;
        body.work.spawned = true;
        let mut game = GameState::default();
        game.re2.characters.0 = vec![Some(Box::new(body))];
        let mut draw = |x: i32, model: Option<std::sync::Arc<Emd>>| {
            game.re2.characters.0[0].as_mut().unwrap().body.pos = [x, 0, 0];
            draw_placed(&mut game, &RoomState::default(), |_| model.clone());
            let work = &game.re2.characters.0[0].as_ref().unwrap().work;
            work.parts[0].expect("drawn").t[0]
        };
        assert_eq!(draw(100, Some(std::sync::Arc::new(posable_model()))), 100);
        assert_eq!(draw(300, None), 300);
    }

    /// A body hung on a part of the player's is composed on it by each draw,
    /// again when no move of its came between, and its own place is the one
    /// before the first of them. Off the player, there is none to put back.
    #[test]
    fn a_body_on_the_player_keeps_its_own_place_from_the_first_draw() {
        let mut body = sherry(0);
        body.id = 0x29;
        body.be_flg = 0x300_0001;
        body.body.pos = [10, 20, 30];
        body.work.super_part = Some(0);
        let part0 = player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [1, 0, 0],
        };
        let zombie = body.zombie.get_or_insert_default();
        zombie.pose_tree = player2::PoseTree::chain(1);
        zombie.pose_tree.set_local(0, part0);
        let mut game = GameState::default();
        game.re2.player.parts = vec![Some(player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t: [1000, 0, 0],
        })];
        game.re2.characters.0 = vec![Some(Box::new(body))];
        let mut draw = |be_flg: u32| {
            game.re2.characters.0[0].as_mut().unwrap().be_flg = be_flg;
            let looked_at = game.re2.necks()[2];
            on_player_parts(&mut game);
            assert_eq!(game.re2.necks()[2], looked_at, "until the draw");
            game.re2.tick_parts_down(None);
            let body = game.re2.characters.0[0].as_ref().unwrap();
            // Its part 0, where the player's head turns to, is composed on the
            // body's place, not on its last.
            if be_flg & 1 != 0 {
                assert_eq!(body.neck_place(), Some([body.body.pos[0] + 1, 20, 30]));
            }
            (body.body.pos[0], body.work.super_local)
        };
        let own = Some([10, 20, 30]);
        assert_eq!(draw(0x300_0001), (1010, own));
        assert_eq!(draw(0x300_0001), (2010, own));
        assert_eq!(draw(0x300_0000), (2010, own), "not drawn");
        assert_eq!(draw(1), (2010, None));
    }

    /// `Game_loop` draws a stopped partner too, on a door's last stopped pass
    /// as well: the next search for her `Ground` is under the part 0 the draw
    /// before left, and her parts go where a script has put her.
    #[test]
    fn a_stopped_partners_shadow_catches_up_with_her() {
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let at = |x: i32| {
            Some(crate::player2::Matrix {
                m: [[0x1000, 0, 0], [0, 0x1000, 0], [0, 0, 0x1000]],
                t: [x, 0, 0],
            })
        };
        let mut partner = sherry(0);
        partner.work.parts = vec![at(200)];
        partner.work.kage_at = [200, 0, 0];
        partner.work.parts_at = Some([200, 0, 0]);
        partner.body.pos = [300, 0, 0];
        let mut game = GameState::default();
        game.re2.characters.0 = vec![None; SPLAYER_SLOT + 1];
        game.re2.characters.0[SPLAYER_SLOT] = Some(Box::new(partner));
        game.re2.set_flag(crate::scd2::host::STOP_BANK, 1, 1);
        assert!(game.re2.character_stopped(SPLAYER_SLOT));
        let mut models = EntityModelCache::default();
        tick(&mut game, &RoomState::default(), &pack, &mut models, None);
        let partner = game.re2.characters.0[SPLAYER_SLOT].as_deref().unwrap();
        assert_eq!(partner.work.kage_at, [200, 0, 0]);
        assert_eq!(partner.work.parts[0].unwrap().t, [300, 0, 0]);
        game.re2.draw_works(None, None);
        game.re2.characters.0[SPLAYER_SLOT]
            .as_mut()
            .unwrap()
            .body
            .pos = [400, 0, 0];
        run_load_stop_with(&mut game, &RoomState::default(), &pack, None, |_| None);
        let partner = game.re2.characters.0[SPLAYER_SLOT].as_deref().unwrap();
        assert_eq!(partner.work.kage_at, [300, 0, 0]);
        assert_eq!(partner.work.parts[0].unwrap().t, [400, 0, 0]);
    }

    /// The load's last pass: a door, a script's `pos_set` or a driver's warp
    /// has placed the player, which the port applies only once the scripts'
    /// pass ends. A zombie whose `Root_ck` looks in that pass routes toward
    /// that place, as the original's does (`leon_a_20a_20c`'s zombie 0 starts
    /// with the warp's place as its `Dest`), not toward the last tick's.
    #[test]
    fn the_loads_last_pass_routes_a_zombie_toward_the_pending_place() {
        let model = std::sync::Arc::new(posable_model());
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.set_sight_turn(1);
        let mut character = sherry(0);
        character.id = 0x10;
        character.model = 0x10;
        character.partner = None;
        character.body.pos = [1000, 0, 2000];
        character.work.routine = [1, 0, 0, 0];
        character.zombie = Some(zombie);
        let mut game = GameState::default();
        game.re2.characters.0 = vec![Some(Box::new(character))];
        game.entities[0].pos = [-20000, 0, -20000];
        game.re2.pending_player.pos = Some([3000, 0, 4000]);
        let room = RoomState {
            guides: vec![crate::state::Guide {
                x0: 0,
                z0: 0,
                x1: 5000,
                z1: 5000,
                links: 0,
            }],
            ..RoomState::default()
        };
        run_load_stop_with(&mut game, &room, &pack, None, |_| Some(model.clone()));
        let character = game.re2.characters.0[0].as_deref().unwrap();
        assert_eq!(character.work.dest, [3000, 4000]);
    }

    /// An enemy's turn of the player is the player's `Cdir_y` from that
    /// write on (`Game_loop` runs the slots in order, the player last): the
    /// body in the next slot reads it on the same tick, though the port puts
    /// it on the player only once every body has run (#1096).
    #[test]
    fn a_later_body_reads_the_angle_an_earlier_one_turned_the_player_to() {
        let model = posable_model();
        let mut writer = crate::pack::PackWriter::new();
        for (id, script) in [
            ("2c", "function update(e) e:set_player_angle(0x900) end"),
            ("3e", "function update(e) e:set_angle(e:player_angle()) end"),
        ] {
            let path = format!("enemy/{id}/enemy.lua");
            writer.add(&path, script.as_bytes().to_vec()).unwrap();
        }
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let placed = |id: u8| {
            let mut body = sherry(0x4000);
            body.id = id;
            body.model = id;
            body.partner = None;
            body.work.routine = [1, 0, 0, 0];
            body
        };
        let mut holder = placed(crate::zombie2::EM2C_ID);
        let mut reader = placed(crate::zombie2::EM3E_ID);
        let mut game = GameState::default();
        game.entities[0].angle = 0x100;
        let room = RoomState::default();
        for (slot, body) in [&mut holder, &mut reader].into_iter().enumerate() {
            let mut zombie = crate::zombie2::Zombie::default();
            let _ = run_zombie(
                &mut game,
                &room,
                &pack,
                Some(&mut lua),
                body,
                &mut zombie,
                slot,
                &model,
                false,
                false,
            );
        }
        assert_eq!(game.re2.player.turn_to, Some(0x900));
        assert_eq!(
            game.entities[0].angle, 0x100,
            "the player's own, until the pass ends"
        );
        assert_eq!(reader.body.angle, 0x900, "what the holder wrote");
        // A walker's ripples take the same heading (`Tick::player_angle`),
        // and in a load's pass the turn lands on the door's placing.
        let tick = tick_of(&room, &game, &reader, 1, &model, None, &[], false);
        assert_eq!(tick.player_angle, Some(0x900));
        game.re2.pending_player.angle = Some(0xA00);
        assert_eq!(player_at(&game, true).1, 0x900);
        game.re2.player.turn_to = None;
        assert_eq!(player_at(&game, true).1, 0xA00);
        assert_eq!(player_at(&game, false).1, 0x100);
    }

    /// The body that turns the player reads its own write for the rest of its
    /// routine, as the original's reads the `Cdir_y` it has just stored:
    /// Mr. X's backhand (`FUN_0047e9e0`) turns the player with `Goto00` and
    /// then asks `Cdir_ck` which way he now faces (#1096).
    #[test]
    fn a_body_reads_the_angle_it_turned_the_player_to() {
        let model = posable_model();
        let mut writer = crate::pack::PackWriter::new();
        let script = "function update(e)
            e:set_player_angle(0x900)
            e:set_angle(e:player_angle())
            e:slow_frames(true)
        end";
        writer
            .add("enemy/2c/enemy.lua", script.as_bytes().to_vec())
            .unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let mut body = sherry(0x4000);
        body.id = crate::zombie2::EM2C_ID;
        body.model = body.id;
        body.partner = None;
        body.work.routine = [1, 0, 0, 0];
        let mut game = GameState::default();
        game.entities[0].angle = 0x100;
        let (room, mut zombie) = (RoomState::default(), crate::zombie2::Zombie::default());
        let lua = Some(&mut lua);
        let _ = run_zombie(
            &mut game,
            &room,
            &pack,
            lua,
            &mut body,
            &mut zombie,
            0,
            &model,
            false,
            false,
        );
        assert_eq!(game.re2.player.turn_to, Some(0x900));
        assert_eq!(body.body.angle, 0x900, "its own write, not 0x100");
        assert!(game.re2.slow_frames, "and the frames' rate is the game's");
    }

    /// The object an alligator blows up (`Om_explosion_set`) flies apart the
    /// faster way from its next draw, and one blown up already goes on.
    #[test]
    fn an_enemy_blows_an_object_up_once() {
        let mut writer = crate::pack::PackWriter::new();
        let script = "function update(e) e:blow_up_object(1) end";
        writer
            .add("enemy/23/enemy.lua", script.as_bytes().to_vec())
            .unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let mut game = GameState::default();
        game.objects.records = vec![crate::objects::ObjectRecord::default(); 2];
        let mut blown_up = crate::objects::BlownUp::default();
        for _ in 0..2 {
            let mut body = sherry(0x4000);
            body.id = crate::zombie2::ALLIGATOR_ID;
            body.model = body.id;
            body.partner = None;
            body.work.routine = [1, 0, 0, 0];
            let _ = run_zombie(
                &mut game,
                &RoomState::default(),
                &pack,
                Some(&mut lua),
                &mut body,
                &mut crate::zombie2::Zombie::default(),
                0,
                &posable_model(),
                false,
                false,
            );
            let blown = game.objects.records.iter().map(|object| object.blown_up);
            assert_eq!(blown.collect::<Vec<_>>(), [None, Some(blown_up)]);
            blown_up.draw();
            game.objects.records[1].blown_up = Some(blown_up);
        }
    }

    /// `Snd_se_walk` heads a walker's ripples by the player's `Cdir_y`, so a
    /// character's tick carries it: the player's angle as it stands when the
    /// character runs, and in the load's pass the one the door, a script's
    /// `pos_set` or a driver's warp placed them with, never the character's.
    #[test]
    fn a_characters_tick_carries_the_players_facing() {
        let model = posable_model();
        let mut character = sherry(0);
        character.body.angle = 0x300;
        let mut game = GameState::default();
        game.entities[0].angle = 0x7C5;
        let room = RoomState::default();
        let tick = tick_of(&room, &game, &character, 0, &model, None, &[], false);
        assert_eq!(tick.player_angle, Some(0x7C5));
        game.re2.pending_player.angle = Some(0xA00);
        let tick = tick_of(&room, &game, &character, 0, &model, None, &[], false);
        assert_eq!(tick.player_angle, Some(0x7C5));
        let tick = tick_of(&room, &game, &character, 0, &model, None, &[], true);
        assert_eq!(tick.player_angle, Some(0xA00));
    }

    /// One tick of an enemy facing `angle` whose script is `script`.
    fn scripted_tick(script: &str, angle: u16) -> GameState {
        let model = posable_model();
        let mut writer = crate::pack::PackWriter::new();
        writer
            .add("enemy/2c/enemy.lua", script.as_bytes().to_vec())
            .unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let mut body = sherry(0x4000);
        body.id = crate::zombie2::EM2C_ID;
        body.model = body.id;
        body.partner = None;
        body.work.routine = [1, 0, 0, 0];
        body.body.angle = angle;
        let mut game = GameState::default();
        let bank = crate::esp2::test_moving_bank();
        game.re2.effects.enter_room(bank);
        let (room, mut zombie) = (RoomState::default(), crate::zombie2::Zombie::default());
        zombie.drawn = vec![Some(bens_part_8()); 2];
        let lua = Some(&mut lua);
        let _ = run_zombie(
            &mut game,
            &room,
            &pack,
            lua,
            &mut body,
            &mut zombie,
            0,
            &model,
            false,
            false,
        );
        game
    }

    /// `Esp_kill` asks for a kind, a row and a matrix: the fire on a part that
    /// has come off goes out, and what is on another part, or is another
    /// effect on that one, stays.
    #[test]
    fn a_parts_effects_are_killed_by_kind_row_and_part() {
        let live = |kills: &str| {
            let script = format!(
                "function update(e)
                    e:effect(7, 0, 0x1000, 0, 0, 0, 0, 0)
                    e:effect(7, 0, 0x1000, 0, 1, 0, 0, 0)
                    {kills}
                end"
            );
            scripted_tick(&script, 0).re2.effects.test_live_count()
        };
        assert_eq!(live(""), 2);
        assert_eq!(live("e:kill_part_effects(7, 0, 1)"), 1);
        assert_eq!(live("e:kill_part_effects(7, 0, 2)"), 2);
        assert_eq!(live("e:kill_part_effects(7, 1, 1)"), 2);
        assert_eq!(live("e:kill_part_effects(5, 0, 1)"), 2);
        let both = "e:kill_part_effects(7, 0, 0) e:kill_part_effects(7, 0, 1)";
        assert_eq!(live(both), 0);
    }

    /// An enemy's write of the player's `Cdir_y` is the sum as it stands: the
    /// Super Tyrant's `Cdir_y + 0x800` past 0xFFF stays there (#1105).
    #[test]
    fn an_enemys_write_of_the_players_facing_keeps_the_whole_word() {
        let script = "function update(e) e:set_player_angle(e:angle() + 0x800) end";
        let game = scripted_tick(script, 0x900);
        assert_eq!(game.re2.player.turn_to, Some(0x1100));
    }

    /// `Esp_call` takes its direction as the signed word (`FUN_00481070`
    /// hands it `Cdir_y` as a short): a body that has turned left past 0
    /// faces 0xFFxx, and its script's effects take that facing as they take
    /// any other, the script running on to its end.
    #[test]
    fn an_effects_direction_is_the_facings_word_past_0x7fff() {
        let script = "function update(e)
            local dir = e:angle()
            e:call_effect(0, 0, 0x1000, dir, 0, 0, 0)
            e:effect(0, 0, 0x1000, dir, 0, 0, 0, 0)
            e:body_effect(0, 0, 0x1000, dir, 0, 0, 0)
            e:effect_posed(0, 0, 0x1000, dir, 0, 0, 0, 0, 0)
            e:player_part_effect(0, 0, 0x1000, dir, 0, 0, 0, 0)
            e:object_effect(0, 0, 0, 0x1000, dir, 0, 0, 0)
            e:set_player_angle(dir)
        end";
        let game = scripted_tick(script, 0xFFF0);
        assert_eq!(game.re2.player.turn_to, Some(0xFFF0));
        let script = "function update(e) e:call_effect(7, 0, 0x1000, e:angle(), 0, 0, 0) end";
        let game = scripted_tick(script, 0xFFF0);
        assert_eq!(game.re2.effects.test_dirs(), [-0x10]);
    }

    /// The head G4's arm takes hangs on G4's part 0x12 as its last draw left
    /// that. Without a G4 the draw hangs nothing.
    #[test]
    fn a_head_an_enemy_took_hangs_on_it() {
        let at = |t: [i32; 3]| player2::Matrix {
            m: player2::rot_matrix([0; 3]),
            t,
        };
        let mut g4 = sherry(0);
        g4.work.drawn_parts = vec![None; 0x13];
        g4.work.drawn_parts[0x12] = Some(at([1000, -500, 0]));
        let mut game = GameState::default();
        game.re2.characters.0 = vec![None, Some(Box::new(g4))];
        let player = &mut game.re2.player;
        player.parts_at = Some([0; 3]);
        player.parts_pose = player2::PoseTree::chain(9);
        player.hung = Some(crate::zombie2::Hung {
            part: 8,
            on_slot: 1,
            on_part: 0x12,
            at: [0, 600, 300],
            in_play: true,
        });
        hang_player_part(&mut game);
        let parts = &game.re2.player.parts;
        assert_eq!(parts[8].unwrap().t, [1000, 100, 300]);
        assert_eq!(parts[7].unwrap().t, [0; 3]);
        let hung = parts.clone();
        game.re2.characters.0[1] = None;
        hang_player_part(&mut game);
        assert_eq!(game.re2.player.parts, hung);
    }

    /// `Joint_trans2` runs on every tick, one that stops the enemies as well,
    /// and sends `MarniSortEmdGallery` the parts of a body in view that no
    /// flag hides: only a draw fills a part's packets.
    #[test]
    fn a_draw_sends_the_parts_that_nothing_hides() {
        let model = std::sync::Arc::new(posable_model());
        let mut body = sherry(0);
        body.partner = None;
        body.body.pos = [50, 0, 50];
        body.work.bank = player2::Bank::Pld;
        body.zombie = Some(crate::zombie2::Zombie::default());
        let square = |at: i16| crate::state::Zone {
            corners: [
                [at, at],
                [at, at + 100],
                [at + 100, at + 100],
                [at + 100, at],
            ],
            ..Default::default()
        };
        let sent = |body: &Character, at: i16| {
            let mut game = GameState::default();
            game.re2.characters.0 = vec![Some(Box::new(body.clone()))];
            let room = RoomState {
                zones: vec![square(at)],
                ..Default::default()
            };
            keep_joints_with(&mut game, &room, |_| Some(model.clone()));
            let body = game.re2.characters.0[0].as_ref().unwrap();
            body.zombie.as_ref().unwrap().sent_parts
        };
        assert_eq!(sent(&body, 0), 0x7FFF, "in view");
        assert_eq!(sent(&body, 1000), 0, "out of view");
        let mut hidden = body.clone();
        hidden.be_flg |= 0x80000;
        assert_eq!(sent(&hidden, 0), 0, "the body hidden");
        let mut part = body.clone();
        part.work.hidden_parts = 1 << 3;
        part.work.unseen_parts = 1 << 4;
        assert_eq!(sent(&part, 0), 0x7FFF & !(0b11 << 3), "two parts hidden");
        let mut own = body.clone();
        own.zombie.as_mut().unwrap().sent_parts = 1 << 20;
        assert_eq!(sent(&own, 1000), 1 << 20, "what was sent stays sent");
    }

    /// G5's masses and its eyes are parts of the body with no joint of the
    /// skeleton's (`em036` has two, and seven meshes): they are sent with the
    /// rest. One that goes by its own place is looked for where it is drawn.
    #[test]
    fn a_draw_sends_the_parts_past_the_skeleton() {
        let mut body = sherry(0);
        body.partner = None;
        body.body.pos = [50, 0, 50];
        body.work.own_view_parts = 0b11 << 5;
        let mut zombie = crate::zombie2::Zombie::default();
        let at = |t: [i32; 3]| player2::Matrix {
            t,
            ..player2::Matrix::default()
        };
        // Part 5 is hung in view and part 6 out of it.
        let mut parts = vec![None; 7];
        parts[5] = Some(at([60, 0, 60]));
        parts[6] = Some(at([500, 0, 500]));
        zombie.take_draw(&parts, player2::rot_matrix([0; 3]), [0; 3]);
        body.zombie = Some(zombie);
        let joints = [crate::anim::Mat4x3::default(); 2];
        let places = part_places(&body, &joints, 7);
        assert_eq!(places.len(), 7);
        assert_eq!(places[4..], [None, Some([60, 0, 60]), Some([500, 0, 500])]);
        let square = |at: i16, cut: i16| crate::state::Zone {
            cam_from: cut,
            corners: [
                [at, at],
                [at, at + 100],
                [at + 100, at + 100],
                [at + 100, at],
            ],
            ..Default::default()
        };
        let room = RoomState {
            zones: vec![square(0, 0), square(450, 1)],
            ..Default::default()
        };
        assert_eq!(parts_sent(&body, &room, 0, &places), 0b011_1111);
        // Through the other cut only the part there is in view.
        assert_eq!(parts_sent(&body, &room, 1, &places), 0b100_0000);
        // One lit from where it is goes whatever its place.
        body.work.own_light_parts = 1 << 2;
        assert_eq!(parts_sent(&body, &room, 1, &places), 0b100_0100);
        // One of the skeleton's hung on another body is where that has it.
        body.zombie.as_mut().unwrap().hung = Some(crate::zombie2::Hung {
            part: 1,
            on_slot: 1,
            on_part: 0,
            at: [0; 3],
            in_play: true,
        });
        assert_eq!(part_places(&body, &joints, 7)[1], None);
    }

    #[test]
    fn keep_joints_poses_the_characters_in_play() {
        let model = std::sync::Arc::new(posable_model());
        let mut placed = sherry(0);
        placed.partner = None;
        placed.body.pos = [-24000, 0, -19000];
        placed.work.bank = player2::Bank::Pld;
        let mut out = placed.clone();
        out.be_flg = 0;
        let mut waiting = placed.clone();
        waiting.with_room = true;
        waiting.zombie = Some(crate::zombie2::Zombie::default());
        let mut game = GameState::default();
        game.re2.characters.0 = vec![
            Some(Box::new(placed)),
            Some(Box::new(out)),
            None,
            Some(Box::new(waiting)),
        ];
        keep_joints_with(&mut game, &RoomState::default(), |_| Some(model.clone()));
        let kept = &game.re2.character_joints;
        assert_eq!(kept.len(), 4);
        assert_eq!(kept[0].len(), 15, "in play: its parts");
        assert_eq!(kept[0][0].t, [-24000, 0, -19000], "on its body's matrix");
        assert!(kept[1].is_empty(), "out of play");
        assert!(kept[2].is_empty(), "no character");
        assert!(kept[3].is_empty(), "waiting for the room's scripts");
        // No model: nothing kept.
        keep_joints_with(&mut game, &RoomState::default(), |_| None);
        assert!(game.re2.character_joints.iter().all(Vec::is_empty));
    }

    /// `Game_loop`'s draw calls `Joint_trans2` on every body whose `Be_flg`
    /// has bit 0, whatever holds its routine: a scene character a script
    /// moves and turns while its `Type` keeps it from running, or while
    /// `fg_stop` stops the enemies, has its parts where it stands on that
    /// tick, and one out of play keeps what it had (#921).
    #[test]
    fn a_held_scene_characters_parts_are_drawn_where_it_stands() {
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let mut models = EntityModelCache::default();
        models
            .models
            .insert((0x45, 0), std::sync::Arc::new(posable_model()));
        let mut character = sherry(0);
        character.partner = None;
        character.with_room = false;
        character.work.bank = player2::Bank::Pld;
        character.work.kind |= player2::KIND_NOT_MOVED;
        assert!(!moves(&character));
        let mut game = GameState::default();
        game.re2.characters.0 = vec![Some(Box::new(character))];
        let mut drawn = |game: &mut GameState, x: i32, angle: u16| {
            let body = game.re2.characters.0[0].as_deref_mut().unwrap();
            body.body.pos = [x, 0, 0];
            body.body.angle = angle;
            tick(game, &RoomState::default(), &pack, &mut models, None);
            let work = &game.re2.characters.0[0].as_deref().unwrap().work;
            let head = work.neck.position.map(|at| at[0]);
            (work.workm(0).map(|part| part.t[0]), head, work.drawn_turn)
        };
        let faces = |angle| Some(player2::rot_matrix([0, angle, 0]));
        // Part 0, the head and `M`'s turn.
        let at = |x, angle| (Some(x), Some(x), faces(angle));
        assert_eq!(drawn(&mut game, 1000, 0), at(1000, 0));
        assert_eq!(drawn(&mut game, 3000, 0x400), at(3000, 0x400));
        // Stopped with the enemies, a script's door's pass included.
        game.re2.set_enemies_stopped(true);
        game.re2.script_door = true;
        let stopped = drawn(&mut game, 5000, 0x800);
        assert_eq!(stopped, at(5000, 0x800));
        // Out of play, nothing draws it.
        game.re2.characters.0[0].as_deref_mut().unwrap().be_flg = 0;
        assert_eq!(drawn(&mut game, 7000, 0), stopped);
    }

    #[test]
    fn a_character_stops_when_out_of_play_or_told_not_to_move() {
        let mut character = Character {
            id: 0x45,
            model: 0x45,
            em_set: (0, 0, NO_ENEMY_FLAG),
            arms: Arms::default(),
            be_flg: 1,
            work: player2::Work::default(),
            body: crate::player::spawn(RoomId::parse("1140").unwrap(), &RoomState::default()),
            kind: 0,
            kage: None,
            l_spl: 0,
            dir_spl: 0,
            start: (0, 0),
            sound_type: 0,
            distance: 0,
            area: crate::scd2::host::NO_AREA,
            with_room: false,
            held_bank: None,
            partner: None,
            zombie: None,
        };
        assert!(moves(&character));
        character.work.kind = player2::KIND_NOT_MOVED;
        assert!(!moves(&character));
        character.work.kind = 0;
        character.be_flg = 0;
        assert!(!moves(&character));
    }

    #[test]
    fn no_enemies_switches_off_every_slot_but_the_kept_rooms_ones() {
        let room = RoomId::parse("1010").unwrap();
        let character = Character {
            id: 0x48,
            model: 0x48,
            em_set: (0, 0, NO_ENEMY_FLAG),
            arms: Arms::default(),
            be_flg: 3,
            work: player2::Work::default(),
            body: crate::player::spawn(room, &RoomState::default()),
            kind: 0,
            kage: None,
            l_spl: 0,
            dir_spl: 0,
            start: (0, 0),
            sound_type: 0,
            distance: 0,
            area: crate::scd2::host::NO_AREA,
            with_room: false,
            held_bank: None,
            partner: None,
            zombie: None,
        };
        let mut game = GameState::default();
        game.id = room;
        game.re2.characters.0 = vec![
            Some(Box::new(character.clone())),
            None,
            Some(Box::new(character)),
        ];
        let flags = |game: &GameState| {
            game.re2
                .characters
                .0
                .iter()
                .map(|c| c.as_ref().map(|c| c.be_flg))
                .collect::<Vec<_>>()
        };

        game.apply_re2_no_enemies();
        assert_eq!(
            flags(&game),
            [Some(3), None, Some(3)],
            "no setup leaves them alone"
        );

        game.re2_no_enemies = Some(crate::game::Re2NoEnemies {
            keep: vec![(Some(0x101), 0), (Some(0x102), 2)],
            room: None,
        });
        game.apply_re2_no_enemies();
        assert_eq!(
            flags(&game),
            [Some(3), None, Some(2)],
            "slot 0 is kept in room 101 only"
        );

        let reset = |game: &mut GameState| {
            for character in game.re2.characters.0.iter_mut().flatten() {
                character.be_flg = 1;
            }
        };
        game.id = RoomId::parse("1020").unwrap();
        reset(&mut game);
        game.apply_re2_no_enemies();
        assert_eq!(flags(&game), [Some(0), None, Some(1)]);

        // `--keep-enemy 2`: slot 2 in every room.
        game.re2_no_enemies = Some(crate::game::Re2NoEnemies {
            keep: vec![(None, 2)],
            room: None,
        });
        reset(&mut game);
        game.apply_re2_no_enemies();
        assert_eq!(flags(&game), [Some(0), None, Some(1)], "kept in room 102");
        game.id = RoomId::parse("2030").unwrap();
        reset(&mut game);
        game.apply_re2_no_enemies();
        assert_eq!(flags(&game), [Some(0), None, Some(1)], "and in room 203");

        // `--no-enemies-room 0`: rooms 100, 200 and so on, and no other.
        game.re2_no_enemies = Some(crate::game::Re2NoEnemies {
            keep: Vec::new(),
            room: Some(0),
        });
        reset(&mut game);
        game.apply_re2_no_enemies();
        assert_eq!(
            flags(&game),
            [Some(1), None, Some(1)],
            "room 203 is left alone"
        );
        game.id = RoomId::parse("2000").unwrap();
        game.apply_re2_no_enemies();
        assert_eq!(
            flags(&game),
            [Some(0), None, Some(0)],
            "room 200 is cleared"
        );

        // The partner isn't in `enemy_work`: `remove_enemies` leaves it.
        let splayer = crate::scd2::host::SPLAYER_SLOT;
        let mut partner = game.re2.characters.0[0].clone();
        partner.as_mut().unwrap().be_flg = 1;
        game.re2.characters.0.resize(splayer + 1, None);
        game.re2.characters.0[splayer] = partner;
        game.apply_re2_no_enemies();
        assert_eq!(
            game.re2.characters.0[splayer].as_ref().map(|c| c.be_flg),
            Some(1)
        );
    }

    #[test]
    fn claire_is_pushed_out_of_a_body_with_her_own_width() {
        // Kendo's body in room 101 (`At_w` 450) and the player walking past it,
        // 850 units off: Leon (450 wide) touches it, Claire (350) doesn't.
        let room = RoomId::parse("1010").unwrap();
        let mut body = crate::player::spawn(room, &RoomState::default());
        body.pos = [0, 0, 0];
        body.radius = 450;
        let kendo = Character {
            id: 0x48,
            model: 0x48,
            em_set: (0, 0, NO_ENEMY_FLAG),
            arms: Arms::default(),
            be_flg: 0x2005,
            work: player2::Work::default(),
            body,
            kind: 0,
            kage: None,
            l_spl: 0,
            dir_spl: 0,
            start: (0, 0),
            sound_type: 0,
            distance: 0,
            area: crate::scd2::host::NO_AREA,
            with_room: false,
            held_bank: None,
            partner: None,
            zombie: None,
        };
        for (player_flag, x) in [(0, -901), (1, -850)] {
            let mut game = GameState::default();
            game.id = room;
            game.id.player_flag = player_flag;
            game.re2.pl_id = player_flag;
            game.re2.characters.0 = vec![Some(Box::new(kendo.clone()))];
            let mut player = crate::player::spawn(room, &RoomState::default());
            player.pos = [-850, 0, 0];
            oba_ck_em2(&mut game, &mut player, [-850, 0, 0]);
            assert_eq!(player.pos, [x, 0, 0], "player {player_flag}");
            let touched = if player_flag == 0 { 0x2000 } else { 0 };
            assert_eq!(game.re2.player.at_em_flg, touched);
        }
    }

    /// Each kind's `+0x1EE` as its init writes it (#974): one row per
    /// writer in the decompile, by the kind `Em_move_tbl_set` gives it.
    #[test]
    fn each_kinds_eff_at_r_is_its_inits() {
        use crate::zombie2 as z;
        let kinds = [
            (0x10, 500),
            (0x1F, 500),
            (z::DOG_ID, 600),
            (z::CROW_ID, 300),
            (z::ALLIGATOR_ID, 1100),
            (z::SPIDER_ID, 800),
            (z::YOUNG_ID, 20),
            (z::EMBRYO_ID, 300),
            (z::ADULT_ID, 800),
            (z::ROACH_ID, 800),
            (z::MRX_ID, 800),
            (z::TYRANT_ID, 800),
            (z::EM2D_ID, 800),
            (z::IVY_ID, 800),
            (z::POISON_IVY_ID, 800),
            (z::VINE_ID, 1200),
            (z::G1_ID, 500),
            (z::G2_ID, 800),
            (z::G3_ID, 900),
            (z::G4_ID, 800),
            (z::G5_ID, 0x1644),
            (z::G5_ARM_ID, 800),
            (z::MOTH_ID, 900),
            (z::LARVA_ID, 200),
        ];
        for (id, widen) in kinds {
            assert_eq!(eff_at_r(id, 0, None), widen, "kind {id:#x}");
        }
        assert_eq!(eff_at_r(z::LARVA_ID, 0x2004, None), 400);
        assert_eq!(eff_at_r(z::LARVA_ID, 0x6001, None), 200);
    }

    #[test]
    fn a_grenade_meets_a_floor_licker_by_its_wider_blast_box() {
        // Room 110 (`claire_a_110_10a`, tick 1287): the second round, at
        // (-25203, -8682, 9875), meets the licker coming on. `Em22_Atd_set_1`
        // widens a blast's box by 700 / 4 for it (`+0x1EE`), not by its head
        // box's `At_w` (0x180), which falls short this tick. On a wall
        // `Em22_Atd_set_2` makes it 0x1E4.
        let room = RoomId::parse("1100").unwrap();
        let mut body = crate::player::spawn(room, &RoomState::default());
        body.pos = [-25866, -7200, 10158];
        body.angle = 1904;
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.life = 41;
        zombie.atd = crate::zombie2::Atd {
            ofs_x: 0x2A0,
            ofs_y: 0,
            at_w: 0x250,
            at_h: 600,
            w: 1000,
            at: [-26600, -7200, 10212],
        };
        let mut licker = crate::zombie2::licker::Licker::default();
        licker.head = crate::zombie2::Atd {
            ofs_x: -0x60,
            ofs_y: -0x180,
            at_w: 0x180,
            at_h: 0x180,
            w: 0x180,
            at: [0; 3],
        };
        let floor = Box::new(licker);
        let mut wall = floor.clone();
        wall.back = Some(crate::zombie2::Atd::default());
        for (licker, widen) in [(floor, 700), (wall, 0x1E4)] {
            zombie.licker = Some(licker);
            let character = Character {
                id: 0x22,
                model: 0x22,
                em_set: (0, 0, NO_ENEMY_FLAG),
                arms: Arms::default(),
                be_flg: 1,
                work: player2::Work::default(),
                body: body.clone(),
                kind: 0,
                kage: None,
                l_spl: 0,
                dir_spl: 0,
                start: (0, 0),
                sound_type: 0,
                distance: 0,
                area: crate::scd2::host::NO_AREA,
                with_room: false,
                held_bank: None,
                partner: None,
                zombie: Some(zombie.clone()),
            };
            let mut game = GameState::default();
            game.re2.characters.0 = vec![Some(Box::new(character))];
            let targets = targets_of(&game.re2);
            assert_eq!(targets[0].widen, widen);
            let hits = |widen: u16| {
                let mut targets = targets.clone();
                targets[0].widen = widen;
                let blast = crate::weapon2::Blast {
                    at: [-25203, -8682 + 1000, 9875],
                    dir: 3048,
                    word: 0x3_0009,
                };
                let mut rect = [-1400, 0, 350, 250];
                crate::weapon2::blast_ck(&blast, &mut rect, &mut targets)
                    .iter()
                    .any(|effect| matches!(effect, crate::weapon2::BlastEffect::Hit(_)))
            };
            assert!(hits(widen));
            assert!(!hits(0x180));
        }
    }

    #[test]
    fn a_grenade_meets_the_g_adult_by_its_wider_blast_box() {
        // `FUN_004771d0`, the G adult's init, sets `+0x1EE` to 800: a blast's
        // box is 200 wider for it, where arklay's old 500 gave 125. Room
        // 309's second acid round (`claire_a_309_30a`, tick 1528) meets the
        // adult by that margin.
        let room = RoomId::parse("3090").unwrap();
        let mut body = crate::player::spawn(room, &RoomState::default());
        body.pos = [650, 0, 0];
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.life = 479;
        zombie.atd = crate::zombie2::Atd {
            ofs_x: 0,
            ofs_y: -1000,
            at_w: 1000,
            at_h: 1000,
            w: 1000,
            at: [650, 0, 0],
        };
        let character = Character {
            id: crate::zombie2::ADULT_ID,
            model: crate::zombie2::ADULT_ID,
            em_set: (0, 0, NO_ENEMY_FLAG),
            arms: Arms::default(),
            be_flg: 1,
            work: player2::Work::default(),
            body,
            kind: 0,
            kage: None,
            l_spl: 0,
            dir_spl: 0,
            start: (0, 0),
            sound_type: 0,
            distance: 0,
            area: crate::scd2::host::NO_AREA,
            with_room: false,
            held_bank: None,
            partner: None,
            zombie: Some(zombie),
        };
        let mut game = GameState::default();
        game.re2.characters.0 = vec![Some(Box::new(character))];
        let targets = targets_of(&game.re2);
        assert_eq!(targets[0].widen, 800);
        let hits = |widen: u16| {
            let mut targets = targets.clone();
            targets[0].widen = widen;
            let blast = crate::weapon2::Blast {
                at: [0, -1000, 0],
                dir: 0,
                word: 0x3_000B,
            };
            let mut rect = [-1400, 0, 350, 250];
            crate::weapon2::blast_ck(&blast, &mut rect, &mut targets)
                .iter()
                .any(|effect| matches!(effect, crate::weapon2::BlastEffect::Hit(_)))
        };
        assert!(hits(800));
        assert!(!hits(500));
    }

    #[test]
    fn a_crow_flying_low_clears_claires_head_but_not_leons() {
        // Room 109's crow (`claire_a_108_10b`, tick 934): its box (`Ofs_y`
        // -350, `At_w` 350, `At_h` 530) at -3310 high, 697 from the player on
        // the floor. Leon's box (`At_h` 1530) reaches it; Claire's
        // (`Pl_init`'s 1350) doesn't, so she isn't pushed.
        let room = RoomId::parse("1090").unwrap();
        let mut body = crate::player::spawn(room, &RoomState::default());
        body.pos = [-2477, -2960, -12521];
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.atd = crate::zombie2::Atd {
            ofs_x: 0,
            ofs_y: -350,
            at_w: 350,
            at_h: 530,
            w: 350,
            at: [-2477, -3310, -12521],
        };
        let crow = Character {
            id: 0x21,
            model: 0x21,
            em_set: (0, 0, NO_ENEMY_FLAG),
            arms: Arms::default(),
            be_flg: 1,
            work: player2::Work::default(),
            body,
            kind: 0,
            kage: None,
            l_spl: 0,
            dir_spl: 0,
            start: (0, 0),
            sound_type: 0,
            distance: 0,
            area: crate::scd2::host::NO_AREA,
            with_room: false,
            held_bank: None,
            partner: None,
            zombie: Some(zombie),
        };
        // Each 110 inside its reach (`At_w` 450 or 350, and the crow's 350).
        for (player_flag, pushed) in [(0, true), (1, false)] {
            let mut game = GameState::default();
            game.id = room;
            game.id.player_flag = player_flag;
            game.re2.pl_id = player_flag;
            game.re2.characters.0 = vec![Some(Box::new(crow.clone()))];
            let mut player = crate::player::spawn(room, &RoomState::default());
            let at = [
                -2477 + 690 - 450 + i32::from(player_width(player_flag)),
                0,
                -12521,
            ];
            player.pos = at;
            oba_ck_em2(&mut game, &mut player, at);
            assert_eq!(player.pos != at, pushed, "player {player_flag}");
            assert_eq!(game.re2.player.at_em_flg, if pushed { 0x2000 } else { 0 });
            assert_eq!(
                game.re2
                    .player
                    .atd
                    .map(|atd| (atd.ofs_y, atd.at_h, atd.at[1])),
                Some(if pushed {
                    (-0x5FA, 0x5FA, -0x5FA)
                } else {
                    (-0x546, 0x546, -0x546)
                })
            );
        }
    }

    #[test]
    fn at_em_flg_has_a_bit_by_the_bodys_place_in_player_work() {
        let room = RoomId::parse("5021").unwrap();
        // The partner's place, the first and the last enemy slot with a bit,
        // and a slot that pushes with none.
        for (slot, bit) in [(SPLAYER_SLOT, 0x4000), (0, 0x2000), (13, 1), (14, 0)] {
            let mut body = sherry(0x400);
            body.be_flg = 0x2005;
            let mut game = GameState::default();
            game.id = room;
            game.id.player_flag = 1;
            game.re2.pl_id = 1;
            game.re2.characters.0 = vec![None; SPLAYER_SLOT + 1];
            game.re2.characters.0[slot] = Some(Box::new(body));
            let mut player = crate::player::spawn(room, &RoomState::default());
            player.pos = [-400, 0, 0];
            oba_ck_em2(&mut game, &mut player, [-400, 0, 0]);
            assert_ne!(player.pos, [-400, 0, 0], "slot {slot} pushes");
            assert_eq!(game.re2.player.at_em_flg, bit, "slot {slot}");
        }
    }

    /// Who stands in `splayer_work`, not the player nor an enemy, and the
    /// origin with nobody there.
    #[test]
    fn a_held_player_knows_where_the_partner_stands() {
        let mut game = GameState::default();
        game.re2.characters.0 = vec![None; SPLAYER_SLOT + 1];
        let at = |pos| {
            let mut body = sherry(0x400);
            body.body.pos = pos;
            Some(Box::new(body))
        };
        game.re2.characters.0[0] = at([7, 8, 9]);
        assert_eq!(splayer_place(&game.re2), [0, 0]);
        game.re2.characters.0[SPLAYER_SLOT] = at([-1200, -5400, 3400]);
        assert_eq!(splayer_place(&game.re2), [-1200, 3400]);
    }

    /// A spider's bite on the partner (`FUN_00473100` with 1): 20 off her
    /// life and the saved life, her stagger from in front or behind with
    /// `+0x1D3` locked, nothing more while it is set, and `Routine_0` 3 when
    /// the life goes below 0.
    #[test]
    fn a_bite_on_the_partner_takes_her_life_and_staggers_her() {
        let bitten = |life: i16, angle: u16, damage_cnt: u8| {
            let mut partner = sherry(0x400);
            partner.partner.as_deref_mut().unwrap().life = life;
            partner.body.angle = 0;
            partner.work.damage_cnt = damage_cnt;
            let mut game = GameState::default();
            game.re2.partner_life = life;
            game.re2.characters.0 = vec![None; SPLAYER_SLOT + 1];
            game.re2.characters.0[SPLAYER_SLOT] = Some(Box::new(partner));
            let mut work = splayer_work(&game.re2).unwrap();
            work.bitten(angle, 20);
            put_splayer_work(&mut game.re2, &work);
            let partner = game.re2.characters.0[SPLAYER_SLOT].take().unwrap();
            let life = partner.partner.as_deref().unwrap().life;
            (
                life,
                game.re2.partner_life,
                partner.work.routine,
                partner.work.damage_cnt,
            )
        };
        // Facing her (half a turn round) bites her from in front, facing her
        // way from behind.
        assert_eq!(bitten(200, 0x800, 0), (180, 180, [2, 2, 0, 0], 0x80));
        assert_eq!(bitten(200, 0, 0), (180, 180, [2, 3, 0, 0], 0x80));
        // `Spl_life_down` takes nothing while `+0x1D3` is set at all.
        assert_eq!(bitten(200, 0x800, 3), (200, 200, [2, 2, 0, 0], 0x83));
        assert_eq!(bitten(10, 0x800, 0), (-10, -10, [3, 0, 0, 0], 0));
        // Which is what kills her, not the life below 0 on its own.
        assert_eq!(bitten(-10, 0x800, 3), (-10, -10, [2, 2, 0, 0], 0x83));
    }

    /// The partner's script calls on a real `splayer_work`: a dog's hold
    /// writes her angle, `+0x1D3` and `Be_flg`, and they reach her character
    /// with her life and routines. With nobody there the reads give 0, the
    /// writes go nowhere, and there is still no place to go after.
    #[test]
    fn a_scripts_writes_to_the_partner_reach_her_character() {
        let script = "function update(e)
            e:set_var(0, e:splayer_life())
            e:set_var(1, e:splayer_floor())
            e:set_var(2, e:splayer_routine(1))
            e:set_var(3, e:splayer_life_down(30, 0))
            e:splayer_or_be_flg(10)
            e:set_splayer_angle(e:angle() + 0x800)
            e:splayer_set_damage_cnt(0xFF)
            e:set_var(4, e:splayer_damage_cnt())
            e:set_var(5, e:splayer_work_pos() or -1)
        end";
        let mut writer = crate::pack::PackWriter::new();
        let path = "enemy/20/enemy.lua";
        writer.add(path, script.as_bytes().to_vec()).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let model = posable_model();
        let run = |partner: Option<Character>| {
            let mut lua = crate::enemy::LuaEnemyHost::new();
            let mut dog = sherry(0);
            dog.id = crate::zombie2::DOG_ID;
            dog.model = dog.id;
            dog.partner = None;
            dog.body.angle = 0x900;
            dog.work.routine = [1, 0, 0, 0];
            let mut zombie = crate::zombie2::Zombie::default();
            let mut game = GameState::default();
            game.re2.partner_life = 20;
            game.re2.characters.0 = vec![None; SPLAYER_SLOT + 1];
            game.re2.characters.0[SPLAYER_SLOT] = partner.map(Box::new);
            let _ = run_zombie(
                &mut game,
                &RoomState::default(),
                &pack,
                Some(&mut lua),
                &mut dog,
                &mut zombie,
                0,
                &model,
                false,
                false,
            );
            let vars = [0, 1, 2, 3, 4, 5].map(|index| zombie.vars()[index]);
            let partner = game.re2.characters.0[SPLAYER_SLOT].take();
            (vars, partner, game.re2.partner_life)
        };
        let mut her = sherry(0x400);
        her.partner.as_deref_mut().unwrap().life = 20;
        her.body.pos = [700, 0, 0];
        her.work.floor = 2;
        her.work.routine = [1, 4, 0, 0];
        let (vars, partner, saved) = run(Some(her));
        assert_eq!(vars, [20, 2, 4, 2, 0xFF, 700]);
        let her = partner.unwrap();
        assert_eq!(her.partner.as_deref().unwrap().life, -10);
        assert_eq!((saved, her.work.routine), (-10, [3, 0, 0, 0]));
        assert_eq!((her.body.angle, her.work.damage_cnt), (0x1100, 0xFF));
        assert_eq!(her.be_flg, 1 | 10);
        let (vars, partner, saved) = run(None);
        assert_eq!(vars, [0, 0, 0, 2, 0, -1]);
        assert!(partner.is_none());
        assert_eq!(saved, 20);
    }

    pub(crate) fn sherry(kind: u16) -> Character {
        let mut body = crate::player::spawn(RoomId::parse("21B1").unwrap(), &RoomState::default());
        body.pos = [0, 0, 0];
        body.radius = 250;
        let mut work = player2::Work::default();
        work.routine = [0; 4];
        Character {
            id: 0x45,
            model: 0x45,
            em_set: (0, 0, NO_ENEMY_FLAG),
            arms: Arms::default(),
            be_flg: 1,
            work,
            body,
            kind,
            kage: None,
            l_spl: 0,
            dir_spl: 0,
            start: (0, 0),
            sound_type: 0,
            distance: 0,
            area: crate::scd2::host::NO_AREA,
            with_room: false,
            held_bank: None,
            partner: Some(Box::new(crate::partner2::Partner::placed(0, 0, [0; 4]))),
            zombie: None,
        }
    }

    /// `_Spl` with no model: banks without clips.
    fn spl_tick(room: &RoomState, skeleton: &crate::model::Skeleton) -> Tick<'static> {
        let empty: (&[Clip], &[Keyframe]) = (&[], &[]);
        // The test's room and skeleton live as long as the test.
        let room: &'static RoomState = Box::leak(Box::new(room.clone()));
        let skeleton: &'static crate::model::Skeleton = Box::leak(Box::new(skeleton.clone()));
        Tick {
            room,
            skeleton,
            morphs: &[],
            banks: Banks {
                pld: empty,
                weapon: empty,
                room: empty,
                held: empty,
            },
            input: Default::default(),
            options: Default::default(),
            id: 0x45,
            life: 200,
            poisoned: false,
            stopped: false,
            weapon: Default::default(),
            necks: [None; player2::NECK_WORKS],
            targets: &[],
            neck_targets: &[],
            enemies: 0,
            pushing: false,
            objects: &[],
            bodies: &[],
            key_trg: 0,
            player_angle: None,
        }
    }

    /// Ben in his death (`Spl_sp44_00`, `Routine_0` 8) on `frame` of clip 0
    /// at `step`, with his part 0 drawn at (100, 200, 300) unturned.
    fn ben_dying(step: u8, frame: u8) -> Character {
        let mut ben = sherry(0);
        ben.id = BEN;
        ben.model = BEN;
        ben.partner = None;
        ben.work.routine = [player2::MODE_SPECIAL, 0, step, 0];
        ben.work.move_cnt = frame;
        ben.body.angle = 0x400;
        ben.work.parts = vec![Some(player2::Matrix {
            m: [[0x1000, 0, 0], [0, 0x1000, 0], [0, 0, 0x1000]],
            t: [100, 200, 300],
        })];
        ben
    }

    /// `Spl_sp44_00`'s start: clip 0 from its start through `Hokan_flg` 0xf,
    /// two drops of blood (kind 0, row 0, 0x1770) on part 0, the second
    /// turned half round, and then the first frame's two (rows 1 and 0)
    /// with `Timer0` 0.
    #[test]
    fn bens_death_starts_clip_0_with_his_blood() {
        let mut ben = ben_dying(0, 9);
        let tick = spl_tick(&RoomState::default(), &Default::default());
        let out = player2::spl_special(&mut ben.work, &mut ben.body, &tick, spl_sp44_00);
        let calls: Vec<_> = out
            .calls
            .iter()
            .map(|&(kind, row, size, dir, _, point)| (kind, row, size, dir, point))
            .collect();
        assert_eq!(
            calls,
            [
                (0, 0, 0x1770, 0x400, [200, -400, -200]),
                (0, 0, 0x1770, 0xC00, [0x96, -0x15E, -200]),
                (0, 1, 0xBB8, 0x400, [200, -400, -200]),
                (0, 0, 0x1388, 0xC00, [100, -0x15E, -200]),
            ]
        );
        assert_eq!((ben.work.move_no, ben.work.hokan), (0, 0xF));
        assert_eq!(ben.work.timers[0], 1);
        assert!(!out.burst);
    }

    /// On clip 0's frame 0x46 the embryo comes out of him: `enemy_work[1]`'s
    /// `Routine_2` 5. Off the fourth frames he doesn't bleed, and from 0x24 to
    /// 0x36 every fourth frame bleeds row 2 at part 0 itself.
    #[test]
    fn bens_death_lets_the_embryo_out_on_frame_0x46() {
        let mut game = GameState::default();
        game.re2.characters.0 = vec![None; 3];
        let mut embryo = sherry(0);
        embryo.id = crate::zombie2::EMBRYO_ID;
        embryo.work.routine = [1, 3, 2, 0];
        game.re2.characters.0[1] = Some(Box::new(embryo));
        let tick = spl_tick(&RoomState::default(), &Default::default());
        let mut ben = ben_dying(1, 0x45);
        spl_sp_move(&mut game, &mut ben, &tick, 0);
        let routine = |game: &GameState| game.re2.characters.0[1].as_ref().unwrap().work.routine[2];
        assert_eq!(routine(&game), 2);
        let mut ben = ben_dying(1, 0x46);
        spl_sp_move(&mut game, &mut ben, &tick, 0);
        assert_eq!(routine(&game), 5);
        let mut ben = ben_dying(1, 0x28);
        let out = player2::spl_special(&mut ben.work, &mut ben.body, &tick, spl_sp44_00);
        let rows: Vec<u8> = out.calls.iter().map(|call| call.1).collect();
        assert_eq!(rows, [1, 0, 2]);
        let mut ben = ben_dying(1, 0x29);
        let out = player2::spl_special(&mut ben.work, &mut ben.body, &tick, spl_sp44_00);
        assert!(out.calls.is_empty());
    }

    /// `Spl_sp44_00`'s timers: step 0 sets `Timer2` 5 and `Timer3` 0 and
    /// part 0's weight 0x200 on the room's bank; below frame 0x2a `Timer2`
    /// counts down as a byte and round from 0 to 5, part 0 shrinking by 0x50
    /// while it's under 4 and swelling by 200 from 4; past frame 0x32 it
    /// swells by 200 until it passes 0x1000, which sets `Timer3`. Step 2
    /// sets `Timer0` 0x96 and goes on to 3.
    #[test]
    fn bens_death_counts_its_timers_and_part_0s_weight() {
        let tick = spl_tick(&RoomState::default(), &Default::default());
        let mut ben = ben_dying(0, 0);
        ben.work.bank = player2::Bank::Weapon;
        player2::spl_special(&mut ben.work, &mut ben.body, &tick, spl_sp44_00);
        assert_eq!(ben.work.bank, player2::Bank::Room);
        // Step 0 falls into 1 on frame 0: `Timer2` 5 (swell), then 4.
        assert_eq!((ben.work.timers[2], ben.work.sp_timer3), (4, 0));
        assert_eq!(ben.work.sp_weight, 0x200 + 200);
        let mut ben = ben_dying(1, 1);
        ben.work.timers[2] = 3;
        ben.work.sp_weight = 0x400;
        player2::spl_special(&mut ben.work, &mut ben.body, &tick, spl_sp44_00);
        assert_eq!((ben.work.timers[2], ben.work.sp_weight), (2, 0x400 - 0x50));
        let mut ben = ben_dying(1, 1);
        ben.work.timers[2] = 0;
        player2::spl_special(&mut ben.work, &mut ben.body, &tick, spl_sp44_00);
        assert_eq!(ben.work.timers[2], 5);
        for (frame, weight, timer3) in [(0x32, 0xF80, 0), (0x33, 0xF00, 0), (0x33, 0xF80, 1)] {
            let mut ben = ben_dying(1, frame);
            ben.work.sp_weight = weight;
            player2::spl_special(&mut ben.work, &mut ben.body, &tick, spl_sp44_00);
            let swollen = if frame == 0x32 {
                weight
            } else {
                (weight + 200).min(0x1000)
            };
            assert_eq!(
                (ben.work.sp_weight, ben.work.sp_timer3),
                (swollen, timer3),
                "{frame:#x} {weight:#x}"
            );
        }
        let mut ben = ben_dying(2, 0);
        player2::spl_special(&mut ben.work, &mut ben.body, &tick, spl_sp44_00);
        assert_eq!((ben.work.timers[0], ben.work.routine[2]), (0x96, 3));
    }

    /// `Spl_Sp_Move`'s table has Ben's death for ids 0x44 and 0x46, on
    /// `Routine_1` 0 only; anyone else in it stands still.
    #[test]
    fn spl_sp_move_runs_ben_s_death_for_both_his_ids() {
        let tick = spl_tick(&RoomState::default(), &Default::default());
        for (id, one, runs) in [
            (BEN, 0, true),
            (BEN_ALT, 0, true),
            (BEN, 1, false),
            (IRONS, 0, true),
            (IRONS, 1, false),
            (0x41, 0, false),
        ] {
            let mut game = GameState::default();
            let mut ben = ben_dying(0, 0);
            ben.id = id;
            ben.work.routine[1] = one;
            spl_sp_move(&mut game, &mut ben, &tick, 0);
            assert_eq!(ben.work.routine[2] != 0, runs, "{id:#x} {one}");
        }
    }

    /// Irons in his death (`Spl_sp40_00`) at `step` with `Timer0` `count`,
    /// and the embryo in `enemy_work[1]` at `Routine_2` `embryo`.
    fn irons_dying(step: u8, count: u16, embryo: u8) -> (GameState, Character) {
        let mut game = GameState::default();
        game.re2.characters.0 = vec![None; 3];
        let mut g = sherry(0);
        g.id = crate::zombie2::EMBRYO_ID;
        g.work.routine = [1, 3, embryo, 0];
        game.re2.characters.0[1] = Some(Box::new(g));
        let mut irons = ben_dying(step, 0);
        irons.id = IRONS;
        irons.model = IRONS;
        irons.work.timers[0] = count;
        (game, irons)
    }

    fn embryo_step(game: &GameState) -> u8 {
        game.re2.characters.0[1].as_ref().unwrap().work.routine[2]
    }

    /// Irons's death starts as Ben's does: clip 0 of the room's bank through
    /// `Hokan_flg` 0xf, his blood on part 0, and on frame 0x46 the embryo
    /// out of him (`Routine_2` 5).
    #[test]
    fn irons_s_death_plays_clip_0_and_lets_the_embryo_out() {
        let tick = spl_tick(&RoomState::default(), &Default::default());
        let (mut game, mut irons) = irons_dying(0, 0, 2);
        irons.work.move_cnt = 9;
        irons.work.bank = player2::Bank::Weapon;
        spl_sp_move(&mut game, &mut irons, &tick, 0);
        assert_eq!(irons.work.bank, player2::Bank::Room);
        assert_eq!((irons.work.move_no, irons.work.hokan), (0, 0xF));
        assert_eq!(irons.work.timers[0], 1);
        // Parts 9 to 11 go by their own place in the view; Ben's don't.
        assert_eq!(irons.work.own_view_parts, 0xE00);
        let mut ben = ben_dying(0, 0);
        spl_sp_move(&mut game, &mut ben, &tick, 0);
        assert_eq!(ben.work.own_view_parts, 0);
        assert_eq!(embryo_step(&game), 2);
        let (mut game, mut irons) = irons_dying(1, 0, 2);
        irons.work.move_cnt = 0x46;
        spl_sp_move(&mut game, &mut irons, &tick, 0);
        assert_eq!(embryo_step(&game), 5);
    }

    /// Step 2 sets `Timer0` 0x96 and falls into step 3, which counts it
    /// down; at 0x82 it moves the embryo's `Routine_2` on one, and on the
    /// tick it counts from 0 it goes on to step 4 and moves it on again.
    /// Ben's step 2 doesn't fall through, and his step 3 does nothing.
    #[test]
    fn irons_s_death_counts_down_and_moves_the_embryo_on() {
        let tick = spl_tick(&RoomState::default(), &Default::default());
        let (mut game, mut irons) = irons_dying(2, 0, 9);
        spl_sp_move(&mut game, &mut irons, &tick, 0);
        assert_eq!((irons.work.routine[2], irons.work.timers[0]), (3, 0x95));
        assert_eq!(embryo_step(&game), 9);
        let (mut game, mut irons) = irons_dying(3, 0x82, 9);
        spl_sp_move(&mut game, &mut irons, &tick, 0);
        assert_eq!((irons.work.routine[2], irons.work.timers[0]), (3, 0x81));
        assert_eq!(embryo_step(&game), 10);
        let (mut game, mut irons) = irons_dying(3, 1, 10);
        spl_sp_move(&mut game, &mut irons, &tick, 0);
        assert_eq!((irons.work.routine[2], irons.work.timers[0]), (3, 0));
        assert_eq!(embryo_step(&game), 10);
        spl_sp_move(&mut game, &mut irons, &tick, 0);
        assert_eq!((irons.work.routine[2], irons.work.timers[0]), (4, 0xFFFF));
        assert_eq!(embryo_step(&game), 11);
        spl_sp_move(&mut game, &mut irons, &tick, 0);
        assert_eq!(irons.work.timers[0], 0xFFFF, "step 4 does nothing");
        let (mut game, mut ben) = irons_dying(2, 0, 9);
        ben.id = BEN;
        spl_sp_move(&mut game, &mut ben, &tick, 0);
        assert_eq!((ben.work.routine[2], ben.work.timers[0]), (3, 0x96));
        ben.work.timers[0] = 0x82;
        spl_sp_move(&mut game, &mut ben, &tick, 0);
        assert_eq!((ben.work.routine[2], ben.work.timers[0]), (3, 0x82));
        assert_eq!(embryo_step(&game), 9);
    }

    /// Step 3 swells part 0 by 100 from 0x81 to 0x78, shrinks it by 200
    /// from 0x76 to 0x72, swells it by 0x50 from 0x70 to 0x67 and shrinks
    /// it by 0xa0 from 0x65 to 0x61; it bleeds kind 0 row 2 (0xfa0) on
    /// part 0 at the counts of eight from 0x88 to 0x78.
    #[test]
    fn irons_s_death_swells_part_0_and_bleeds_by_its_count() {
        let tick = spl_tick(&RoomState::default(), &Default::default());
        for (count, swell, bleeds) in [
            (0x90, 0, false),
            (0x88, 0, true),
            (0x82, 0, false),
            (0x81, 100, false),
            (0x80, 100, true),
            (0x78, 100, true),
            (0x77, 0, false),
            (0x76, -200, false),
            (0x72, -200, false),
            (0x71, 0, false),
            (0x70, 0x50, false),
            (0x67, 0x50, false),
            (0x66, 0, false),
            (0x65, -0xA0, false),
            (0x61, -0xA0, false),
            (0x60, 0, false),
        ] {
            let (_, mut irons) = irons_dying(3, count, 9);
            irons.work.sp_weight = 0x800;
            let out = player2::spl_special(&mut irons.work, &mut irons.body, &tick, spl_sp40_00);
            assert_eq!(irons.work.sp_weight, 0x800 + swell, "{count:#x}");
            let calls: Vec<_> = out
                .calls
                .iter()
                .map(|&(kind, row, size, dir, _, point)| (kind, row, size, dir, point))
                .collect();
            let expected: &[_] = if bleeds {
                &[(0, 2, 0xFA0, 0x400, [0; 3])]
            } else {
                &[]
            };
            assert_eq!(calls, expected, "{count:#x}");
        }
    }

    /// `_Spl`'s `Routine_0` 2 on the partner, `Spl_Damage`: the first tick
    /// plays `Snd_se_enem(0)` (slot 0x10 under `Be_flg`'s 0x2000) from where
    /// she stood before the stagger's step and clears `Be_flg`'s 4; the
    /// clip's end gives her back to `Spl_Auto`.
    #[test]
    fn a_bitten_partner_cries_from_where_she_stood_and_staggers() {
        let mut game = GameState::default();
        let mut character = sherry(0x400);
        character.be_flg = 0x2005;
        character.body.pos = [1000, 0, 2000];
        character.body.angle = 0;
        character.work.routine = [2, 2, 0, 0];
        let tick = spl_tick(&RoomState::default(), &Default::default());
        spl(&mut game, &mut character, &tick);
        let cry = crate::se2::SoundId::decode(3 << 24 | 0x10 << 16 | 1).unwrap();
        assert_eq!(
            game.re2.sounds,
            [crate::scd2::host::SoundRequest::enemy(cry, [1000, 0, 2000])]
        );
        assert_ne!(character.body.pos, [1000, 0, 2000], "the stagger steps");
        assert_eq!(character.be_flg, 0x2001);
        assert_eq!(character.work.routine[..3], [2, 2, 2]);
        // No cry on the later ticks; the end hands her back.
        game.re2.sounds.clear();
        spl(&mut game, &mut character, &tick);
        assert!(game.re2.sounds.is_empty());
        assert_eq!(character.work.routine, [1, 0, 0, 0]);
        assert_eq!(character.work.damage_cnt, 0);
    }

    /// `_Spl`'s `Routine_0` 3 on the partner, `Spl_die00`: the first tick
    /// plays `Snd_se_enem(3)` (slot 0x13 under `Be_flg`'s 0x2000) and starts
    /// `Die`, both once, and `Be_flg` keeps its 4, unlike a hit's. Then
    /// `Spl_Dead` leaves her as she lies.
    #[test]
    fn a_partners_death_cries_and_starts_the_game_over_once() {
        for (be_flg, slot) in [(5, 3), (0x2005, 0x13)] {
            let mut game = GameState::default();
            let mut character = sherry(0x400);
            character.be_flg = be_flg;
            character.body.pos = [1000, 0, 2000];
            character.work.routine = [3, 0, 0, 0];
            let tick = spl_tick(&RoomState::default(), &Default::default());
            spl(&mut game, &mut character, &tick);
            let cry = crate::se2::SoundId::decode(3 << 24 | slot << 16 | 1).unwrap();
            assert_eq!(
                game.re2.sounds,
                [crate::scd2::host::SoundRequest::enemy(cry, [1000, 0, 2000])]
            );
            assert!(std::mem::take(&mut game.re2.player.die_start));
            assert_eq!(character.be_flg, be_flg);
            // With no clips the first tick is also the clip's last.
            assert_eq!(character.work.routine, [3, 0, 2, 0]);
            game.re2.sounds.clear();
            for _ in 0..3 {
                spl(&mut game, &mut character, &tick);
                assert_eq!(character.work.routine, [7, 0, 0, 0]);
                assert_eq!(character.body.pos, [1000, 0, 2000]);
            }
            assert!(game.re2.sounds.is_empty());
            assert!(!game.re2.player.die_start);
        }
    }

    #[test]
    fn a_partner_sherry_raises_the_partner_bit_and_keeps_routine_1() {
        let mut game = GameState::default();
        game.re2.partner_life = 150;
        let mut character = sherry(0x400);
        let tick = spl_tick(&RoomState::default(), &Default::default());
        spl(&mut game, &mut character, &tick);
        assert!(game.re2.partner_bit());
        assert_eq!(character.work.routine[0], 1);
        assert_eq!(character.kind, 0x400);
        let partner = character.partner.as_deref().unwrap();
        assert_eq!((partner.life, partner.max_life), (150, 200));
        assert_eq!(character.work.neck.flags, 0);
        assert_eq!(
            character.work.neck.target,
            Some(0),
            "she looks at the player"
        );
    }

    pub(crate) fn ada(kind: u16) -> Character {
        Character {
            id: 0x41,
            model: 0x41,
            ..sherry(kind)
        }
    }

    /// Character `id` as `sce_em_set` places it with `kind`, after its first
    /// tick, and `morphs` with one vertex for each part and target.
    fn placed(id: u8, kind: u16, morphs: &'static [crate::model::PartMorph]) -> Character {
        let mut character = sherry(kind);
        character.id = id;
        character.model = id;
        character.partner = None;
        spl_once(&mut GameState::default(), &mut character, morphs);
        character
    }

    fn spl_once(
        game: &mut GameState,
        character: &mut Character,
        morphs: &'static [crate::model::PartMorph],
    ) {
        let tick = spl_tick(&RoomState::default(), &Default::default());
        spl(game, character, &Tick { morphs, ..tick });
    }

    /// Part 0's and its twin's morphs, `targets` each: part 1 hangs from part
    /// 0 at 100, and at 200 in every target.
    fn twin_morphs(twin: u8, targets: usize) -> &'static [crate::model::PartMorph] {
        let morph = |part: u8| {
            let joints = if part == 0 {
                vec![(1, [100; 3])]
            } else {
                Vec::new()
            };
            crate::model::PartMorph {
                part,
                base: vec![[0; 3]],
                targets: vec![vec![[0x100; 3]]; targets],
                joint_targets: vec![vec![[200; 3]; joints.len()]; targets],
                joints,
                all_joints: Vec::new(),
                all_targets: Vec::new(),
                weights: vec![0; targets],
            }
        };
        Box::leak(vec![morph(0), morph(twin)].into_boxed_slice())
    }

    /// `Type`'s `0x100` puts the wounds on by `Id` and goes, once.
    #[test]
    fn a_characters_wounds_come_with_types_0x100() {
        for (id, parts) in [
            (0x42, 0b11_0110_0000_0001),
            (0x44, 0b01_0010_0000_0001),
            (0x46, 0b01_0010_0000_0001),
            (0x47, 0b01_0010_0000_0000),
            (0x48, 0b11_0110_0110_1111),
            (0x49, 0b11_0110_0000_0010),
            (0x50, 1),
            (0x5A, 1),
        ] {
            let mut character = placed(id, 0, &[]);
            assert_eq!(character.arms.wounded, 0, "{id:#x}");
            character.work.kind |= 0x100;
            spl_once(&mut GameState::default(), &mut character, &[]);
            assert_eq!(character.arms.wounded, parts, "{id:#x}");
            assert_eq!(type_bits(&character) & 0x100, 0, "{id:#x}");
        }
        // Irons and the odd ids have no such call: the bit stays.
        for id in [IRONS, 0x51] {
            let mut character = placed(id, 0x100, &[]);
            spl_once(&mut GameState::default(), &mut character, &[]);
            assert_eq!(character.arms.wounded, 0, "{id:#x}");
            assert_ne!(type_bits(&character) & 0x100, 0, "{id:#x}");
        }
    }

    /// `Spl_mv50` does nothing while `fg_zapping`'s 5 or 15 is up.
    #[test]
    fn the_extra_modes_keep_the_player_characters_unwounded() {
        for flag in [5, 15] {
            let mut game = GameState::default();
            game.re2.set_flag(29, flag, 1);
            let mut character = placed(0x50, 0, &[]);
            character.work.kind |= 0x100;
            spl_once(&mut game, &mut character, &[]);
            assert_eq!(character.arms.wounded, 0);
            assert_ne!(type_bits(&character) & 0x100, 0);
            let mut annette = placed(0x49, 0, &[]);
            annette.work.kind |= 0x100;
            spl_once(&mut game, &mut annette, &[]);
            assert_ne!(annette.arms.wounded, 0);
        }
    }

    /// `Spl_chenge04`: Irons's legs go, and part 1 draws part 16's mesh.
    #[test]
    fn irons_is_cut_in_two() {
        let mut irons = placed(IRONS_CUT, 0x800, &[]);
        let meshes = joint_meshes(&irons, 15, 17).unwrap();
        assert_eq!((meshes[1], meshes[11]), (1, 15), "the gun alone");
        irons.work.kind |= 0x100;
        spl_once(&mut GameState::default(), &mut irons, &[]);
        let meshes = joint_meshes(&irons, 15, 17).unwrap();
        assert_eq!((meshes[1], meshes[11]), (16, 15));
        assert_eq!(irons.work.hidden_parts, 0b1_1000_0000_1111_1100);
    }

    /// `_Spl` calls by `Id` after any routine: a script's `Type` wounds a
    /// character in its own scene (`Spl_Sp_Move`) too.
    #[test]
    fn a_character_is_wounded_in_any_routine() {
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let mut models = EntityModelCache::default();
        models
            .models
            .insert((BEN, 0), std::sync::Arc::new(posable_model()));
        for routine in [player2::MODE_SCENARIO, player2::MODE_SPECIAL] {
            let mut ben = placed(BEN, 0, &[]);
            // `Spl_Sp_Move` has nothing for `Routine_1` 1.
            ben.work.routine = [routine, 1, 0, 0];
            ben.work.bank = player2::Bank::Pld;
            let mut game = GameState::default();
            game.re2.characters.0 = vec![Some(Box::new(ben))];
            for (kind, wounded) in [(0, 0), (0x100, wounded_parts(BEN))] {
                game.re2.characters.0[0].as_mut().unwrap().work.kind |= kind;
                tick(&mut game, &RoomState::default(), &pack, &mut models, None);
                let ben = game.re2.characters.0[0].as_deref().unwrap();
                assert_eq!(ben.arms.wounded, wounded, "routine {routine}");
                assert_eq!(type_bits(ben) & 0x100, 0);
            }
        }
    }

    /// `Spl_in42`: `Type`'s `0x800` puts the gun hand's mesh on part 11.
    #[test]
    fn annettes_hand_holds_her_gun_with_types_0x800() {
        for id in [0x47, 0x49] {
            let annette = placed(id, 0x800, &[]);
            assert_eq!(joint_meshes(&annette, 15, 16).unwrap()[11], 15);
            assert_ne!(annette.work.hidden_parts & 1 << 15, 0);
            assert!(joint_meshes(&placed(id, 0, &[]), 15, 16).is_none());
        }
        // Behind Irons's twin the spare part is in the list too.
        let irons = placed(IRONS, 0x800, &[]);
        let meshes = joint_meshes(&irons, 17, 17).unwrap();
        assert_eq!((meshes[11], meshes[15], meshes[16]), (15, 11, 16));
    }

    /// `Type`'s `0x200` places Irons and Ben as their deaths left them.
    #[test]
    fn a_body_torn_open_is_placed_with_its_wounds() {
        for (id, twin, targets) in [(IRONS, 16, 2), (BEN, 15, 1), (BEN_ALT, 15, 1)] {
            let morphs = twin_morphs(twin, targets);
            let whole = placed(id, 0, morphs);
            assert_ne!(whole.work.hidden_parts & 1 << twin, 0);
            let mut joints = vec![crate::anim::Mat4x3::default(); 15];
            place_twin(&whole, &mut joints, 17);
            assert_eq!(joints.len(), 15);

            let torn = placed(id, 0x200, morphs);
            assert_eq!(torn.work.hidden_parts & 1 << twin, 0);
            assert_eq!(torn.arms.wounded, wounded_parts(id));
            assert_eq!(type_bits(&torn) & 0x300, 0x200);
            let weights: &[i16] = if targets == 2 {
                &[0, 0x1000]
            } else {
                &[0x1000]
            };
            let shapes = vec![(0, weights.to_vec()), (twin, weights.to_vec())];
            assert_eq!(torn.work.morphs, shapes);
            assert_eq!(torn.work.joint_offsets, [(1, [200; 3])]);
            joints[0].t = [1, 2, 3];
            place_twin(&torn, &mut joints, 17);
            assert_eq!(joints.len(), usize::from(twin) + 1);
            assert_eq!(joints[usize::from(twin)].t, [1, 2, 3]);
        }
    }

    /// The deaths' own draw: the twin shows from the start and swells with
    /// part 0, and the wounds come on frames 0x28 and 0x32.
    #[test]
    fn a_death_swells_part_0_with_its_twin_and_shows_the_wounds() {
        for (id, twin, targets, at_28) in [(BEN, 15, 1, 1 | 1 << 9), (IRONS, 16, 2, 1)] {
            let tick = spl_tick(&RoomState::default(), &Default::default());
            let tick = Tick {
                morphs: twin_morphs(twin, targets),
                ..tick
            };
            let mut game = GameState::default();
            let mut body = ben_dying(0, 0);
            body.id = id;
            body.model = id;
            body.work.hidden_parts = 1 << 15 | 1 << twin;
            spl_sp_move(&mut game, &mut body, &tick, 0);
            assert_eq!(body.work.hidden_parts & 1 << twin, 0);
            let weight = |body: &Character| -> Vec<Option<i16>> {
                let of = |part| body.work.morphs.iter().find(|(index, _)| *index == part);
                [0, twin]
                    .map(|part| of(part).and_then(|(_, w)| w.last().copied()))
                    .to_vec()
            };
            assert_eq!(weight(&body), [Some(0x2C8); 2]);
            for (frame, parts) in [(0x27, 0), (0x28, at_28), (0x32, wounded_parts(id))] {
                body.work.routine[2] = 1;
                body.work.move_cnt = frame;
                spl_sp_move(&mut game, &mut body, &tick, 0);
                assert_eq!(body.arms.wounded, parts, "{id:#x} {frame:#x}");
            }
        }
    }

    /// `Oba_ck_hit` and `Oba_ck_esp` take `nOba` boxes of each body: one
    /// with none (room 301's embryo in Ben) has nothing to push against.
    #[test]
    fn a_body_with_no_oba_has_no_box_for_the_others() {
        let mut game = GameState::default();
        let mut embryo = sherry(0);
        embryo.id = crate::zombie2::EMBRYO_ID;
        embryo.zombie = Some(Default::default());
        game.re2.characters.0 = vec![None, Some(Box::new(embryo))];
        assert_eq!(slot_bodies(&game).len(), 1);
        let embryo = game.re2.characters.0[1].as_deref_mut().unwrap();
        embryo.zombie.as_mut().unwrap().no_oba = true;
        assert!(slot_bodies(&game).is_empty());
    }

    /// `Sca_ck_em` leaves a character with `Be_flg`'s 8 where it stands:
    /// room 301's Ben, whom `main_00` sets it on, lies in his bunk's box
    /// rather than being pushed 634 units out of it while the room loads.
    #[test]
    fn a_scene_character_with_be_flg_8_is_not_pushed_out_of_the_walls() {
        let bunk = crate::state::ScaRect {
            x: -19000,
            z: -25000,
            width: 2000,
            depth: 2000,
            id: crate::sca::CHARACTER_MASK,
            kind: 0xF,
            floor: 1,
        };
        let room = RoomState {
            sca: Some(crate::state::Sca {
                records: vec![bunk],
                ..Default::default()
            }),
            ..RoomState::default()
        };
        let placed = |be_flg| {
            let mut character = ada(0);
            character.be_flg = be_flg;
            character.body.pos = [-17950, 0, -24000];
            character.body.collision_mirror = [-17950, -24000];
            character.work.neck.position = Some([-17900, -1500, -24100]);
            spl_sca_ck_em(&room, &mut character);
            // The head is on the body where the wall leaves it, for who looks
            // from it or at it before the next draw: room 405's Ada, who
            // slides along a wall as a zombie comes into her sight.
            let [x, y, z] = character.body.pos;
            let head = character.work.neck.position;
            assert_eq!(head, Some([x + 50, y - 1500, z - 100]));
            (character.body.pos, character.body.collision_mirror)
        };
        let (pushed, _) = placed(1);
        assert_ne!(pushed, [-17950, 0, -24000], "pushed out of the box");
        // Placed on a floor the box isn't on, whatever the height: room 408's
        // scene in scenario B, on floor 31.
        let mut character = ada(0);
        character.work.floor = 31;
        character.body.pos = [-17950, 0, -24000];
        character.body.collision_mirror = [0, 0];
        spl_sca_ck_em(&room, &mut character);
        assert_eq!(character.body.pos, [-17950, 0, -24000]);
        assert_eq!(character.body.collision_mirror, [-17950, -24000]);
        let (kept, mirror) = placed(1 | crate::zombie2::BE_NO_SCA);
        assert_eq!(kept, [-17950, 0, -24000]);
        assert_eq!(mirror, [-17950, -24000]);
    }

    /// A room's load keeps the player's box where the last room left it,
    /// sized for the player `Pl_init` makes: room 21A's sleeping dog in slot
    /// 0 is pushed out of where Leon stood at 219's door 2.
    #[test]
    fn pl_init_keeps_the_players_box_where_the_last_room_left_it() {
        let mut game = GameState::default();
        game.re2.player.atd = Some(crate::zombie2::Atd {
            ofs_x: 0,
            ofs_y: -100,
            at_w: 1,
            at_h: 2,
            w: 3,
            at: [-6299, -1530, -12275],
        });
        game.re2.player = game.re2.player.entering_room();
        pl_init_atd(&mut game);
        let atd = game.re2.player.atd.unwrap();
        assert_eq!(atd.at, [-6299, -1530, -12275]);
        let sized = player_atd(&game, [0; 3]);
        assert_eq!(
            (atd.ofs_y, atd.at_w, atd.at_h, atd.w),
            (sized.ofs_y, sized.at_w, sized.at_h, sized.w)
        );
        game.re2.player.atd = None;
        game.re2.player = game.re2.player.entering_room();
        pl_init_atd(&mut game);
        assert_eq!(game.re2.player.atd, None, "none before: none yet");
    }

    /// Kendo standing at the origin of room 101, with a body 450 wide.
    fn kendo_at_origin() -> (RoomId, Character) {
        let room = RoomId::parse("1010").unwrap();
        let mut body = crate::player::spawn(room, &RoomState::default());
        body.pos = [0, 0, 0];
        body.radius = 450;
        let kendo = Character {
            id: 0x48,
            model: 0x48,
            em_set: (0, 0, NO_ENEMY_FLAG),
            arms: Arms::default(),
            be_flg: 0x2005,
            work: player2::Work::default(),
            body,
            kind: 0,
            kage: None,
            l_spl: 0,
            dir_spl: 0,
            start: (0, 0),
            sound_type: 0,
            distance: 0,
            area: crate::scd2::host::NO_AREA,
            with_room: false,
            held_bank: None,
            partner: None,
            zombie: None,
        };
        (room, kendo)
    }

    /// `Game_loop` runs `Oba_ck_em2` once a tick, a held one too: where the
    /// player's own tick didn't push, the push runs from where the player
    /// stands; where it did, it doesn't run twice; a player whose `Type` has
    /// 0x8000 isn't pushed.
    #[test]
    fn the_push_runs_once_a_tick_with_the_player_held_too() {
        let (room, kendo) = kendo_at_origin();
        let setup = || {
            let mut game = GameState::default();
            game.id = room;
            game.re2.characters.0 = vec![Some(Box::new(kendo.clone()))];
            let mut player = crate::player::spawn(room, &RoomState::default());
            player.pos = [-850, 0, 0];
            (game, player)
        };

        let (mut game, mut player) = setup();
        oba_ck_em2_unmoved(&mut game, &mut player);
        assert_eq!(
            player.pos,
            [-901, 0, 0],
            "held: pushed from where it stands"
        );
        assert_eq!(game.re2.player.at_em_flg, 0x2000);
        assert_eq!(game.re2.player.atd.map(|atd| atd.at[0]), Some(-901));
        assert!(!game.re2.player.oba_ran);

        let (mut game, mut player) = setup();
        oba_ck_em2(&mut game, &mut player, [-850, 0, 0]);
        player.pos = [-850, 0, 0];
        oba_ck_em2_unmoved(&mut game, &mut player);
        assert_eq!(player.pos, [-850, 0, 0], "moved: pushed once, not twice");
        assert!(!game.re2.player.oba_ran, "the next tick starts unpushed");

        let (mut game, mut player) = setup();
        game.re2.player.kind |= player2::KIND_NOT_MOVED;
        oba_ck_em2_unmoved(&mut game, &mut player);
        assert_eq!(player.pos, [-850, 0, 0], "Type 0x8000: not pushed");
        assert_eq!(game.re2.player.atd, None);
    }

    /// A start's last stopped pass pushes the player out of a character's box
    /// before the first live tick (the original's tick 343 of a warp: rooms
    /// 503's and 700's partner in scenario B), so the character's own first
    /// move finds nothing to push itself out of; and it leaves `Atd[0]` where
    /// the player stood, for a script of that tick that moves the player away
    /// (room 113's). A place the load's scripts gave is where the pass finds
    /// the player, and the pushed place lands with it; a player whose `Type`
    /// has 0x8000 isn't pushed.
    #[test]
    fn a_starts_last_stopped_pass_pushes_the_player_out_of_a_character() {
        let (room, kendo) = kendo_at_origin();
        let setup = || {
            let mut game = GameState::default();
            game.id = room;
            game.is_re2_room = true;
            game.re2.characters.0 = vec![Some(Box::new(kendo.clone()))];
            let player = crate::player::spawn(room, &RoomState::default());
            (game, player)
        };
        let settle = crate::engine::settle_re2_start;

        let (mut game, mut player) = setup();
        player.pos = [-850, 0, 0];
        game.entities[0].pos = player.pos;
        game.re2.player.neck.position = Some([-840, -1500, 20]);
        settle(&RoomState::default(), &mut game, &mut player, None);
        assert_eq!(player.pos, [-901, 0, 0], "the player is the one pushed");
        assert_eq!(
            game.re2.player.neck.position,
            Some([-891, -1500, 20]),
            "the pass's draw has the head on the pushed body"
        );
        assert_eq!(game.entities[0].pos, [-901, 0, 0]);
        assert_eq!(player.collision_mirror, [-901, 0]);
        let kendo_at = |game: &GameState| game.re2.characters.0[0].as_ref().unwrap().body.pos;
        assert_eq!(kendo_at(&game), [0, 0, 0]);
        assert_eq!(game.re2.player.atd.map(|atd| atd.at[0]), Some(-901));
        assert!(!game.re2.player.oba_ran, "the first live tick pushes too");

        // Clear of every box: nothing moves, and `Atd[0]` is where the player stands.
        let (mut game, mut player) = setup();
        player.pos = [-5000, 0, 300];
        settle(&RoomState::default(), &mut game, &mut player, None);
        assert_eq!(player.pos, [-5000, 0, 300]);
        let atd = game.re2.player.atd.unwrap();
        assert_eq!([atd.at[0], atd.at[2]], [-5000, 300]);

        // The load's `pos_set` waits for the first live pass, but the pass
        // pushes from it.
        let (mut game, mut player) = setup();
        player.pos = [-5000, 0, 300];
        game.re2.pending_player.pos = Some([-850, 0, 0]);
        game.re2.pending_player.warp = Some([-850, 0, 0]);
        settle(&RoomState::default(), &mut game, &mut player, None);
        assert_eq!(player.pos, [-5000, 0, 300], "not moved yet");
        assert_eq!(game.re2.pending_player.pos, Some([-901, 0, 0]));
        assert_eq!(game.re2.pending_player.warp, Some([-901, 0, 0]));

        let (mut game, mut player) = setup();
        player.pos = [-850, 0, 0];
        game.re2.player.kind |= player2::KIND_NOT_MOVED;
        settle(&RoomState::default(), &mut game, &mut player, None);
        assert_eq!(player.pos, [-850, 0, 0], "Type 0x8000: not pushed");
        assert_eq!(game.re2.player.atd, None);

        // A head placed with its body (`place_neck`) follows the push once:
        // the tick's own follow, from the settled place, adds nothing.
        let (mut game, mut player) = setup();
        player.pos = [-850, 0, 0];
        game.re2.player.neck.position = Some([-840, -1500, 20]);
        game.re2.player.neck.body = Some(player.pos);
        settle(&RoomState::default(), &mut game, &mut player, None);
        assert_eq!(game.re2.player.neck.body, Some([-901, 0, 0]));
        player2::follow_pushes(&mut game.re2.player, player.pos);
        assert_eq!(game.re2.player.neck.position, Some([-891, -1500, 20]));

        // `Set_door` wrote `Old_x`, `Old_y` and `Old_z` with the door's
        // place, and the load's `pos_set` moved `Pos` alone: the push starts
        // from the door's. From a door above the body's height and across
        // it, `Oba_ck_hit` takes the player through to the far side, where a
        // push from the scripted place itself would put them back out the
        // near one (-901). Both olds are the settled place afterwards.
        let (mut game, mut player) = setup();
        player.pos = [1000, -9000, 0];
        game.re2.pending_player.pos = Some([-850, 0, 0]);
        game.re2.pending_player.warp = Some([1000, -9000, 0]);
        settle(&RoomState::default(), &mut game, &mut player, None);
        let settled = game.re2.pending_player.pos.unwrap();
        assert!(settled[0] > -850, "through to the far side: {settled:?}");
        assert_eq!(game.re2.pending_player.warp, Some(settled));
        // With no push, too: the first live tick's old place is the pass's.
        let (mut game, mut player) = setup();
        player.pos = [-5000, 0, 300];
        game.re2.pending_player.pos = Some([-3000, 0, 300]);
        game.re2.pending_player.warp = Some([-5000, 0, 300]);
        settle(&RoomState::default(), &mut game, &mut player, None);
        assert_eq!(game.re2.pending_player.pos, Some([-3000, 0, 300]));
        assert_eq!(game.re2.pending_player.warp, Some([-3000, 0, 300]));
    }

    /// The pass's `Sce_at` runs with the scheduler off (`fg_stop`'s
    /// `0x2000000` is in the load's `0xEF000000`): a damage area the player
    /// starts in hits before play, so the first live `Player_move` plays the
    /// hit (the original's tick 343 of a warp into room 10A's fire), where an
    /// event area waits for a pass that isn't stopped (`Sce_Event` alone
    /// tests the stop).
    #[test]
    fn a_starts_last_stopped_pass_runs_the_areas_but_no_event() {
        use crate::scd2::vm::Host;
        let room = RoomId::parse("1010").unwrap();
        let mut game = GameState::default();
        game.id = room;
        game.is_re2_room = true;
        let mut player = crate::player::spawn(room, &RoomState::default());
        player.pos = [500, 0, 500];
        game.entities[0].health = 100;
        let aot_set = crate::scd2::opcode::lookup(0x2C).unwrap();
        // Slot 3: `Sce_Damage` (kind 0, 10 points) on the body, the player's.
        let damage = [3, 11, 0x41, 0, 0, 0, 0, 1000, 1000, 0, 0, 10, 0, 0, 0];
        // Slot 4: `Sce_Event` (script 0, procedure 3) on the same box.
        let event = [4, 5, 0x41, 0, 0, 0, 0, 1000, 1000, 0, 0, 0, 3, 0, 0];
        for area in [damage, event] {
            crate::scd2::host::GameHost { game: &mut game }.exec(0, aot_set, &area);
        }
        crate::engine::settle_re2_start(&RoomState::default(), &mut game, &mut player, None);
        assert_eq!(game.entities[0].health, 90);
        assert_eq!(game.re2.player.routine[0], 2, "`Pl_damage` is next");
        assert!(game.re2.pending_damage.is_empty());
        assert!(game.re2.pending_events.is_empty(), "the event waits");
        assert!(!game.re2.areas_stopped && !game.re2.stopped_door);
        // `Sce_Damage` staggers `Pos` after `Sca_ck_em` has stored its old
        // place, which stays where the pushes left the player.
        assert_ne!(player.pos, [500, 0, 500], "staggered");
        assert_eq!(player.collision_mirror, [500, 500]);
        assert_eq!(game.entities[0].pos, player.pos);

        // A pending place keeps both: the place for the first live pass,
        // and the old one as the warp it lands with.
        let mut waiting = crate::player::spawn(room, &RoomState::default());
        game.re2.player = Default::default();
        game.re2.pending_player.pos = Some([500, 0, 500]);
        game.re2.pending_player.warp = Some([500, 0, 500]);
        crate::engine::settle_re2_start(&RoomState::default(), &mut game, &mut waiting, None);
        assert_eq!(game.re2.pending_player.pos, Some(player.pos));
        assert_eq!(game.re2.pending_player.warp, Some([500, 0, 500]));

        // A pending turn waits too, but the pass drew the player at it: a
        // `Super_on` in the first live pass finds the matrix turned.
        let mut turned = crate::player::spawn(room, &RoomState::default());
        turned.angle = 0;
        game.entities[0].angle = 0;
        game.re2.player = Default::default();
        game.re2.pending_player = Default::default();
        game.re2.pending_player.pos = Some([5000, 0, 5000]);
        game.re2.pending_player.angle = Some(611);
        // An object a script of the load moved is drawn there too.
        game.objects.records = vec![crate::objects::ObjectRecord {
            be_flg: 1,
            pos: [-21500, -180, -20500],
            rotation: [0, 64, 0],
            ..Default::default()
        }];
        crate::engine::settle_re2_start(&RoomState::default(), &mut game, &mut turned, None);
        assert_eq!(game.re2.pending_player.angle, Some(611));
        assert_eq!((turned.angle, game.entities[0].angle), (0, 611));
        let object = game.objects.record(0).unwrap();
        assert_eq!(object.work_m.t, object.pos);
        assert_eq!(object.work_m.m, player2::rot_matrix([0, 64, 0]));

        // A `Type` of 0x8000 holds `Player_move` and the pushes, not `Sce_at`.
        let mut held = crate::player::spawn(room, &RoomState::default());
        held.pos = [500, 0, 500];
        game.re2.pending_player = Default::default();
        game.re2.player = Default::default();
        game.re2.player.kind |= player2::KIND_NOT_MOVED;
        held.collision_mirror = [400, 450];
        crate::engine::settle_re2_start(&RoomState::default(), &mut game, &mut held, None);
        assert_eq!(game.entities[0].health, 70);
        assert_eq!(game.re2.player.atd, None, "no push");
        assert_eq!(held.collision_mirror, [400, 450], "nor `Sca_ck_em`");
    }

    /// Ben's part 8 at (1000, -500, 2000), turned a quarter round.
    fn bens_part_8() -> player2::Matrix {
        player2::Matrix {
            m: player2::rot_matrix([0, 0x400, 0]),
            t: [1000, -500, 2000],
        }
    }

    fn hung_on_ben() -> crate::zombie2::Hung {
        crate::zombie2::Hung {
            part: 0x12,
            on_slot: 0,
            on_part: 8,
            at: [0xF6, -0xFB, 0],
            in_play: true,
        }
    }

    /// What a hung part hangs on: a scene character's latched `Workm`
    /// (`Work::parts`), a zombie's `drawn`, and
    /// nothing for the body's own slot or an empty one.
    #[test]
    fn a_hung_part_hangs_on_the_other_works_drawn_part() {
        let mut ben = ada(0);
        ben.id = 0x44;
        ben.work.parts = vec![None; 9];
        ben.work.parts[8] = Some(bens_part_8());
        let mut characters = vec![Some(Box::new(ben)), None];
        assert_eq!(hung_on(&characters, 1, hung_on_ben()), Some(bens_part_8()));
        assert_eq!(hung_on(&characters, 0, hung_on_ben()), None, "its own slot");
        let off = crate::zombie2::Hung {
            on_slot: 1,
            ..hung_on_ben()
        };
        assert_eq!(hung_on(&characters, 2, off), None, "an empty slot");
        let mut g1 = ada(0);
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.drawn = vec![None; 9];
        zombie.drawn[8] = Some(bens_part_8());
        g1.zombie = Some(zombie);
        g1.work.parts = vec![None; 9];
        characters[0] = Some(Box::new(g1));
        assert_eq!(
            hung_on(&characters, 1, hung_on_ben()),
            Some(bens_part_8()),
            "a zombie's drawn part"
        );
    }

    /// `Em_init_move` poses a licker as its room loads and nothing draws it, so
    /// the load's last pass finds its mouth at 0 and the tick after has it on
    /// the body (room 616, `sweep_60e_leon_a_area_03`, tick 403).
    #[test]
    fn a_licker_drools_at_0_until_the_loads_last_pass_draws_it() {
        let model = posable_model();
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let mut character = sherry(0);
        character.id = 0x24;
        character.model = 0x24;
        character.partner = None;
        character.body.pos = [-9511, 0, -22824];
        character.work.bank = player2::Bank::Pld;
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.licker = Some(Box::default());
        let mut game = GameState::default();
        game.re2.characters.0 = vec![None; 4];
        let mut run = |loading: bool| {
            let room = RoomState::default();
            game.re2.set_enemies_stopped(!loading);
            let _ = run_zombie(
                &mut game,
                &room,
                &pack,
                None,
                &mut character,
                &mut zombie,
                3,
                &model,
                loading,
                true,
            );
            let mut ran = character.clone();
            ran.zombie = Some(zombie.clone());
            (zombie.licker.as_ref().unwrap().test_drool(), ran)
        };
        run(true);
        let (mouth, loaded) = run(true);
        assert_eq!(mouth, [0; 3], "a start's second run, still in the load");
        assert_eq!(run(false).0, [0; 3], "the load's last pass");
        let (drawn, live) = run(false);
        assert_ne!(drawn, [0; 3], "drawn by then");
        // From here on it isn't run and is still drawn, frozen by `Type`'s
        // 0x8000 or on a tick that runs no one (START's, as the status screen
        // opens): its mouth is where the last draw left it.
        let before = |ran: &Character, routine: u8| {
            let mut character = ran.clone();
            character.work.routine[0] = routine;
            character.zombie.as_mut().unwrap().life = 100;
            let mut re2 = crate::scd2::host::Re2State::default();
            re2.characters.0 = vec![Some(Box::new(character))];
            [(); 3].map(|()| {
                let rng = re2.rnd;
                re2.tick_before();
                let zombie = re2.characters.0[0].as_ref().unwrap().zombie.as_ref();
                let licker = zombie.unwrap().licker.as_ref().unwrap();
                (licker.test_drool(), re2.rnd != rng)
            })
        };
        // The load's last pass, the first to draw it, doesn't run it.
        let mouths = before(&loaded, 1);
        assert_eq!(mouths, [([0; 3], true), (drawn, true), (drawn, true)]);
        // The tick that ran it, and two that don't.
        assert_eq!(before(&live, 1), [(drawn, true); 3]);
        // Before its init nothing drools, and nothing is drawn from `Rnd`.
        assert!(before(&loaded, 0).iter().all(|&(_, drew)| !drew));
    }

    /// `run_zombie` on the G1 in slot 1 composes its hung part 0x12 on Ben's
    /// part 8 in slot 0 as Ben's tick latched it.
    #[test]
    fn run_zombie_draws_a_hung_part_on_the_scene_characters_part() {
        let model = posable_model();
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let mut ben = ada(0);
        ben.id = 0x44;
        ben.work.parts = vec![None; 9];
        ben.work.parts[8] = Some(bens_part_8());
        let mut g1 = sherry(0);
        g1.id = 0x10;
        g1.model = 0x10;
        g1.partner = None;
        g1.work.routine = [1, 0, 0, 0];
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.hung = Some(hung_on_ben());
        let mut game = GameState::default();
        game.re2.characters.0 = vec![Some(Box::new(ben)), None];
        let _ = run_zombie(
            &mut game,
            &RoomState::default(),
            &pack,
            None,
            &mut g1,
            &mut zombie,
            1,
            &model,
            false,
            false,
        );
        let drawn = zombie.drawn[0x12].unwrap();
        assert_eq!(drawn.m, bens_part_8().m);
        assert_eq!(drawn.t, [1000, -500 - 0xFB, 2000 - 0xF6]);
    }

    /// The parts a move composes into their `Workm` itself are this tick's
    /// for what runs after it, and the rest still the last draw's: the ivy's
    /// `FUN_004886f0` does nine as `Em_2E` ends, and a wading zombie's rings
    /// (`FUN_0045bb80`) part 0.
    #[test]
    fn a_move_that_writes_a_parts_workm_is_seen_the_same_tick() {
        let model = posable_model();
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let old = crate::player2::Matrix {
            t: [7, 7, 7],
            ..bens_part_8()
        };
        let written = |id: u8, water: i16| {
            let mut body = sherry(0);
            body.id = id;
            body.model = id;
            body.partner = None;
            body.work.routine = [1, 0, 0, 0];
            body.work.bank = player2::Bank::Pld;
            body.work.water = water;
            body.work.move_cnt = 1;
            body.work.spd[0] = 11;
            let mut zombie = crate::zombie2::Zombie::default();
            zombie.drawn = vec![Some(old); 15];
            zombie.keep_draw();
            let mut game = GameState::default();
            game.re2.characters.0 = vec![None, None];
            let _ = run_zombie(
                &mut game,
                &RoomState::default(),
                &pack,
                None,
                &mut body,
                &mut zombie,
                1,
                &model,
                false,
                false,
            );
            (0..15)
                .filter(|&part| zombie.last_draw(part) != Some(old))
                .collect::<Vec<_>>()
        };
        assert_eq!(written(0x2E, 0), [0, 1, 5, 9, 10, 14]);
        assert_eq!(written(0x10, -100), [0], "it rings the water");
        assert!(written(0x10, 0).is_empty(), "out of the water");
    }

    /// `FUN_0045b330` builds the body's own `M` at the turn its torn legs walk
    /// by, which `FUN_0045bb80`'s `CompM` for the rings then finds instead of
    /// the last draw's.
    #[test]
    fn a_torn_zombies_rings_go_the_way_its_legs_walk() {
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let turned = |torn: bool| {
            let mut body = sherry(0);
            body.id = 0x10;
            body.model = 0x10;
            body.partner = None;
            body.body.angle = 0x400;
            body.work.routine = [1, 0, 0, 0];
            body.work.bank = player2::Bank::Pld;
            body.work.drawn_turn = Some(player2::rot_matrix([0; 3]));
            (body.work.water, body.work.move_cnt, body.work.spd[0]) = (-100, 1, 11);
            let mut zombie = crate::zombie2::Zombie::default();
            if torn {
                zombie.leave_legs([0; 3], 0x200);
            }
            zombie.keep_draw();
            let mut game = GameState::default();
            game.re2.characters.0 = vec![None, None];
            let _ = run_zombie(
                &mut game,
                &RoomState::default(),
                &pack,
                None,
                &mut body,
                &mut zombie,
                1,
                &posable_model(),
                false,
                false,
            );
            zombie.last_draw(0).unwrap().m
        };
        assert_eq!(turned(false), player2::rot_matrix([0; 3]));
        assert_eq!(turned(true), player2::rot_matrix([0, 0x200, 0]));
    }

    /// The ivy bleeds (`FUN_00488570`) from its parts' `Workm`s, which are the
    /// last draw's until `FUN_004886f0` composes nine of them for its vines.
    #[test]
    fn an_ivy_bleeds_from_its_parts_as_they_were_drawn() {
        let old = crate::player2::Matrix {
            t: [7, 7, 7],
            ..bens_part_8()
        };
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.drawn = vec![Some(old); 15];
        zombie.parts = vec![None; 15];
        let script = "function update(e) e:set_var(40, (e:own_part(1))) end";
        tick_of_id(0x2E, script, &mut zombie);
        assert_eq!(zombie.vars()[40], 7);
        assert_ne!(
            zombie.parts[1],
            Some(old),
            "its vines hang from this tick's"
        );
        assert_eq!(zombie.parts[2], Some(old));
    }

    /// `FUN_004afcb0` and `FUN_004883d0` write a part's `+0x68` and compose
    /// its `M` from it: the part is posed by the last set, not by their sum,
    /// and `Joint_move` writes its clip's over it.
    #[test]
    fn a_part_is_posed_by_the_last_turn_set_on_it() {
        let script = "function update(e)
            e:set_part_rot(0, 100, 0, 7)
            e:set_part_rot(0, 1024, 0, 0)
            e:set_var(40, (e:part_rot(0)))
            e:set_var(41, (e:part_rot(1)))
        end";
        let mut zombie = crate::zombie2::Zombie::default();
        tick_of_id(0x2E, script, &mut zombie);
        assert_eq!(zombie.vars()[40..42], [1024, 0]);
        let part = |at: usize| zombie.parts[at].unwrap().t;
        // The model's parts stand 100 above one another: a quarter turn
        // about x lays part 1 level with part 0.
        assert_eq!(part(1)[1], part(0)[1]);
        assert_eq!((part(1)[2] - part(0)[2]).abs(), 100);
        let script = "function update(e)
            e:set_part_rot(0, 1024, 0, 0)
            e:clip(0, 0, 0)
            e:joint(0x200)
            e:set_var(40, (e:part_rot(0)))
        end";
        tick_of_id(0x2E, script, &mut zombie);
        assert_eq!(zombie.vars()[40], 0);
    }

    /// `Em10Dm02` hangs the waist (part 1) from a matrix of the body's own:
    /// the body's turn with the chest's under it, the chest's height over the
    /// floor, and the place the body tore at. Later calls turn and lower it
    /// where it is, and with none it stays as the chest goes.
    #[test]
    fn a_torn_bodys_waist_stays_where_it_tore() {
        let mut zombie = crate::zombie2::Zombie::default();
        let mut culled = Vec::new();
        let mut places = |script: &str| {
            let script = format!("function update(e) {script} end");
            let mut game = GameState::default();
            let work = tick_on(&mut game, 0x10, &script, &mut zombie, &posable_model());
            culled.push((work.own_view_parts, work.own_light_parts));
            let waist = zombie.torn_waist().map(|(part, at)| (part, at.t));
            let [chest, drawn] = [0, 1].map(|part| zombie.drawn_part(part).unwrap());
            (chest.t, drawn, waist.map(|(part, _)| part))
        };
        let (chest, whole, waist) = places("e:set_pos(300, 0, 400)");
        assert_eq!((chest[0], chest[2], waist), (300, 400, None));
        let hangs = whole.t[1] - chest[1];
        let (chest, torn, waist) = places("e:set_pos(300, 0, 400) e:hold_waist(50, true)");
        assert_eq!(waist, Some(1));
        assert_eq!(torn.t, [300, chest[1] + 50 + hangs, 400]);
        let (chest, held, _) = places("e:set_pos(900, -70, 400) e:hold_waist(50, false)");
        assert_eq!((chest[0], held.t), (900, torn.t));
        // A quarter turn about z brings the part under the chest beside it.
        let (_, bent, _) =
            places("e:set_pos(900, 0, 400) e:set_lean(1024, 0, 0) e:hold_waist(50, false)");
        assert_eq!((bent.t[0] - 300).abs(), hangs.abs());
        let (chest, left, _) = places("e:set_pos(2000, 0, 2000)");
        assert_eq!((chest[0], left.t), (2000, bent.t));
        // `FUN_00455170` has every part of one it starts again on the body.
        let (.., waist) = places("e:hold_waist(50, false) e:reset_parts()");
        assert_eq!(waist, None);
        // `Be_flg |= 0x9000` on the waist and the legs, each tick it holds them.
        assert_eq!(
            culled,
            [0, 0xFE, 0xFE, 0xFE, 0, 0].map(|parts| (parts, parts))
        );
    }

    /// `MulKage` runs in the torn legs' move, before `Game_loop` finds the
    /// body's `Ground` for this draw: their shadow lies where the draw before
    /// left it, stays on a tick the enemies are stopped, and `Be_flg`'s 0x400
    /// hides it.
    #[test]
    fn torn_legs_shadow_is_on_the_last_draws_ground() {
        let mut game = GameState::default();
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.leave_legs([700, 5, 800], 0x200);
        let on = "function update(e) e:set_flags(1) end";
        let mut tick = |ground: i16, script: &str, stop: bool| {
            game.re2.set_enemies_stopped(stop);
            tick_from(
                &mut game,
                0x10,
                script,
                &mut zombie,
                &posable_model(),
                ground,
            );
            zombie.legs_shadow().map(|(at, ..)| at[1])
        };
        assert_eq!(tick(0, on, false), Some(0));
        assert_eq!(tick(-900, on, false), Some(-900));
        assert_eq!(tick(0, on, true), Some(-900));
        // They fall, and a draw has them lie still, which is a return before
        // `MulKage`.
        assert_eq!(tick(0, on, false), Some(-900));
        assert_eq!(tick(0, on, false), Some(0));
        let hidden = "function update(e) e:set_flags(1) e:set_be_flg(0x401) end";
        assert_eq!(tick(0, hidden, false), None);
    }

    /// `FUN_0045B330`: the legs a torn body leaves walk on by the clip it
    /// walked by, trip and fall, and lie there kicking until a draw stops
    /// them, each state drawing `Rnd` as the original's does.
    #[test]
    fn torn_legs_walk_on_and_fall() {
        use crate::model::ClipFrame;
        use crate::player2::Matrix;
        let mut model = posable_model();
        let frame = |keyframe| ClipFrame {
            keyframe,
            ..ClipFrame::default()
        };
        let of = |frames: usize| Clip {
            frames: vec![frame(0); frames],
        };
        let mut clips = vec![of(1); 0x17];
        (clips[1], clips[0x16]) = (of(3), of(4));
        model.banks.push(crate::model::AnimBank {
            keyframes: vec![Keyframe {
                offset: [0, -300, 0],
                vertex: [0; 3],
                rotations: vec![[0x100, 0, 0]; 15],
            }],
            clips,
        });
        // Which way each ends: kicking on, still as it falls, still after a rest.
        let mut ends = [0; 3];
        for seed in [1, 3, 18] {
            let mut game = GameState::default();
            for _ in 0..seed {
                game.re2.rnd.draw();
            }
            let mut rnd = game.re2.rnd;
            let mut zombie = crate::zombie2::Zombie::default();
            let at = |t| Matrix {
                m: crate::player2::rot_matrix([0; 3]),
                t,
            };
            zombie.waist = Some(at([0, 0, 0]));
            zombie.drawn = vec![Some(at([1000, 7, 2000])); 15];
            let mut tick = |game: &mut GameState| {
                let script = "function update(e) e:set_flags(1) e:set_var(6, 50) end";
                tick_on(game, 0x10, script, &mut zombie, &model);
                (
                    zombie.waist.unwrap(),
                    zombie.legs_shadow().unwrap().2,
                    [6, 7].map(|part| zombie.pose_tree.local(part).unwrap().m),
                    zombie.drawn_part(1).unwrap(),
                )
            };
            // The walk, a tick more than its count, from where it was drawn.
            let mut x = 1000;
            for _ in 0..=(rnd.draw() & 0x1F) + 10 {
                x += i32::from(rnd.draw() & 7) + 10;
                let (waist, ..) = tick(&mut game);
                assert_eq!(waist, at([x, 50, 2000]));
                assert_eq!(game.re2.rnd, rnd);
            }
            // The trip, 30 a tick, whose last tick only moves them.
            for _ in 0..3 {
                x += 30;
                let (waist, color, [leg, foot], _) = tick(&mut game);
                assert_eq!((waist.t[0], color), (x, crate::shadow::PLAYER_COLOR));
                assert_eq!(waist.t[1], 50 - 300);
                assert_eq!(waist.m, crate::player2::rot_matrix([0x100, 0, 0]));
                assert_eq!(leg, crate::player2::rot_matrix([0xE0, 0, 0]));
                assert_eq!(foot, crate::player2::rot_matrix([0; 3]));
            }
            let fell = tick(&mut game);
            let lies = fell.3;
            assert_eq!((fell.0.t[0], fell.1), (x, crate::zombie2::POOL_COLOR));
            // Where they lie they stay, whatever the draws say of the kicks.
            rnd.draw();
            let mut still = rnd.draw() & 1 != 0;
            let mut end = if still { 1 } else { 0 };
            let (mut clip, mut rest) = (3, 0u8);
            for _ in 0..200 {
                assert_eq!(game.re2.rnd, rnd);
                assert_eq!(tick(&mut game).3, lies);
                if still {
                    continue;
                }
                if clip > 0 {
                    clip -= 1;
                    continue;
                }
                if rest == 0 {
                    rest = (rnd.draw() & 0x1F) + 0x3C + 1;
                    still = rnd.draw() & 0xF == 0;
                    end = if still { 2 } else { 0 };
                }
                if !still {
                    rest -= 1;
                    clip = if rest == 0 { 4 } else { 0 };
                }
            }
            ends[end] += 1;
        }
        assert_eq!(ends, [1; 3]);
    }

    /// The tongue's shapes are `Em_22`'s own and `Em_24`'s own.
    #[test]
    fn each_kind_of_licker_steps_its_own_models_tongue() {
        for (id, stepped) in [(0x22, [0x800, 0]), (0x24, [0, 0x800])] {
            let mut zombie = crate::zombie2::Zombie::default();
            zombie.licker = Some(Box::new(crate::zombie2::licker::Licker::tongue_out()));
            let game = tick_of_id(id, "", &mut zombie);
            assert_eq!(game.re2.tongue_weights.map(|weights| weights[0]), stepped);
        }
    }

    /// `Game_loop` finds a licker's `Ground` under its third part before the
    /// draw places that again, and `Em22_before` sizes its shadow by how high
    /// its first part, still the last draw's too, is over it.
    #[test]
    fn a_lickers_ground_and_shadow_go_by_the_last_draw() {
        let step = crate::objects::ObjectRecord {
            pos: [1500, 0, 1500],
            be_flg: 1,
            atd2: crate::objects::ObjectAtd {
                ofs: [0, 0, 0],
                at_w: 300,
                at_h: 900,
                at_d: 300,
            },
            ..Default::default()
        };
        let mut body = sherry(0);
        body.id = 0x22;
        body.body.pos = [5000, 0, 5000];
        body.work.routine = [1, 0, 0, 0];
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.licker = Some(Box::default());
        let part = |t| {
            Some(player2::Matrix {
                m: player2::rot_matrix([0; 3]),
                t,
            })
        };
        let mut game = GameState::default();
        game.re2.effects.object_records = vec![step];
        // It has leapt off the step: the draw before left it over there.
        zombie.drawn = vec![part([5000, -1500, 5000]), None, part([1500, -1200, 1500])];
        zombie.keep_draw();
        zombie.drawn = vec![part([5000, 0, 5000]), None, part([5000, 0, 5000])];
        body.zombie = Some(zombie);
        game.re2.characters.0 = vec![Some(Box::new(body))];
        game.re2.draw_works(None, None);
        let body = game.re2.characters.0[0].as_deref().unwrap();
        assert_eq!(body.work.ground, -900);
        let licker = body.zombie.as_ref().unwrap().licker.as_ref().unwrap();
        assert_eq!(licker.shadow_scale(), 9000 - 1500 + 900);
    }

    /// `Em_22`'s init puts its first two parts where the body is, so its first
    /// shadow is sized by the ceiling it hangs from, which no draw has
    /// composed it at yet.
    #[test]
    fn a_lickers_first_shadow_goes_by_the_place_its_init_gave_it() {
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.licker = Some(Box::default());
        let mut game = GameState::default();
        let mut body = sherry(0);
        body.id = 0x22;
        body.work.routine = [1, 0, 0, 0];
        for (height, scale) in [(0, 9000), (-5400, 3600)] {
            let script = format!("function update(e) e:set_pos(0, {height}, 0) e:init_parts() end");
            let _ = tick_of_id(0x22, &script, &mut zombie);
            body.zombie = Some(zombie.clone());
            game.re2.characters.0 = vec![Some(Box::new(body.clone()))];
            game.re2.draw_works(None, None);
            let body = game.re2.characters.0[0].as_deref().unwrap();
            let licker = body.zombie.as_ref().unwrap().licker.as_ref().unwrap();
            assert_eq!(licker.shadow_scale(), scale);
        }
    }

    /// A body on a part of the player's has its own place there in `Pos` when
    /// `Game_loop` looks for its `Ground`, on a stopped tick too: the draw
    /// turns it into the room's only after.
    #[test]
    fn a_body_on_the_player_finds_its_ground_under_its_own_place() {
        let step = crate::objects::ObjectRecord {
            pos: [1500, 0, 1500],
            be_flg: 1,
            atd2: crate::objects::ObjectAtd {
                ofs: [0, 0, 0],
                at_w: 300,
                at_h: 900,
                at_d: 300,
            },
            ..Default::default()
        };
        let mut body = sherry(0);
        body.id = 0x29;
        body.be_flg = 0x300_0001;
        body.body.pos = [5000, -1200, 5000];
        body.zombie = Some(Default::default());
        let mut game = GameState::default();
        game.re2.effects.object_records = vec![step];
        for (local, ground) in [(None, 0), (Some([1500, -1200, 1500]), -900)] {
            body.work.super_local = local;
            game.re2.characters.0 = vec![Some(Box::new(body.clone()))];
            game.re2.draw_works(None, None);
            let body = game.re2.characters.0[0].as_deref().unwrap();
            assert_eq!(body.work.ground, ground, "{local:?}");
        }
    }

    /// `FUN_00461f90` and the spider's `FUN_004719f0` set a flung part's
    /// `Be_flg` 0x40, which stops the draw composing it: it leaves from where
    /// the last draw left it, not from this tick's pose.
    #[test]
    fn a_flung_part_leaves_from_where_it_was_last_drawn() {
        let mut zombie = crate::zombie2::Zombie::default();
        zombie.drawn = vec![
            Some(crate::player2::Matrix {
                t: [20000, 0, 0],
                ..bens_part_8()
            });
            15
        ];
        let script = "function update(e) e:fling_part(2, 0, 100, 0x14, 0) end";
        tick_of_id(0x21, script, &mut zombie);
        let at = zombie.thrown[0].matrix.t[0];
        assert!((19000..21000).contains(&at), "{at}");
    }

    /// `Snd_se_enem` reads `Be_flg`'s 0x2000 at the call: a roach's wings beat
    /// (`FUN_0047c550`) from the second half of the bank on the tick it lands,
    /// which clears the bit after.
    #[test]
    fn a_sound_is_of_the_half_its_enemy_had_at_the_call() {
        let mut game = GameState::default();
        let script = "function update(e)
                e:set_be_flg(e:be_flg() | 0x2000)
                e:sound(3)
                e:set_be_flg(e:be_flg() & ~0x2000)
                e:sound(3)
            end";
        let mut zombie = crate::zombie2::Zombie::default();
        tick_in(&mut game, 0x29, script, &mut zombie);
        let ids: Vec<_> = game.re2.sounds.iter().map(|sound| sound.id).collect();
        let slot = |slot: u32| crate::se2::SoundId::decode(3 << 24 | slot << 16 | 1).unwrap();
        assert_eq!(ids, [slot(0x13), slot(3)]);
    }

    /// `FUN_00453510`'s knock plays `Snd_se_enem(4)` as it is called, before
    /// the sounds after it and from where the body is then, and only when the
    /// other can be knocked.
    #[test]
    fn a_knocks_sound_is_among_the_ticks_others() {
        let sounds = |standing: bool| {
            let mut game = GameState::default();
            let script = format!(
                "function update(e)
                    e:sound(1)
                    if {standing} then e:spawn(0x10, 0, {{}}) end
                    e:set_pos(100, 0, 0)
                    e:knock(0)
                    e:set_pos(200, 0, 0)
                    e:sound(2)
                end"
            );
            let mut zombie = crate::zombie2::Zombie::default();
            tick_in(&mut game, 0x10, &script, &mut zombie);
            let sounds = game.re2.sounds.iter();
            sounds.map(|s| (s.id, s.pos)).collect::<Vec<_>>()
        };
        let slot = |slot: u32| crate::se2::SoundId::decode(3 << 24 | slot << 16 | 1).unwrap();
        let alone = sounds(false);
        assert_eq!(alone.len(), 2, "nobody to knock: {alone:?}");
        let knocked = sounds(true);
        assert_eq!(knocked[1], (slot(4), [100, 0, 0]));
        assert_eq!([knocked[0], knocked[2]], [alone[0], alone[1]]);
    }

    /// `Set_enemy_work` clears no more of a work than `Sce_em_set` does: a
    /// setup's variables start the enemy another makes too, under what its
    /// maker writes in it, and only the first one in the slot.
    #[test]
    fn a_setup_scripts_vars_start_a_spawn_in_its_slot_and_room() {
        let mut game = GameState::default();
        let room = u16::from(game.id.stage) << 8 | u16::from(game.id.room);
        game.re2_enemy_vars = vec![(room, 0, 5, 1355), (room, 0, 6, 9), (room, 3, 5, 7)];
        let script = "function update(e) e:spawn(0x2E, 1, { [6] = 2 }) end";
        let mut zombie = crate::zombie2::Zombie::default();
        tick_in(&mut game, 0x2E, script, &mut zombie);
        let made = game.re2.characters.0[0].as_deref().unwrap();
        assert_eq!(made.zombie.as_ref().unwrap().vars()[5..7], [1355, 2]);
        assert_eq!(game.re2_enemy_vars, [(room, 3, 5, 7)]);

        // Extreme Battle's F11 by its own name, `0xF11`, as the setup gives it.
        let mut game = GameState::default();
        game.id = RoomId::parse("f110").unwrap();
        let mut zombie = crate::zombie2::Zombie::default();
        game.re2_enemy_vars = vec![(0x611, 0, 5, 1), (0xF11, 0, 5, 2)];
        game.re2_enemy_dest = vec![(0x611, 0, [1, 1]), (0xF11, 0, [2, 3])];
        let script = "function update(e) e:spawn(0x2E, 1, {}) end";
        tick_in(&mut game, 0x2E, script, &mut zombie);
        let made = game.re2.characters.0[0].as_deref().unwrap();
        assert_eq!(made.zombie.as_ref().unwrap().vars()[5], 2);
        assert_eq!(made.work.dest, [2, 3]);
    }

    /// `scd_var_stage` is 0 to 6 under Extreme Battle too (`Set_room` picks
    /// the letter apart from it), so what an enemy keys to a room, HARD's five
    /// times the life up to stage 4 with it, takes A17 for 117.
    #[test]
    fn an_enemy_in_a_letter_room_reads_its_stages_room() {
        let read = |stage, room| {
            let mut game = GameState::default();
            (game.id.stage, game.id.room) = (stage, room);
            let mut zombie = crate::zombie2::Zombie::default();
            let script = "function update(e) e:set_var(5, e:room_code()) end";
            tick_in(&mut game, 0x10, script, &mut zombie);
            zombie.vars()[5]
        };
        assert_eq!([read(1, 0x17), read(10, 0x17)], [0x117, 0x117]);
        assert_eq!([read(5, 0), read(14, 0)], [0x500, 0x500]);
    }

    /// A swarm bug on the player counts the raw pad's new buttons
    /// (`0x9885FE`), of which START is one, though `Pad_set` maps no key to it.
    #[test]
    fn an_enemy_reads_the_raw_pads_new_buttons() {
        let mut game = GameState::default();
        game.pad_repeat.step_trigger(0x800);
        let mut zombie = crate::zombie2::Zombie::default();
        let script = "function update(e)
             e:set_var(5, e:pad_trg())
             e:set_var(6, e:key_trg())
         end";
        tick_in(&mut game, 0x29, script, &mut zombie);
        assert_eq!(zombie.vars()[5..7], [0x800, 0]);
        game.pad_repeat.step_trigger(0x800);
        tick_in(&mut game, 0x29, script, &mut zombie);
        assert_eq!(zombie.vars()[5], 0, "held");
    }

    /// A vine another grows starts with the turn its memory held, under a
    /// setup's and what its maker writes; the joints `Sce_em_set`'s vine takes
    /// and the sprites' packets lie before it.
    #[test]
    fn a_grown_vine_starts_with_the_turn_its_memory_held() {
        use crate::scd2::vm::Host;
        const VINE: u8 = crate::zombie2::VINE_ID;
        let files = crate::heap2::tests::vine_room();
        let grown = |given: &[(usize, i32)], script: &str| {
            let mut game = GameState::default();
            let room = u16::from(game.id.stage) << 8 | u16::from(game.id.room);
            game.re2_enemy_vars = given.iter().map(|&(var, to)| (room, 0, var, to)).collect();
            game.re2_heap_files = files.clone();
            game.re2_heap.enter_room(&files, "1000", 0xFFFF, false);
            let mut heap = game.re2_heap.clone();
            // The room's own vine, whose `Type`'s low byte is 0.
            let operands = [0, 2, 0x2F, 0, 0x20, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0];
            let op = crate::scd2::opcode::by_mnemonic("sce_em_set").unwrap();
            game.re2.room_loading = true;
            crate::scd2::host::GameHost { game: &mut game }.exec(0, op, &operands);
            game.re2.room_loading = false;
            game.re2_heap.after_load();
            heap.em_set(&files, 2, VINE, VINE, 0, 0, false, true);
            heap.vine_joints(2);
            heap.after_load();
            // `Em_init_move`'s end.
            let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap());
            game.re2.characters = Default::default();
            let room = RoomState::default();
            init_with(&mut game, &room, &pack.unwrap(), None, |_| None);
            heap.after_inits();
            let under = heap.top_byte(0);
            assert!(under.is_some());
            assert_eq!(game.re2_heap.top_byte(0), under, "past the packets");
            let turn = heap.grow(0, VINE, 1, false).vine_turn.unwrap();
            assert_ne!(turn, 0);
            let mut zombie = crate::zombie2::Zombie::default();
            tick_in(&mut game, VINE, script, &mut zombie);
            let made = game.re2.characters.0[0].as_deref().unwrap();
            (made.zombie.as_ref().unwrap().vars()[5], i32::from(turn))
        };
        let script = "function update(e) e:spawn(0x2F, 1, { [6] = 2 }) end";
        let (yaw, turn) = grown(&[], script);
        assert_eq!(yaw, turn);
        assert_eq!(grown(&[(5, 1355)], script).0, 1355, "a setup's stands");
        let script = "function update(e) e:spawn(0x2F, 1, { [5] = 7 }) end";
        assert_eq!(grown(&[], script).0, 7, "and what its maker writes");
    }

    /// The vines an ivy grows are copies of the room's own, boxes and all, and
    /// solid (`Be_flg` 1) until their own init: `Oba_ck_em` pushes the ivy out
    /// of them that same tick. The room's vine, past its init, is not.
    #[test]
    fn an_ivy_is_pushed_out_of_the_vines_it_has_just_grown() {
        use crate::zombie2::{Atd, VINE_ID, Zombie};
        let pack = |script: &str| {
            let mut writer = crate::pack::PackWriter::new();
            let script = script.as_bytes().to_vec();
            writer.add("enemy/2e/enemy.lua", script).unwrap();
            Pack::from_bytes(writer.to_bytes().unwrap()).unwrap()
        };
        let body = |id: u8, pos: [i32; 3], be_flg: u32| {
            let mut body = sherry(0);
            (body.id, body.model, body.partner) = (id, id, None);
            (body.body.pos, body.be_flg) = (pos, be_flg);
            body.work.routine = [1, 0, 0, 0];
            body.work.bank = player2::Bank::Pld;
            body
        };
        let at = |pos: [i32; 3], at_w: u16| Atd {
            ofs_x: 0,
            ofs_y: -1500,
            at_w,
            at_h: 1500,
            w: at_w,
            at: [pos[0], pos[1] - 1500, pos[2]],
        };
        let ivy_after = |script: &str| {
            let (hangs, stands) = ([5441, 0, -5526], [5641, 0, -5949]);
            let mut game = GameState::default();
            let mut vine = body(VINE_ID, hangs, 3);
            let mut hung = Zombie::default();
            hung.atd = at(hangs, 500);
            vine.zombie = Some(hung);
            game.re2.characters.0 = vec![Some(Box::new(vine)), None];
            let mut ivy = body(0x2E, stands, 1);
            let mut zombie = Zombie::default();
            zombie.atd = at(stands, 700);
            let mut lua = crate::enemy::LuaEnemyHost::new();
            let _ = run_zombie(
                &mut game,
                &RoomState::default(),
                &pack(script),
                Some(&mut lua),
                &mut ivy,
                &mut zombie,
                1,
                &posable_model(),
                false,
                false,
            );
            let grown = game.re2.characters.0.get(2).and_then(Option::as_deref);
            let grown = grown.map(|vine| vine.zombie.as_ref().unwrap().atd.at);
            (ivy.body.pos, grown)
        };
        let (stood, _) = ivy_after("function update(e) end");
        assert_eq!(stood, [5641, 0, -5949], "the room's vine isn't solid");
        let (pushed, grown) = ivy_after("function update(e) e:spawn(0x2F, 1, {}) end");
        assert_eq!(grown, Some([5441, -1500, -5526]), "the copy's box");
        let (x, z) = (f64::from(pushed[0] - 5441), f64::from(pushed[2] + 5526));
        let reach = 500.0 + 700.0;
        assert!((x.hypot(z) - reach).abs() < 2.0, "{pushed:?}");
    }

    /// Mr. X put in play by a script takes his joints' 0x18F0 bytes on the
    /// first tick that moves him.
    #[test]
    fn a_work_takes_its_joints_as_it_first_moves() {
        let files = crate::heap2::tests::models_room();
        let mut game = GameState::default();
        game.re2_heap.enter_room(&files, "1000", 0xFFFF, false);
        game.re2_heap.after_load();
        game.re2_heap.after_inits();
        let heap = &mut game.re2_heap;
        heap.em_set(&files, 1, 0x2A, 0x2A, 0, 0, false, false);
        let top = |game: &GameState| crate::heap2::tests::top(&game.re2_heap).unwrap();
        let placed = top(&game);
        let mut body = sherry(0);
        body.id = 0x2A;
        body.partner = None;
        game.re2.characters.0 = vec![None, Some(Box::new(body))];
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let mut models = EntityModelCache::default();
        let mut step = |game: &mut GameState| {
            super::tick(game, &RoomState::default(), &pack, &mut models, None);
        };
        game.re2.characters.0[1].as_mut().unwrap().be_flg &= !1;
        step(&mut game);
        assert_eq!(top(&game), placed, "not while he doesn't move");
        game.re2.characters.0[1].as_mut().unwrap().be_flg |= 1;
        game.re2.set_enemies_stopped(true);
        step(&mut game);
        assert_eq!(top(&game), placed, "nor while the enemies are stopped");
        game.re2.set_enemies_stopped(false);
        step(&mut game);
        assert_eq!(top(&game), placed + 0x18F0);
        step(&mut game);
        assert_eq!(top(&game), placed + 0x18F0);
    }

    /// `set_shadow` is a new `Kage_work_set`: it brings back a shadow that
    /// `set_shadow_off` took away, and one with no size is still on.
    #[test]
    fn a_script_turns_its_shadow_off_and_on() {
        let mut zombie = crate::zombie2::Zombie::default();
        for (call, off, half) in [
            ("e:set_shadow_off()", true, None),
            ("e:set_shadow(0)", false, Some(0)),
            ("e:set_shadow_off()", true, Some(0)),
            ("e:set_shadow(400, 300)", false, Some(400)),
        ] {
            let script = format!("function update(e) {call} end");
            tick_of_id(0x27, &script, &mut zombie);
            assert_eq!(
                (zombie.shadow_off, zombie.shadow_half),
                (off, half),
                "{call}"
            );
        }
        assert_eq!(zombie.shadow_half_z, Some(300));
    }

    /// One tick of an enemy that is only `id`, with `script` as its `update`'s
    /// file, and the game after it.
    pub(crate) fn tick_of_id(
        id: u8,
        script: &str,
        zombie: &mut crate::zombie2::Zombie,
    ) -> GameState {
        let mut game = GameState::default();
        tick_in(&mut game, id, script, zombie);
        game
    }

    /// [`tick_of_id`] in a game of the test's own.
    fn tick_in(game: &mut GameState, id: u8, script: &str, zombie: &mut crate::zombie2::Zombie) {
        tick_on(game, id, script, zombie, &posable_model());
    }

    /// [`tick_in`] on a model of the test's own.
    fn tick_on(
        game: &mut GameState,
        id: u8,
        script: &str,
        zombie: &mut crate::zombie2::Zombie,
        model: &Emd,
    ) -> player2::Work {
        tick_from(game, id, script, zombie, model, 0)
    }

    /// [`tick_on`] with the `Ground` the last draw found.
    fn tick_from(
        game: &mut GameState,
        id: u8,
        script: &str,
        zombie: &mut crate::zombie2::Zombie,
        model: &Emd,
        ground: i16,
    ) -> player2::Work {
        let mut body = zombie_body(id);
        body.work.ground = ground;
        tick_body(game, script, &mut body, zombie, model);
        body.work
    }

    /// A body of `id` that a script's `update` moves.
    fn zombie_body(id: u8) -> Character {
        let mut body = sherry(0);
        body.id = id;
        body.model = id;
        body.partner = None;
        body.work.routine = [1, 0, 0, 0];
        body.work.bank = player2::Bank::Pld;
        body
    }

    /// One tick of `body` by `script`.
    fn tick_body(
        game: &mut GameState,
        script: &str,
        body: &mut Character,
        zombie: &mut crate::zombie2::Zombie,
        model: &Emd,
    ) {
        let id = body.id;
        let mut writer = crate::pack::PackWriter::new();
        writer
            .add(
                &format!("enemy/{id:02x}/enemy.lua"),
                script.as_bytes().to_vec(),
            )
            .unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        game.re2.characters.0 = vec![None, None];
        let mut lua = crate::enemy::LuaEnemyHost::new();
        let _ = run_zombie(
            game,
            &RoomState::default(),
            &pack,
            Some(&mut lua),
            body,
            zombie,
            1,
            model,
            false,
            false,
        );
    }

    /// `Em10Dm00` turns two parts' `M`, which only `J_seq` writes again: on
    /// the first tick of a death (`FUN_00459460`), which plays no frame, the
    /// body still leans as the shot before left it. The blood of the head
    /// shot off starts there.
    #[test]
    fn a_body_leans_until_it_plays_a_frame() {
        let mut game = GameState::default();
        let mut zombie = crate::zombie2::Zombie::default();
        let mut body = zombie_body(0x10);
        let mut above = |script: &str| {
            let script = format!("function update(e) {script} end");
            tick_body(&mut game, &script, &mut body, &mut zombie, &posable_model());
            let [chest, waist] = [0, 1].map(|part| zombie.drawn_part(part).unwrap().t);
            [waist[0] - chest[0], waist[1] - chest[1]]
        };
        let straight = above("e:clip(0, 0, 0) e:joint(0x200)");
        assert_eq!(straight[0], 0);
        let leaning = above("e:joint(0x200) e:set_lean(1024)");
        assert_eq!(leaning[0].abs(), straight[1].abs());
        assert_eq!(above(""), leaning);
        assert_eq!(above("e:joint(0x200)"), straight);
    }

    /// A giant spider's script sees Extreme Battle's flag (`fg_system`'s
    /// 0x1000000), by which its hits and deaths send fewer young, and a
    /// larva's `fg_room`'s 31, which holds it.
    #[test]
    fn a_giant_spider_and_a_larva_read_the_flags_they_test() {
        let sees = |id: u8, (bank, bit): (u8, u8), raised: u8| {
            let mut game = GameState::default();
            game.re2.set_flag(bank, bit, raised);
            let mut zombie = crate::zombie2::Zombie::default();
            let script =
                format!("function update(e) e:set_var(40, e:flag({bank}, {bit}) and 1 or 0) end");
            tick_in(&mut game, id, &script, &mut zombie);
            zombie.vars()[40]
        };
        for (id, flag) in [(0x25, (0, 7)), (0x3B, (5, 0x1F))] {
            assert_eq!([sees(id, flag, 0), sees(id, flag, 1)], [0, 1]);
        }
    }

    /// `Em_25` puts a floating spider under the water's level while `fg_stop`
    /// holds the enemies, and no lower than the `Ground` its last draw found.
    #[test]
    fn a_floating_spider_is_placed_while_the_enemies_are_held() {
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let height = |id: u8, floats: i32, ground: i16| {
            let mut game = GameState::default();
            game.re2.set_enemies_stopped(true);
            let mut body = sherry(0);
            body.id = id;
            body.model = id;
            body.partner = None;
            body.body.pos[1] = -1000;
            body.work.routine = [1, 0, 0, 0];
            body.work.bank = player2::Bank::Pld;
            body.work.ground = ground;
            game.re2.characters.0 = vec![None, None];
            let mut zombie = crate::zombie2::Zombie::default();
            zombie.set_var(crate::zombie2::SPIDER_FLOATS, floats);
            let _ = run_zombie(
                &mut game,
                &RoomState::default(),
                &pack,
                None,
                &mut body,
                &mut zombie,
                1,
                &posable_model(),
                false,
                false,
            );
            body.body.pos[1]
        };
        assert_eq!(height(0x25, 1, 100), 0x46, "no water: its level is 0");
        assert_eq!(height(0x25, 1, -300), -300);
        assert_eq!(height(0x25, 0, -300), -1000, "on its feet");
    }

    /// `Spl_enemy_ck` looks from the partner's head to the part the enemy's
    /// `Neck_no` names, where the last draw left it, whichever that is of the
    /// kind.
    #[test]
    fn a_partner_sees_each_kind_by_its_own_neck() {
        use crate::zombie2::*;
        // A wall on the +z side, between her and what stands behind it.
        let room = RoomState {
            sca: Some(crate::state::Sca {
                records: vec![crate::state::ScaRect {
                    x: 400,
                    z: 100,
                    width: 100,
                    depth: 5000,
                    id: 0xFC80,
                    kind: 0x90C3,
                    floor: 0xF,
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let tick = spl_tick(&room, &Default::default());
        let at = |z| {
            let m = player2::rot_matrix([0; 3]);
            let t = [1000, -1500, z];
            Some(player2::Matrix { m, t })
        };
        let (clear, hidden) = (at(-500), at(1000));
        let sees = |id: u8, kind: u16, last: Option<Vec<_>>, now: Vec<_>| {
            let mut enemy = sherry(0);
            enemy.id = id;
            enemy.work.kind = kind;
            enemy.body.pos = [1000, 0, 1000];
            let zombie = enemy.zombie.get_or_insert_default();
            zombie.life = 100;
            if let Some(last) = last {
                zombie.old_drawn = Some(enemy.body.pos);
                zombie.drawn = last;
                zombie.keep_draw();
            }
            zombie.drawn = now;
            let mut game = GameState::default();
            game.re2.characters.0 = vec![Some(Box::new(enemy))];
            game.re2.enemies = 1;
            spl_enemy_ck(&mut game, &tick, [0; 3], Some([0, -1500, 0]));
            game.re2.nearest_slots[0] == Some(0)
        };
        for (id, kind, neck) in [
            (0x1F, 0, 8),
            (DOG_ID, 0, 2),
            (CROW_ID, 0, 8),
            (0x22, 0, 8),
            (ALLIGATOR_ID, 0, 6),
            (0x24, 0, 8),
            (SPIDER_ID, 0, 8),
            (YOUNG_ID, 0, 0),
            (EMBRYO_ID, 0, 0),
            (ADULT_ID, 0, 4),
            (ROACH_ID, 0, 0),
            (MRX_ID, 0, 9),
            (TYRANT_ID, 0, 5),
            (EM2C_ID, 0, 0),
            (EM2D_ID, 0, 1),
            (EM2D_ID, 1, 8),
            (IVY_ID, 0, 9),
            (VINE_ID, 0, 0),
            (G1_ID, 0, 3),
            (G2_ID, 0, 3),
            (G3_ID, 0, 3),
            (G4_ID, 0, 0x1A),
            (G5_ID, 0, 1),
            (G5_ARM_ID, 0, 3),
            (POISON_IVY_ID, 0, 9),
            (MOTH_ID, 0, 0),
            (LARVA_ID, 0, 0),
            (EM3E_ID, 0, 0),
            (EM3F_ID, 0, 0),
        ] {
            let mut last = vec![hidden; 32];
            last[neck] = clear;
            assert!(sees(id, kind, Some(last), vec![hidden; 32]), "{id:#x}");
            let mut last = vec![clear; 32];
            last[neck] = hidden;
            assert!(
                !sees(id, kind, Some(last), vec![clear; 32]),
                "{id:#x} hidden"
            );
            // Not drawn yet: the parts are where their setup leaves them, 0,
            // whether it has run or was only placed (behind the wall).
            assert!(sees(id, kind, None, vec![hidden; 32]), "{id:#x} new");
            assert!(sees(id, kind, None, Vec::new()), "{id:#x} placed");
        }
        // A model without the part: the body's own place, behind the wall.
        assert!(!sees(DOG_ID, 0, Some(vec![clear; 2]), vec![clear; 2]));
        assert!(sees(YOUNG_ID, 0, Some(vec![clear]), vec![hidden]));
    }

    /// `Em_25`'s `Neck_no` 8 is where the draw leaves it, after the pushes
    /// that moved the body, and not before that draw.
    #[test]
    fn a_spiders_neck_is_where_the_draw_leaves_it_after_the_pushes() {
        let model = posable_model();
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        // A wall from x 100 east, which the room check pushes the body out of.
        let room = RoomState {
            sca: Some(crate::state::Sca {
                cell_x: -10000,
                cell_z: -10000,
                records: vec![crate::state::ScaRect {
                    x: 100,
                    z: -5000,
                    width: 5000,
                    depth: 10000,
                    id: 0xFC80,
                    kind: 0x90C3,
                    floor: 0xF,
                }],
                ..crate::state::Sca::default()
            }),
            ..RoomState::default()
        };
        let mut spider = sherry(0);
        spider.id = crate::zombie2::SPIDER_ID;
        spider.model = crate::zombie2::SPIDER_ID;
        spider.partner = None;
        spider.work.routine = [1, 0, 0, 0];
        spider.work.bank = player2::Bank::Pld;
        spider.body.pos = [300, 0, 0];
        let mut zombie = crate::zombie2::Zombie::default();
        let mut game = GameState::default();
        game.re2.characters.0 = vec![None, None];
        let _ = run_zombie(
            &mut game,
            &room,
            &pack,
            None,
            &mut spider,
            &mut zombie,
            1,
            &model,
            false,
            false,
        );
        assert_ne!(spider.body.pos[0], 300, "the body was pushed");
        assert_eq!(spider.work.neck.joint, Some(8));
        spider.zombie = Some(zombie);
        assert_eq!(spider.neck_place(), Some([0; 3]), "not drawn yet");
        spider.zombie.as_mut().unwrap().keep_draw();
        let neck = spider.neck_place().unwrap();
        assert_eq!([neck[0], neck[2]], [spider.body.pos[0], spider.body.pos[2]]);
    }

    /// Until an `Oba_ck_em2` places the player's box, the other bodies check
    /// it where the work's memory has it, the origin, and not on the player:
    /// an enemy the door's place is inside stays there through the load, and
    /// one by the origin is pushed out of the box. A box a last room left is
    /// checked where it is.
    #[test]
    fn an_enemy_checks_the_players_unplaced_box_at_the_origin() {
        let model = posable_model();
        let pack = Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap()).unwrap();
        let room = RoomState::default();
        let door = [5200, 0, 300];
        let run = |from: i32, kept: Option<[i32; 3]>, loading: bool| {
            let mut spider = sherry(0);
            spider.id = crate::zombie2::SPIDER_ID;
            spider.model = crate::zombie2::SPIDER_ID;
            spider.partner = None;
            spider.work.routine = [1, 0, 0, 0];
            spider.work.bank = player2::Bank::Pld;
            spider.body.pos = [from, 0, 300];
            let mut zombie = crate::zombie2::Zombie::default();
            zombie.atd = crate::zombie2::Atd {
                ofs_y: -1000,
                at_w: 300,
                at_h: 1000,
                w: 300,
                ..Default::default()
            };
            let mut game = GameState::default();
            game.re2.characters.0 = vec![None, None];
            game.re2.pending_player.pos = Some(door);
            game.re2.player.atd = kept.map(|at| player_atd(&game, at));
            let _ = run_zombie(
                &mut game,
                &room,
                &pack,
                None,
                &mut spider,
                &mut zombie,
                1,
                &model,
                loading,
                true,
            );
            spider.body.pos[0]
        };
        let far = Some([90000, 0, 90000]);
        for loading in [true, false] {
            let clear = run(5000, far, loading);
            assert_eq!(
                run(5000, None, loading),
                clear,
                "not out of the door's place"
            );
            assert!(run(5000, Some(door), loading) < clear - 100, "a kept box");
            let clear = run(100, far, loading);
            assert!(run(100, None, loading) > clear + 100, "out of the origin's");
        }
    }

    /// `Game_loop` runs `splayer_work`, then the enemy slots from 0: slot 0's
    /// scene character latches its parts before slot 1's G1 hangs on them.
    #[test]
    fn the_partner_runs_first_then_the_slots_from_0() {
        let order: Vec<usize> = run_order().take(3).collect();
        assert_eq!(order, [SPLAYER_SLOT, 0, 1]);
    }

    /// After `Sca_ck_em` pushes a scene character out of a wall, the draw
    /// (`latch_drawn`) composes its parts where it was pushed to.
    #[test]
    fn a_scene_characters_parts_are_drawn_where_the_pushes_leave_it() {
        let wall = crate::state::ScaRect {
            x: -19000,
            z: -25000,
            width: 2000,
            depth: 2000,
            id: crate::sca::CHARACTER_MASK,
            kind: 0xF,
            floor: 1,
        };
        let room = RoomState {
            sca: Some(crate::state::Sca {
                records: vec![wall],
                ..Default::default()
            }),
            ..RoomState::default()
        };
        let model = posable_model();
        let mut character = ada(0);
        character.body.pos = [-17950, 0, -24000];
        character.body.collision_mirror = [-17950, -24000];
        let tick = spl_tick(&room, &model.skeleton);
        let tick = Tick {
            banks: Banks {
                pld: (&model.clips, &model.keyframes),
                ..tick.banks
            },
            ..tick
        };
        character.work.bank = player2::Bank::Pld;
        spl_sca_ck_em(&room, &mut character);
        let pushed = character.body.pos;
        assert_ne!(pushed, [-17950, 0, -24000], "pushed out of the box");
        player2::latch_drawn(&mut character.work, &mut character.body, &tick);
        let part0 = character.work.parts[0].unwrap();
        assert_eq!([part0.t[0], part0.t[2]], [pushed[0], pushed[2]]);
    }

    /// `Sca_hit_slope` steps a partner's `nFloor` as she walks a slope: on
    /// its top end she is on the upper floor.
    #[test]
    fn a_partner_on_a_slope_takes_its_floor() {
        let slope = crate::state::ScaRect {
            x: 1000,
            z: 1000,
            width: 1000,
            depth: 1000,
            id: crate::sca::CHARACTER_MASK | 11,
            kind: 0xF | (3 << 4) | (1 << 6),
            floor: 0b11,
        };
        let room = RoomState {
            sca: Some(crate::state::Sca {
                records: vec![slope],
                ..Default::default()
            }),
            ..RoomState::default()
        };
        let mut character = ada(0);
        character.work.floor = 0;
        character.body.pos = [1500, -1710, 1000];
        character.body.collision_mirror = [1500, 1100];
        spl_sca_ck_em(&room, &mut character);
        assert_eq!(character.body.pos[1], -1800);
        assert_eq!(character.work.floor, 1);
    }

    #[test]
    fn a_scene_adas_gun_hand_swaps_once_and_marks_her_set_up() {
        // Room 216's `sce_em_set` gives her `Type` 0x0800: the original's
        // work then holds 0x5080.
        let mut game = GameState::default();
        let mut character = ada(0x0800);
        let tick = spl_tick(&RoomState::default(), &Default::default());
        spl(&mut game, &mut character, &tick);
        assert_eq!(character.kind, 0x5080);
        assert!(character.arms.swapped);
        assert_ne!(character.work.hidden_parts & 1 << ADA_SPARE_HAND, 0);
        let meshes = joint_meshes(&character, 16, 16).unwrap();
        assert_eq!(meshes[ADA_HAND], ADA_SPARE_HAND);
        assert!(!game.re2.partner_bit());
        assert_eq!(character.work.routine[0], player2::MODE_SCENARIO);
    }

    /// Room 611's scripts put `0x100` and then `0x800` in Ada's `Type`: the
    /// original's reads 0x5080 again on the same tick each time.
    #[test]
    fn a_script_swaps_adas_hand_in_play() {
        let mut game = GameState::default();
        let mut character = ada(0);
        let tick = spl_tick(&RoomState::default(), &Default::default());
        spl(&mut game, &mut character, &tick);
        assert_eq!(character.kind, 0x5080);
        character.kind |= 0x100;
        spl(&mut game, &mut character, &tick);
        assert_eq!((character.kind, character.arms.swapped), (0x5080, false));
        for swapped in [true, false] {
            character.kind |= 0x800;
            spl(&mut game, &mut character, &tick);
            assert_eq!((character.kind, character.arms.swapped), (0x5080, swapped));
            assert_ne!(character.work.hidden_parts & 1 << ADA_SPARE_HAND, 0);
        }
    }

    #[test]
    fn a_partner_ada_raises_the_partner_bit_and_follows() {
        let mut game = GameState::default();
        game.re2.partner_life = 150;
        let mut character = ada(0x400);
        let tick = spl_tick(&RoomState::default(), &Default::default());
        spl(&mut game, &mut character, &tick);
        assert!(game.re2.partner_bit());
        assert_eq!(character.kind, 0x480);
        assert_eq!(character.work.routine, [1, 0, 0, 0]);
        let partner = character.partner.as_deref().unwrap();
        assert_eq!((partner.life, partner.max_life), (150, 200));
        assert_eq!(character.work.neck.target, Some(0));
        // The partner's 0x400 takes 0x800, so the gun hand swaps here too.
        assert!(character.arms.swapped);
        assert_ne!(character.work.hidden_parts & 1 << ADA_SPARE_HAND, 0);
        // `Spl_Auto` runs `Ada_move` from the next tick: 2000 from the point,
        // Sherry's stand would leave (past 1500) and Ada's stays.
        character.partner.as_deref_mut().unwrap().dist = 2000;
        spl(&mut game, &mut character, &tick);
        assert_eq!(character.work.routine, [1, 0, 1, 0]);
        let mut sherry = sherry(0x400);
        spl(&mut game, &mut sherry, &tick);
        sherry.partner.as_deref_mut().unwrap().dist = 2000;
        spl(&mut game, &mut sherry, &tick);
        assert_ne!(sherry.work.routine[1], 0, "Sherry leaves the stand");
    }

    #[test]
    fn ada_0x43_as_the_partner_follows_whatever_0x4000_chose() {
        let mut game = GameState::default();
        let mut character = Character {
            id: 0x43,
            model: 0x43,
            ..ada(0x4400)
        };
        let tick = spl_tick(&RoomState::default(), &Default::default());
        spl(&mut game, &mut character, &tick);
        assert!(game.re2.partner_bit());
        assert_eq!(character.work.routine, [1, 0, 0, 0]);
    }

    /// Room 21B's body on the desk (`Spl_in4b`) keeps its first pose, at the
    /// height of its place, rather than starting `Spl_sce06`'s idle, whose
    /// clip her one-clip model doesn't have (and which drew nothing).
    #[test]
    fn the_desk_body_holds_its_first_pose_with_its_part_at_height_0() {
        let mut game = GameState::default();
        let mut character = Character {
            id: DESK_BODY,
            model: DESK_BODY,
            partner: None,
            ..sherry(0)
        };
        // Her model: one part and one clip of one frame, in the body's own bank.
        let mut tick = spl_tick(&RoomState::default(), &Default::default());
        let clips: &'static [Clip] = Box::leak(Box::new([Clip {
            frames: vec![crate::model::ClipFrame::default()],
        }]));
        let keyframes: &'static [Keyframe] = Box::leak(Box::new([Keyframe {
            offset: [10, -1810, 20],
            rotations: vec![[0; 3]],
            ..Default::default()
        }]));
        tick.banks.pld = (clips, keyframes);
        tick.id = DESK_BODY;
        spl(&mut game, &mut character, &tick);
        assert_eq!(character.work.routine, [4, SCE_STILL, 0, 0]);
        assert_eq!(character.work.neck.flags, 1);
        assert_eq!(character.work.neck.joint, Some(0));
        assert_eq!(character.be_flg & 0xB, 0xB);
        spl(&mut game, &mut character, &tick);
        assert_eq!(character.work.routine, [4, SCE_STILL, 0, 0]);
        // Drawn: her own bank's first frame, at height 0.
        let (clips, keyframes) = tick.banks.get(character.work.bank);
        let mut pose = character
            .body
            .anim
            .pose_keyframe(clips, keyframes)
            .expect("a pose to draw");
        character
            .work
            .apply_to_pose(&character.body.anim, &mut pose);
        assert_eq!(pose.offset, [10, 0, 20]);
    }

    #[test]
    fn adas_pendant_is_on_only_with_scenario_flag_80() {
        let hidden = |flag: bool| {
            let mut game = GameState::default();
            if flag {
                game.re2.set_flag(3, ADA_PENDANT_FLAG, 1);
            }
            let mut character = ada(0x0800);
            let tick = spl_tick(&RoomState::default(), &Default::default());
            spl(&mut game, &mut character, &tick);
            character.work.hidden_parts & 1 << ADA_PENDANT != 0
        };
        assert!(hidden(false));
        assert!(!hidden(true));
        // With it there the spare hand is in the list of meshes too.
        let mut armed = ada(0);
        armed.arms.swapped = true;
        let meshes = joint_meshes(&armed, 17, 17).unwrap();
        assert_eq!((meshes[11], meshes[15], meshes[16]), (15, 11, 16));
    }

    #[test]
    fn a_scene_sherry_clears_the_partner_bit() {
        let mut game = GameState::default();
        game.re2.set_partner_bit(true);
        let mut character = sherry(0);
        let tick = spl_tick(&RoomState::default(), &Default::default());
        spl(&mut game, &mut character, &tick);
        assert!(!game.re2.partner_bit());
        assert_eq!(character.work.routine[..2], [4, 6]);
        assert_eq!(character.kind, 0x5000, "Spl_Init's 0x4000 and 0x1000");
        let partner = character.partner.as_deref().unwrap();
        assert_eq!((partner.life, partner.max_life), (-1, -1));
        assert_eq!(character.work.neck.flags, 0x92);
    }

    /// A scene's character has one `Timer0` and one `Timer1`: a jump down
    /// (`Aida_mv09`, room 30A) keeps what the partner's last state left there
    /// until she leaves the edge, and what a state of the scene writes shows
    /// in the words, whoever the character is and with the partner bit up.
    #[test]
    fn a_scene_character_has_one_timer0_and_timer1() {
        let tick = spl_tick(&RoomState::default(), &Default::default());
        for (id, partner_bit) in [(0x45, false), (0x45, true), (0x51, false)] {
            let mut game = GameState::default();
            let mut character = sherry(0);
            character.id = id;
            spl(&mut game, &mut character, &tick);
            game.re2.set_partner_bit(partner_bit);
            let words = character.partner.as_deref_mut().unwrap();
            (words.timer0, words.timer1) = (60, -3);
            character.work.routine = [4, 0x19, 2, 0];
            spl(&mut game, &mut character, &tick);
            assert_eq!(character.work.scene_timers(), [60, -3]);
            assert_eq!(character.work.timers[1], 0, "the held player's own");
            let words = character.partner.as_deref().unwrap();
            assert_eq!((words.timer0, words.timer1), (60, -3), "{id:#x}");
            // `FUN_004f6800`, in a zombie's hands, starts at 0x800.
            character.work.routine = [4, 0x20, 0, 0];
            spl(&mut game, &mut character, &tick);
            let words = character.partner.as_deref().unwrap();
            assert_eq!((words.timer0, words.timer1), (0x800, -3), "{id:#x}");
            // A step of the stairs ends (`Aida_mv07`, with no clip at once).
            character.work.routine = [4, 0x1A, 4, 0];
            spl(&mut game, &mut character, &tick);
            let words = character.partner.as_deref().unwrap();
            assert_eq!((words.timer0, words.timer1), (0x800, -4), "{id:#x}");
        }
    }

    /// A death in `Spl_Sp_Move` counts in the same `Timer0`: what its step 2
    /// writes is the heading a scene's stairs then turn to, and `Timer1` stays
    /// the partner's. No shipped room is known to have a partner die so.
    #[test]
    fn a_partners_own_scene_counts_in_its_one_timer0() {
        let tick = spl_tick(&RoomState::default(), &Default::default());
        let mut game = GameState::default();
        let mut ben = Character {
            partner: sherry(0).partner,
            ..ben_dying(2, 0)
        };
        let words = ben.partner.as_deref_mut().unwrap();
        (words.timer0, words.timer1) = (0x700, 3);
        ben.work.set_scene_timers([0x10, 9]);
        spl_sp_move(&mut game, &mut ben, &tick, SPLAYER_SLOT);
        let words = ben.partner.as_deref().unwrap();
        assert_eq!((words.timer0, words.timer1), (0x96, 3));
        ben.work.routine = [4, 0x1A, 1, 0];
        spl(&mut game, &mut ben, &tick);
        assert_eq!(ben.body.angle, 0x400 - 0x50, "down to 0x96");
        let words = ben.partner.as_deref().unwrap();
        assert_eq!((words.timer0, words.timer1), (0x96, 3));
    }

    /// `Spl_Init` drops the partner's 0x1000 and sends anyone with 0x4000 to
    /// `Spl_Scenario`, but `Spl_in45` sends the partner Sherry to `Spl_Auto`
    /// even with 0x4000.
    #[test]
    fn spl_init_drops_the_partners_0x1000_and_spl_in45_keeps_her_on_auto() {
        let mut game = GameState::default();
        let mut character = sherry(0x1400);
        let tick = spl_tick(&RoomState::default(), &Default::default());
        spl(&mut game, &mut character, &tick);
        assert_eq!(character.kind, 0x400);
        assert_eq!(character.work.routine[0], 1);
        let mut character = sherry(0x4400);
        spl(&mut game, &mut character, &tick);
        assert_eq!(character.work.routine[..2], [1, 0]);
        assert!(game.re2.partner_bit());
    }

    /// Ada's, Sherry's and 0x5A's own inits clear the `D_life_u` that
    /// `sce_em_set` left as the work's memory held it; Ben's doesn't.
    #[test]
    fn the_inits_that_clear_d_life_u() {
        let tick = spl_tick(&RoomState::default(), &Default::default());
        for (id, kept) in [
            (0x41, 0),
            (0x43, 0),
            (0x45, 0),
            (0x4F, 0),
            (0x5A, 0),
            (0x46, 234),
        ] {
            let mut character = sherry(0);
            character.id = id;
            character.partner = None;
            character.work.d_life_u = 234;
            spl(&mut GameState::default(), &mut character, &tick);
            assert_eq!(character.work.d_life_u, kept, "{id:#x}");
        }
    }

    /// `Oba_ck_em2` and `Oba_ck_em` go through `player_work` in its order,
    /// where `splayer_work` is before the enemies: the player between the
    /// partner and a zombie is pushed out of her first, and the zombie's
    /// push starts from there (room 502, Ada beside Leon as a zombie falls
    /// at him).
    #[test]
    fn the_partners_box_is_tested_before_the_enemies() {
        let mut game = GameState::default();
        game.id = RoomId::parse("5020").unwrap();
        let mut zombie = sherry(0);
        zombie.id = 0x1F;
        zombie.body.pos = [-700, 0, 0];
        let mut work = crate::zombie2::Zombie::default();
        work.atd = crate::zombie2::Atd {
            ofs_x: 0,
            ofs_y: -1530,
            at_w: 500,
            at_h: 1530,
            w: 500,
            at: [-700, -1530, 0],
        };
        zombie.zombie = Some(work);
        let mut ada = sherry(0x400);
        ada.id = 0x41;
        ada.body.radius = 350;
        ada.body.pos = [250, 0, 740];
        game.re2.characters.0 = vec![None; SPLAYER_SLOT + 1];
        game.re2.characters.0[3] = Some(Box::new(zombie));
        game.re2.characters.0[SPLAYER_SLOT] = Some(Box::new(ada));
        let slots: Vec<u8> = slot_bodies(&game).iter().map(|body| body.slot).collect();
        assert_eq!(slots, [SPLAYER_SLOT as u8, 3]);
        let mut player = crate::player::spawn(game.id, &RoomState::default());
        player.pos = [0, 0, 0];
        game.entities[0].pos = player.pos;
        oba_ck_em2(&mut game, &mut player, [0, 0, 0]);
        // `Oba_ck_hit`'s push of a body on its own box, out of one other.
        let one = |pos: [i32; 3], other: [i32; 2], reach: i32| {
            let (dx, dz) = (pos[0] - other[0], pos[2] - other[1]);
            let distance = crate::sca::square_root0(dz * dz + dx * dx);
            let over = reach - distance;
            [
                pos[0] + dx * over / (distance + 1),
                0,
                pos[2] + dz * over / (distance + 1),
            ]
        };
        let width = i32::from(player_width(game.re2.pl_id));
        let first = one([0, 0, 0], [250, 740], width + 350);
        let then = one(first, [-700, 0], width + 500);
        assert_ne!(first, [0, 0, 0]);
        assert_ne!(then, first);
        assert_eq!(player.pos, then);
        assert_ne!(
            one(
                one([0, 0, 0], [-700, 0], width + 500),
                [250, 740],
                width + 350
            ),
            then,
            "the other order ends elsewhere"
        );
    }

    #[test]
    fn the_partners_box_is_810_high_and_250_wide() {
        assert_eq!(player2::character_height(0x45), 810);
        assert_eq!(player2::character_height(0x4F), 810);
        assert_eq!(player2::character_height(0x48), 0x5FA);
        let mut game = GameState::default();
        game.re2.characters.0 = vec![Some(Box::new(sherry(0x400)))];
        let bodies = slot_bodies(&game);
        let atd = bodies[0].atd;
        assert_eq!((atd.ofs_y, atd.at_h, atd.at_w), (-810, 810, 250));
    }

    #[test]
    fn sherry_is_pushed_out_of_claire() {
        let mut game = GameState::default();
        game.id = RoomId::parse("21B1").unwrap();
        let mut player = crate::player::spawn(game.id, &RoomState::default());
        player.pos = [-400, 0, 0];
        game.entities[0].pos = player.pos;
        // The box the player's last `Oba_ck_em2` left.
        let at = player.pos;
        oba_ck_em2(&mut game, &mut player, at);
        let mut character = sherry(0x400);
        spl_oba_ck_em(&game, &mut character, [0; 3]);
        assert!(character.body.pos[0] > 0, "{:?}", character.body.pos);
        assert_eq!(character.body.pos[2], 0);
    }

    /// `_Spl` pushes every character it runs, not only the partner, and runs
    /// before the player's move: a scene character on the player is pushed
    /// off it, and the player's own `Oba_ck_em2` then stays where it is.
    #[test]
    fn a_scene_character_on_the_player_is_pushed_off_it_first() {
        let mut game = GameState::default();
        game.id = RoomId::parse("4040").unwrap();
        let mut player = crate::player::spawn(game.id, &RoomState::default());
        player.pos = [-400, 0, 0];
        game.entities[0].pos = player.pos;
        let at = player.pos;
        oba_ck_em2(&mut game, &mut player, at);
        let mut character = sherry(0x400);
        character.id = 0x50;
        character.model = 0x50;
        character.partner = None;
        character.work.neck.position = Some([0, -1500, 0]);
        spl_after_routine(&mut game, &mut character, 0, [0; 3]);
        assert!(character.body.pos[0] > 0, "{:?}", character.body.pos);
        let head = [character.body.pos[0], -1500, character.body.pos[2]];
        assert_eq!(character.work.neck.position, Some(head));
        game.re2.characters.0 = vec![Some(Box::new(character))];
        oba_ck_em2(&mut game, &mut player, at);
        assert_eq!(player.pos, [-400, 0, 0]);
        assert_eq!(game.re2.player.at_em_flg, 0);
    }

    /// Kendo's blood in room 101 (`FUN_004f6800`) is on his head's `Workm`, by
    /// pointer: its drops go on turning with the head as he goes down.
    #[test]
    fn a_held_characters_blood_is_on_its_head() {
        use crate::esp2::{Anchor, Body};
        for (slot, body, spray) in [
            (0, Body::Enemy(0), false),
            (0, Body::Enemy(0), true),
            (SPLAYER_SLOT, Body::Partner, true),
        ] {
            let mut game = GameState::default();
            let effects = &mut game.re2.effects;
            effects.enter_room(crate::esp2::test_following_bank_of(0));
            let mut character = sherry(0);
            character.partner = None;
            character.work.drawn_parts = vec![None; 9];
            character.work.drawn_parts[8] = Some(crate::player2::Matrix {
                t: [-16458, -256, -14230],
                ..bens_part_8()
            });
            character.work.sce_blood = Some(spray);
            spl_after_routine(&mut game, &mut character, slot, [0; 3]);
            let on = game.re2.effects.anchors_in_use();
            assert_eq!(on, [Anchor { body, part: 8 }]);
            assert!(character.work.sce_blood.is_none());
        }
    }

    #[test]
    fn marvins_right_hand_holds_the_gun_with_type_0x800() {
        let mut character = Character {
            id: MARVIN,
            model: MARVIN,
            em_set: (0, 0, NO_ENEMY_FLAG),
            arms: Arms::default(),
            be_flg: 1,
            work: player2::Work::default(),
            body: crate::player::spawn(RoomId::parse("2020").unwrap(), &RoomState::default()),
            kind: 0x5800,
            kage: None,
            l_spl: 0,
            dir_spl: 0,
            start: (0, 0),
            sound_type: 0,
            distance: 0,
            area: crate::scd2::host::NO_AREA,
            with_room: false,
            held_bank: None,
            partner: None,
            zombie: None,
        };
        let meshes = joint_meshes(&character, 15, 24).unwrap();
        assert_eq!(meshes[11], MARVIN_GUN_HAND);
        assert_eq!(meshes[10], 10);
        // Init with `0x100` swaps the arms for the spare meshes, the hand mesh 22.
        character.kind = 0x5900;
        spl_in4a(&mut character);
        assert_eq!(character.kind, 0x5800);
        // The spares and the gun hand go off, but not black: only the fade's
        // end blackens them.
        assert_eq!(character.work.hidden_parts, 0xFE8000);
        assert!((0..24).all(|part| character.work.part_rgb[part] == player2::DEFAULT_PART_RGB));
        let meshes = joint_meshes(&character, 15, 24).unwrap();
        assert_eq!(&meshes[8..15], &[17, 20, 21, 22, 18, 15, 19]);
        // As a zombie he keeps them: the model decides.
        character.id = 0x1E;
        assert!(joint_meshes(&character, 15, 24).is_some());
        character.model = 0x45;
        assert!(joint_meshes(&character, 15, 24).is_none());
    }

    /// `Spl_Root_ck_sys` counts a scene character's turn (`+0x150`) every
    /// tick from the slot `Sce_em_set` seeded it with, and room 202's script
    /// making Marvin's work a zombie's hands it on to `Root_ck` (the
    /// original's `rc` over his scene: 6, 5, ... 0, 6, and on as id 30).
    #[test]
    fn a_scene_characters_root_turn_counts_and_goes_on_as_a_zombie() {
        let mut character = sherry(0x1000);
        character.partner = None;
        character.id = MARVIN;
        character.model = MARVIN;
        character.work.root_turn = 0;
        let game = GameState::default();
        let room = RoomState::default();
        let turns: Vec<u8> = (0..9)
            .map(|_| {
                root_ck_sys(&game, &room, &mut character, false);
                character.work.root_turn
            })
            .collect();
        assert_eq!(turns, [6, 5, 4, 3, 2, 1, 0, 6, 5]);
        character.id = 0x1E;
        crate::scd2::host::become_zombie(&mut character, 0);
        assert_eq!(character.zombie.as_ref().unwrap().root_turn(), 5);
    }

    /// `Set_enemy_work` ORs the caller's `Be_flg` bits into the work it
    /// takes, before its first run: the nest's sound bank for its larvae.
    #[test]
    fn a_spawn_takes_the_callers_be_flg_bits() {
        use crate::scd2::vm::Host;
        let mut game = GameState::default();
        let operands = [
            0, 0, 0x3B, 0, 0x6002, 0, 0, 0, 28, -24500, -5400, -5500, 0, 0, 1,
        ];
        let op = crate::scd2::opcode::by_mnemonic("sce_em_set").unwrap();
        crate::scd2::host::GameHost { game: &mut game }.exec(0, op, &operands);
        let nest = game.re2.characters.0[0].as_deref().unwrap().clone();
        let spawn = crate::zombie2::Spawn {
            slot: 1,
            id: 0x3B,
            kind: 0x6001,
            vars: Vec::new(),
            reused: false,
            place: None,
            run_now: false,
            be_flg: 0x2000,
            floor: None,
        };
        set_enemy_work(&mut game.re2, &nest, 0, spawn, false);
        let larva = game.re2.characters.0[1].as_deref().unwrap();
        assert_eq!(larva.be_flg & 0x2000, 0x2000);
        assert_eq!(larva.kind, 0x6001);
    }

    /// A new work's `Dest` and speeds are its memory's, which a setup script
    /// hands over for the slot, once: the G adult's embryos in room 303 (slot
    /// 4). A dead work `Set_enemy_work` takes back keeps its own.
    #[test]
    fn a_new_works_memory_is_the_setups() {
        use crate::scd2::vm::Host;
        let mut game = GameState::default();
        let operands = [
            0, 8, 0x2F, 0, 0x2000, 0, 0, 0, 255, -22883, -18010, -21005, 713, 0, 0,
        ];
        let op = crate::scd2::opcode::by_mnemonic("sce_em_set").unwrap();
        crate::scd2::host::GameHost { game: &mut game }.exec(0, op, &operands);
        let template = game.re2.characters.0[8].as_deref().unwrap().clone();
        let mut dests = vec![
            (0x303, 3, [1, 2]),
            (0x303, 4, [9547, 9548]),
            (0x309, 4, [5, 6]),
            (0x303, 4, [7, 8]),
        ];
        let mut speeds = vec![(0x303, 4, [80, 10605, 9547]), (0x303, 4, [3, 4, 5])];
        let mut spls = vec![(0x303, 4, (0x4000_0123, 9)), (0x303, 4, (7, 0))];
        // What the partner measured of the last of the id isn't the new one's.
        let last = game.re2.characters.0[8].as_deref_mut().unwrap();
        (last.l_spl, last.dir_spl) = (0x8000_0999, 77);
        let mut spawn = |reused| {
            let spawn = crate::zombie2::Spawn {
                slot: 4,
                id: 0x2F,
                kind: 0x0F,
                vars: Vec::new(),
                reused,
                place: None,
                run_now: false,
                be_flg: 0,
                floor: None,
            };
            let given = (&mut dests, &mut speeds, &mut spls);
            let held = crate::heap2::Held {
                dest: Some([-1, -2]),
                l_spl: Some(0x7FFF_FFFE),
                dir_spl: Some(0x456),
                ..Default::default()
            };
            spawn_on_memory(
                &mut game.re2,
                &template,
                7,
                spawn,
                false,
                0x303,
                held,
                given,
            );
            let new = game.re2.characters.0[4].as_deref().unwrap();
            (new.work.dest, new.work.spd, (new.l_spl, new.dir_spl))
        };
        let first = ([9547, 9548], [80, 10605, 9547], (0x4000_0123, 9));
        assert_eq!(spawn(false), first);
        assert_eq!(spawn(true), first, "its own");
        assert_eq!(
            spawn(false),
            ([7, 8], [3, 4, 5], (7, 0)),
            "each is used once"
        );
        assert_eq!(
            spawn(false),
            ([-1, -2], [0; 3], (0x7FFF_FFFE, 0x456)),
            "its memory's"
        );
        assert_eq!(dests, [(0x303, 3, [1, 2]), (0x309, 4, [5, 6])]);
        assert_eq!(speeds, []);
    }

    /// `Em_2E` writes its own `nFloor` into each vine `Set_enemy_work` copies
    /// from the room's template (room 60E's ivy is on floor 10, its template
    /// vine on 0), so the vine's lash reaches a player on the ivy's floor.
    #[test]
    fn a_spawn_takes_the_callers_floor_over_the_templates() {
        use crate::scd2::vm::Host;
        let mut game = GameState::default();
        let operands = [
            0, 8, 0x2F, 0, 0x2000, 0, 0, 0, 255, -22883, -18010, -21005, 713, 0, 0,
        ];
        let op = crate::scd2::opcode::by_mnemonic("sce_em_set").unwrap();
        crate::scd2::host::GameHost { game: &mut game }.exec(0, op, &operands);
        let template = game.re2.characters.0[8].as_deref().unwrap().clone();
        assert_eq!(template.zombie.as_ref().unwrap().floor, 0);
        let spawn = |slot, floor| crate::zombie2::Spawn {
            slot,
            id: 0x2F,
            kind: 0x0F,
            vars: Vec::new(),
            reused: false,
            place: None,
            run_now: false,
            be_flg: 0,
            floor,
        };
        set_enemy_work(&mut game.re2, &template, 7, spawn(9, None), false);
        set_enemy_work(&mut game.re2, &template, 7, spawn(10, Some(10)), false);
        let copied = game.re2.characters.0[9].as_deref().unwrap();
        assert_eq!(copied.zombie.as_ref().unwrap().floor, 0);
        let vine = game.re2.characters.0[10].as_deref().unwrap();
        assert_eq!(vine.zombie.as_ref().unwrap().floor, 10);
        assert_eq!(vine.work.floor, 10);
        // Grown in the load, `Em_init_move`'s pass still comes to a work above
        // its maker's; room 60B's ivy in slot 2 grows one in slot 1 too.
        let mut started = |slot| {
            set_enemy_work(&mut game.re2, &template, 7, spawn(slot, None), true);
            let vine = game.re2.characters.0[slot].as_deref().unwrap();
            vine.with_room
        };
        assert!(started(11));
        assert!(!started(6));
        // The partner's work, slot 32, runs before them all.
        set_enemy_work(&mut game.re2, &template, SPLAYER_SLOT, spawn(5, None), true);
        assert!(game.re2.characters.0[5].as_deref().unwrap().with_room);
    }

    /// The player's `Snd_se_on` pans from where they were at the call, not
    /// from where the tick's walls left them (G4's throw at room 617's edge).
    #[test]
    fn a_players_sound_is_placed_where_it_was_called() {
        let mut game = GameState::default();
        game.entities[0].pos = [-11631, 0, -11394];
        let pos = [-11331, 0, -11394];
        let word = 0x402_0001;
        game.re2.player.sounds = vec![player2::PlacedSound { word, pos }];
        take_hit(&mut game);
        assert!(game.re2.player.sounds.is_empty());
        let placed: Vec<_> = game.re2.sounds.iter().map(|s| (s.id, s.pos)).collect();
        assert_eq!(placed, [(crate::se2::SoundId::decode(word).unwrap(), pos)]);
    }

    /// A young spider's first tick reads its `Water` before the areas set it.
    /// arklay gives it its sender's, where the original's has what its memory
    /// held.
    #[test]
    fn a_young_spider_starts_in_the_water_it_was_sent_from() {
        use crate::scd2::vm::Host;
        let mut game = GameState::default();
        let operands = [0, 1, 0x26, 0, 0, 0, 0, 0, 255, 100, 0, 200, 0, 0, 0];
        let op = crate::scd2::opcode::by_mnemonic("sce_em_set").unwrap();
        crate::scd2::host::GameHost { game: &mut game }.exec(0, op, &operands);
        let mut template = game.re2.characters.0[1].as_deref().unwrap().clone();
        assert_eq!(template.work.water, 0);
        template.work.water = -180;
        let spawn = crate::zombie2::Spawn {
            slot: 2,
            id: crate::zombie2::YOUNG_ID,
            kind: 0x2003,
            vars: Vec::new(),
            reused: false,
            place: None,
            run_now: false,
            be_flg: 0,
            floor: None,
        };
        set_enemy_work(&mut game.re2, &template, 1, spawn, false);
        let young = game.re2.characters.0[2].as_deref().unwrap();
        assert_eq!(young.work.water, -180);
    }

    /// `Set_enemy_work` on a work of the id that is out of play (the G
    /// adult's spit zeroes the room's template embryo's `Be_flg` and takes
    /// it) runs `Init_Parts_work`: every part's `Be_flg` is 1 and its
    /// `Poly_rgb` 0x808080 again, so the template's undrawn parts and a dead
    /// embryo's colours don't carry into the new one.
    #[test]
    fn a_spawn_into_a_dead_work_starts_its_parts_again() {
        use crate::scd2::vm::Host;
        let mut game = GameState::default();
        let operands = [0, 1, 0x27, 0, 0, 0, 0, 0, 255, 100, 0, 200, 0, 0, 0];
        let op = crate::scd2::opcode::by_mnemonic("sce_em_set").unwrap();
        crate::scd2::host::GameHost { game: &mut game }.exec(0, op, &operands);
        let template = game.re2.characters.0[1].as_deref_mut().unwrap();
        template.be_flg = 0;
        template.work.unseen_parts = 0x3FF;
        template.work.own_view_parts = 0x3FF;
        template.work.hidden_parts = 0x4;
        template.work.part_rgb[3] = 0x20_2020;
        template.work.added_parts = 0x3FF;
        template.work.lean = [0, 0, 0x40];
        template.work.held_turns = vec![(2, [[0; 3]; 3])];
        template.work.jseq2 = Some(vec![[[0; 3]; 3]]);
        template.work.neck.turn = [0x80, 0x40];
        template.work.neck.fixed = true;
        template.work.rest_turns = vec![(1, [0x40; 3])];
        template.kage = Some(crate::scd2::host::Kage {
            color: 0x20_2020,
            half: (100, 100),
            off: (0, 0),
        });
        template.work.neck.turn_two = Some(0x80);
        let posed = crate::model::Keyframe::default();
        template.body.anim.set_applied_pose(Some(posed));
        let zombie = template.zombie.as_mut().unwrap();
        zombie.stretch = vec![(3, [0; 3])];
        zombie.sizes.set(4, [0; 3]);
        zombie.sizes.squashed = 0x3FF;
        let parent = template.clone();
        let spawn = crate::zombie2::Spawn {
            slot: 1,
            id: 0x27,
            kind: 2,
            vars: Vec::new(),
            reused: true,
            place: None,
            run_now: false,
            be_flg: 0,
            floor: None,
        };
        // A work of its own starts at rest too, linked rather than set again.
        let new = crate::zombie2::Spawn {
            slot: 2,
            reused: false,
            vars: Vec::new(),
            ..spawn
        };
        set_enemy_work(&mut game.re2, &parent, 0, new, false);
        let linked = game.re2.characters.0[2].as_deref().unwrap();
        assert!(!linked.body.anim.posed() && !linked.work.parts_restarted);
        assert!(linked.work.spawned);
        set_enemy_work(&mut game.re2, &parent, 0, spawn, false);
        let embryo = game.re2.characters.0[1].as_deref().unwrap();
        assert!(!embryo.body.anim.posed() && embryo.work.parts_restarted);
        assert!(embryo.work.spawned);
        assert_eq!(embryo.be_flg & 1, 1);
        assert_eq!(embryo.work.routine, [0; 4]);
        assert_eq!((embryo.work.unseen_parts, embryo.work.hidden_parts), (0, 0));
        assert_eq!(embryo.work.own_view_parts, 0);
        assert_eq!(embryo.work.part_rgb, [player2::DEFAULT_PART_RGB; 32]);
        assert_eq!(embryo.work.added_parts, 0);
        assert_eq!(embryo.work.lean, [0; 3]);
        assert_eq!(embryo.work.held_turns, []);
        assert!(embryo.kage.is_none(), "its shadow is made anew");
        assert_eq!(embryo.work.rest_turns, []);
        assert_eq!(embryo.work.jseq2, Some(Vec::new()));
        let neck = &embryo.work.neck;
        assert_eq!((neck.turn, neck.turn_two), ([0; 2], Some(0)));
        assert!(!neck.fixed, "its init gives the head its rate and limit");
        let zombie = embryo.zombie.as_ref().unwrap();
        assert_eq!(zombie.stretch, []);
        assert_eq!(zombie.sizes, crate::zombie2::PartSizes::default());
    }

    /// `Sce_em_set` seeds the turn with the work's number plus 2 (in 0 to
    /// 7), and each of `Em_init_move`'s `_Spl` calls counts it, the second
    /// only with a start: room 202's Marvin (slot 0, start 261) loads at 0.
    #[test]
    fn sce_em_set_seeds_the_root_turn_and_em_init_move_counts_it_per_spl() {
        use crate::scd2::vm::Host;
        let cases = [
            (0, 261, 2, 0),
            (0, 0, 2, 1),
            (6, 261, 0, 5),
            (6, 0, 0, 6),
            (7, 0, 1, 0),
        ];
        for (slot, start, seed, loaded) in cases {
            let mut game = GameState::default();
            let operands = [
                0, slot, 74, 0, 8, 0, 0, 0, 28, -6100, 0, -16100, 2048, start, 20,
            ];
            let op = crate::scd2::opcode::by_mnemonic("sce_em_set").unwrap();
            crate::scd2::host::GameHost { game: &mut game }.exec(0, op, &operands);
            let mut character = game.re2.characters.0[slot as usize].take().unwrap();
            assert_eq!(character.id, MARVIN);
            assert_eq!(character.work.root_turn, seed, "slot {slot}'s seed");
            let room = RoomState::default();
            let tick = spl_tick(&room, &Default::default());
            em_init_move(&mut game, &room, &mut character, &tick);
            assert_eq!(
                character.work.root_turn, loaded,
                "slot {slot}, start {start}"
            );
        }
    }

    /// The partner's too: room 505's Sherry in the train's scene (with a
    /// start) loads at 6, and Ada there (without) at 0.
    #[test]
    fn em_init_move_counts_the_partners_turn_in_each_spl() {
        use crate::scd2::vm::Host;
        for (start, loaded) in [(0, 0), (1, 6)] {
            let mut game = GameState::default();
            let operands = [
                0, 255, 0x45, 0, 0, 0, 0, 0, 28, -14636, 0, -26045, 2992, start, 0,
            ];
            let op = crate::scd2::opcode::by_mnemonic("sce_em_set").unwrap();
            crate::scd2::host::GameHost { game: &mut game }.exec(0, op, &operands);
            let mut character = game.re2.characters.0[SPLAYER_SLOT].take().unwrap();
            let room = RoomState::default();
            let tick = spl_tick(&room, &Default::default());
            em_init_move(&mut game, &room, &mut character, &tick);
            let words = character.partner.as_deref().unwrap();
            assert_eq!(words.root_cnt, loaded, "start {start}");
        }
    }

    #[test]
    fn marvins_arms_fade_for_127_ticks_then_clear_the_bit() {
        let mut character = Character {
            id: MARVIN,
            model: MARVIN,
            em_set: (0, 0, NO_ENEMY_FLAG),
            arms: Arms::default(),
            be_flg: 1,
            work: player2::Work::default(),
            body: crate::player::spawn(RoomId::parse("2020").unwrap(), &RoomState::default()),
            kind: 0x5000,
            kage: None,
            l_spl: 0,
            dir_spl: 0,
            start: (0, 0),
            sound_type: 0,
            distance: 0,
            area: crate::scd2::host::NO_AREA,
            with_room: false,
            held_bank: None,
            partner: None,
            zombie: None,
        };
        spl_in4a(&mut character);
        assert!(!character.arms.swapped);
        assert_eq!(marvin_fade(&character), None);
        // Room 202's script sets the bit in the work's `Type`.
        character.work.kind = 0x200;
        // The two parts of a joint always make 0x80, the solid one the more
        // of it, and the joint's solid mesh turns half way.
        let mut fades = Vec::new();
        for _ in 1..MARVIN_FADE_TICKS {
            spl_mv4a(&mut character);
            let fade = marvin_fade(&character).unwrap();
            assert_eq!(fade.solid + fade.added, 0x80_8080);
            let mesh = joint_meshes(&character, 15, 24).unwrap()[8];
            assert_eq!(mesh, if fade.turned { 17 } else { 8 });
            fades.push((fade.turned, fade.solid));
        }
        // His gun hand is the one of his own he fades from when he holds it.
        let hand = |character: &Character| {
            let pairs = marvin_fade_joints(character);
            pairs.into_iter().find(|&(joint, ..)| joint == 11).unwrap()
        };
        assert_eq!(hand(&character), (11, 11, 22));
        let mut armed = character.clone();
        armed.work.kind |= 0x800;
        assert_eq!(hand(&armed), (11, MARVIN_GUN_HAND, 22));
        assert_eq!(fades[0], (false, 0x7F_7F7F));
        assert_eq!(fades[62], (false, 0x41_4141));
        assert_eq!(fades[63], (true, 0x41_4141));
        assert_eq!(fades[125], (true, 0x7F_7F7F));
        assert!(!character.arms.swapped);
        assert_eq!(character.work.kind, 0x200);
        assert_eq!(
            character.work.hidden_parts,
            1 << MARVIN_GUN_HAND,
            "only the gun hand, from init, is hidden before the swap"
        );
        spl_mv4a(&mut character);
        assert!(character.arms.swapped);
        assert_eq!(marvin_fade(&character), None);
        // The spares (15, 17 to 22) and the gun hand (23) go off, the spares
        // black: with `Em10_Init`'s 16 that's the original's `zp` for him.
        assert_eq!(character.work.hidden_parts, 0xFE8000);
        let black: Vec<usize> = (0..24)
            .filter(|&part| character.work.part_rgb[part] == 0)
            .collect();
        assert_eq!(black, [15, 17, 18, 19, 20, 21, 22]);
        assert_eq!(character.work.kind, 0);
        // A second fade never ends.
        character.work.kind = 0x200;
        for _ in 0..200 {
            spl_mv4a(&mut character);
        }
        assert_eq!(character.work.kind, 0x200);
    }

    #[test]
    fn pl_init_box_by_id() {
        // `Pl_init`: Claire's and Ada's 350 by 1350, Sherry's 250 by 810,
        // Leon's `Player_set` 450 by 0x5FA.
        for (id, width, height) in [
            (0, 450, 0x5FA),
            (1, 350, 1350),
            (0xE, 350, 1350),
            (0xF, 250, 810),
        ] {
            let mut game = GameState::default();
            game.re2.pl_id = id;
            let atd = player_atd(&game, [100, 0, 200]);
            assert_eq!(
                (atd.at_w, atd.w, atd.at_h),
                (width, width, height),
                "id {id:#x}"
            );
            assert_eq!(atd.ofs_y, -(height as i16));
            assert_eq!(atd.at, [100, -i32::from(height), 200]);
            assert_eq!(crate::sca::player_radius(id), i32::from(width));
        }
    }
}
