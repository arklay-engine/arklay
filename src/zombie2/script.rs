//! The `e` of an RE2 enemy script: the fields of the original's work, and the
//! low-level calls behaviour is written with. See `lua-types/re2-enemy.lua`.

use mlua::{UserData, UserDataMethods};

use super::licker::Licker;
use super::{Atd, Em, PLAYER_BODY, direction_ck, goto, square_root0, surface, turn_within};
use crate::player2::{self, Bank};

/// One script call's view of its enemy, valid only for that call: the host's
/// `Lua::scope` seals the userdata so the script can't keep it.
pub(super) struct Api {
    em: *mut Em<'static, 'static, 'static>,
    /// Null on a zombie, which keeps its `var`s and `flags` on the `Zombie`.
    l: *mut Licker,
}

impl Api {
    pub(super) fn new(em: &mut Em<'_, '_, '_>, l: &mut Licker) -> Self {
        let em: *mut Em<'_, '_, '_> = em;
        Self { em: em.cast(), l }
    }

    pub(super) fn zombie(em: &mut Em<'_, '_, '_>) -> Self {
        let em: *mut Em<'_, '_, '_> = em;
        Self {
            em: em.cast(),
            l: std::ptr::null_mut(),
        }
    }

    fn em(&mut self) -> &mut Em<'static, 'static, 'static> {
        // SAFETY: `new` took these from live borrows that outlast the script
        // call this `Api` exists for, and `&mut self` makes this the only path
        // to them.
        unsafe { &mut *self.em }
    }

    fn l(&mut self) -> mlua::Result<&mut Licker> {
        // SAFETY: as in `em`; the `Licker` is out of the `Em` for the call.
        unsafe { self.l.as_mut() }
            .ok_or_else(|| mlua::Error::RuntimeError("this isn't a licker".to_owned()))
    }

    fn var(&mut self, index: i64) -> mlua::Result<&mut i32> {
        let vars: &mut [i32] = if self.l.is_null() {
            &mut self.em().z.vars[..]
        } else {
            &mut self.l()?.vars
        };
        usize::try_from(index)
            .ok()
            .and_then(|index| vars.get_mut(index))
            .ok_or_else(|| mlua::Error::RuntimeError(format!("no var {index}")))
    }

    fn flags(&mut self) -> &mut u16 {
        // SAFETY: as in `l`.
        match unsafe { self.l.as_mut() } {
            Some(l) => &mut l.flags,
            None => &mut self.em().z.flags,
        }
    }
}

/// The numbers scripts have for the original's motion tables.
/// `e:blow_part`'s arguments: the part, the direction, then the speed, the
/// rise, the gravity, the colour and the slowing, each optional.
type BlowPartArgs = (
    usize,
    i32,
    Option<i16>,
    Option<i16>,
    Option<i16>,
    Option<u32>,
    Option<i16>,
);

/// `e:effect`'s and `e:player_part_effect`'s arguments: the kind, the row,
/// the size, the direction, the part, the point on it, and `Esp_call2`'s id.
/// The direction is a facing's whole word or a sum on it, which `Esp_call`
/// takes as a short.
type PartEffectArgs = (u8, u8, u16, i64, usize, i32, i32, i32, Option<u8>);
/// `e:effect_posed`'s: as `e:effect`'s with the part posed after the part,
/// and at the end where its matrix was moved to.
type PosedEffectArgs = (
    u8,
    u8,
    u16,
    i64,
    usize,
    usize,
    i32,
    i32,
    i32,
    Option<[i32; 3]>,
);
/// How far from the origin a script may put a part off the skeleton.
const LOOSE_REACH: i32 = 0x00FF_FFFF;

fn bank(index: i64) -> mlua::Result<Bank> {
    match index {
        0 => Ok(Bank::Pld),
        1 => Ok(Bank::Weapon),
        2 => Ok(Bank::Room),
        _ => Err(mlua::Error::RuntimeError(format!("no bank {index}"))),
    }
}

/// `Sca_ck_hit`'s two answers `FUN_004654f0` reads: the surface over the
/// point, a room object's among them (`param_4` 0), and the one under it.
fn sca_hit(
    sca: Option<&crate::state::Sca>,
    objects: &[crate::objects::ObjectRecord],
    pos: [i32; 3],
    mask: u16,
) -> (i32, i32) {
    let ground = crate::objects::sca_ck_hit(sca, objects, pos, 0, mask);
    let over = if ground.blocked || ground.under_record {
        ground.ceiling
    } else {
        ground.height
    };
    (over, ground.below.max(ground.above))
}

/// A collision record a script names, from 1.
fn sca_record(e: &mut Api, record: i64) -> mlua::Result<&'static crate::state::ScaRect> {
    let room = e.em().mover.tick.room;
    room.sca
        .as_ref()
        .and_then(|sca| sca.records.get(usize::try_from(record - 1).ok()?))
        .ok_or_else(|| mlua::Error::RuntimeError(format!("no record {record}")))
}

fn parent(e: &mut Api) -> mlua::Result<&super::ParentView> {
    e.em()
        .world
        .parent
        .as_ref()
        .ok_or_else(|| mlua::Error::RuntimeError("no parent".to_owned()))
}

/// Whether two points on the floor are less than `within` apart, by
/// `SquareRoot0` of their wrapped sum of squares, compared unsigned
/// (`FUN_004b25a0`): the root rounds down, so 700 apart is within 700.
fn point_within([x0, z0]: [i32; 2], [x1, z1]: [i32; 2], within: i32) -> bool {
    let (dx, dz) = (x1.wrapping_sub(x0), z1.wrapping_sub(z0));
    let root = crate::sca::square_root0(dx.wrapping_mul(dx).wrapping_add(dz.wrapping_mul(dz)));
    (root as u32) < within as u32
}

/// `Sca_ck_info` with no push at `point`, for a work whose `Atd[0]` is at
/// `body`: its answer, and the records it lists, from 1.
fn sca_ck_info(
    sca: &crate::state::Sca,
    point: [i32; 2],
    body: [i32; 2],
    floor: i32,
    mask: u16,
    radius: i32,
) -> (u16, Vec<usize>) {
    let floor = (floor & 0x1F) as u8;
    let list = crate::sca::list_at(sca, mask, point[0], point[1], radius, floor);
    (
        crate::sca::info_flags_for(sca, mask, point, body, radius, floor),
        list.into_iter().map(|record| record + 1).collect(),
    )
}

/// The floor `e:sca_touch` asks `Sca_ck_info` on: the body's own, or the one
/// the script names, by its low five bits as `Sca_ck_info`'s callers shift
/// by them (`1 << (nFloor & 0x1f)`).
fn touch_floor(own: u8, asked: Option<i32>) -> u8 {
    asked.map_or(own, |floor| (floor & 0x1F) as u8)
}

fn routine_index(index: i64) -> mlua::Result<usize> {
    usize::try_from(index)
        .ok()
        .filter(|index| *index < 4)
        .ok_or_else(|| mlua::Error::RuntimeError(format!("no routine {index}")))
}

impl UserData for Api {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // The fields the engine doesn't read.
        methods.add_method_mut("var", |_, e, index: i64| Ok(*e.var(index)?));
        methods.add_method_mut("set_var", |_, e, (index, value): (i64, i32)| {
            *e.var(index)? = value;
            Ok(())
        });

        // `Routine_0` to `Routine_3`.
        methods.add_method_mut("routine", |_, e, index: i64| {
            Ok(e.em().work().routine[routine_index(index)?])
        });
        methods.add_method_mut("set_routine", |_, e, (index, value): (i64, i64)| {
            e.em().work().routine[routine_index(index)?] = value as u8;
            Ok(())
        });
        methods.add_method_mut("routines", |_, e, r: (i64, i64, i64, i64)| {
            e.em().work().routine = [r.0 as u8, r.1 as u8, r.2 as u8, r.3 as u8];
            Ok(())
        });
        methods.add_method_mut("restore_routine", |_, e, ()| {
            let em = e.em();
            let last = em.z.last_routine;
            em.work().routine = last;
            Ok(())
        });
        methods.add_method_mut("go", |_, e, state: i64| {
            e.em().state(state as u8, 0);
            Ok(())
        });
        methods.add_method_mut("step", |_, e, ended: bool| {
            e.em().step(ended);
            Ok(())
        });

        // The animation.
        methods.add_method_mut("clip", |_, e, (clip, count, hokan): (i64, i64, i64)| {
            e.em().clip(clip as u8, count as u8, hokan as u8);
            Ok(())
        });
        methods.add_method_mut("move_no", |_, e, ()| Ok(e.em().work().move_no));
        methods.add_method_mut("move_cnt", |_, e, ()| Ok(e.em().work().move_cnt));
        methods.add_method_mut("set_move_cnt", |_, e, count: i64| {
            e.em().work().move_cnt = count as u8;
            Ok(())
        });
        // `Joint_move`'s flags above 0xFFFF play the clip from its end
        // (`0x4C1C52`), as `reverse` does.
        methods.add_method_mut("joint", |_, e, (late, reverse): (i64, Option<bool>)| {
            let em = e.em();
            em.work().bank = Bank::Pld;
            let reverse = reverse.unwrap_or(false) || late & 0xFFFF_0000 != 0;
            Ok(em.mover.joint_move_late_reversed(late as u16, reverse))
        });
        // `Joint_move2`: the step through `J_seq2`, which eases each part's
        // matrix rather than its angles. A body that played through `J_seq`
        // until now eases from the matrices its last draw had.
        methods.add_method_mut("joint2", |_, e, late: i64| {
            let em = e.em();
            em.work().bank = Bank::Pld;
            if em.work().jseq2.is_none() {
                em.mover.start_jseq2_turned();
            }
            let reverse = late & 0xFFFF_0000 != 0;
            Ok(em.mover.joint_move_late_reversed(late as u16, reverse))
        });
        methods.add_method_mut("spd", |_, e, ()| {
            e.em().spd(Bank::Pld);
            Ok(())
        });
        methods.add_method_mut("spd_reversed", |_, e, ()| {
            let em = e.em();
            em.work().bank = Bank::Pld;
            em.mover.spd_get_reversed(true);
            Ok(())
        });
        methods.add_method_mut("add_speed_xz", |_, e, ()| {
            e.em().mover.add_speed_xz();
            Ok(())
        });
        methods.add_method_mut("add_speed_xyz", |_, e, ()| {
            e.em().mover.add_speed_xyz();
            Ok(())
        });
        methods.add_method_mut("speed", |_, e, ()| {
            let [x, y, z] = e.em().work().spd;
            Ok((x, y, z))
        });
        methods.add_method_mut("set_speed", |_, e, (x, y, z): (i64, i64, i64)| {
            e.em().work().spd = [x as i16, y as i16, z as i16];
            Ok(())
        });
        // `Spd_base`, which `Spd_get` takes the next frame's place from.
        methods.add_method_mut("set_speed_base", |_, e, (x, y, z): (i64, i64, i64)| {
            e.em().work().spd_base = [x as i16, y as i16, z as i16];
            Ok(())
        });

        // The body.
        methods.add_method_mut("pos", |_, e, ()| {
            let [x, y, z] = e.em().mover.player.pos;
            Ok((x, y, z))
        });
        methods.add_method_mut("add_pos", |_, e, (x, y, z): (i32, i32, i32)| {
            let pos = &mut e.em().mover.player.pos;
            pos[0] += x;
            pos[1] += y;
            pos[2] += z;
            Ok(())
        });
        methods.add_method_mut("water", |_, e, ()| Ok(e.em().mover.work.water));
        methods.add_method_mut("set_pos_y", |_, e, y: i32| {
            e.em().mover.player.pos[1] = y;
            Ok(())
        });
        methods.add_method_mut("angle", |_, e, ()| Ok(e.em().mover.player.angle));
        methods.add_method_mut("set_angle", |_, e, angle: i64| {
            e.em().mover.player.angle = angle as u16;
            Ok(())
        });
        methods.add_method_mut("goto_angle", |_, e, (to, rate): (i64, i32)| {
            let body = &mut *e.em().mover.player;
            body.angle = goto(body.angle, to as u16, rate);
            Ok(())
        });
        methods.add_method_mut("rotate", |_, e, (angle, x, z): (i64, i32, i32)| {
            let _ = e;
            Ok(player2::rotate(angle as u16, x, z))
        });
        methods.add_method_mut("be_flg", |_, e, ()| Ok(*e.em().be_flg));
        methods.add_method_mut("set_be_flg", |_, e, value: i64| {
            *e.em().be_flg = value as u32;
            Ok(())
        });
        methods.add_method_mut("kind", |_, e, ()| Ok(e.em().work().kind));
        methods.add_method_mut("slot", |_, e, ()| Ok(e.em().world.slot));
        methods.add_method_mut("clear_neck", |_, e, ()| {
            e.em().work().neck.flags = 0;
            Ok(())
        });
        // A point given on `part`'s matrix as this tick's frame poses it, or
        // nils without a pose of it (`drawn_part_point` reads the last
        // draw's).
        methods.add_method_mut(
            "part_point",
            |_, e, (part, x, y, z): (usize, i32, i32, i32)| {
                Ok(e.em()
                    .mover
                    .part_point(part, [x, y, z])
                    .map_or((None, None, None), |[x, y, z]| (Some(x), Some(y), Some(z))))
            },
        );
        methods.add_method_mut(
            "first_wall",
            |_, e, (x, y, z, radius): (i32, i32, i32, i32)| {
                let em = e.em();
                let floor = em.z.floor;
                let hit = em.mover.tick.room.sca.as_ref().and_then(|sca| {
                    crate::sca::first_hit(sca, super::MASK, [x, y, z], radius, floor)
                });
                Ok(hit.map_or((None, None, None, None), |record| {
                    (
                        Some(i32::from(record.x)),
                        Some(i32::from(record.z)),
                        Some(i32::from(record.width)),
                        Some(i32::from(record.depth)),
                    )
                }))
            },
        );

        // `EM_WORK`.
        methods.add_method_mut("life", |_, e, ()| Ok(e.em().z.life));
        methods.add_method_mut("set_life", |_, e, life: i16| {
            e.em().z.life = life;
            Ok(())
        });
        methods.add_method_mut("damage_cnt", |_, e, ()| Ok(e.em().z.damage_cnt));
        methods.add_method_mut("set_damage_cnt", |_, e, value: i64| {
            e.em().z.damage_cnt = value as u8;
            Ok(())
        });
        methods.add_method_mut("damage_no", |_, e, ()| Ok(e.em().z.damage_no));
        // `pDamage_work`'s `+0x99` and `+0x9a` when the last hit was a bolt.
        methods.add_method_mut("bolt", |_, e, ()| {
            let z = &e.em().z;
            Ok((z.bolt_part, z.bolt_yaw))
        });
        methods.add_method_mut("set_damage_no", |_, e, value: i64| {
            e.em().z.damage_no = value as u8;
            Ok(())
        });
        methods.add_method_mut("damage_flg", |_, e, ()| Ok(i64::from(e.em().z.damage_flg)));
        methods.add_method_mut("set_damage_flg", |_, e, value: i64| {
            e.em().z.damage_flg = value as _;
            Ok(())
        });
        methods.add_method_mut("sca_info", |_, e, ()| Ok(e.em().z.sca_info));
        methods.add_method_mut("set_died", |_, e, ()| {
            e.em().z.died = true;
            Ok(())
        });
        methods.add_method_mut("sound", |_, e, slot: i64| {
            let em = e.em();
            em.z.sounds.push((slot as u8, em.mover.player.pos));
            Ok(())
        });
        // `Snd_se_on(word, &Pos_x)`: a sound of any bank, from the body's
        // place at the call, after the tick's `Snd_se_enem`s.
        methods.add_method_mut("se_on", |_, e, (word, at): (u32, Option<bool>)| {
            let em = e.em();
            let at = if at.unwrap_or(false) {
                em.world.player
            } else {
                em.mover.player.pos
            };
            em.z.se_on.push((word, at));
            Ok(())
        });
        methods.add_method_mut("rnd", |_, e, ()| Ok(e.em().rnd()));
        // `At_em_no` is the player or their partner.
        methods.add_method_mut("touching", |_, e, ()| {
            let at = e.em().z.at_em_no;
            Ok(at == PLAYER_BODY || at == crate::scd2::host::SPLAYER_SLOT as u8)
        });

        // `Em_22`'s end of the work.
        methods.add_method_mut("flags", |_, e, ()| Ok(*e.flags()));
        methods.add_method_mut("set_flags", |_, e, flags: i64| {
            *e.flags() = flags as u16;
            Ok(())
        });
        methods.add_method_mut("reach", |_, e, ()| Ok(e.l()?.reach));
        methods.add_method_mut("set_reach", |_, e, reach: i16| {
            e.l()?.reach = reach;
            Ok(())
        });
        methods.add_method_mut("timer1", |_, e, ()| Ok(e.l()?.timer1));
        methods.add_method_mut("set_timer1", |_, e, timer: i16| {
            e.l()?.timer1 = timer;
            Ok(())
        });
        methods.add_method_mut("set_fading", |_, e, fading: i64| {
            e.l()?.fading = fading as u8;
            Ok(())
        });
        methods.add_method_mut("tongue", |_, e, ()| Ok(e.l()?.tongue));
        methods.add_method_mut("tongue_out", |_, e, ()| {
            e.l()?.tongue = 1;
            Ok(())
        });
        methods.add_method_mut(
            "set_atd",
            |_, e, (which, ofs_x, ofs_y, at_w, at_h, w): (i64, i16, i16, u16, u16, u16)| {
                let atd = Atd {
                    ofs_x,
                    ofs_y,
                    at_w,
                    at_h,
                    w,
                    at: [0; 3],
                };
                match which {
                    0 => e.em().z.atd = atd,
                    1 => e.l()?.head = atd,
                    _ => e.l()?.back = Some(atd),
                }
                Ok(())
            },
        );
        // `nOba`: 0 leaves `Atd[0]` where it was (`Oba_set_ofs` writes no
        // box), and gives the others no box of this body. Where it was is
        // the work's memory, which arklay doesn't keep: it is put where
        // `Oba_set_ofs` would put it now.
        methods.add_method_mut("set_oba_count", |_, e, count: u8| {
            let em = e.em();
            let ahead = em.atd_ahead();
            let pos = em.mover.player.pos;
            em.z.set_oba_count(count, pos, ahead);
            Ok(())
        });
        methods.add_method_mut("clear_back_atd", |_, e, ()| {
            e.l()?.back = None;
            Ok(())
        });

        // The surface it walks on (`Super_matrix`).
        methods.add_method_mut("super_add", |_, e, (x, y, z): (i64, i64, i64)| {
            e.l()?.super_add = [x as i16, y as i16, z as i16];
            Ok(())
        });
        methods.add_method_mut("init_super", |_, e, ()| {
            e.em().work().super_matrix = None;
            Ok(())
        });
        // `pSuper` set to the player's part `part`'s `Workm` (nil: back to
        // the body's own `Super_matrix`).
        methods.add_method_mut("set_super_part", |_, e, part: Option<u8>| {
            e.em().work().super_part = part;
            Ok(())
        });
        methods.add_method_mut(
            "super_rotate",
            |_, e, (angle, x, y, z): (i64, i32, i32, i32)| {
                let surface = e.em().work().super_matrix;
                let [x, y, z] = surface::rotate(surface, angle as u16, [x, y, z]);
                Ok((x, y, z))
            },
        );
        methods.add_method_mut("super_axis", |_, e, ()| {
            Ok(surface::axis(e.em().work().super_matrix))
        });
        methods.add_method_mut("super_plane", |_, e, ()| {
            Ok(surface::plane(e.em().work().super_matrix))
        });
        methods.add_method_mut("add_speed_super", |_, e, (turn_y, turn_z): (i64, i64)| {
            let em = e.em();
            let on = em.work().super_matrix;
            if on.is_none() && turn_y == 0 && turn_z == 0 {
                em.mover.add_speed_xyz();
                return Ok(());
            }
            let spd = em.work().spd.map(i32::from);
            let angle = em.mover.player.angle.wrapping_add(turn_y as u16);
            let turn = player2::rot_matrix([0, angle as i16, turn_z as i16]);
            let m = on.map_or(turn, |on| player2::mul_matrix(&on, &turn));
            let by = surface::apply(&m, spd);
            let body = &mut *em.mover.player;
            for (pos, by) in body.pos.iter_mut().zip(by) {
                *pos += i32::from(by as i16);
            }
            Ok(())
        });
        methods.add_method_mut(
            "goto_super",
            |_, e, (x, y, z, rate): (i32, i32, i32, i16)| {
                let em = e.em();
                let surface = em.work().super_matrix;
                let body = &mut *em.mover.player;
                body.angle = surface::goto_point(surface, body.angle, body.pos, [x, y, z], rate);
                Ok(())
            },
        );
        methods.add_method_mut("goto_angle_super", |_, e, (to, rate): (i32, i16)| {
            let em = e.em();
            let surface = em.work().super_matrix;
            let body = &mut *em.mover.player;
            body.angle = surface::goto_angle(surface, body.angle, to, rate);
            Ok(())
        });
        methods.add_method_mut(
            "direction",
            |_, _, (x0, z0, x1, z1): (i32, i32, i32, i32)| Ok(direction_ck(x0, z0, x1, z1)),
        );
        // `Approach`: whether it has got there.
        methods.add_method_mut("approach", |_, e, (x, z, rate): (i32, i32, i32)| {
            let body = &mut *e.em().mover.player;
            let [old_x, _, old_z] = body.pos;
            let angle = direction_ck(old_x, old_z, x, z);
            let (dx, dz) = player2::rotate(angle, rate, 0);
            let (new_x, new_z) = (old_x + dx, old_z + dz);
            if (new_x - x < 0) == (old_x - x < 0) && (new_z - z < 0) == (old_z - z < 0) {
                body.pos[0] = new_x;
                body.pos[2] = new_z;
                return Ok(false);
            }
            body.pos[0] = x;
            body.pos[2] = z;
            Ok(true)
        });
        // `Approach_one`, on its height.
        methods.add_method_mut("approach_y", |_, e, (y, rate): (i32, i32)| {
            let body = &mut *e.em().mover.player;
            let old = body.pos[1];
            let new = if old - y < 0 { old + rate } else { old - rate };
            if (new - y < 0) == (old - y < 0) {
                body.pos[1] = new;
                return Ok(false);
            }
            body.pos[1] = y;
            Ok(true)
        });

        // The room's collision records, which scripts name by number from 1.
        methods.add_method_mut("floor", |_, e, ()| Ok(e.em().z.floor));
        // `nFloor`, which a body that leaps between levels writes itself.
        methods.add_method_mut("set_floor", |_, e, floor: i64| {
            e.em().z.floor = floor as u8;
            Ok(())
        });
        // `Atd[0]`'s `X` and `Z` as the last `Oba_set_ofs` and `Sca_ck_em`
        // left them.
        methods.add_method_mut("box_pos", |_, e, ()| {
            let [x, y, z] = e.em().z.atd.at;
            Ok((x, z, y))
        });
        // `Sca_ck_em` from the routine, at the box where the last tick left
        // it.
        methods.add_method_mut("sca_ck_em", |_, e, mask: i64| {
            e.em().sca_ck_stored(mask as u16);
            Ok(())
        });
        methods.add_method_mut(
            "sca_list",
            |_, e, (x, z, floor, mask, radius): (i32, i32, i32, i64, Option<i32>)| {
                let room = e.em().mover.tick.room;
                Ok(room.sca.as_ref().map_or_else(Vec::new, |sca| {
                    let floor = (floor & 0x1F) as u8;
                    let radius = radius.unwrap_or(10);
                    let list = crate::sca::list_at(sca, mask as u16, x, z, radius, floor);
                    list.into_iter().map(|record| record + 1).collect()
                }))
            },
        );
        methods.add_method_mut("sca_all", |_, e, (areas, mask): (i64, i64)| {
            let room = e.em().mover.tick.room;
            Ok(room.sca.as_ref().map_or_else(Vec::new, |sca| {
                let list = crate::sca::list_all(sca, areas as u16, mask as u16);
                list.into_iter().map(|record| record + 1).collect()
            }))
        });
        methods.add_method_mut("sca_rect", |_, e, record: i64| {
            let rect = sca_record(e, record)?;
            Ok((
                i32::from(rect.x),
                i32::from(rect.z),
                i32::from(rect.width),
                i32::from(rect.depth),
                rect.id,
                rect.floor,
            ))
        });
        // `Sca_ck_info` with no push: its answer, and its list as `sca_list`'s.
        methods.add_method_mut(
            "sca_ck_info",
            |_, e, (x, z, floor, mask, radius): (i32, i32, i32, i64, i32)| {
                let em = e.em();
                let [bx, _, bz] = em.z.atd.at;
                let sca = em.mover.tick.room.sca.as_ref();
                Ok(sca.map_or_else(
                    || (0, Vec::new()),
                    |sca| sca_ck_info(sca, [x, z], [bx, bz], floor, mask as u16, radius),
                ))
            },
        );
        methods.add_method_mut("sca_side", |_, e, (record, x, z): (i64, i32, i32)| {
            Ok(crate::sca::side_of(sca_record(e, record)?, x, z))
        });
        methods.add_method_mut("sca_edge", |_, e, (record, side): (i64, i64)| {
            Ok(crate::sca::edge_of(sca_record(e, record)?, side as u8))
        });
        methods.add_method_mut(
            "sca_face",
            |_, e, (record, x, y, z): (i64, i32, i32, i32)| {
                let plane = surface::plane(e.em().work().super_matrix);
                Ok(crate::sca::face_of(
                    sca_record(e, record)?,
                    [x, y, z],
                    plane,
                ))
            },
        );
        methods.add_method_mut(
            "sca_onto_edge",
            |_, e, (record, x, y, z): (i64, i32, i32, i32)| {
                let plane = surface::plane(e.em().work().super_matrix);
                let [x, y, z] = crate::sca::onto_edge(sca_record(e, record)?, [x, y, z], plane);
                Ok((x, y, z))
            },
        );
        methods.add_method_mut("sca_hit", |_, e, (x, y, z, mask): (i32, i32, i32, i64)| {
            let tick = &e.em().mover.tick;
            let sca = tick.room.sca.as_ref();
            Ok(sca_hit(sca, tick.objects, [x, y, z], mask as u16))
        });
        // `Sca_ck_hit` of a point grown by `radius`, with the room's objects
        // (`param_4` 0): its return, `DWORD_00695e74`, the lowest top that
        // rises past the point (0 when none does), and whether
        // `DWORD_00695e84` is raised (`sca_struck`, an object's box included).
        methods.add_method_mut(
            "sca_ck_hit",
            |_, e, (x, y, z, radius, mask): (i32, i32, i32, i32, i64)| {
                let tick = &e.em().mover.tick;
                let ground = crate::objects::sca_ck_hit(
                    tick.room.sca.as_ref(),
                    tick.objects,
                    [x, y, z],
                    radius,
                    mask as u16,
                );
                Ok((
                    ground.height,
                    ground.ceiling,
                    ground.blocked || ground.under_record,
                ))
            },
        );
        // `Sca_ck_hit` of a point grown by `radius` without the room's
        // objects: whether `DWORD_00695e84` is raised, by a record that
        // holds the point or one that starts above it.
        methods.add_method_mut(
            "sca_struck",
            |_, e, (x, y, z, radius, mask): (i32, i32, i32, i32, i64)| {
                let room = e.em().mover.tick.room;
                Ok(room.sca.as_ref().is_some_and(|sca| {
                    let ground = crate::sca::ground_at(sca, [x, y, z], radius, mask as u16);
                    ground.blocked || ground.under_record
                }))
            },
        );
        methods.add_method_mut("init_parts", |_, e, ()| {
            let pos = e.em().mover.player.pos;
            let l = e.l()?;
            l.part0 = pos;
            l.part1 = pos;
            Ok(())
        });

        // The tongue's one owner in a room, `DWORD_006894f8`.
        methods.add_method_mut("tongue_owner", |_, e, ()| Ok(*e.em().world.tongue_owner));
        methods.add_method_mut("set_tongue_owner", |_, e, owner: i64| {
            *e.em().world.tongue_owner = owner as u8;
            Ok(())
        });

        // `Em_2D`'s wait before the next wake groan, `BYTE_00689610`.
        methods.add_method_mut("groan_wait", |_, e, ()| Ok(*e.em().world.em2d_groan));
        methods.add_method_mut("set_groan_wait", |_, e, value: i64| {
            *e.em().world.em2d_groan = value as u8;
            Ok(())
        });

        // Turning, and how the player lies.
        methods.add_method_mut("distance", |_, e, ()| Ok(e.em().distance));
        methods.add_method_mut("distance_now", |_, e, ()| {
            let em = e.em();
            let body = em.mover.player.pos;
            let [x, _, z] = em.world.player;
            let (dx, dz) = (x - body[0], z - body[2]);
            Ok(square_root0(
                dx.wrapping_mul(dx).wrapping_add(dz.wrapping_mul(dz)),
            ))
        });
        methods.add_method_mut("goto_player", |_, e, rate: i32| {
            e.em().goto_player(rate);
            Ok(())
        });
        methods.add_method_mut("goto_dest", |_, e, rate: i32| {
            e.em().goto_dest(rate);
            Ok(())
        });
        methods.add_method_mut("turn_to_player", |_, e, rate: i32| {
            Ok(e.em().turn_to_player(rate))
        });
        // The turn to the player, `0..0x1000`.
        methods.add_method_mut("angle_to_player", |_, e, ()| {
            let em = e.em();
            let body = em.mover.player.pos;
            let [x, _, z] = em.world.player;
            Ok(direction_ck(body[0], body[2], x, z).wrapping_sub(em.mover.player.angle) & 0xFFF)
        });
        methods.add_method_mut("player_turn_here", |_, e, rate: i32| {
            let em = e.em();
            let [x, _, z] = em.mover.player.pos;
            let [from_x, _, from_z] = em.world.player;
            let target = direction_ck(from_x, from_z, x, z);
            Ok(turn_within(em.world.player_facing(), target, rate))
        });
        methods.add_method_mut("cdir_player", |_, e, ()| Ok(e.em().cdir_player()));

        // The player.
        methods.add_method_mut("player_life", |_, e, ()| Ok(*e.em().world.player_life));
        // With `die` false, a life below 0 waits for `pl_start_die` (the
        // ivy's kill writes -1 a step before it starts `Die`).
        methods.add_method_mut(
            "set_player_life",
            |_, e, (life, die): (i16, Option<bool>)| {
                *e.em().world.player_life = life;
                // The enemies that write the life as -1 do it with `fg_system`'s
                // `0x4000000`.
                if life < 0 && die.unwrap_or(true) {
                    e.em().world.pl.die_start = true;
                }
                Ok(())
            },
        );
        // `fg_system`'s `0x4000000`: `Die` starts.
        methods.add_method_mut("pl_start_die", |_, e, ()| {
            e.em().world.pl.die_start = true;
            Ok(())
        });
        methods.add_method_mut("player_angle", |_, e, ()| Ok(e.em().world.player_facing()));
        methods.add_method_mut("pl_routine", |_, e, index: i64| {
            Ok(e.em().world.pl.routine[routine_index(index)?])
        });
        methods.add_method_mut("pl_set_routine", |_, e, r: (i64, i64, i64, i64)| {
            e.em().world.pl.routine = [r.0 as u8, r.1 as u8, r.2 as u8, r.3 as u8];
            Ok(())
        });
        methods.add_method_mut("pl_damage_cnt", |_, e, ()| Ok(e.em().world.pl.damage_cnt));
        methods.add_method_mut("pl_timer", |_, e, index: usize| {
            let timer = e.em().world.pl.timers.get(index).copied();
            timer.ok_or_else(|| mlua::Error::RuntimeError(format!("no timer {index}")))
        });
        // The player's `Spd_x` and `Spd_z`.
        methods.add_method_mut("pl_set_speed_xz", |_, e, (x, z): (i16, i16)| {
            let spd = &mut e.em().world.pl.spd;
            spd[0] = x;
            spd[2] = z;
            Ok(())
        });
        // A part of the player's that isn't drawn (its `Be_flg`'s bit 0).
        methods.add_method_mut("pl_hide_part", |_, e, part: u32| {
            if part < 32 {
                e.em().world.pl.hidden_parts |= 1 << part;
            }
            Ok(())
        });
        // The player's `Spd_x`, `Spd_y` and `Spd_z`.
        methods.add_method_mut("pl_speed", |_, e, ()| {
            let [x, y, z] = e.em().world.pl.spd;
            Ok((x, y, z))
        });
        // The player's `pSub1_kan_t_ptr` and `pSub1_seq_t_ptr` become this
        // body's (its model's second bank), for `Pl_damage`'s falls.
        // The player's `Move_no`, `Move_cnt` and `Hokan_flg` on `pSub1`'s
        // clips, and their speed.
        methods.add_method_mut(
            "pl_set_motion",
            |_,
             e,
             (clip, count, hokan, x, y, z, neck): (i64, i64, i64, i64, i64, i64, Option<i64>)| {
                let pl = &mut *e.em().world.pl;
                pl.neck.flags |= neck.unwrap_or(0) as u8;
                pl.bank = player2::Bank::Held;
                pl.move_no = clip as u8;
                pl.move_cnt = count as u8;
                pl.hokan = hokan as u8;
                pl.spd = [x as i16, y as i16, z as i16];
                Ok(())
            },
        );
        methods.add_method_mut("pl_set_sub1", |_, e, ()| {
            e.em().world.sub1 = true;
            Ok(())
        });
        methods.add_method_mut("pl_hold", |_, e, ()| {
            let world = &mut *e.em().world;
            world.pl.held_by = Some(world.slot);
            // The same word, `pEnemy_ptr`, as the aim's.
            world.pl.aim_target = Some(world.slot);
            Ok(())
        });
        methods.add_method_mut("pl_held_kill", |_, e, ()| {
            let pl = &mut *e.em().world.pl;
            pl.held_kill = true;
            pl.die_held_back = false;
            Ok(())
        });
        methods.add_method_mut("pl_hold_back_die", |_, e, ()| {
            e.em().world.pl.die_held_back = true;
            Ok(())
        });
        methods.add_method_mut("pl_life_down", |_, e, (down, low): (i32, Option<bool>)| {
            Ok(e.em().pl_life_down(down, low.unwrap_or(false)))
        });
        methods.add_method_mut("player_root_point", |_, e, (x, y, z): (i32, i32, i32)| {
            let point = [x, y, z];
            let at = e.em().world.pl.root.as_ref().map(|root| {
                std::array::from_fn::<i32, 3, _>(|axis| {
                    let turned: i32 = (0..3)
                        .map(|index| i32::from(root.m[axis][index]) * point[index])
                        .sum();
                    root.t[axis] + (turned >> 12)
                })
            });
            Ok(at.map_or((None, None, None), |[x, y, z]| (Some(x), Some(y), Some(z))))
        });

        // `CompM(Workm, M).t` for the player's part `part` as the last tick
        // left it (`Work::parts`), with `M.t` the point: nils without a pose
        // of it. Part 0 is `player_root_point`'s.
        methods.add_method_mut(
            "player_part_point",
            |_, e, (part, x, y, z): (usize, i32, i32, i32)| {
                let point = [x, y, z];
                let at = e
                    .em()
                    .world
                    .pl
                    .parts
                    .get(part)
                    .copied()
                    .flatten()
                    .map(|matrix| {
                        std::array::from_fn::<i32, 3, _>(|axis| {
                            let turned: i32 = (0..3)
                                .map(|index| i32::from(matrix.m[axis][index]) * point[index])
                                .sum();
                            matrix.t[axis] + (turned >> 12)
                        })
                    });
                Ok(at.map_or((None, None, None), |[x, y, z]| (Some(x), Some(y), Some(z))))
            },
        );
        // The cockroaches' globals (`Re2State::swarm`), 0 to 3.
        methods.add_method_mut("swarm", |_, e, index: usize| {
            e.em()
                .world
                .swarm
                .get(index)
                .copied()
                .map(i64::from)
                .ok_or_else(|| mlua::Error::RuntimeError(format!("no swarm word {index}")))
        });
        methods.add_method_mut("set_swarm", |_, e, (index, value): (usize, i64)| {
            let word = e
                .em()
                .world
                .swarm
                .get_mut(index)
                .ok_or_else(|| mlua::Error::RuntimeError(format!("no swarm word {index}")))?;
            *word = value as u32;
            Ok(())
        });

        // The rest of the game.
        methods.add_method_mut("weapon", |_, e, ()| Ok(e.em().world.weapon));
        methods.add_method_mut("noise", |_, e, ()| Ok(e.em().world.noise));
        methods.add_method_mut("easy", |_, e, ()| Ok(e.em().world.easy));
        methods.add_method_mut("hard_mode", |_, e, ()| Ok(e.em().world.difficulty.hard));
        methods.add_method_mut("level3", |_, e, ()| Ok(e.em().world.difficulty.level3));
        methods.add_method_mut("censorship_off", |_, e, ()| {
            Ok(e.em().world.difficulty.uncensored)
        });
        methods.add_method_mut("common_a4", |_, e, ()| Ok(e.em().world.common_a4));

        // `Em_Zombie`'s end of the work: `Timer0` to `Timer3`, which keep their
        // own widths.
        methods.add_method_mut("timer", |_, e, index: i64| {
            let timers = e.em().z.timers;
            match index {
                0 => Ok(i64::from(timers.0)),
                1 => Ok(i64::from(timers.1)),
                2 => Ok(i64::from(timers.2)),
                3 => Ok(i64::from(timers.3)),
                _ => Err(mlua::Error::RuntimeError(format!("no timer {index}"))),
            }
        });
        methods.add_method_mut("set_timer", |_, e, (index, value): (i64, i64)| {
            let timers = &mut e.em().z.timers;
            match index {
                0 => timers.0 = value as u16,
                1 => timers.1 = value as u16,
                2 => timers.2 = value as u8,
                3 => timers.3 = value as i8,
                _ => return Err(mlua::Error::RuntimeError(format!("no timer {index}"))),
            }
            Ok(())
        });
        methods.add_method_mut("last_routine", |_, e, index: i64| {
            Ok(e.em().z.last_routine[routine_index(index)?])
        });
        methods.add_method_mut("d_life", |_, e, index: usize| {
            let d_life = e.em().z.d_life;
            d_life
                .get(index)
                .copied()
                .ok_or_else(|| mlua::Error::RuntimeError(format!("no d_life {index}")))
        });
        methods.add_method_mut("set_d_life", |_, e, value: i64| {
            e.em().z.d_life = [value as u8; 3];
            Ok(())
        });
        methods.add_method_mut("shot_high", |_, e, ()| Ok(e.em().z.shot_high));
        methods.add_method_mut("in_sight", |_, e, ()| {
            Ok(e.em().z.status & super::STATUS_IN_SIGHT != 0)
        });
        methods.add_method_mut("at_em_no", |_, e, ()| Ok(e.em().z.at_em_no));
        methods.add_method_mut("knock", |_, e, slot: i64| {
            e.em().world.knocks.push(slot as u8);
            Ok(())
        });
        // `Atd[0]`'s size, leaving where it stands.
        methods.add_method_mut("body_box", |_, e, ()| {
            let atd = e.em().z.atd;
            Ok((atd.ofs_y, atd.at_w, atd.at_h, atd.w))
        });
        methods.add_method_mut(
            "set_body_box",
            |_, e, (ofs_y, at_w, at_h, w): (i16, u16, u16, u16)| {
                let atd = &mut e.em().z.atd;
                atd.ofs_y = ofs_y;
                atd.at_w = at_w;
                atd.at_h = at_h;
                atd.w = w;
                Ok(())
            },
        );
        methods.add_method_mut("pool", |_, e, ()| Ok(e.em().z.pool));
        methods.add_method_mut("set_pool", |_, e, pool: i64| {
            e.em().z.pool = pool as u16;
            Ok(())
        });
        methods.add_method_mut("own_pool", |_, e, ()| {
            e.em().z.own_pool = true;
            Ok(())
        });
        methods.add_method_mut("set_shadow_color", |_, e, rgb: Option<u32>| {
            e.em().z.shadow_color = rgb;
            Ok(())
        });
        methods.add_method_mut("burn_parts", |_, e, ()| {
            crate::zombie2::burn_parts(&mut e.em().work().part_rgb);
            Ok(())
        });
        methods.add_method_mut("char_parts", |_, e, ()| {
            crate::zombie2::char_parts(&mut e.em().work().part_rgb);
            Ok(())
        });
        methods.add_method_mut("reset_part_colours", |_, e, ()| {
            e.em().work().part_rgb = [player2::DEFAULT_PART_RGB; 32];
            Ok(())
        });
        // One part's `Poly_rgb`.
        methods.add_method_mut("set_part_rgb", |_, e, (part, rgb): (usize, u32)| {
            if let Some(slot) = e.em().work().part_rgb.get_mut(part) {
                *slot = rgb;
            }
            Ok(())
        });
        methods.add_method_mut("part_rgb", |_, e, part: usize| {
            let rgb = e.em().work().part_rgb.get(part).copied();
            Ok(rgb.unwrap_or(player2::DEFAULT_PART_RGB))
        });
        methods.add_method_mut("model_type", |_, e, ()| Ok(e.em().z.model_type));
        methods.add_method_mut("set_skin", |_, e, skin: i64| {
            e.em().z.skin = skin as u8;
            Ok(())
        });
        methods.add_method_mut(
            "light_flame",
            |_, e, (size, part, x, y, z, group): (u16, u8, i32, i32, i32, Option<u8>)| {
                e.em().light_flame(size, part, [x, y, z], group);
                Ok(())
            },
        );
        // `Esp_kill` with no matrix, and `Esp_kill2`.
        methods.add_method_mut("kill_effects", |_, e, (kind, row): (u8, u8)| {
            e.em().world.effects.kill(kind, row);
            Ok(())
        });
        methods.add_method_mut("kill_effect_group", |_, e, group: u8| {
            e.em().world.effects.kill_group(group);
            Ok(())
        });
        // A part off the skeleton that the script places: its place and its
        // angles as it leaves, then `RotMatrix` of the angles at the place.
        methods.add_method_mut("loose_part", |_, e, part: usize| {
            let (at, angles) = e.em().loose_part(part).unwrap_or_default();
            Ok((at[0], at[1], at[2], angles[0], angles[1], angles[2]))
        });
        methods.add_method_mut(
            "set_loose_part",
            |_, e, (part, x, y, z, rx, ry, rz): (usize, i32, i32, i32, i64, i64, i64)| {
                // Kept where the draw's sums of a part and those under it
                // can't run over.
                let at = [x, y, z].map(|axis| axis.clamp(-LOOSE_REACH, LOOSE_REACH));
                e.em()
                    .set_loose_part(part, at, [rx as i16, ry as i16, rz as i16]);
                Ok(())
            },
        );
        // `Be_flg = 0` on a part: not drawn, not flown, no `Workm` of its own.
        methods.add_method_mut("drop_part", |_, e, part: u8| {
            e.em().drop_part(part);
            Ok(())
        });
        // `Sca_ck_info(point, 0, 1 << nFloor, 0x400)` with no push: whether a
        // record holds the point (`sca::info_hit`).
        methods.add_method_mut("wall_at", |_, e, (x, y, z): (i32, i32, i32)| {
            let em = e.em();
            let (floor, body) = (em.z.floor, em.z.atd.at);
            Ok(em
                .mover
                .tick
                .room
                .sca
                .as_ref()
                .is_some_and(|sca| crate::sca::info_hit(sca, super::MASK, [x, y, z], floor, body)))
        });

        // The work, as `Em_Zombie` uses it.
        methods.add_method_mut("set_kind", |_, e, kind: i64| {
            e.em().work().kind = kind as u16;
            Ok(())
        });
        methods.add_method_mut("set_move_no", |_, e, clip: i64| {
            e.em().work().move_no = clip as u8;
            Ok(())
        });
        methods.add_method_mut("hokan", |_, e, ()| Ok(e.em().work().hokan));
        methods.add_method_mut("set_hokan", |_, e, hokan: i64| {
            e.em().work().hokan = hokan as u8;
            Ok(())
        });
        methods.add_method_mut("neck_flags", |_, e, ()| Ok(e.em().work().neck.flags));
        methods.add_method_mut("set_neck_flags", |_, e, flags: i64| {
            e.em().work().neck.flags = flags as _;
            Ok(())
        });
        methods.add_method_mut("set_lean", |_, e, (lean, yaw): (i64, Option<i64>)| {
            e.em().work().lean = lean as i16;
            e.em().work().lean_yaw = yaw.unwrap_or(0) as i16;
            Ok(())
        });
        methods.add_method_mut("set_sce_flg", |_, e, flags: i64| {
            e.em().work().sce_flg = flags as u16;
            Ok(())
        });
        methods.add_method_mut("sce_free", |_, e, index: usize| {
            let free = e.em().work().sce_free;
            free.get(index)
                .copied()
                .ok_or_else(|| mlua::Error::RuntimeError(format!("no sce_free {index}")))
        });
        methods.add_method_mut("set_sce_free", |_, e, (index, value): (usize, i64)| {
            let free = e.em().work().sce_free.get_mut(index);
            *free.ok_or_else(|| mlua::Error::RuntimeError(format!("no sce_free {index}")))? =
                value as i16;
            Ok(())
        });
        methods.add_method_mut("set_parts0_y", |_, e, scale: i32| {
            e.em().work().set_parts0_y(scale);
            Ok(())
        });
        methods.add_method_mut("hidden_parts", |_, e, ()| Ok(e.em().work().hidden_parts));
        methods.add_method_mut("set_hidden_parts", |_, e, parts: i64| {
            e.em().work().hidden_parts = parts as u32;
            Ok(())
        });
        // The parts' `Be_flg` `0x4000`: posed with the rest, and not drawn.
        methods.add_method_mut("unseen_parts", |_, e, ()| Ok(e.em().work().unseen_parts));
        methods.add_method_mut("set_unseen_parts", |_, e, parts: i64| {
            e.em().work().unseen_parts = parts as u32;
            Ok(())
        });
        // A copy of this tick's pose of a part into its `Workm`, as G2's
        // `FUN_00490060` makes for its claws before an `Esp_call` on them:
        // the draw would only write it after the move. With a point, the copy
        // is moved to it, as the claws' check for a wall moves it.
        methods.add_method_mut(
            "pose_part",
            |_, e, (part, x, y, z): (usize, Option<i32>, Option<i32>, Option<i32>)| {
                let em = e.em();
                let point = [x, y, z].map(Option::unwrap_or_default);
                if let Some(mut matrix) = em.mover.part_matrix(part)
                    && let Some(at) = em.mover.part_point(part, point)
                {
                    matrix.t = at;
                    if em.z.drawn.len() <= part {
                        em.z.drawn.resize(part + 1, None);
                    }
                    em.z.drawn[part] = Some(matrix);
                }
                Ok(())
            },
        );
        // A part the original throws away as a part of its own, just no longer
        // drawn.
        methods.add_method_mut("hide_part", |_, e, part: i64| {
            player2::set_part_flags(e.em().work(), part as u8, 0);
            Ok(())
        });
        // `Sa_parts_allmv`: the part's own vertices and its children's places
        // by its morph's weights, as the model's morph data has them.
        methods.add_method_mut(
            "morph",
            |_, e, (part, weights): (u8, mlua::Variadic<i16>)| {
                let em = e.em();
                let Some(morph) = em.mover.tick.morphs.iter().find(|morph| morph.part == part)
                else {
                    return Ok(());
                };
                let joints = morph.joint_offsets(&weights);
                let work = em.work();
                work.joint_offsets
                    .retain(|(index, _)| joints.iter().all(|(child, _)| child != index));
                work.joint_offsets.extend(joints);
                work.set_morph(part, &weights);
                Ok(())
            },
        );
        // `FUN_004e0070`: every part's place blended by the weights of the
        // morph of `part`, as `morph` does for its children.
        methods.add_method_mut(
            "morph_all",
            |_, e, (part, weights): (u8, mlua::Variadic<i16>)| {
                let em = e.em();
                let Some(morph) = em.mover.tick.morphs.iter().find(|morph| morph.part == part)
                else {
                    return Ok(());
                };
                let joints = morph.all_joint_offsets(&weights);
                let offsets = &mut em.work().joint_offsets;
                offsets.retain(|(index, _)| joints.iter().all(|(child, _)| child != index));
                offsets.extend(joints);
                Ok(())
            },
        );
        // A part's morph weights as the model's data has them.
        methods.add_method_mut("morph_weights", |_, e, part: u8| {
            let em = e.em();
            let weights = em
                .mover
                .tick
                .morphs
                .iter()
                .find(|morph| morph.part == part)
                .map_or_else(Vec::new, |morph| morph.weights.clone());
            Ok(mlua::Variadic::from_iter(weights))
        });
        // Where `pSin_parts_ptr[part]` hangs from its parent: the skeleton's
        // place, or what the work has put in its stead.
        methods.add_method_mut("part_offset", |_, e, part: usize| {
            let em = e.em();
            let [x, y, z] = player2::part_place(
                &em.mover.tick.skeleton.relative,
                &em.mover.work.joint_offsets,
                part,
            )
            .map_or([0; 3], |at| at.map(i32::from));
            Ok((x, y, z))
        });
        // `pSin_parts_ptr[part].Pos`: the place under its parent, which the
        // pose and the draw compose from then on. Part 0's is the clip's,
        // which `Joint_move` writes each frame.
        methods.add_method_mut(
            "set_part_offset",
            |_, e, (part, x, y, z): (usize, i64, i64, i64)| {
                let em = e.em();
                let parts = em.mover.tick.skeleton.relative.len();
                set_part_offset(
                    &mut em.work().joint_offsets,
                    parts,
                    part,
                    [x as i16, y as i16, z as i16],
                )
                .map_err(|error| mlua::Error::RuntimeError(error.to_owned()))
            },
        );

        // The motion, on any of the banks.
        methods.add_method_mut("set_bank", |_, e, index: i64| {
            e.em().work().bank = bank(index)?;
            Ok(())
        });
        methods.add_method_mut(
            "joint_bank",
            |_, e, (index, late, reverse): (i64, i64, Option<bool>)| {
                let em = e.em();
                let bank = bank(index)?;
                Ok(match reverse {
                    Some(reverse) => {
                        em.work().bank = bank;
                        em.mover.joint_move_late_reversed(late as u16, reverse)
                    }
                    None => em.joint(bank, late as u16),
                })
            },
        );
        methods.add_method_mut("spd_bank", |_, e, index: i64| {
            let bank = bank(index)?;
            e.em().spd(bank);
            Ok(())
        });
        methods.add_method_mut("speed_x", |_, e, ()| Ok(e.em().work().spd[0]));
        methods.add_method_mut("set_speed_x", |_, e, x: i64| {
            e.em().work().spd[0] = x as i16;
            Ok(())
        });
        methods.add_method_mut("set_speed_z", |_, e, z: i64| {
            e.em().work().spd[2] = z as i16;
            Ok(())
        });
        methods.add_method_mut("add_speed_xz_at", |_, e, dir: i64| {
            e.em().mover.add_speed_xz_at(dir as u16);
            Ok(())
        });
        methods.add_method_mut("skip_frame", |_, e, ()| {
            e.em().mover.skip_frame();
            Ok(())
        });
        methods.add_method_mut("now_seq", |_, e, ()| Ok(e.em().mover.now_seq()));
        methods.add_method_mut("root_y", |_, e, ()| Ok(e.em().mover.root_y()));
        methods.add_method_mut("foot_position", |_, e, ()| {
            Ok(e.em()
                .mover
                .foot_position()
                .map_or((None, None, None), |[x, y, z]| (Some(x), Some(y), Some(z))))
        });
        methods.add_method_mut(
            "foot_set",
            |_, e, (x, y, z): (Option<i32>, Option<i32>, Option<i32>)| {
                let planted = x.zip(y).zip(z).map(|((x, y), z)| [x, y, z]);
                e.em().mover.foot_set(planted);
                Ok(())
            },
        );
        methods.add_method_mut("null_pos_set", |_, e, turn: i64| {
            e.em().mover.null_pos_set(turn as u16);
            Ok(())
        });
        // `Spl_Scenario`, on the model's own bank.
        methods.add_method_mut("scenario", |_, e, ()| {
            let em = e.em();
            em.work().bank = Bank::Pld;
            em.mover.scenario();
            Ok(())
        });

        // Turning.
        methods.add_method_mut("goto_point", |_, e, (x, z, rate): (i32, i32, i32)| {
            e.em().goto(x, z, rate);
            Ok(())
        });
        // `Goto01_ck`: 0 once within `rate` of `angle`, or the way to turn.
        methods.add_method_mut("turn_to", |_, e, (angle, rate): (i64, i32)| {
            Ok(turn_within(e.em().mover.player.angle, angle as u16, rate))
        });
        methods.add_method_mut("direction_to_player", |_, e, ()| {
            let em = e.em();
            let body = em.mover.player.pos;
            let [x, _, z] = em.world.player;
            Ok(direction_ck(body[0], body[2], x, z))
        });
        // `Dir_pos_ck`.
        methods.add_method_mut("player_within", |_, e, (angle, within): (i64, i32)| {
            Ok(e.em().player_within(angle as u16, within))
        });
        methods.add_method_mut(
            "place_within",
            |_, e, (x, z, angle, within): (i32, i32, i64, i32)| {
                Ok(e.em().place_within([x, z], angle as u16, within))
            },
        );

        // Parts leaving the body.
        methods.add_method_mut(
            "throw_part",
            |_, e, (part, along, up, gravity): (usize, i16, i16, i16)| {
                e.em().throw_part(part, along, up, gravity);
                Ok(())
            },
        );
        methods.add_method_mut("melt_part", |_, e, (part, ticks): (usize, u16)| {
            e.em().melt_part(part, ticks);
            Ok(())
        });
        methods.add_method_mut(
            "blow_part",
            |_, e, (part, dir, speed, up, gravity, rgb, slowing): BlowPartArgs| {
                e.em().blow_part(
                    part,
                    dir as u16,
                    speed.unwrap_or(800),
                    (up.unwrap_or(0), gravity.unwrap_or(10)),
                    rgb,
                    slowing.unwrap_or(100),
                );
                Ok(())
            },
        );
        methods.add_method_mut(
            "fling_part",
            |_, e, (part, dir, along, gravity, rest): (usize, i32, i16, i16, i32)| {
                e.em()
                    .fling_part(part, dir as u16, along, gravity, rest as i16);
                Ok(())
            },
        );
        // Both arms, as `FUN_00458d40` reads them before it starts its clip.
        methods.add_method_mut("keep_arms", |_, e, ()| {
            let em = e.em();
            em.kept_arms = [em.mover.part_matrix(9), em.mover.part_matrix(12)];
            Ok(())
        });
        methods.add_method_mut(
            "throw_kept_arm",
            |_, e, (part, along, up, gravity): (usize, i16, i16, i16)| {
                let em = e.em();
                let kept = em.kept_arms[usize::from(part != 9)];
                em.throw_matrix(part, kept, along, up, gravity);
                Ok(())
            },
        );
        methods.add_method_mut("pull_part", |_, e, (part, behind): (usize, bool)| {
            e.em().start_pull(part, behind);
            Ok(())
        });

        // The player, in a grab.
        methods.add_method_mut("same_floor", |_, e, ()| {
            let em = e.em();
            Ok(em.z.floor == em.world.player_floor)
        });
        methods.add_method_mut("player_id", |_, e, ()| Ok(e.em().world.player_id));
        methods.add_method_mut("gacha", |_, e, ()| Ok(e.em().world.gacha));
        methods.add_method_mut("key_trg", |_, e, ()| Ok(e.em().world.key_trg));
        methods.add_method_mut("key", |_, e, ()| Ok(e.em().world.key));
        methods.add_method_mut("pl_set_damage_cnt", |_, e, value: i64| {
            e.em().world.pl.damage_cnt = value as u8;
            Ok(())
        });
        methods.add_method_mut("pl_set_routine_at", |_, e, (index, value): (i64, i64)| {
            e.em().world.pl.routine[routine_index(index)?] = value as u8;
            Ok(())
        });
        methods.add_method_mut("pl_or_neck_flags", |_, e, bits: i64| {
            e.em().world.pl.neck.flags |= bits as u8;
            Ok(())
        });
        methods.add_method_mut("pl_or_be_flg", |_, e, bits: i64| {
            e.em().world.pl.be_flg |= bits as u32;
            Ok(())
        });
        methods.add_method_mut("pl_clear_be_flg", |_, e, bits: i64| {
            e.em().world.pl.be_flg &= !(bits as u32);
            Ok(())
        });
        methods.add_method_mut("pl_set_timer", |_, e, (index, value): (usize, i64)| {
            let timer = e.em().world.pl.timers.get_mut(index);
            *timer.ok_or_else(|| mlua::Error::RuntimeError(format!("no timer {index}")))? =
                value as u16;
            Ok(())
        });
        // `Set_base_pos`, for the player's hold and for a body a script names.
        methods.add_method_mut("pl_set_base", |_, e, ()| {
            let em = e.em();
            em.world.pl.base = em.mover.set_base_pos();
            Ok(())
        });
        // The hold follows this body's base, which a wall's push moves.
        methods.add_method_mut("pl_follow_base", |_, e, ()| {
            let em = e.em();
            let [x, _, z] = em.mover.work.base;
            em.world.pl.base[0] = x;
            em.world.pl.base[2] = z;
            Ok(())
        });
        methods.add_method_mut("grab_body", |_, e, ()| {
            let em = e.em();
            em.z.grabbed = Some(em.mover.set_base_pos());
            Ok(())
        });
        methods.add_method_mut("let_go", |_, e, ()| {
            e.em().let_go();
            Ok(())
        });

        // The room.
        // `Root_ck`, with the target its caller gives.
        methods.add_method_mut("root_ck", |_, e, (x, z): (i32, i32)| {
            Ok(e.em().root_ck_to([x as i16, z as i16], None))
        });
        methods.add_method_mut("root_ck_area", |_, e, area: i64| {
            Ok(e.em().root_ck_to([0, 0], Some(area as u8)))
        });
        // `Rnd_area`, or -1 in a room without guide areas.
        methods.add_method_mut("rnd_area", |_, e, ()| {
            let em = e.em();
            let count = em.world.guides.len() as i32;
            if count == 0 {
                return Ok(-1);
            }
            Ok(i32::from(em.world.rnd.draw()) % count)
        });
        methods.add_method_mut("area_count", |_, e, ()| Ok(e.em().world.guides.len()));
        methods.add_method_mut("guide_middle", |_, e, area: usize| {
            let guide = e.em().world.guides.get(area);
            let guide = guide.ok_or_else(|| {
                mlua::Error::runtime(format!("the room has no guide area {area}"))
            })?;
            Ok(guide.middle())
        });
        // `Guide_check` at a point: the last guide area holding it, or 0xff.
        methods.add_method_mut("guide_at", |_, e, (x, z): (i32, i32)| {
            let guides = e.em().world.guides;
            Ok(super::guide_check(guides, x as i16, z as i16).unwrap_or(0xFF))
        });
        // `Goto00_ck`: 0 once within `rate`, or the way to turn.
        // `Hit_ck_point4` of the body's place on the view of the cut on screen
        // (`DWORD_00988630`); true when the cut has none.
        methods.add_method_mut("in_cut_view", |_, e, ()| {
            let em = e.em();
            let [x, _, z] = em.mover.player.pos;
            let cut = em.world.shown_cut;
            Ok(em.mover.tick.room.in_view_of_cut(cut, x, z).unwrap_or(true))
        });
        methods.add_method_mut("goto_ck", |_, e, (x, z, rate): (i32, i32, i32)| {
            let body = &*e.em().mover.player;
            let target = direction_ck(body.pos[0], body.pos[2], x, z);
            Ok(turn_within(body.angle, target, rate))
        });
        methods.add_method_mut("add_speed_xyz_at", |_, e, dir: i64| {
            let em = e.em();
            em.mover.add_speed_xz_at(dir as u16);
            let up = i32::from(em.work().spd[1]);
            em.mover.player.pos[1] += up;
            Ok(())
        });
        methods.add_method_mut("player_pos", |_, e, ()| {
            let [x, y, z] = e.em().world.player;
            Ok((x, y, z))
        });
        // `Goto01` and `Goto00` on the player, from where this tick has turned it.
        methods.add_method_mut("player_goto_angle", |_, e, (to, rate): (i64, i32)| {
            let world = &mut *e.em().world;
            let angle = world.player_facing();
            world.turn_player = Some(player2::goto(angle, to as u16, rate));
            Ok(())
        });
        methods.add_method_mut(
            "player_goto_point",
            |_, e, (x, z, rate): (i32, i32, i32)| {
                let world = &mut *e.em().world;
                let angle = world.player_facing();
                let [from_x, _, from_z] = world.player;
                let target = direction_ck(from_x, from_z, x, z);
                world.turn_player = Some(player2::goto(angle, target, rate));
                Ok(())
            },
        );
        methods.add_method_mut("player_floor", |_, e, ()| Ok(e.em().world.player_floor));
        // `Approach` on the player's position.
        methods.add_method_mut("set_player_xz", |_, e, (x, z): (i32, i32)| {
            let world = &mut *e.em().world;
            world.player_moved = true;
            world.player[0] = x;
            world.player[2] = z;
            Ok(())
        });
        methods.add_method_mut("player_approach", |_, e, (x, z, rate): (i32, i32, i32)| {
            let world = &mut *e.em().world;
            let [old_x, _, old_z] = world.player;
            let angle = direction_ck(old_x, old_z, x, z);
            let (dx, dz) = player2::rotate(angle, rate, 0);
            let (new_x, new_z) = (old_x + dx, old_z + dz);
            world.player_moved = true;
            let stays = (new_x - x < 0) == (old_x - x < 0) && (new_z - z < 0) == (old_z - z < 0);
            let (x, z) = if stays { (new_x, new_z) } else { (x, z) };
            world.player[0] = x;
            world.player[2] = z;
            Ok(!stays)
        });
        // `Old_x` and `Old_z`: where the player ended the last tick.
        methods.add_method_mut("player_old", |_, e, ()| {
            let world = &*e.em().world;
            let [x, _, z] = world.pl.old.unwrap_or(world.player);
            Ok((x, z))
        });
        methods.add_method_mut("hypot", |_, e, (dx, dz): (i32, i32)| {
            let _ = e;
            Ok(square_root0(
                dx.wrapping_mul(dx).wrapping_add(dz.wrapping_mul(dz)),
            ))
        });
        methods.add_method_mut("hand", |_, e, hand: usize| {
            let at = super::MRX_HANDS + hand.min(1) * 3;
            let vars = &e.em().z.vars;
            Ok((vars[at], vars[at + 1], vars[at + 2]))
        });
        methods.add_method_mut("player_at_w", |_, e, ()| {
            let world = &*e.em().world;
            Ok(world
                .bodies
                .iter()
                .find(|body| body.slot == PLAYER_BODY)
                .map_or(0, |body| body.atd.at_w))
        });
        methods.add_method_mut("draw_buffer", |_, e, ()| Ok(e.em().world.draw_buffer));
        methods.add_method_mut("room_code", |_, e, ()| Ok(e.em().world.room_code));
        methods.add_method_mut("set_status", |_, e, bits: i64| {
            let world = &mut e.em().world;
            world.status_or |= bits as u32;
            world.status_and_not &= !(bits as u32);
            Ok(())
        });
        methods.add_method_mut("clear_status", |_, e, bits: i64| {
            let world = &mut e.em().world;
            world.status_and_not |= bits as u32;
            world.status_or &= !(bits as u32);
            Ok(())
        });
        // Whether any of `bits` is set in `fg_status`'s first word.
        methods.add_method_mut("status", |_, e, bits: i64| {
            let world = &e.em().world;
            let word = world
                .banks
                .get(usize::from(crate::scd2::host::STATUS_BANK))
                .map_or(0, |words| words[0]);
            // The aim's `0x80` (`pl_mv_05`) is kept on the player.
            let aim = if world.pl.holds_view() { 0x80 } else { 0 };
            Ok((word | world.status_or | aim) & !world.status_and_not & bits as u32 != 0)
        });
        // `Flg_ck` of a flag bank, with what the script changed this tick.
        methods.add_method_mut("flag", |_, e, (bank, index): (u8, u8)| {
            let world = &e.em().world;
            if let Some(&(_, _, op)) = world
                .flag_ops
                .iter()
                .rev()
                .find(|&&(b, i, _)| b == bank && i == index)
            {
                return Ok(op == 1);
            }
            Ok(world.banks.get(usize::from(bank)).is_some_and(|words| {
                words[usize::from(index >> 5) & 7] & (0x8000_0000 >> (index & 31)) != 0
            }))
        });
        methods.add_method_mut("set_flag", |_, e, (bank, index, on): (u8, u8, bool)| {
            e.em().world.flag_ops.push((bank, index, u8::from(on)));
            Ok(())
        });
        // `Cut_change`.
        methods.add_method_mut("cut_change", |_, e, cut: u8| {
            e.em().world.cut = Some(cut);
            Ok(())
        });
        // `BYTE_0098f07b = 1`.
        methods.add_method_mut("cut_load", |_, e, ()| {
            e.em().world.cut_load = true;
            Ok(())
        });
        // Where object `index` of the room (`obj_model_set`) stands.
        methods.add_method_mut("object_pos", |_, e, index: usize| {
            let object = e.em().world.objects.get(index).copied();
            let [x, y, z] = object.unwrap_or_default().pos;
            Ok((x, y, z))
        });
        methods.add_method_mut("cut", |_, e, ()| Ok(e.em().world.camera_cut));
        // A light of the camera's cut in the room's own data, made a point
        // light at a place.
        methods.add_method_mut(
            "light_cut",
            |_,
             e,
             (index, x, y, z, radius, red, green, blue): (
                u8,
                i32,
                i32,
                i32,
                u16,
                u8,
                u8,
                u8,
            )| {
                use crate::scd2::host::LightChange;
                let at = [x, y, z].map(|value| value as i16);
                let pos = (0..3u8).zip(at);
                let pos = pos.map(|(axis, value)| LightChange::Pos { axis, value });
                let changes = pos.chain([
                    LightChange::Point,
                    LightChange::Radius(radius),
                    LightChange::Color([red, green, blue]),
                ]);
                let lights = &mut e.em().world.lights;
                lights.extend(changes.map(|change| (index, change)));
                Ok(())
            },
        );
        // A room object's `Be_flg` zeroed: it's gone (`Om_explosion_set`'s end).
        methods.add_method_mut("hide_object", |_, e, index: usize| {
            e.em().world.hidden_objects.push(index);
            Ok(())
        });
        methods.add_method_mut(
            "set_object_pos",
            |_, e, (index, x, y, z): (usize, i32, i32, i32)| {
                if let Some(object) = e.em().world.objects.get_mut(index) {
                    object.pos = [x, y, z];
                }
                Ok(())
            },
        );
        // An object onto a part's `Workm`, and back into the world.
        methods.add_method_mut("hang_object", |_, e, (index, part): (usize, u8)| {
            e.em().hang_object(index, part);
            Ok(())
        });
        methods.add_method_mut("free_object", |_, e, index: usize| {
            e.em().free_object(index);
            Ok(())
        });
        // `Esp_call` on object `index`'s `Work_m` as the last draw left it, at
        // a vector on it.
        methods.add_method_mut(
            "object_effect",
            |_,
             e,
             (index, kind, row, size, dir, x, y, z): (u8, u8, u8, u16, i64, i16, i16, i16)| {
                let world = &mut e.em().world;
                let Some(object) = world.objects.get(usize::from(index)) else {
                    return Ok(());
                };
                let call = crate::esp2::EsprCall {
                    kind,
                    row,
                    size,
                    dir: dir as i16,
                    at: [x, y, z],
                    rotation: [0; 3],
                    group: 0,
                };
                let on = object.work_m;
                world.effects.call_placed_on_object(call, index, on);
                Ok(())
            },
        );
        // A point given on `part`'s matrix as the last draw left it (`Workm`),
        // in the world (`Rot_add_matrix`'s translation), or nils before the
        // first draw; `part_point` poses the part on this tick's frame instead.
        methods.add_method_mut(
            "drawn_part_point",
            |_, e, (part, x, y, z): (usize, i32, i32, i32)| {
                let matrix = e.em().z.parts.get(part).copied().flatten();
                let Some(matrix) = matrix else {
                    return Ok((None, None, None));
                };
                let at = [x, y, z];
                let [wx, wy, wz] = std::array::from_fn(|row| {
                    let turned: i64 = (0..3)
                        .map(|k| i64::from(matrix.m[row][k]) * i64::from(at[k]))
                        .sum();
                    matrix.t[row].wrapping_add((turned >> 12) as i32)
                });
                Ok((Some(wx), Some(wy), Some(wz)))
            },
        );
        // `Rot_neck` with `Neck_flg`'s 4: `Neck_no` `joint` turns toward
        // `Neck_point` (`+0x170`) rather than the player's head, in yaw and in
        // pitch.
        methods.add_method_mut(
            "rot_neck_point",
            |_, e, (joint, rates, limits, at): (usize, [i32; 2], [i32; 2], [i32; 3])| {
                let em = e.em();
                let from = em.z.parts.get(joint).copied().flatten().map(|m| m.t);
                let angle = em.mover.player.angle as i16;
                em.work().neck.joint = Some(joint as u8);
                em.work().neck.joint_turned = Some([true; 2]);
                em.mover
                    .rot_neck_joint(joint, from, Some(at), angle, rates[0], limits[0]);
                em.mover
                    .rot_neck_joint_pitch(joint, from, at, rates[1], limits[1]);
                Ok(())
            },
        );
        // `Rot_neck_em` on `Neck_no` `joint`, with the joint's rate and limit
        // (its `+0x9C` and `+0xA0`), from where the last draw left it toward
        // the player's head.
        methods.add_method_mut(
            "rot_neck_part",
            |_, e, (joint, rate, limit, folded): (usize, i32, i32, Option<bool>)| {
                let em = e.em();
                let from = em.z.parts.get(joint).copied().flatten().map(|m| m.t);
                let target = em.world.player_neck;
                let angle = em.mover.player.angle as i16;
                em.work().neck.joint = Some(joint as u8);
                em.work().neck.folded = folded == Some(true);
                em.work().neck.joint_turned = Some([true, false]);
                em.mover
                    .rot_neck_joint(joint, from, target, angle, rate, limit);
                Ok(())
            },
        );
        // The alligator's jaws: the roll of parts 6 and 7 on top of their pose.
        methods.add_method_mut("set_jaw", |_, e, (six, seven): (i16, i16)| {
            e.em().work().neck.jaw = [six, seven];
            Ok(())
        });
        // The player's `At_em_flg`: a body touched them this tick.
        methods.add_method_mut("player_touched", |_, e, ()| {
            let pl = &e.em().world.pl;
            Ok(pl.at_em_flg != 0)
        });
        // The player's place, height and all.
        methods.add_method_mut("set_player_pos", |_, e, (x, y, z): (i32, i32, i32)| {
            let world = &mut *e.em().world;
            world.player_moved = true;
            world.player_lifted = true;
            world.player = [x, y, z];
            Ok(())
        });
        // `Key |= raise` and `Key &= ~drop`, which `Player_move` reads after
        // the enemies' moves.
        methods.add_method_mut("force_key", |_, e, (raise, drop): (i64, Option<i64>)| {
            let world = &mut *e.em().world;
            let (raise, drop) = (raise, drop.unwrap_or(0));
            let carried = i64::from(player2::KEY_AIM | player2::KEY_FIRE);
            if (raise | drop) & !carried != 0 || raise & drop != 0 {
                return Err(mlua::Error::RuntimeError(
                    "force_key: only the aim (0x100) and the fire (0x40), each raised or dropped"
                        .to_owned(),
                ));
            }
            let (raise, drop) = (raise as u16, drop as u16);
            world.key_or = (world.key_or | raise) & !drop;
            world.key_clear = (world.key_clear | drop) & !raise;
            world.key = (world.key | raise) & !drop;
            Ok(())
        });
        // `Tama_ck_i` of the weapon in hand, with its `fg_status |= 0x800000`
        // for a count that never runs out.
        methods.add_method_mut("loaded", |_, e, ()| {
            let world = &mut *e.em().world;
            if world.endless {
                world.status_or |= 0x80_0000;
                world.status_and_not &= !0x80_0000;
            }
            Ok(world.loaded)
        });
        // `Xa_play(0, no)`.
        methods.add_method_mut("xa_play", |_, e, no: u8| {
            e.em().world.xa = Some(no);
            Ok(())
        });
        // `DWORD_00988610 = seed`.
        methods.add_method_mut("set_rnd", |_, e, seed: i64| {
            e.em().world.rnd.0 = seed as u16;
            Ok(())
        });
        methods.add_method_mut("set_player_angle", |_, e, angle: i64| {
            e.em().world.turn_player = Some(angle as u16);
            Ok(())
        });
        methods.add_method_mut("room_enemy", |_, e, ()| Ok(*e.em().world.room_enemy));
        methods.add_method_mut("set_room_enemy", |_, e, value: i64| {
            *e.em().world.room_enemy = value as u8;
            Ok(())
        });
        // `Ck_em_id`, of this one's id.
        methods.add_method_mut("same_id", |_, e, ()| Ok(e.em().world.same_id));
        methods.add_method_mut("take_player_floor", |_, e, ()| {
            let em = e.em();
            em.z.floor = em.world.player_floor;
            Ok(())
        });
        methods.add_method_mut("ground", |_, e, ()| Ok(e.em().z.vars[super::DOG_GROUND]));
        methods.add_method_mut("ground_under", |_, e, ()| {
            let em = e.em();
            Ok(em.ground_at(em.mover.player.pos))
        });
        methods.add_method_mut("set_dest", |_, e, (x, z): (i64, i64)| {
            e.em().work().dest = [x as i16, z as i16];
            Ok(())
        });
        methods.add_method_mut("dest", |_, e, ()| {
            let [x, z] = e.em().work().dest;
            Ok((i32::from(x), i32::from(z)))
        });
        methods.add_method_mut(
            "point_within",
            |_, _, (x0, z0, x1, z1, within): (i32, i32, i32, i32, i32)| {
                Ok(point_within([x0, z0], [x1, z1], within))
            },
        );
        methods.add_method_mut("set_body_ofs_x", |_, e, ofs: i16| {
            e.em().z.atd.ofs_x = ofs;
            Ok(())
        });
        methods.add_method_mut("body_ofs_x", |_, e, ()| Ok(e.em().z.atd.ofs_x));
        // `Sca_ck_info` at a point, on this body's floor or on `floor`:
        // whether a record of `mask`, grown by `radius`, holds it, a box by
        // its outline and a triangle, the diamond or the circle by whether
        // the body's `Atd[0]` (`+0x84`) is in it (the ivy's `FUN_00488660`;
        // Mr. X's `FUN_0047dbf0`, which asks on the player's floor).
        methods.add_method_mut(
            "sca_touch",
            |_, e, (x, _y, z, radius, mask, floor): (i32, i32, i32, i32, u16, Option<i32>)| {
                let em = e.em();
                let floor = touch_floor(em.z.floor, floor);
                let [bx, _, bz] = em.z.atd.at;
                Ok(em.mover.tick.room.sca.as_ref().is_some_and(|sca| {
                    crate::sca::info_flags_for(sca, mask, [x, z], [bx, bz], radius, floor) != 0
                }))
            },
        );
        // `Ck_em_id`: the slot of another work in play with `id`, or nil.
        methods.add_method_mut("other_of", |_, e, id: u8| {
            let world = &*e.em().world;
            Ok(world
                .works
                .iter()
                .find(|&&(other, other_id, in_play)| {
                    other != world.slot && other_id == Some(id) && in_play
                })
                .map(|&(other, ..)| other))
        });
        // Its own entity id, `Id`.
        methods.add_method_mut("id", |_, e, ()| {
            let world = &*e.em().world;
            Ok(world
                .works
                .iter()
                .find(|&&(other, ..)| other == world.slot)
                .and_then(|&(_, id, _)| id))
        });
        // `enemy_work[slot]`'s id, in play or not: nil for an empty slot.
        methods.add_method_mut("slot_id", |_, e, slot: usize| {
            let world = &*e.em().world;
            Ok(world
                .works
                .iter()
                .find(|&&(other, ..)| other == slot)
                .and_then(|&(_, id, _)| id))
        });
        // Whether that work is in play: bit 0 of its `Be_flg`, where
        // `0x48a540` tests the whole dword (`*(int *)enemy_work[slot] != 0`).
        methods.add_method_mut("slot_in_play", |_, e, slot: usize| {
            let world = &*e.em().world;
            Ok(world
                .works
                .iter()
                .any(|&(other, _, in_play)| other == slot && in_play))
        });
        // Hang `part` (off the skeleton) on work `slot`'s part `on_part` at
        // (x, y, z) there, as the draw composes it from now on while it's in
        // play.
        methods.add_method_mut(
            "hang_part",
            |_, e, (part, slot, on_part, x, y, z, in_play): (u8, u8, u8, i32, i32, i32, bool)| {
                e.em().z.hung = Some(super::Hung {
                    part,
                    on_slot: slot,
                    on_part,
                    at: [x, y, z],
                    in_play,
                });
                Ok(())
            },
        );
        // A part's place on its parent as the draw scales it
        // (`ko_joint_trans2` for a part with `Be_flg`'s `0x800`, by its
        // parent's `Size_x`, `Size_y` and `Size_z`): 0x1000 is the whole of
        // it. It stays until it is set again.
        methods.add_method_mut(
            "stretch_part",
            |_, e, (part, x, y, z): (u8, i32, i32, i32)| {
                let stretch = &mut e.em().z.stretch;
                stretch.retain(|&(other, _)| other != part);
                if [x, y, z] != [0x1000; 3] {
                    stretch.push((part, [x, y, z]));
                }
                Ok(())
            },
        );
        // Hang `part` (off the skeleton) on this body's own part `on` at
        // (x, y, z) there, unturned: the draw composes it from then on,
        // after the parts hung before it.
        methods.add_method_mut(
            "hang_own_part",
            |_, e, (part, on, x, y, z): (u8, u8, i32, i32, i32)| {
                let hung = &mut e.em().z.own_hung;
                match hung.iter_mut().find(|(other, ..)| *other == part) {
                    Some(entry) => *entry = (part, on, [x, y, z]),
                    None => hung.push((part, on, [x, y, z])),
                }
                Ok(())
            },
        );
        // Where the jaw was when this tick began.
        methods.add_method_mut("jaw", |_, e, ()| {
            let em = e.em();
            Ok((em.z.vars[super::DOG_JAW], em.z.vars[super::DOG_JAW + 1]))
        });
        // `Rot_neck_em`.
        methods.add_method_mut("rot_neck", |_, e, ()| {
            let em = e.em();
            let target = em.world.player_neck;
            let drawn = [2, 3].map(|part| Some(em.z.drawn.get(part).copied().flatten()?.t));
            em.mover.rot_neck_dog(target, drawn);
            Ok(())
        });
        // `Em_seq_sound`.
        methods.add_method_mut("seq_sound", |_, e, ()| {
            let em = e.em();
            let seq = em.mover.now_seq();
            if seq & super::SEQ_SOUND != 0 {
                em.z.sounds.push(((seq >> 28) as u8, em.mover.player.pos));
            }
            Ok(())
        });
        methods.add_method_mut("set_pos", |_, e, (x, y, z): (i32, i32, i32)| {
            e.em().mover.player.pos = [x, y, z];
            Ok(())
        });
        // `Old_x` to `Old_z`: where the body was when the tick began.
        methods.add_method_mut("old_pos", |_, e, ()| {
            let [x, y, z] = e.em().old_pos;
            Ok((x, y, z))
        });
        // `Water_ck`.
        methods.add_method_mut("water_ck", |_, e, (x, z): (i32, i32)| {
            Ok(super::water_ck(&e.em().world.water, x, z))
        });
        // A part's `Workm.t` as the body's script finds it: this tick's pose
        // for most, the last draw's for the ivy (`run_plant`).
        methods.add_method_mut("own_part", |_, e, part: usize| {
            let t = e
                .em()
                .z
                .parts
                .get(part)
                .copied()
                .flatten()
                .map_or([0; 3], |matrix| matrix.t);
            Ok((t[0], t[1], t[2]))
        });
        // `Neck_no`'s turn (`+0x98`). A neck of two joints (the dog's) has
        // one each, and setting it sets both (`Em20_Init` zeroes parts 2 and
        // 3's).
        methods.add_method_mut("neck_turn", |_, e, ()| Ok(e.em().work().neck.turn[0]));
        methods.add_method_mut("set_neck_turn", |_, e, turn: i16| {
            let neck = &mut e.em().work().neck;
            neck.turn[0] = turn;
            if let Some(two) = &mut neck.turn_two {
                *two = turn;
            }
            Ok(())
        });
        // `Goto00_ck` from a point, facing `angle`.
        methods.add_method_mut(
            "goto_ck_at",
            |_, _, (x0, z0, angle, x, z, rate): (i32, i32, i64, i32, i32, i32)| {
                let target = direction_ck(x0, z0, x, z);
                Ok(turn_within(angle as u16 & 0xFFF, target, rate))
            },
        );
        // The ivy a vine grew from (`pEnemy_ptr`), as it stood after its run.
        methods.add_method_mut("has_parent", |_, e, ()| Ok(e.em().world.parent.is_some()));
        // Keep another work as this one's `parent_*`, from the next tick: the
        // giant spider's partner (`+0x240`).
        methods.add_method_mut("set_parent", |_, e, slot: Option<u8>| {
            e.em().z.parent = slot;
            Ok(())
        });
        methods.add_method_mut("parent_var", |_, e, index: usize| {
            Ok(parent(e)?.vars.get(index).copied().unwrap_or(0))
        });
        methods.add_method_mut("parent_pos", |_, e, ()| {
            let [x, y, z] = parent(e)?.pos;
            Ok((x, y, z))
        });
        methods.add_method_mut("parent_angle", |_, e, ()| Ok(parent(e)?.angle));
        // The ivy's `Ground`, which `Game_loop` finds under its body.
        methods.add_method_mut("parent_ground", |_, e, ()| {
            let at = parent(e)?.pos;
            Ok(e.em().ground_at(at))
        });
        methods.add_method_mut("parent_life", |_, e, ()| Ok(parent(e)?.life));
        methods.add_method_mut("parent_kind", |_, e, ()| Ok(parent(e)?.kind));
        methods.add_method_mut("parent_routine", |_, e, index: i64| {
            Ok(parent(e)?.routine[routine_index(index)?])
        });
        // A part's `Workm.t` (`+0x5c`), as the shorts a vine reads of it.
        methods.add_method_mut("parent_part", |_, e, part: usize| {
            let t = parent(e)?
                .parts
                .get(part)
                .copied()
                .flatten()
                .map_or([0; 3], |matrix| matrix.t);
            Ok((t[0] as i16, t[1] as i16, t[2] as i16))
        });
        // A part's own rotation this tick (`+0x68`).
        methods.add_method_mut("parent_part_rot", |_, e, part: usize| {
            let r = parent(e)?.rotations.get(part).copied().unwrap_or([0; 3]);
            Ok((r[0], r[1], r[2]))
        });
        // `Set_enemy_work(id)`: the slot it gave, with `kind` and the fields in
        // `vars` set before the work's first run, or nil.
        methods.add_method_mut(
            "spawn",
            |_, e, (id, kind, vars, be_flg, floor): (u8, u16, mlua::Table, Option<u32>, Option<u8>)| {
                let world = &mut *e.em().world;
                let Some((slot, reused)) = world.set_enemy_work(id) else {
                    return Ok(None);
                };
                let mut fields = Vec::new();
                for pair in vars.pairs::<usize, i32>() {
                    let (index, value) = pair?;
                    if index >= super::VARS {
                        return Err(mlua::Error::RuntimeError(format!("no var {index}")));
                    }
                    fields.push((index, value));
                }
                fields.sort_unstable();
                world.spawns.push(super::Spawn {
                    slot,
                    id,
                    kind,
                    vars: fields,
                    reused,
                    place: None,
                    run_now: false,
                    be_flg: be_flg.unwrap_or(0),
                    floor,
                });
                Ok(Some(slot))
            },
        );
        // The last `spawn`'s place and facing, and fields set as well: its
        // routine then runs on it at once, as `FUN_004732a0` runs `Em_26`.
        methods.add_method_mut(
            "place_spawn",
            |_, e, (x, y, z, angle, vars, run): (i32, i32, i32, i64, mlua::Table, Option<bool>)| {
                let world = &mut *e.em().world;
                let Some(spawn) = world.spawns.last_mut() else {
                    return Err(mlua::Error::RuntimeError("no spawn to place".into()));
                };
                for pair in vars.pairs::<usize, i32>() {
                    let (index, value) = pair?;
                    if index >= super::VARS {
                        return Err(mlua::Error::RuntimeError(format!("no var {index}")));
                    }
                    spawn.vars.retain(|&(other, _)| other != index);
                    spawn.vars.push((index, value));
                }
                spawn.vars.sort_unstable();
                spawn.place = Some(([x, y, z], angle as u16));
                spawn.run_now = run.unwrap_or(true);
                Ok(())
            },
        );
        // `*(undefined4 *)enemy_work[slot] = 0`: take a work out of play, so
        // `Set_enemy_work` finds it dead and gives it back.
        methods.add_method_mut("free_work", |_, e, slot: usize| {
            let world = &mut *e.em().world;
            if let Some(entry) = world.works.iter_mut().find(|entry| entry.0 == slot)
                && entry.2
            {
                entry.2 = false;
                world.freed.push(slot);
            }
            Ok(())
        });
        // A point on `enemy_work[0]`'s part `part`, as its last draw left it:
        // `ApplyMatrixSV` of the point (in shorts) plus the part's place. Nils
        // when there's no such part or no view of the work.
        methods.add_method_mut(
            "work0_point",
            |_, e, (part, x, y, z): (usize, i16, i16, i16)| {
                let world = &*e.em().world;
                let matrix = world
                    .work0
                    .as_ref()
                    .and_then(|work0| work0.parts.get(part).copied().flatten());
                let Some(matrix) = matrix else {
                    return Ok((None, None, None));
                };
                let [x, y, z] = super::point_on(&matrix, [x, y, z]);
                Ok((Some(x), Some(y), Some(z)))
            },
        );
        // `enemy_work[0]`'s `Cdir_y`.
        methods.add_method_mut("work0_angle", |_, e, ()| {
            Ok(e.em().world.work0.as_ref().map(|work0| work0.angle))
        });
        // `enemy_work[0]`'s `Life`.
        methods.add_method_mut("work0_life", |_, e, ()| {
            Ok(e.em().world.work0.as_ref().map(|work0| work0.life))
        });
        // Writes in another work, done when this run is over.
        methods.add_method_mut(
            "set_slot_routines",
            |_, e, (slot, zero, one, two, three): (usize, u8, u8, u8, u8)| {
                e.em().world.slot_writes.push(super::SlotWrite::Routines {
                    slot,
                    routines: [zero, one, two, three],
                });
                Ok(())
            },
        );
        methods.add_method_mut(
            "set_slot_routine",
            |_, e, (slot, index, value): (usize, i64, u8)| {
                let index = routine_index(index)?;
                let write = super::SlotWrite::Routine { slot, index, value };
                e.em().world.slot_writes.push(write);
                Ok(())
            },
        );
        methods.add_method_mut(
            "set_slot_var",
            |_, e, (slot, index, value): (usize, usize, i32)| {
                let write = super::SlotWrite::Var { slot, index, value };
                e.em().world.slot_writes.push(write);
                Ok(())
            },
        );
        methods.add_method_mut(
            "slot_var_bits",
            |_, e, (slot, index, clear, set): (usize, usize, i32, i32)| {
                e.em().world.slot_writes.push(super::SlotWrite::VarBits {
                    slot,
                    index,
                    clear,
                    set,
                });
                Ok(())
            },
        );
        methods.add_method_mut(
            "slot_be_bits",
            |_, e, (slot, clear, set): (usize, i64, i64)| {
                e.em().world.slot_writes.push(super::SlotWrite::BeBits {
                    slot,
                    clear: clear as u32,
                    set: set as u32,
                });
                Ok(())
            },
        );
        // `enemy_work[0]`'s `Pos_x`, `Pos_y` and `Pos_z`.
        methods.add_method_mut("work0_pos", |_, e, ()| {
            let pos = e.em().world.work0.as_ref().map(|work0| work0.pos);
            Ok(match pos {
                Some([x, y, z]) => (Some(x), Some(y), Some(z)),
                None => (None, None, None),
            })
        });
        // `enemy_work[0]`'s `Routine_0` to `Routine_2`, for after this tick.
        methods.add_method_mut(
            "set_work0_routines",
            |_, e, (zero, one, two): (u8, u8, u8)| {
                e.em().world.work0_routines = Some([zero, one, two]);
                Ok(())
            },
        );
        // `ApplyMatrixSV` of a point on the parent's part `part`, as drawn.
        methods.add_method_mut(
            "parent_apply",
            |_, e, (part, x, y, z): (usize, i16, i16, i16)| {
                let matrix = parent(e)?.parts.get(part).copied().flatten();
                let Some(mut matrix) = matrix else {
                    return Ok((0, 0, 0));
                };
                matrix.t = [0; 3];
                let [x, y, z] = crate::esp2::apply_matrix(&matrix, [x, y, z]);
                Ok((x, y, z))
            },
        );
        // `Ck_em_id(work, 0, id, 0)`: how many others in play have `id`.
        methods.add_method_mut("count_of", |_, e, id: u8| {
            let world = &*e.em().world;
            Ok(world
                .works
                .iter()
                .filter(|&&(other, other_id, in_play)| {
                    other != world.slot && other_id == Some(id) && in_play
                })
                .count())
        });
        // `Em10_Die`'s `0x98E9B8 += 1`: one more body among the kills.
        methods.add_method_mut("count_kill", |_, e, ()| {
            let world = &mut e.em().world;
            world.kills = world.kills.wrapping_add(1);
            Ok(())
        });
        // `Kill_enemy_work`: `Be_flg` and the routines go to 0, and the room
        // counts one enemy fewer.
        methods.add_method_mut("kill", |_, e, ()| {
            let em = e.em();
            *em.be_flg = 0;
            em.work().routine = [0; 4];
            em.world.killed = true;
            Ok(())
        });
        // `Rot_neck_em` on `Neck_no` `joint`, facing `angle`, from where the
        // joint was last tick toward the player's head.
        methods.add_method_mut(
            "rot_neck_joint",
            |_, e, (joint, angle, rate, limit): (usize, i64, i32, i32)| {
                let em = e.em();
                let from = em.work().neck.position;
                // Only the yaw is used, which the player's position gives
                // before their neck has one.
                let target = em.world.player_neck.or(Some(em.world.player));
                em.mover
                    .rot_neck_joint(joint, from, target, angle as i16, rate, limit);
                Ok(())
            },
        );
        // Add to a part's own rotation (`+0x68`): it stays until a frame of
        // its clip writes the part again, and a blend eases out of it.
        methods.add_method_mut(
            "turn_part",
            |_, e, (part, x, y, z): (usize, i64, i64, i64)| {
                let by = [x as i16, y as i16, z as i16];
                e.em().mover.player.anim.rotate_joints(vec![(part, by)]);
                Ok(())
            },
        );
        // Every part's `Workm` composed from the root on this tick's pose,
        // as `Em37_trans` does before the draw: whole, whatever the draw
        // scales or hides. `drawn_part_point` reads them from then on.
        methods.add_method_mut("compose_parts", |_, e, ()| {
            let em = e.em();
            em.z.parts = em.mover.posed_parts();
            Ok(())
        });
        // One of this body's boxes (`Atd[which]`), put at a place with a
        // width (`At_w`, `At_d`, `W` and `D`) and a height (`At_h`).
        methods.add_method_mut(
            "set_box",
            |_, e, (which, x, y, z, width, height): (usize, i32, i32, i32, u16, u16)| {
                let body = &mut *e.em().z;
                let placed = Atd {
                    ofs_x: 0,
                    ofs_y: 0,
                    at_w: width,
                    at_h: height,
                    w: width,
                    at: [x, y, z],
                };
                if which == 0 {
                    body.atd = Atd {
                        ofs_x: body.atd.ofs_x,
                        ofs_y: body.atd.ofs_y,
                        ..placed
                    };
                } else {
                    if body.more_atd.len() < which {
                        body.more_atd.resize(which, Atd::default());
                    }
                    body.more_atd[which - 1] = placed;
                }
                Ok(())
            },
        );
        // `Oba_ck_hit(em, &pPl)`: the player's push out of this body's
        // boxes, and whether any touched.
        methods.add_method_mut("push_player", |_, e, ()| Ok(e.em().push_player()));
        // A part's own rotation this tick (`+0x68`).
        methods.add_method_mut("part_rot", |_, e, part: usize| {
            let em = e.em();
            let (clips, keyframes) = em.mover.tick.banks.get(em.mover.work.bank);
            let r = em
                .mover
                .player
                .anim
                .pose_keyframe(clips, keyframes)
                .and_then(|pose| pose.rotations.get(part).copied())
                .unwrap_or([0; 3]);
            Ok((r[0], r[1], r[2]))
        });
        // The same set, which the next `Joint_move`'s blend starts from.
        methods.add_method_mut(
            "set_part_rot",
            |_, e, (part, x, y, z): (usize, i64, i64, i64)| {
                e.em()
                    .mover
                    .set_part_rotation(part, [x, y, z].map(|axis| axis as i16));
                Ok(())
            },
        );
        methods.add_method_mut("partner", |_, e, ()| Ok(e.em().world.partner));
        methods.add_method_mut("l_spl", |_, e, ()| Ok(e.em().world.l_spl));
        methods.add_method_mut("dir_spl", |_, e, ()| Ok(e.em().world.dir_spl));
        // `splayer_work`'s place, or nothing while the partner isn't with the player.
        methods.add_method_mut("splayer_pos", |_, e, ()| {
            let splayer = e.em().world.splayer.as_ref();
            let at = splayer.filter(|s| s.with_player).map(|s| s.pos);
            Ok((at.map(|p| p[0]), at.map(|p| p[1]), at.map(|p| p[2])))
        });
        // `splayer_work`'s place whatever `fg_status` says: an enemy goes on
        // after a partner who stopped following.
        methods.add_method_mut("splayer_work_pos", |_, e, ()| {
            let at = e.em().world.splayer.as_ref().map(|s| s.pos);
            Ok((at.map(|p| p[0]), at.map(|p| p[1]), at.map(|p| p[2])))
        });
        methods.add_method_mut("splayer_damage_cnt", |_, e, ()| {
            Ok(e.em().splayer().damage_cnt)
        });
        methods.add_method_mut("splayer_life", |_, e, ()| Ok(e.em().splayer().life));
        methods.add_method_mut("splayer_floor", |_, e, ()| Ok(e.em().splayer().floor));
        methods.add_method_mut("splayer_at_w", |_, e, ()| Ok(e.em().splayer().at_w));
        methods.add_method_mut("splayer_routine", |_, e, index: i64| {
            Ok(e.em().splayer().routine[routine_index(index)?])
        });
        methods.add_method_mut("cdir_splayer", |_, e, ()| {
            let em = e.em();
            let angle = em.mover.player.angle;
            Ok(em.splayer().cdir_ck(angle))
        });
        methods.add_method_mut("splayer_life_down", |_, e, (down, mode): (i16, u8)| {
            let em = e.em();
            let angle = em.mover.player.angle;
            Ok(em.write_splayer(|s| s.life_down(angle, down, mode)))
        });
        methods.add_method_mut("splayer_set_routine", |_, e, r: (i64, i64, i64, i64)| {
            let routine = [r.0 as u8, r.1 as u8, r.2 as u8, r.3 as u8];
            e.em().write_splayer(|s| s.routine = routine);
            Ok(())
        });
        methods.add_method_mut("splayer_set_damage_cnt", |_, e, value: i64| {
            e.em().write_splayer(|s| s.damage_cnt = value as u8);
            Ok(())
        });
        methods.add_method_mut("splayer_or_be_flg", |_, e, bits: i64| {
            e.em().write_splayer(|s| s.be_flg |= bits as u32);
            Ok(())
        });
        methods.add_method_mut("set_splayer_angle", |_, e, angle: i64| {
            e.em().write_splayer(|s| s.angle = angle as u16);
            Ok(())
        });
        // `FUN_00473100(w, 1, reach)` past its tests: the partner is bitten
        // (`Splayer::bitten`).
        methods.add_method_mut("bite_splayer", |_, e, down: Option<i16>| {
            let em = e.em();
            let hard = em.world.difficulty.hard;
            let down = down.unwrap_or(if hard { 30 } else { 20 });
            let angle = em.mover.player.angle;
            em.write_splayer(|s| s.bitten(angle, down));
            Ok(())
        });
        methods.add_method_mut("enemies", |_, e, ()| Ok(e.em().world.enemies));
        methods.add_method_mut("has_guides", |_, e, ()| Ok(!e.em().world.guides.is_empty()));
        methods.add_method_mut("scene_target", |_, e, ()| {
            let [x, y, z] = e.em().world.scene_target;
            Ok((x, y, z))
        });

        // `Em_21`'s end of the work.
        methods.add_method_mut("line_to_player", |_, e, mask: i64| {
            let em = e.em();
            let from = em.mover.player.pos;
            Ok(!super::sca_ck_line_plan(
                em.world.sca,
                from,
                em.world.player,
                mask as u16,
            ))
        });
        // `FUN_004e2ec0` on `pSca_hit_data`, from where the body stands, and
        // the middle of that record: nothing if `Sca_ck_em` hit none.
        methods.add_method_mut("hit_side", |_, e, ()| {
            let em = e.em();
            let [x, _, z] = em.mover.player.pos;
            Ok(em.z.sca_hit.map(|[left, near, width, depth]| {
                crate::sca::side_across(x, z, [left, near], [width, depth])
            }))
        });
        methods.add_method_mut("hit_middle", |_, e, ()| {
            Ok(match e.em().z.sca_hit {
                Some([left, near, width, depth]) => {
                    (Some(left + (width >> 1)), Some(near + (depth >> 1)))
                }
                None => (None, None),
            })
        });
        methods.add_method_mut("wall_side", |_, e, return_to: i32| {
            Ok(e.em().wall_side(return_to))
        });
        methods.add_method_mut("tilt", |_, e, ()| {
            let [pitch, roll] = e.em().z.tilt;
            Ok((pitch, roll))
        });
        methods.add_method_mut("set_tilt", |_, e, (pitch, roll): (i64, i64)| {
            e.em().z.tilt = [pitch as u16, roll as u16];
            Ok(())
        });
        // `Size`, which the draw scales the body by from then on (`Be_flg`'s
        // 0x800).
        methods.add_method_mut("set_size", |_, e, size: i64| {
            e.em().z.size = Some(size as i16);
            Ok(())
        });
        // `Cdir_x` and `Cdir_z`, which turn the body as it's posed as well as
        // drawn.
        methods.add_method_mut("cdir", |_, e, ()| {
            let [x, z] = e.em().work().tilt;
            Ok((i64::from(x), i64::from(z)))
        });
        methods.add_method_mut("set_cdir", |_, e, (x, z): (i64, i64)| {
            let em = e.em();
            em.work().tilt = [x as i16, z as i16];
            em.z.tilt = [x as u16, z as u16];
            Ok(())
        });
        // `RotMatrix(angle)` then `ApplyMatrixSV` on a point.
        methods.add_method_mut(
            "rot_apply",
            |_, _, (ax, ay, az, x, y, z): (i64, i64, i64, i32, i32, i32)| {
                let m = player2::rot_matrix([ax as i16, ay as i16, az as i16]);
                let [x, y, z] = std::array::from_fn(|row| {
                    let sum = i32::from(m[row][0]) * x
                        + i32::from(m[row][1]) * y
                        + i32::from(m[row][2]) * z;
                    i32::from((sum >> 12) as i16)
                });
                Ok((x, y, z))
            },
        );
        // `RotMatrix(&Super_vector, pSuper)` while `pSuper` is `&Super_matrix`:
        // the surface the body is drawn on.
        methods.add_method_mut("set_super", |_, e, (x, y, z): (i64, i64, i64)| {
            e.em().work().super_matrix = Some(player2::rot_matrix([x as i16, y as i16, z as i16]));
            Ok(())
        });
        methods.add_method_mut("rsin", |_, _, angle: i64| Ok(player2::rsin(angle as i32)));
        methods.add_method_mut("rcos", |_, _, angle: i64| Ok(player2::rcos(angle as i32)));
        methods.add_method_mut("set_shadow", |_, e, (half, half_z): (i32, Option<i32>)| {
            let z = &mut *e.em().z;
            z.shadow_half = Some(half);
            z.shadow_half_z = half_z;
            Ok(())
        });
        // The player's `Ground`, which `Game_loop` finds at the shadow's
        // probe.
        methods.add_method_mut("player_ground", |_, e, ()| {
            let em = e.em();
            let tick = &em.mover.tick;
            Ok(i32::from(player2::kage_ground(
                tick.room.sca.as_ref(),
                tick.objects,
                em.world.pl,
                em.world.player,
            )))
        });
        methods.add_method_mut("direction_from_player", |_, e, ()| {
            let em = e.em();
            let [x, _, z] = em.mover.player.pos;
            let [from_x, _, from_z] = em.world.player;
            Ok(direction_ck(from_x, from_z, x, z))
        });
        methods.add_method_mut("scenario_claire", |_, e, ()| Ok(e.em().world.claire));
        // `FUN_00463070`: every body of this id, but those with `skip` in
        // `flags`, gets `bits` there and two fields cleared.
        methods.add_method_mut(
            "call_kin",
            |_, e, (flags, skip, bits, one, two): (usize, i32, i32, usize, usize)| {
                if flags.max(one).max(two) >= super::VARS {
                    return Err(mlua::Error::RuntimeError(format!("no var {flags}")));
                }
                let em = e.em();
                let call = super::KinCall {
                    flags,
                    skip,
                    bits,
                    clear: [one, two],
                };
                // It hears itself as it calls, before it can change what keeps it out.
                em.z.hear(&call);
                em.world.kin.push(call);
                Ok(())
            },
        );

        // `Esp_call`.
        methods.add_method_mut(
            "effect",
            |_, e, (kind, row, size, dir, part, x, y, z, group): PartEffectArgs| {
                let em = e.em();
                let first = em.effect(kind, row, size, dir as i16, part, [x, y, z]);
                if let (Some(first), Some(group)) = (first, group) {
                    em.world.effects.set_group(first, group);
                }
                Ok(())
            },
        );
        // `Esp_call` on the work's own `M`, which the effect keeps.
        methods.add_method_mut(
            "body_effect",
            |_, e, (kind, row, size, dir, x, y, z): (u8, u8, u16, i64, i32, i32, i32)| {
                let call = super::EffectCall {
                    kind,
                    row,
                    size,
                    dir: dir as i16,
                };
                e.em().effect_on_root(call, [x, y, z]);
                Ok(())
            },
        );
        // `Esp_call` on part `part`'s `Workm` once the routine has written
        // this tick's pose of part `from` over it, moved to `at` if it's given.
        methods.add_method_mut(
            "effect_posed",
            |_, e, (kind, row, size, dir, part, from, x, y, z, at): PosedEffectArgs| {
                let call = super::EffectCall {
                    kind,
                    row,
                    size,
                    dir: dir as i16,
                };
                e.em().effect_posed(call, (part, from), [x, y, z], at);
                Ok(())
            },
        );
        // `Esp_call` on the player's part `part` as the last draw left it
        // (`Work::parts`) at the point (x, y, z) on it: the effect keeps the
        // part, as the original's keeps a pointer to its `Workm`. Nothing
        // without a pose of the part.
        methods.add_method_mut(
            "player_part_effect",
            |_, e, (kind, row, size, dir, part, x, y, z, group): PartEffectArgs| {
                let world = &mut *e.em().world;
                let Some(matrix) = world.pl.parts.get(part).copied().flatten() else {
                    return Ok(());
                };
                let anchor = crate::esp2::Anchor {
                    body: crate::esp2::Body::Player,
                    part: part as u8,
                };
                let point = [x as i16, y as i16, z as i16];
                let first = world
                    .effects
                    .call_on_part(kind, row, size, dir as i16, anchor, matrix, point);
                if let (Some(first), Some(group)) = (first, group) {
                    world.effects.set_group(first, group);
                }
                Ok(())
            },
        );
        methods.add_method_mut(
            "call_effect",
            |_, e, (kind, row, size, dir, x, y, z): (u8, u8, u16, i64, i64, i64, i64)| {
                let at = [x as i16, y as i16, z as i16];
                e.em()
                    .world
                    .effects
                    .call(kind, row, size, dir as i16, at, false);
                Ok(())
            },
        );
    }
}

/// Put `part` of a skeleton of `parts` at `at` under its parent, in place of
/// what the work had there. Part 0 has no place to put, whatever the
/// skeleton: its is the clip's, which `Joint_move` writes each frame. A part
/// the skeleton doesn't have is passed by, and so is one past 255, which the
/// work has no room for.
fn set_part_offset(
    own: &mut Vec<(u8, [i16; 3])>,
    parts: usize,
    part: usize,
    at: [i16; 3],
) -> Result<(), &'static str> {
    if part == 0 {
        return Err("part 0's place is the clip's");
    }
    let Some(part) = u8::try_from(part).ok().filter(|_| part < parts) else {
        return Ok(());
    };
    match own.iter_mut().find(|(index, _)| *index == part) {
        Some((_, place)) => *place = at,
        None => own.push((part, at)),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `FUN_004b25a0`'s root rounds 700 and 701 down to 698, so the vines'
    /// 700 reaches them; 703 is out.
    #[test]
    fn point_within_takes_square_root0s_rounded_root() {
        assert_eq!(crate::sca::square_root0(700 * 700), 698);
        assert!(point_within([0, 0], [700, 0], 700));
        assert!(point_within([0, 0], [0, -701], 700));
        assert!(!point_within([0, 0], [703, 0], 700));
        assert!(!point_within([5, 5], [5, 5], 0));
    }

    /// `FUN_004654f0`'s look from inside room 203's box finds its top over the
    /// point; without the box, and beside it, there's only the floor.
    #[test]
    fn sca_hit_finds_an_objects_top() {
        use crate::objects::tests::{BOX_AT_Z, BOX_Z, box_203};
        let objects = [box_203(BOX_Z)];
        let inside = [-18673, -1000, BOX_AT_Z];
        assert_eq!(sca_hit(None, &objects, inside, 0x600).0, -1800);
        assert_eq!(sca_hit(None, &[], inside, 0x600).0, 0);
        let beside = [-18673 + 601, -1000, BOX_AT_Z];
        assert_eq!(sca_hit(None, &objects, beside, 0x600).0, 0);
    }

    /// Room 201's pillar, the one circle a giant spider's masks find: listed
    /// by the point asked, it counts by where the body's `Atd[0]` is.
    #[test]
    fn sca_ck_info_counts_a_circle_by_the_body() {
        let sca = crate::state::Sca {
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
        };
        let middle = [-19629, -21519];
        // Inside the outline grown by 800, and off the grown circle.
        let corner = [-21200, -23090];
        let ask = |point, body| sca_ck_info(&sca, point, body, 0, 0x400, 800);
        assert_eq!(ask(corner, middle), (1, vec![1]));
        assert_eq!(ask(middle, corner), (0, vec![1]));
        assert_eq!(ask([-19629, -10000], middle), (0, vec![]));
    }

    /// The names a source registers through `add_method`, `add_function` or
    /// their `_mut` forms, in order.
    fn registered_names(source: &str) -> Vec<&str> {
        let mut names = Vec::new();
        for (at, _) in source.match_indices(".add_") {
            let rest = &source[at + ".add_".len()..];
            let kind_len = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            if !matches!(
                &rest[..kind_len],
                "method" | "method_mut" | "function" | "function_mut"
            ) {
                continue;
            }
            let Some(args) = rest[kind_len..].strip_prefix('(') else {
                continue;
            };
            let Some(quoted) = args.trim_start().strip_prefix('"') else {
                continue;
            };
            if let Some(end) = quoted.find('"') {
                names.push(&quoted[..end]);
            }
        }
        names
    }

    fn repeated_names<'a>(names: &[&'a str]) -> Vec<&'a str> {
        let mut seen = std::collections::HashSet::new();
        names
            .iter()
            .copied()
            .filter(|name| !seen.insert(*name))
            .collect()
    }

    /// mlua keeps the last of two methods registered under one name, so a
    /// second registration silently replaces the first for every script.
    #[test]
    fn no_enemy_script_method_is_registered_twice() {
        for (file, source) in [
            ("src/zombie2/script.rs", include_str!("script.rs")),
            ("src/enemy/lua.rs", include_str!("../enemy/lua.rs")),
        ] {
            // The tests' own samples below aren't registrations.
            let code = source.split("#[cfg(test)]").next().unwrap_or(source);
            let names = registered_names(code);
            assert!(
                names.len() > 100,
                "{file}: only {} names found",
                names.len()
            );
            assert_eq!(repeated_names(&names), Vec::<&str>::new(), "{file}");
        }
    }

    #[test]
    fn the_registration_scan_finds_a_repeated_name() {
        let source = r#"
            methods.add_method_mut("pos", |_, e, ()| Ok(()));
            methods.add_method(
                "part_point",
                |_, e, ()| Ok(()),
            );
            methods.add_function("pos", |_, ()| Ok(()));
            methods.add_meta_method(MetaMethod::ToString, |_, e, ()| Ok(()));
        "#;
        let names = registered_names(source);
        assert_eq!(names, ["pos", "part_point", "pos"]);
        assert_eq!(repeated_names(&names), ["pos"]);
    }

    /// `script` under the `require` that hands it `lib/spurt.lua`, as the
    /// pack's loader does.
    fn with_spurt(script: &str) -> String {
        format!(
            "local function require(name)
                 assert(name == '/lib/spurt')
                 return (function()
                     {}
                 end)()
             end
             {script}",
            include_str!("../../games/re2/lib/spurt.lua")
        )
    }

    const SCRIPTS: [&str; 16] = [
        include_str!("../../games/re2/enemy/20/enemy.lua"),
        include_str!("../../games/re2/enemy/21/enemy.lua"),
        include_str!("../../games/re2/enemy/23/enemy.lua"),
        include_str!("../../games/re2/enemy/25/enemy.lua"),
        include_str!("../../games/re2/enemy/26/enemy.lua"),
        include_str!("../../games/re2/enemy/27/enemy.lua"),
        include_str!("../../games/re2/enemy/28/enemy.lua"),
        include_str!("../../games/re2/enemy/29/enemy.lua"),
        include_str!("../../games/re2/enemy/2a/enemy.lua"),
        include_str!("../../games/re2/enemy/2d/enemy.lua"),
        include_str!("../../games/re2/enemy/2f/enemy.lua"),
        include_str!("../../games/re2/enemy/34/enemy.lua"),
        include_str!("../../games/re2/lib/ivy.lua"),
        include_str!("../../games/re2/lib/spurt.lua"),
        include_str!("../../games/re2/lib/licker.lua"),
        include_str!("../../games/re2/lib/zombie.lua"),
    ];

    /// Each licker's variant names every clip `lib/licker.lua` asks it for,
    /// and a life for each of the sixteen draws.
    #[test]
    fn each_licker_id_runs_the_shared_driver() {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        let library = include_str!("../../games/re2/lib/licker.lua");
        let mut names: Vec<&str> = library
            .split("V.clips.")
            .skip(1)
            .map(|rest| {
                rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .next()
                    .unwrap()
            })
            .collect();
        names.sort_unstable();
        names.dedup();
        for script in [
            include_str!("../../games/re2/enemy/22/enemy.lua"),
            include_str!("../../games/re2/enemy/24/enemy.lua"),
        ] {
            lua.globals().set("NAMES", names.clone()).unwrap();
            let ok: bool = lua
                .load(format!(
                    "local variant
                     local function require(name)
                         assert(name == '/lib/licker')
                         return {{ run = function(e, v) variant = v end }}
                     end
                     {script}
                     update(nil)
                     for _, name in ipairs(NAMES) do
                         assert(variant.clips[name], name)
                     end
                     for i = 0, 15 do
                         assert(variant.life[i] and variant.life_easy[i])
                     end
                     return variant.starts[0] ~= nil and variant.blood ~= nil
                         and variant.init_late ~= nil"
                ))
                .eval()
                .unwrap();
            assert!(ok);
        }
    }

    /// A stand-in for the licker's work, enough for `lib/licker.lua`'s init,
    /// the scripted drop (`Routine_1` 0x10) and `listen` (0x0E); any other
    /// call does nothing. A clip ends on its `CLIP_LEN`th step, `Rnd` gives
    /// `RND`, `Direction_ck` gives `DIR`, `Super_vector` doesn't turn, and
    /// `SEES` has the player touch it. `tick()` runs one `update`.
    const LICKER_STUB: &str = "
        w = { r = { [0] = 0, 0, 0, 0 }, vars = {}, be = 0, kind = KIND,
            pos = { 32000, -5700, 32000 }, spd = { 0, 0, 0 }, angle = 1024,
            move_no = -1, move_cnt = 0, frame = 0, flags = 0, sce = 0, life = 0,
            supers = {}, init_supers = 0, spxz = 0, clips = {}, atd = 0 }
        e = setmetatable({}, { __index = function() return function() end end })
        function e:routine(i) return w.r[i] end
        function e:set_routine(i, v) w.r[i] = v end
        function e:routines(a, b, c, d) w.r = { [0] = a, b, c, d } end
        function e:go(one) w.r = { [0] = 1, one, 0, 0 } end
        function e:step(ended) if ended then w.r[2] = w.r[2] + 1 end end
        function e:var(i) return w.vars[i] or 0 end
        function e:set_var(i, v) w.vars[i] = v end
        function e:be_flg() return w.be end
        function e:set_be_flg(v) w.be = v end
        function e:kind() return w.kind end
        function e:set_kind(v) w.kind = v end
        function e:flags() return w.flags end
        function e:set_flags(v) w.flags = v end
        function e:sce_free() return w.sce end
        function e:set_sce_free(_, v) w.sce = v end
        function e:easy() return false end
        function e:common_a4() return false end
        function e:rnd() return RND end
        function e:set_life(v) w.life = v end
        function e:move_no() return w.move_no end
        function e:set_move_no(v) w.move_no = v end
        function e:set_move_cnt(v) w.move_cnt = v end
        function e:clip(n, c) w.move_no = n; w.move_cnt = c; w.frame = 0; w.clips[#w.clips + 1] = n end
        function e:joint()
            w.frame = w.frame + 1
            w.move_cnt = w.move_cnt + 1
            return w.frame >= CLIP_LEN
        end
        function e:add_speed_xz() w.spxz = w.spxz + 1 end
        function e:speed() return w.spd[1], w.spd[2], w.spd[3] end
        function e:set_speed(x, y, z) w.spd = { x, y, z } end
        function e:pos() return w.pos[1], w.pos[2], w.pos[3] end
        function e:add_pos(x, y, z) w.pos = { w.pos[1] + x, w.pos[2] + y, w.pos[3] + z } end
        function e:set_pos_y(y) w.pos[2] = y end
        function e:angle() return w.angle end
        function e:set_angle(v) w.angle = v end
        function e:super_add(x, y, z) w.supers[#w.supers + 1] = { x, y, z } end
        function e:super_rotate(_, x, y, z) return x, y, z end
        function e:direction() return DIR end
        function e:init_super() w.init_supers = w.init_supers + 1 end
        function e:set_atd() w.atd = w.atd + 1 end
        function e:weapon() return 2 end
        function e:player_life() return 200 end
        function e:pl_timer() return 0 end
        function e:touching() return SEES end
        function e:noise() return 0 end
        function e:distance() return 20000 end
        function e:pl_routine() return 0 end
        function tick() LICKER.run(e, VARIANT) end
    ";

    /// Runs `body` against [`LICKER_STUB`] with room 204's scene licker
    /// (`Type` 0x4510, `KIND`), after `setup`.
    fn run_licker(setup: &str, body: &str) {
        let script = include_str!("../../games/re2/enemy/22/enemy.lua");
        run_licker_of(script, setup, body);
    }

    /// [`run_licker`] with either licker's enemy script.
    fn run_licker_of(script: &str, setup: &str, body: &str) {
        let (lua, budget) = crate::lua::new_sandboxed_state().unwrap();
        budget.begin();
        let licker: mlua::Table = lua
            .load(include_str!("../../games/re2/lib/licker.lua"))
            .eval()
            .unwrap();
        lua.globals().set("LICKER", licker).unwrap();
        lua.load(format!(
            "local function require() return {{ run = function(e, v) VARIANT = v end }} end
             {script}
             update(nil)
             KIND = 0x4510 RND = 2 CLIP_LEN = 1000 DIR = 0x350 SEES = false
             {setup}
             {LICKER_STUB}"
        ))
        .exec()
        .unwrap();
        budget.begin();
        lua.load(body).exec().unwrap();
    }

    /// Thrown on its back and alive, a licker gets up on its own form's clip
    /// once `Timer0` runs out: 0x16 in `Em_22`'s case 0x1B (`0x467a59`), 0x10
    /// in `Em_24`'s copy (`FUN_0046e600`, `0x46e759`).
    #[test]
    fn each_licker_gets_up_from_its_back_on_its_own_clip() {
        for (script, clip) in [
            (include_str!("../../games/re2/enemy/22/enemy.lua"), 0x16),
            (include_str!("../../games/re2/enemy/24/enemy.lua"), 0x10),
        ] {
            run_licker_of(
                script,
                "",
                &format!(
                    "tick()
                     w.r = {{ [0] = 2, 0xFF, 0, 2 }}
                     w.vars[11] = 1
                     function e:damage_no() return 3 end
                     function e:life() return 10 end
                     tick()
                     assert(w.move_no == {clip} and w.r[3] == 3, w.move_no .. ' ' .. w.r[3])"
                ),
            );
        }
    }

    /// The slash's hit (`switchD_004651fd::caseD_9`, 0x463db0): its blood
    /// is part 13's `Workm.t` as the last draw left it, 200 lower, with no
    /// turn of the part's (#648).
    #[test]
    fn the_slash_bleeds_200_below_part_13() {
        run_licker(
            "",
            "tick()
             w.r = { [0] = 1, 9, 2, 1 }
             function e:own_part(p) if p == 13 then return -16387, -134, -8989 end end
             function e:part_point() return 0, 0, 0 end
             function e:call_effect(...) w.fx = { ... } end
             function e:pl_damage_cnt() return 0 end
             function e:turn_to_player() return 0 end
             function e:distance() return 0x800 end
             function e:pl_life_down() return 0 end
             tick()
             assert(w.fx, 'no blood')
             local fx = w.fx
             assert(fx[1] == 0 and fx[2] == 0 and fx[3] == 0x2400 and fx[4] == 0)
             assert(fx[5] == -16387 and fx[6] == 66 and fx[7] == -8989,
                 fx[5] .. ' ' .. fx[6] .. ' ' .. fx[7])",
        );
    }

    /// `Em22_Init` (0x464B50): a scripted `Type` takes `BYTE_00527c80`, so
    /// 0x4510 starts in `Routine_1` 0x10, turned onto the ceiling (surface 5),
    /// with its life drawn from `Em22_Life`.
    #[test]
    fn a_scripted_ceiling_licker_starts_in_0x10() {
        run_licker(
            "",
            "tick()
             assert(w.r[0] == 1 and w.r[1] == 0x10 and w.r[2] == 0 and w.r[3] == 0)
             assert(#w.supers == 1 and w.supers[1][1] == 0x800 and w.supers[1][2] == 0x800
                 and w.supers[1][3] == 0)
             assert(w.life == VARIANT.life[2], w.life)",
        );
    }

    /// HARD (0x464CCA): `Em22_Init` adds half the drawn life again, rounded
    /// toward 0.
    #[test]
    fn a_hard_licker_has_half_its_life_again() {
        run_licker(
            "",
            "function e:hard_mode() return true end
             function e:life() return w.life end
             tick()
             assert(VARIANT.life[2] == 81 and w.life == 121, w.life)",
        );
    }

    /// HARD's half is of the life after `fg_common` 0xA4's cut: 10 for
    /// `Em_22` (0x464CC2), 30 for `Em_24` (0x46D069), and a half rounds
    /// toward 0.
    #[test]
    fn a_hard_lickers_half_comes_after_the_0xa4_cut() {
        for (script, cut) in [
            (include_str!("../../games/re2/enemy/22/enemy.lua"), 10),
            (include_str!("../../games/re2/enemy/24/enemy.lua"), 30),
        ] {
            let (lua, budget) = crate::lua::new_sandboxed_state().unwrap();
            budget.begin();
            let licker: mlua::Table = lua
                .load(include_str!("../../games/re2/lib/licker.lua"))
                .eval()
                .unwrap();
            lua.globals().set("LICKER", licker).unwrap();
            let life: i64 = lua
                .load(format!(
                    "local function require() return {{ run = function(e, v) VARIANT = v end }} end
                     {script}
                     update(nil)
                     KIND = 0 RND = 2 CLIP_LEN = 1000 DIR = 0 SEES = false
                     {LICKER_STUB}
                     function e:hard_mode() return true end
                     function e:common_a4() return true end
                     function e:life() return w.life end
                     tick()
                     return w.life"
                ))
                .eval()
                .unwrap();
            let drawn = lua.load("return VARIANT.life[2]").eval::<i64>().unwrap() - cut;
            assert_eq!(life, drawn + drawn / 2, "cut {cut}");
        }
    }

    /// HARD's tongue takes 0x23 for 0x19 (0x463D54), at `Routine_3` 0x13,
    /// inside `TONGUE_REACH`.
    #[test]
    fn a_hard_lickers_tongue_takes_more() {
        for (hard, down) in [(false, 0x19), (true, 0x23)] {
            run_licker(
                "",
                &format!(
                    "tick()
                     w.downs = {{}}
                     function e:hard_mode() return {hard} end
                     function e:pl_life_down(down) w.downs[#w.downs + 1] = down return 0 end
                     function e:pl_damage_cnt() return 0 end
                     function e:turn_to_player() return 0 end
                     function e:distance() return 0x800 end
                     function e:move_cnt() return w.move_cnt end
                     w.r = {{ [0] = 1, 8, 2, 0x12 }}
                     w.vars = {{}}
                     tick()
                     assert(#w.downs == 1 and w.downs[1] == {down}, tostring(w.downs[1]))"
                ),
            );
        }
    }

    /// HARD's hits on the player: the slash takes 0x19 for 0xF (0x463F55),
    /// and the jump's bite 0x78 over 0x82 life, else 100, for 100 over 0x6E,
    /// else 0x50 (0x465F58).
    #[test]
    fn a_hard_lickers_slash_and_bite_take_more() {
        for (hard, life, slash, bite) in [
            (false, 200, 0xF, 100),
            (false, 0x6E, 0xF, 0x50),
            (true, 0x83, 0x19, 0x78),
            (true, 0x82, 0x19, 100),
        ] {
            run_licker(
                "",
                &format!(
                    "tick()
                     w.downs = {{}}
                     function e:hard_mode() return {hard} end
                     function e:player_life() return {life} end
                     function e:pl_life_down(down) w.downs[#w.downs + 1] = down return 0 end
                     function e:own_part() return 0, 0, 0 end
                     function e:pl_damage_cnt() return 0 end
                     function e:turn_to_player() return 0 end
                     function e:angle_to_player() return 0 end
                     function e:move_cnt() return w.move_cnt end
                     function e:distance() return 0x800 end
                     w.r = {{ [0] = 1, 9, 2, 1 }}
                     tick()
                     assert(w.downs[1] == {slash}, tostring(w.downs[1]))
                     w.r = {{ [0] = 1, 0xA, 5, 0 }}
                     w.move_no = VARIANT.clips.flight w.move_cnt = 0xA w.frame = 0
                     w.vars = {{}}
                     tick()
                     assert(w.downs[2] == {bite}, tostring(w.downs[2]))"
                ),
            );
        }
    }

    /// The bite's blood (`FUN_00466100`) is turned about the player by their
    /// own `Timer0 << 0xb` (`0x98A048`, read at 0x466187): what their last
    /// routine left there, and the side of a killing bite, which writes it
    /// (0x465FED).
    #[test]
    fn the_bites_blood_turns_by_the_players_timer0() {
        for (timer0, life, behind, turn) in [
            (8, 200, false, 0),
            (9, 200, false, 0x800),
            (9, 200, true, 0x800),
            (9, -5, false, 0),
            (8, -5, true, 0x800),
        ] {
            run_licker(
                "",
                &format!(
                    "tick()
                     w.pl_timers = {{ [0] = {timer0} }}
                     function e:pl_timer(i) return w.pl_timers[i] end
                     function e:pl_set_timer(i, v) w.pl_timers[i] = v end
                     function e:player_life() return {life} end
                     function e:cdir_player() return {behind} end
                     function e:pl_life_down() return 0 end
                     function e:pl_damage_cnt() return 0 end
                     function e:angle_to_player() return 0 end
                     function e:move_cnt() return w.move_cnt end
                     function e:distance() return 0x800 end
                     function e:rotate(turn) w.turn = turn return 0, 0 end
                     w.r = {{ [0] = 1, 0xA, 5, 0 }}
                     w.move_no = VARIANT.clips.flight w.move_cnt = 0xA w.frame = 0
                     w.vars = {{}}
                     tick()
                     assert(w.turn == {turn}, tostring(w.turn))"
                ),
            );
        }
    }

    /// 0x10's `Routine_2` 0 (0x466B00): clip 3 by `Mot_play2_spxz` on the
    /// ceiling until `Sce_free0`, with the script's bit kept.
    #[test]
    fn it_waits_on_the_ceiling_until_sce_free0() {
        run_licker(
            "",
            "for _ = 1, 21 do tick() end
             assert(w.r[1] == 0x10 and w.r[2] == 0)
             assert(w.move_no == 3 and w.spxz == 20)
             assert(w.kind == 0x4510)
             assert(w.pos[2] == -5700)",
        );
    }

    /// The first `member_set(23, 1)` lets it go: `Type` loses 0x4000,
    /// `Sce_free0` is cleared and `Spd_y` starts at 0; the next tick it falls
    /// by 0x48 on clip 0x12 (0x466B45).
    #[test]
    fn the_first_word_lets_it_go() {
        run_licker(
            "",
            "tick() tick()
             w.sce = 1
             tick()
             assert(w.r[2] == 1 and w.kind == 0x0510 and w.sce == 0 and w.spd[2] == 0)
             tick()
             assert(w.spd[2] == 0x48 and w.pos[2] == -5700 + 0x48 and w.move_no == 0x12)",
        );
    }

    /// Clip 0x12's end moves it to `Routine_2` 2 (0x466B67): up by 0xA8C,
    /// turned to `(Direction_ck + 0x100) & 0xC00`, `Em_init_super`, clip
    /// 0x13, and on through state 3's fall to the landing (0x466BE3), all in
    /// one tick: from -3108 after eight falls to 240 and state 4.
    #[test]
    fn it_turns_over_and_lands_in_one_tick() {
        run_licker(
            "CLIP_LEN = 8",
            "tick() w.sce = 1 tick()
             for _ = 1, 8 do tick() end
             assert(w.r[2] == 2 and w.pos[2] == -3108, w.pos[2])
             local supers = w.init_supers
             tick()
             assert(w.pos[2] == 240, w.pos[2])
             assert(w.angle == (0x350 + 0x100) & 0xC00)
             assert(w.init_supers == supers + 1)
             assert(w.clips[#w.clips] == 0x13)
             assert(w.vars[5] == 3 and w.be & 8 == 0 and w.move_no == 0 and w.r[2] == 4)",
        );
    }

    /// State 4 (0x466C55) holds it on the floor through clip 0x13; state 5
    /// (0x466C75) stands up on clip 3 with `FLAG_UP` and gun area 4, and
    /// waits there for the second word.
    #[test]
    fn it_stands_at_0_until_clip_0x13_ends_then_waits_for_the_second_word() {
        run_licker(
            "CLIP_LEN = 8",
            "tick() w.sce = 1 tick()
             for _ = 1, 9 do tick() end
             assert(w.r[2] == 4)
             for _ = 1, 7 do tick() assert(w.pos[2] == 0 and w.r[2] == 4) end
             tick()
             assert(w.r[2] == 5)
             for _ = 1, 10 do tick() end
             assert(w.r[1] == 0x10 and w.r[2] == 5)
             assert(w.flags & 2 ~= 0 and w.vars[5] == 4)",
        );
    }

    /// The second word, in state 5, writes 0x0E01 over the routines and
    /// leaves `Sce_free0` set.
    #[test]
    fn the_second_word_sends_it_to_listen_and_keeps_sce_free0() {
        run_licker(
            "CLIP_LEN = 8",
            "tick() w.sce = 1 tick()
             for _ = 1, 18 do tick() end
             assert(w.r[2] == 5)
             w.sce = 1
             tick()
             assert(w.r[0] == 1 and w.r[1] == 0xE and w.r[2] == 0 and w.r[3] == 0)
             assert(w.sce == 1)",
        );
    }

    /// `Routine_1` 0x0E (0x464130) counts `Routine_3` every tick and, past
    /// 10, hands over to 0x0F when it spots the player; if it doesn't, the
    /// second clip's end goes to 4, and the shared count (0x4641BF) still
    /// runs after it.
    #[test]
    fn listen_hands_over_to_decide_after_eleven_ticks_when_it_spots() {
        let listen = "w.r = { [0] = 1, 0xE, 0, 0 }";
        run_licker(
            "SEES = true",
            &format!(
                "tick() {listen}
                 for i = 1, 10 do tick() assert(w.r[1] == 0xE and w.r[3] == i) end
                 tick()
                 assert(w.r[1] == 0xF and w.r[2] == 0 and w.r[3] == 0)"
            ),
        );
        run_licker(
            "CLIP_LEN = 3",
            &format!(
                "tick() {listen}
                 for _ = 1, 5 do tick() end
                 assert(w.r[1] == 0xE and w.r[2] == 2)
                 tick()
                 assert(w.r[1] == 4 and w.r[2] == 0 and w.r[3] == 1)"
            ),
        );
    }

    /// A stand-in for the work, enough for `enemy/25/enemy.lua`'s init and
    /// floor states: `Rnd` gives `DRAWS` in turn. By default the player is
    /// far away, half a turn round, and no clip ends; `DIST`, `TARGET`,
    /// `CLIP_LEN` and `NOISE` change that. `Goto00_ck` gives `rate` the way to
    /// the player's angle, `TARGET`, or 0 within `rate` of it. `ROUTINES` and
    /// `VARS` start it past its init, `DAMAGE_NO` and `D_LIFE` are the last
    /// hit's, `WATER_LEVEL` is `Water_ck`'s, and a clip's end shows `SEQ_END`.
    /// For the ceiling and the walls, `Sca_ck_info` with mask 0x400 gives
    /// `SCA_FLAGS` and `SCA_LIST`, every record faces `SCA_SIDE` with its
    /// sides' edges at `EDGES`, and nothing else is a spider. `POS` places it.
    const SPIDER_STUB: &str = "
        local draws, drawn = DRAWS, 0
        local dist, target, clip_len = DIST or 20000, TARGET or 0x800, CLIP_LEN or 1000
        local w = { r = ROUTINES or { [0] = 0, 0, 0, 0 }, vars = VARS or {},
            timers = { [0] = 0, 0, 0 }, bloods = 0, blown = 0, died = 0, y = 0, life = 0,
            be = 1, kind = KIND, angle = 0, spd = { 0, 0, 0 }, moved = 0,
            clips = {}, frame = 0, add_dir = -1, pl = { [0] = 1, 0, 0, 0 },
            pl_life = PL_LIFE or 200, pl_dc = 0, sounds = {}, effect = { -1, -1 },
            rotated = { -1, -1 }, cdir = { 0, 0 }, pos = POS or { 0, 0, 0 }, room_enemy = 0 }
        local edges = EDGES or { [0] = 0, 0, 0, 0 }
        local function way(rate)
            local d = (target - w.angle) & 0xFFF
            if d > 0x800 then d = d - 0x1000 end
            if d >= -rate and d <= rate then return 0, d end
            return d < 0 and -rate or rate, d
        end
        local e = {}
        function e:routine(i) return w.r[i] end
        function e:set_routine(i, v) w.r[i] = v end
        function e:routines(a, b, c, d) w.r = { [0] = a, b, c, d } end
        function e:var(i) return w.vars[i] or 0 end
        function e:set_var(i, v) w.vars[i] = v end
        function e:timer(i) return w.timers[i] end
        function e:set_timer(i, v) w.timers[i] = v & 0xFFFF end
        function e:rnd() drawn = drawn + 1; return draws[drawn] end
        function e:be_flg() return w.be end
        function e:set_be_flg(v) w.be = v end
        function e:kind() return w.kind end
        function e:easy() return false end
        function e:set_life(v) w.life = v end
        function e:hard_mode() return HARD or false end
        function e:clip(n) w.clips[#w.clips + 1] = n; w.frame = 0 end
        function e:joint() w.frame = w.frame + 1; return w.frame >= clip_len end
        function e:angle() return w.angle end
        function e:set_angle(v) w.angle = v end
        function e:speed() return w.spd[1], w.spd[2], w.spd[3] end
        function e:set_speed(x, y, z) w.spd = { x, y, z } end
        function e:set_speed_x(x) w.spd[1] = x end
        function e:add_speed_xz_at(dir) w.moved = w.moved + 1; w.add_dir = dir end
        function e:distance() return dist end
        function e:l_spl() return L_SPL or 0 end
        function e:splayer_damage_cnt() return SPLAYER_DC or 0 end
        function e:bite_splayer() w.bit_splayer = (w.bit_splayer or 0) + 1 end
        function e:splayer_pos()
            if SPLAYER then return SPLAYER[1], SPLAYER[2], SPLAYER[3] end
        end
        function e:pos() return w.pos[1], w.pos[2], w.pos[3] end
        function e:add_pos(x, y, z)
            w.pos = { w.pos[1] + x, w.pos[2] + y, w.pos[3] + z }
        end
        function e:rot_apply(ax, ay, az, x, y, z) return x, y, z end
        function e:cdir() return w.cdir[1], w.cdir[2] end
        function e:set_cdir(x, z) w.cdir = { x & 0xFFFF, z & 0xFFFF } end
        function e:floor() return 0 end
        function e:sca_ck_info(x, z, floor, mask)
            if mask == 0x400 then return SCA_FLAGS or 0, SCA_LIST or {} end
            return 0, {}
        end
        function e:sca_side() return SCA_SIDE or 0 end
        function e:sca_edge(record, side) return edges[side] end
        function e:sca_rect() return 0, 0, 0, 0, 0, 0 end
        function e:other_of() return nil end
        function e:has_parent() return false end
        function e:room_enemy() return w.room_enemy end
        function e:set_room_enemy(v) w.room_enemy = v end
        function e:goto_ck_at(x, z, angle, px, pz, rate) return (way(rate)) end
        function e:player_pos() return 0, 0, 20000 end
        function e:goto_ck(x, z, rate) return (way(rate)) end
        function e:goto_point(x, z, rate)
            local turn, d = way(rate)
            w.angle = (w.angle + (turn == 0 and d or turn)) & 0xFFFF
        end
        function e:direction() return 0x400 end
        function e:rotate(dir, x, z) w.rotated = { dir, x }; return 11, 22 end
        function e:part_point() return 30, 0, 40 end
        function e:hypot(x, z) return math_hypot(x, z) end
        function e:now_seq() return w.frame >= clip_len and (SEQ_END or 0) or 0 end
        function e:damage_no() return DAMAGE_NO or 0 end
        function e:d_life() return D_LIFE or 6 end
        function e:water_ck() return WATER_LEVEL or 0 end
        function e:own_part(part) return part, 0, 0 end
        function e:call_effect() w.bloods = w.bloods + 1 end
        function e:blow_part() w.blown = w.blown + 1 end
        function e:set_died() w.died = 1 end
        function e:set_pos_y(y) w.y = y; w.pos[2] = y end
        function e:neck_flags() return 0 end
        function e:noise() return NOISE or 0 end
        function e:at_em_no() return 0xFF end
        function e:sca_info() return 0 end
        function e:cdir_player() return false end
        function e:pl_damage_cnt() return w.pl_dc end
        function e:pl_set_damage_cnt(v) w.pl_dc = v end
        function e:pl_set_routine(a, b, c, d) w.pl = { [0] = a, b, c, d } end
        function e:pl_life_down(down)
            w.pl_life = w.pl_life - down
            return w.pl_life < 0 and 2 or 0
        end
        function e:sound(n) w.sounds[#w.sounds + 1] = n end
        function e:effect(kind, row, size, dir) w.effect = { row, dir } end
        w.spawns, w.free = {}, FREE or 0
        function e:count_of() return IN_PLAY or 0 end
        function e:spawn(id, kind)
            if w.free == 0 then return nil end
            w.free = w.free - 1
            w.spawns[#w.spawns + 1] = { kind = kind }
            return #w.spawns
        end
        function e:place_spawn(x, y, z, angle, vars)
            local spawn = w.spawns[#w.spawns]
            spawn.angle, spawn.drawn = angle, vars[6]
        end
        for _, name in ipairs({ 'set_d_life', 'set_damage_flg', 'set_sce_flg',
            'set_neck_flags', 'set_shadow', 'set_body_ofs_x', 'set_body_box', 'seq_sound',
            'set_parent', 'set_part_rgb' }) do
            e[name] = function() end
        end
    ";

    /// What `run_spider` leaves: its fields by name, and its clips.
    struct Spider(std::collections::HashMap<String, i64>, Vec<u8>);

    impl Spider {
        fn get(&self, name: &str) -> i64 {
            self.0[name]
        }
    }

    fn run_spider(kind: u16, draws: &[u8], ticks: usize) -> Spider {
        run_spider_with(kind, draws, ticks, "")
    }

    /// `run_spider` with `setup`'s globals set before the stub.
    fn run_spider_with(kind: u16, draws: &[u8], ticks: usize, setup: &str) -> Spider {
        let (lua, budget) = crate::lua::new_sandboxed_state().unwrap();
        // A budget never begun is empty: the run would stop at 10,000 instructions.
        budget.begin();
        lua.load(setup).exec().unwrap();
        let script = include_str!("../../games/re2/enemy/25/enemy.lua");
        lua.globals().set("DRAWS", draws.to_vec()).unwrap();
        lua.globals().set("KIND", kind).unwrap();
        lua.globals()
            .set(
                "math_hypot",
                lua.create_function(|_, (x, z): (i32, i32)| Ok(square_root0(x * x + z * z)))
                    .unwrap(),
            )
            .unwrap();
        lua.load(format!(
            "{SPIDER_STUB}
             {script}
             for _ = 1, {ticks} do update(e) end
             return {{ r0 = w.r[0], r1 = w.r[1], r2 = w.r[2], life = w.life, be = w.be,
                 clips = w.clips, angle = w.angle, spd = w.spd[1], moved = w.moved,
                 timer = w.timers[0], timer1 = w.timers[1], drawn = drawn,
                 spd_y = w.spd[2], spd_z = w.spd[3], add_dir = w.add_dir,
                 cooldown = w.vars[0] or 0, pl0 = w.pl[0], pl1 = w.pl[1],
                 pl_life = w.pl_life, pl_dc = w.pl_dc, sounds = #w.sounds,
                 bite_sound = w.sounds[#w.sounds] or -1, effect_row = w.effect[1],
                 effect_dir = w.effect[2], rot_dir = w.rotated[1],
                 rot_by = w.rotated[2], bloods = w.bloods, blown = w.blown,
                 died = w.died, y = w.y, lost = w.vars[12] or 0,
                 revived = w.vars[16] or 0, timer2 = w.timers[2],
                 kind_var = w.vars[2] or 0, add_dir_var = w.vars[1] or 0,
                 facing = w.vars[26] or 0, record = w.vars[24] or 0,
                 between = w.vars[28] or 0, top = w.vars[25] or 0,
                 t225 = w.vars[20] or 0, cdir_x = w.cdir[1], cdir_z = w.cdir[2],
                 room_enemy = w.room_enemy, pos_y = w.pos[2],
                 bit_splayer = w.bit_splayer or 0 }}"
        ))
        .eval::<mlua::Table>()
        .map(|table| {
            let clips = table
                .get::<mlua::Table>("clips")
                .unwrap()
                .sequence_values()
                .map(Result::unwrap)
                .collect();
            let fields = "r0 r1 r2 life be angle spd moved timer drawn timer1 spd_y spd_z \
                add_dir cooldown pl0 pl1 pl_life pl_dc sounds bite_sound effect_row \
                effect_dir rot_dir rot_by bloods blown died y lost revived timer2 kind_var add_dir_var facing record between top t225 \
                cdir_x cdir_z room_enemy pos_y bit_splayer"
                .split_whitespace()
                .map(|name| (name.to_string(), table.get::<i64>(name).unwrap()))
                .collect();
            Spider(fields, clips)
        })
        .unwrap()
    }

    /// `FUN_0046f0c0` doubles the life, `Rnd & 3` included, with `hard_mode`,
    /// and `FUN_00473100`'s bite takes 30 instead of 20.
    #[test]
    fn hard_mode_doubles_a_spiders_life_and_raises_its_bite() {
        let spider = run_spider_with(0, &[4, 2, 0, 0, 0x2E], 1, "HARD = true");
        assert_eq!(spider.get("life"), 0x79 * 2);
        let near = "HARD = true DIST = 1200 TARGET = 0 CLIP_LEN = 4";
        let spider = run_spider_with(0, &[0; 32], 8, near);
        assert_eq!((spider.get("pl0"), spider.get("pl_life")), (2, 170));
    }

    /// `FUN_0046f0c0`: life from the table and `Rnd & 3`, the floor's
    /// `Be_flg`, then the rest until its count runs out.
    #[test]
    fn a_floor_spider_rests_then_walks() {
        // Life row 4 (0x77) plus 2; the rest counts (0 + 10) & 0x1f = 10 ticks;
        // then an even draw picks the walk, whose count is 0x2e & 0x2e.
        let mut draws = vec![4, 2, 0, 0, 0x2E];
        draws.resize(32, 0);
        let spider = run_spider(0, &draws, 1);
        assert_eq!(spider.get("life"), 0x79);
        assert_eq!(spider.get("be"), 0xCC0_0001);
        assert_eq!(spider.get("r1"), 0);
        let spider = run_spider(0, &draws, 11);
        assert_eq!(spider.get("r1"), 0);
        let spider = run_spider(0, &draws, 12);
        assert_eq!(spider.get("r1"), 1);
        let spider = run_spider(0, &draws, 13);
        assert_eq!(spider.get("r2"), 1);
        assert_eq!(spider.get("timer"), 0x2D);
        // Walk 1: clip 2, turned 0x30 toward the player, and stepped by
        // `SquareRoot0` of the foot's move, (30, 40), plus 100.
        assert_eq!(spider.1, [1, 0, 2]);
        assert_eq!(spider.get("angle"), 0x30);
        assert_eq!(spider.get("spd"), i64::from(square_root0(2500)) + 100);
        assert_eq!(spider.get("moved"), 1);
    }

    /// An odd draw as the rest ends turns it on the spot instead, for
    /// `(Rnd + 10) & 0x3f` ticks of 0x18, the other way with another odd draw.
    #[test]
    fn a_floor_spider_turns_on_the_spot() {
        let mut draws = vec![0, 0, 0, 1, 5, 1];
        draws.resize(32, 0);
        let spider = run_spider(0, &draws, 12);
        assert_eq!(spider.get("r1"), 4);
        let spider = run_spider(0, &draws, 13);
        assert_eq!(spider.get("timer"), 14);
        assert_eq!(spider.get("angle"), 0xFFE8);
        assert_eq!(spider.get("moved"), 0);
        let spider = run_spider(0, &draws, 27);
        assert_eq!(spider.get("r1"), 4);
        let spider = run_spider(0, &draws, 28);
        assert_eq!(spider.get("r1"), 0);
    }

    /// Within 8000 units and facing more than 0x400 away, the rest turns it
    /// toward the player (`Routine_1` 5): clip 2, 0x80 a tick until it's
    /// within 0x80, then back to the rest, which, facing the player 5000
    /// away with no cooldown, lunges (7).
    #[test]
    fn a_near_floor_spider_turns_to_face_the_player() {
        let near = "DIST = 5000";
        let draws = [0; 32];
        let spider = run_spider_with(0, &draws, 2, near);
        assert_eq!((spider.get("r1"), spider.get("r2")), (5, 0));
        let spider = run_spider_with(0, &draws, 3, near);
        assert_eq!(spider.1, [1, 0, 2]);
        assert_eq!(spider.get("timer1"), 0x3B);
        assert_eq!(spider.get("angle"), 0x80);
        // Fifteen turns of 0x80 leave it 0x80 short, which faces it.
        let spider = run_spider_with(0, &draws, 18, near);
        assert_eq!((spider.get("r1"), spider.get("r2")), (5, 2));
        assert_eq!(spider.get("angle"), 0x780);
        let spider = run_spider_with(0, &draws, 19, near);
        assert_eq!(spider.get("r1"), 0);
        let spider = run_spider_with(0, &draws, 20, near);
        assert_eq!(spider.get("r1"), 7);
    }

    /// `Routine_1` 7: a step (clip 4) at 100, a turn (clip 5) to within 0x40,
    /// the lunge at 300 that bites a player within 1500 for 20 and sets their
    /// hit reaction, the landing (clip 7), then the rest with `+0x218` at 15.
    #[test]
    fn a_floor_spider_lunges_and_bites() {
        let near = "DIST = 1200 TARGET = 0 CLIP_LEN = 4";
        let draws = [0; 32];
        let spider = run_spider_with(0, &draws, 2, near);
        assert_eq!(spider.get("r1"), 7);
        let spider = run_spider_with(0, &draws, 6, near);
        assert_eq!((spider.get("r2"), spider.get("spd")), (2, 100));
        assert_eq!(spider.get("add_dir"), 0);
        let spider = run_spider_with(0, &draws, 7, near);
        assert_eq!((spider.get("r2"), spider.get("timer")), (4, 0x13));
        let spider = run_spider_with(0, &draws, 8, near);
        assert_eq!(spider.1, [1, 0, 4, 5, 5]);
        assert_eq!((spider.get("r2"), spider.get("spd")), (6, 300));
        assert_eq!((spider.get("pl0"), spider.get("pl1")), (2, 2));
        assert_eq!((spider.get("pl_life"), spider.get("pl_dc")), (180, 0x80));
        assert_eq!((spider.get("sounds"), spider.get("bite_sound")), (1, 1));
        let spider = run_spider_with(0, &draws, 12, near);
        assert_eq!(spider.1, [1, 0, 4, 5, 5, 7]);
        assert_eq!(spider.get("r2"), 8);
        let spider = run_spider_with(0, &draws, 13, near);
        assert_eq!((spider.get("r1"), spider.get("cooldown")), (0, 14));
        // The bite waits for the hit reaction to clear: one lunge, one bite.
        assert_eq!(spider.get("pl_life"), 180);
        // A bite that kills sets the player's `Routine` 3.
        let spider = run_spider_with(0, &draws, 8, &format!("{near} PL_LIFE = 10"));
        assert_eq!((spider.get("pl0"), spider.get("pl1")), (3, 0));
    }

    /// `FUN_00473080`'s second bite: with the player out of reach, the lunge
    /// at the partner it aims at bites her within 1500 (`L_spl`) and under
    /// 0x10CC up or down unless her `+0x1D3`'s 0x80 is set, with the same
    /// sound, and leaves the player.
    #[test]
    fn a_floor_spider_lunges_at_the_partner_and_bites_her() {
        let near = "DIST = 5000 TARGET = 0 CLIP_LEN = 4 SPLAYER = { 0, 0, 0 } \
            L_SPL = 0x40000000 | 1200";
        let draws = [0; 32];
        let spider = run_spider_with(0, &draws, 2, near);
        assert_eq!(spider.get("r1"), 7);
        let spider = run_spider_with(0, &draws, 8, near);
        assert_eq!((spider.get("r2"), spider.get("bit_splayer")), (6, 1));
        assert_eq!((spider.get("pl_life"), spider.get("pl_dc")), (200, 0));
        assert_eq!((spider.get("sounds"), spider.get("bite_sound")), (1, 1));
        let spider = run_spider_with(0, &draws, 8, &format!("{near} SPLAYER_DC = 0x80"));
        assert_eq!((spider.get("bit_splayer"), spider.get("sounds")), (0, 0));
        // Out of the bite's height (0x10CC up or down) she is missed: the
        // lunge aims at her place but the bite needs her within it.
        let apart = |y: i32| {
            let setup = format!(
                "DIST = 5000 TARGET = 0 CLIP_LEN = 4 SPLAYER = {{ 0, {y}, 0 }} \
                 L_SPL = 0x40000000 | 1200"
            );
            run_spider_with(0, &draws, 8, &setup).get("bit_splayer")
        };
        assert_eq!((apart(0x10CB), apart(-0x10CB)), (1, 1));
        assert_eq!((apart(0x10CC), apart(-0x10CC)), (0, 0));
    }

    /// A draw of 6, 8 or 9 at the rest picks the spit (`Routine_1` 8):
    /// `Esp_call` 0x1d with the floor's row 8, along the way it faces, then
    /// the rest with `+0x218` at 15 once clip 0xb ends.
    #[test]
    fn a_floor_spider_spits() {
        let near = "DIST = 1200 TARGET = 0 CLIP_LEN = 4";
        let mut draws = vec![0, 0, 0, 6];
        draws.resize(32, 0);
        let spider = run_spider_with(0, &draws, 2, near);
        assert_eq!(spider.get("r1"), 8);
        let spider = run_spider_with(0, &draws, 3, near);
        assert_eq!(spider.1, [1, 0, 0xB]);
        assert_eq!((spider.get("effect_row"), spider.get("effect_dir")), (8, 0));
        let spider = run_spider_with(0, &draws, 6, near);
        assert_eq!(spider.get("r2"), 2);
        let spider = run_spider_with(0, &draws, 7, near);
        assert_eq!((spider.get("r1"), spider.get("cooldown")), (0, 14));
    }

    /// A noise sends it to the leap (`Routine_1` 9) on an even draw: 0x380
    /// plus a draw off the way to the player, with half a turn on an odd
    /// draw, at 400 plus a draw's low six bits, which `Timer0` keeps and
    /// `Add_speedXZ` adds to `Add_dir`.
    #[test]
    fn a_floor_spider_leaps_aside_from_a_noise() {
        let noise = "NOISE = 1 CLIP_LEN = 4";
        let mut draws = vec![0, 0, 0, 0, 1, 0x10, 5];
        draws.resize(32, 0);
        let spider = run_spider_with(0, &draws, 2, noise);
        assert_eq!(spider.get("r1"), 9);
        let spider = run_spider_with(0, &draws, 3, noise);
        assert_eq!(spider.1, [1, 0, 8]);
        let dir = 0x400 + 0x800 + 0x380 + 0x10;
        assert_eq!(spider.get("timer"), dir);
        assert_eq!((spider.get("rot_dir"), spider.get("rot_by")), (dir, 405));
        assert_eq!(
            (spider.get("spd"), spider.get("spd_y"), spider.get("spd_z")),
            (11, 0, 22)
        );
        assert_eq!(spider.get("add_dir"), dir);
        let spider = run_spider_with(0, &draws, 6, noise);
        assert_eq!(spider.get("r2"), 2);
        let spider = run_spider_with(0, &draws, 7, noise);
        assert_eq!(spider.get("r1"), 0);
    }

    /// `FUN_0046f0c0` on the ceiling (`Type` 2 or 3): kind 1, `Add_dir` and
    /// `Cdir_z` half a turn, `Be_flg`'s height bit 0x10000000 only, and the
    /// floor's rest and walk.
    #[test]
    fn a_ceiling_spider_rests_then_walks() {
        // The fifth draw is the walk's `Timer0`.
        let mut draws = [0; 32];
        draws[4] = 0x2E;
        let spider = run_spider(0x43, &draws, 1);
        assert_eq!(
            (spider.get("kind_var"), spider.get("add_dir_var")),
            (1, 0x800)
        );
        assert_eq!((spider.get("cdir_x"), spider.get("cdir_z")), (0, 0x800));
        assert_eq!(spider.get("be") & 0x1C00_0000, 0x1000_0000);
        assert_eq!(spider.get("top"), 0x4E2);
        let spider = run_spider(0x43, &draws, 12);
        assert_eq!(spider.get("r1"), 1);
        let spider = run_spider(0x43, &draws, 13);
        assert_eq!((spider.get("r1"), spider.get("r2")), (1, 1));
    }

    /// `FUN_004733d0`: with the partner beside the player (`fg_status`'s
    /// `0x10000000`), on her list (`L_spl`'s top bits 01) and nearer than the
    /// player, the spider aims at her. The ceiling's rest walks toward a
    /// target between 3000 and 7500 away (`Routine_1` 1), so the player at
    /// 5000 sets it walking unless the partner at 2000 is the target.
    #[test]
    fn a_ceiling_spider_aims_at_the_partner_when_she_is_listed_and_nearer() {
        let draws = [0; 32];
        let rest = |setup: &str| run_spider_with(0x43, &draws, 2, setup).get("r1");
        assert_eq!(rest("DIST = 5000"), 1);
        let near = "DIST = 5000 SPLAYER = { 0, 0, 0 } L_SPL = 0x40000000 | 2000";
        assert_eq!(rest(near), 0);
        // Off her list, second on it, or apart from the player: the player.
        assert_eq!(rest("DIST = 5000 SPLAYER = { 0, 0, 0 } L_SPL = 2000"), 1);
        assert_eq!(
            rest("DIST = 5000 SPLAYER = { 0, 0, 0 } L_SPL = 0x80000000 | 2000"),
            1
        );
        assert_eq!(rest("DIST = 5000 L_SPL = 0x40000000 | 2000"), 1);
        // Listed but farther than the player.
        assert_eq!(
            rest("DIST = 5000 SPLAYER = { 0, 0, 0 } L_SPL = 0x40000000 | 6000"),
            1
        );
    }

    /// `Routine_1` 1 on the ceiling: over a wall's record that faces its way,
    /// with neither end of the wall within 2500 and the player within 3000 of
    /// the wall, it takes the way down (10) and marks the room's 0x20.
    #[test]
    fn a_ceiling_spider_takes_the_way_down_a_wall() {
        // The fifth draw is the walk's `Timer0`.
        let mut draws = [0; 32];
        draws[4] = 0x2E;
        let wall = "SCA_FLAGS = 1 SCA_LIST = { 4 } EDGES = { [0] = 1000, -10000, 0, 10000 }";
        let spider = run_spider_with(0x43, &draws, 13, wall);
        assert_eq!(spider.get("r1"), 10);
        assert_eq!((spider.get("record"), spider.get("facing")), (4, 0));
        assert_eq!((spider.get("between"), spider.get("room_enemy")), (1, 0x20));
        // With the player 3000 or more from the wall it walks on.
        let far = "SCA_FLAGS = 1 SCA_LIST = { 4 } EDGES = { [0] = 3000, -10000, 0, 10000 }";
        let spider = run_spider_with(0x43, &draws, 13, far);
        assert_eq!((spider.get("r1"), spider.get("room_enemy")), (1, 0));
        // So does one near an end of the wall.
        let end = "SCA_FLAGS = 1 SCA_LIST = { 4 } EDGES = { [0] = 1000, -10000, 0, 2000 }";
        let spider = run_spider_with(0x43, &draws, 13, end);
        assert_eq!(spider.get("r1"), 1);
    }

    /// `FUN_0046f0c0` on a wall (`Type` 4 to 11): kind 3, the way it faces
    /// from `Type`, the climb's top from its high nibble, then the watch (2)
    /// until the player comes within 7200: the crawl (3), or within 3000 the
    /// spit (7). Its height bits follow the player's height below it.
    #[test]
    fn a_wall_spider_watches_for_the_player() {
        let draws = [0; 32];
        let spider = run_spider(9, &draws, 1);
        assert_eq!((spider.get("kind_var"), spider.get("facing")), (3, 2));
        assert_eq!((spider.get("angle"), spider.get("t225")), (0x800, 1));
        assert_eq!(spider.get("top"), -0xF78);
        // `+0x230` keeps the whole byte; only its low two bits are a side.
        let spider = run_spider(0x2B, &draws, 1);
        assert_eq!((spider.get("facing"), spider.get("angle")), (0x13, 0x4C00));
        assert_eq!(spider.get("top"), 2 * -0x708 + 0x4E2);
        let spider = run_spider(9, &draws, 5);
        assert_eq!((spider.get("r0"), spider.get("r1")), (1, 2));
        assert_eq!((spider.get("cdir_x"), spider.get("cdir_z")), (0, 0x400));
        assert_eq!(spider.get("be") & 0x1C00_0000, 0x1C00_0000);
        assert_eq!(spider.get("drawn"), 2);
        let spider = run_spider_with(9, &draws, 3, "DIST = 5000");
        assert_eq!(spider.get("r1"), 3);
        let spider = run_spider_with(9, &draws, 3, "DIST = 1200");
        assert_eq!(spider.get("r1"), 7);
    }

    #[test]
    fn each_zombie_id_runs_the_shared_driver() {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        for script in [
            include_str!("../../games/re2/enemy/10/enemy.lua"),
            include_str!("../../games/re2/enemy/11/enemy.lua"),
            include_str!("../../games/re2/enemy/12/enemy.lua"),
            include_str!("../../games/re2/enemy/13/enemy.lua"),
            include_str!("../../games/re2/enemy/15/enemy.lua"),
            include_str!("../../games/re2/enemy/16/enemy.lua"),
            include_str!("../../games/re2/enemy/17/enemy.lua"),
            include_str!("../../games/re2/enemy/18/enemy.lua"),
            include_str!("../../games/re2/enemy/1e/enemy.lua"),
            include_str!("../../games/re2/enemy/1f/enemy.lua"),
        ] {
            let ran: bool = lua
                .load(format!(
                    "local ran = false
                     local function require(name)
                         assert(name == '/lib/zombie')
                         return {{ run = function(e, v) ran = type(v) == 'table' end }}
                     end
                     {script}
                     update(nil)
                     return ran"
                ))
                .eval()
                .unwrap();
            assert!(ran);
        }
    }

    /// `FUN_00454f30` reaches for the player in the lunge's last step,
    /// `Routine_2` of 3, whatever clip is playing: in room 100 the lunge's
    /// clip is 0x1B when the original's zombie takes hold.
    #[test]
    fn a_lunging_zombie_reaches_in_the_lunges_last_step() {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        let library = include_str!("../../games/re2/lib/zombie.lua");
        let reach = |step: u8| -> (Vec<u8>, i64) {
            lua.globals().set("STEP", step).unwrap();
            lua.load(format!(
                "local w = {{ r = {{ [0] = 1, 0xC, STEP, 0 }}, pl_dc = 0 }}
                 local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
                 function e:routine(i) return w.r[i] end
                 function e:set_routine(i, v) w.r[i] = v end
                 function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
                 function e:move_no() return 0x1B end
                 function e:move_cnt() return 5 end
                 function e:distance() return 1100 end
                 function e:same_floor() return true end
                 function e:player_id() return 0 end
                 function e:player_within() return true end
                 function e:joint_bank() return false end
                 function e:pl_damage_cnt() return w.pl_dc end
                 function e:pl_set_damage_cnt(v) w.pl_dc = v end
                 function e:cdir_player() return false end
                 function e:voice_free() return false end
                 local zombie = (function() {library} end)()
                 zombie.run(e, {{}})
                 R = {{ w.r[0], w.r[1] }}
                 PL_DC = w.pl_dc"
            ))
            .exec()
            .unwrap();
            let routines: Vec<u8> = lua.globals().get("R").unwrap();
            (routines, lua.globals().get("PL_DC").unwrap())
        };
        let (routines, held) = reach(3);
        assert_eq!(routines, [1, 3]);
        assert_ne!(held & 0x80, 0);
        let (routines, held) = reach(1);
        assert_eq!(routines, [1, 0xC]);
        assert_eq!(held & 0x80, 0);
    }

    /// `FUN_00453010`'s wall: a chasing zombie against a wall turns to it
    /// (state 0xA) when the script has raised `Sce_free0`'s high bits
    /// (`+0x1D5`), as room 103's does with `0x8C00`; `Sce_free1` doesn't.
    #[test]
    fn a_chasing_zombie_takes_the_scripts_wall_from_sce_free0() {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        let library = include_str!("../../games/re2/lib/zombie.lua");
        let chase = |free: [i32; 2]| -> Vec<u8> {
            lua.globals().set("FREE", free.to_vec()).unwrap();
            lua.load(format!(
                "local w = {{ r = {{ [0] = 1, 2, 1, 0 }}, free = {{ [0] = FREE[1], FREE[2] }} }}
                 local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
                 function e:routine(i) return w.r[i] end
                 function e:set_routine(i, v) w.r[i] = v end
                 function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
                 function e:sce_free(i) return w.free[i] end
                 function e:set_sce_free(i, v) w.free[i] = v end
                 function e:sca_info() return 1 end
                 function e:distance() return 20000 end
                 function e:turn_to_player() return 0x100 end
                 function e:same_floor() return true end
                 function e:player_id() return 0 end
                 function e:player_within() return false end
                 function e:joint_bank() return false end
                 function e:pl_damage_cnt() return 0 end
                 function e:player_life() return 200 end
                 function e:voice_free() return false end
                 local zombie = (function() {library} end)()
                 zombie.run(e, {{}})
                 R = {{ w.r[0], w.r[1] }}"
            ))
            .exec()
            .unwrap();
            lua.globals().get("R").unwrap()
        };
        assert_eq!(chase([0x8C00 - 0x10000, 0]), [1, 0xA]);
        assert_ne!(chase([0, 0x8C00 - 0x10000])[1], 0xA);
    }

    /// `FUN_00454650`, a crawling zombie lying flat (routine 1, 2): its first
    /// tick writes `Move_no` 0x17 as a word, so `Move_cnt` and `Hokan` go to
    /// 0 with it (`leon_a_200_211`, room 20B's slot 3 on 6288).
    #[test]
    fn a_flat_crawlers_first_tick_starts_its_clip_from_0() {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        let library = include_str!("../../games/re2/lib/zombie.lua");
        lua.load(format!(
            "local w = {{ r = {{ [0] = 1, 2, 0, 0 }}, clip = {{ 0x17, 1, 3 }} }}
             local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
             function e:routine(i) return w.r[i] end
             function e:set_routine(i, v) w.r[i] = v end
             function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
             function e:kind() return 0x2001 end
             function e:in_sight() return false end
             function e:clip(no, count, hokan) w.clip = {{ no, count, hokan }} end
             function e:set_move_no(no) w.clip[1] = no end
             local zombie = (function() {library} end)()
             zombie.run(e, {{}})
             CLIP = w.clip
             STEP = w.r[2]"
        ))
        .exec()
        .unwrap();
        let clip: Vec<i64> = lua.globals().get("CLIP").unwrap();
        let step: i64 = lua.globals().get("STEP").unwrap();
        assert_eq!((clip, step), (vec![0x17, 0, 0], 1));
    }

    /// `Em10Dm01`'s blood on its even ticks: on part 0, with the zombie's
    /// speed (`&Spd_x`) as its vector, after a staggered zombie's drop of 500.
    #[test]
    fn a_knocked_back_zombies_blood_is_on_its_speed() {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        let library = include_str!("../../games/re2/lib/zombie.lua");
        lua.load(format!(
            "local w = {{ r = {{ [0] = 2, 2, 1, 0 }}, vars = {{ [1] = 5, [3] = 1, [4] = 1 }},
                 timers = {{ [1] = 2, [2] = 1 }}, speed = {{ -450, 30, 7 }} }}
             EFFECTS = {{}}
             local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
             function e:routine(i) return w.r[i] end
             function e:set_routine(i, v) w.r[i] = v end
             function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
             function e:var(i) return w.vars[i] or 0 end
             function e:set_var(i, v) w.vars[i] = v end
             function e:timer(i) return w.timers[i] or 0 end
             function e:set_timer(i, v) w.timers[i] = v end
             function e:life() return 100 end
             function e:speed() return w.speed[1], w.speed[2], w.speed[3] end
             function e:set_speed(x, y, z) w.speed = {{ x, y, z }} end
             function e:effect(kind, row, size, dir, part, x, y, z)
                 EFFECTS[#EFFECTS + 1] = {{ kind, size, part, x, y, z }}
             end
             local zombie = (function() {library} end)()
             zombie.run(e, {{}})"
        ))
        .exec()
        .unwrap();
        let effects: Vec<Vec<i64>> = lua.globals().get("EFFECTS").unwrap();
        assert_eq!(effects, [vec![0, 0x13E8, 0, -450, -470, 7]]);
    }

    /// `FUN_00453e40`'s step 6, a zombie on the floor starting to rise with
    /// `Timer3` at `timer3`: `(Be_flg & 0x200 after, the effects as (kind,
    /// size, part, x, y, z))`.
    fn rising_start(timer3: i64) -> (bool, Vec<Vec<i64>>) {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        let library = include_str!("../../games/re2/lib/zombie.lua");
        lua.globals().set("TIMER3", timer3).unwrap();
        lua.load(format!(
            "local w = {{ r = {{ [0] = 1, 5, 6, 0 }}, vars = {{ [1] = 5 }}, flags = 0x212,
                 timers = {{ [3] = TIMER3 }} }}
             EFFECTS = {{}}
             local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
             function e:routine(i) return w.r[i] end
             function e:set_routine(i, v) w.r[i] = v end
             function e:var(i) return w.vars[i] or 0 end
             function e:set_var(i, v) w.vars[i] = v end
             function e:timer(i) return w.timers[i] or 0 end
             function e:set_timer(i, v) w.timers[i] = v end
             function e:flags() return w.flags end
             function e:set_flags(v) w.flags = v end
             function e:body_box() return 0, 0, 0, 0 end
             function e:joint_bank() return false end
             function e:effect(kind, row, size, dir, part, x, y, z)
                 EFFECTS[#EFFECTS + 1] = {{ kind, size, part, x, y, z }}
             end
             local zombie = (function() {library} end)()
             zombie.run(e, {{}})
             STILL = w.flags & 0x200 ~= 0"
        ))
        .exec()
        .unwrap();
        (
            lua.globals().get("STILL").unwrap(),
            lua.globals().get("EFFECTS").unwrap(),
        )
    }

    /// It clears `+0x21b`'s 0x02 (`FLAG_NECK_STILL`), so its head follows the
    /// player again as it gets up, and with `Timer3` 1 it bleeds once more:
    /// `Esp_call(8000, Cdir_y, part 0's Workm, 0)`.
    #[test]
    fn a_rising_zombies_head_follows_again_and_a_last_blood_starts() {
        assert_eq!(rising_start(1), (false, vec![vec![0, 8000, 0, 0, 0, 0]]));
        assert_eq!(rising_start(2), (false, vec![]));
    }

    /// `FUN_00457e60`, a hit while it gets up: the first tick falls from step
    /// 0 into step 1 with the blood's `(0, 300, 0)` still in `local_48`, so
    /// its lean turns 300 about y as well; on the next it is the lean alone,
    /// `Timer3 * Timer1 * Timer0 * -8`.
    #[test]
    fn a_hit_while_rising_first_leans_by_the_bloods_vector() {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        let library = include_str!("../../games/re2/lib/zombie.lua");
        lua.load(format!(
            "local w = {{ r = {{ [0] = 2, 2, 0, 0 }}, vars = {{}}, flags = 0x10, timers = {{}} }}
             LEANS = {{}}
             local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
             function e:routine(i) return w.r[i] end
             function e:set_routine(i, v) w.r[i] = v end
             function e:var(i) return w.vars[i] or 0 end
             function e:set_var(i, v) w.vars[i] = v end
             function e:timer(i) return w.timers[i] or 0 end
             function e:set_timer(i, v) w.timers[i] = v end
             function e:flags() return w.flags end
             function e:set_flags(v) w.flags = v end
             function e:joint_bank() return false end
             function e:set_lean(lean, yaw) LEANS[#LEANS + 1] = {{ lean, yaw or 0 }} end
             local zombie = (function() {library} end)()
             zombie.run(e, {{}})
             zombie.run(e, {{}})"
        ))
        .exec()
        .unwrap();
        let leans: Vec<Vec<i64>> = lua.globals().get("LEANS").unwrap();
        assert_eq!(leans, [vec![0, 300], vec![-0x18 * 8, 0]]);
    }

    /// The heights of a body lying (`Em10_Scenario`, `Routine_1` 7) in water
    /// at `level`, or out of it (0), after each of `ticks` ticks from `y`.
    fn corpse_heights(level: i16, y: i32, ticks: usize) -> Vec<i32> {
        let (lua, budget) = crate::lua::new_sandboxed_state().unwrap();
        let library = include_str!("../../games/re2/lib/zombie.lua");
        lua.load(format!(
            "local w = {{ r = {{ [0] = 7, 7, 0, 0 }}, vars = {{}}, timers = {{}}, y = {y} }}
             local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
             function e:routine(i) return w.r[i] end
             function e:set_routine(i, v) w.r[i] = v end
             function e:var(i) return w.vars[i] or 0 end
             function e:set_var(i, v) w.vars[i] = v end
             function e:timer(i) return w.timers[i] or 0 end
             function e:set_timer(i, v) w.timers[i] = v end
             function e:water() return {level} end
             function e:pos() return 0, w.y, 0 end
             function e:set_pos_y(y) w.y = y end
             local zombie = (function() {library} end)()
             function TICK()
                 zombie.run(e, {{}})
                 return w.y
             end"
        ))
        .exec()
        .unwrap();
        let tick: mlua::Function = lua.globals().get("TICK").unwrap();
        (0..ticks)
            .map(|_| {
                budget.begin();
                tick.call(()).unwrap()
            })
            .collect()
    }

    /// `Em10_Scenario`'s end (`0x45a781`), as room 405's three bodies go in
    /// `leon_a_40a_40e`: up 5 a tick to 300 under the surface, or for 128
    /// ticks, then by 2, 31 ticks up and 32 down, 2 lower each time round
    /// (32 up the first time, after 128 ticks' rise).
    #[test]
    fn a_body_in_water_floats_up_and_bobs() {
        assert_eq!(corpse_heights(0, 0, 3), [0, 0, 0]);
        let ys = corpse_heights(-320, 0, 131);
        assert_eq!(ys[..6], [-5, -10, -15, -20, -20, -22]);
        assert_eq!(ys[4 + 31], -20 - 31 * 2, "up for 31");
        assert_eq!(ys[4 + 31 + 32], -20 - 31 * 2 + 32 * 2, "down for 32");
        assert_eq!(ys[4 + 31 + 33], -20 - 31 * 2 + 31 * 2, "up again");
        assert_eq!(ys[4 + 63 * 2], -20 + 2 * 2, "2 lower each time round");
        let deep = corpse_heights(-2000, 0, 161);
        assert_eq!(deep[126..130], [-635, -640, -642, -644]);
        assert_eq!(deep[127 + 32..], [-640 - 32 * 2, -640 - 31 * 2]);
    }

    /// A handgun hit (`Routine_1` 2) on a standing zombie with life 100 and
    /// `At_sce_no` 1, its moan still waiting: `(At_obj_no, At_sce_no,
    /// Routine_2, the clip, the draws)` after the hit's first tick.
    fn handgun_hit(kind: u16) -> (i64, i64, i64, i64, i64) {
        weapon_hit(kind, 2, 1)
    }

    /// [`handgun_hit`] with another weapon (`Routine_1`) and `At_sce_no`.
    fn weapon_hit(kind: u16, weapon: u8, at_sce_no: u8) -> (i64, i64, i64, i64, i64) {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        let library = include_str!("../../games/re2/lib/zombie.lua");
        lua.globals().set("KIND", kind).unwrap();
        lua.globals().set("WEAPON", weapon).unwrap();
        lua.globals().set("AT_SCE", at_sce_no).unwrap();
        lua.load(format!(
            "local w = {{ r = {{ [0] = 2, WEAPON, 0, 0 }}, vars = {{ [1] = 5, [3] = 0, [4] = AT_SCE }},
                 clip = -1, drawn = 0 }}
             local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
             function e:routine(i) return w.r[i] end
             function e:set_routine(i, v) w.r[i] = v end
             function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
             function e:var(i) return w.vars[i] or 0 end
             function e:set_var(i, v) w.vars[i] = v end
             function e:kind() return KIND end
             function e:life() return 100 end
             function e:move_no() return 9 end
             function e:clip(n) w.clip = n end
             function e:speed() return 0, 0, 0 end
             function e:rnd() w.drawn = w.drawn + 1 return 7 end
             local zombie = (function() {library} end)()
             zombie.run(e, {{}})
             R = {{ w.vars[3], w.vars[4], w.r[2], w.clip, w.drawn }}"
        ))
        .exec()
        .unwrap();
        let r: Vec<i64> = lua.globals().get("R").unwrap();
        (r[0], r[1], r[2], r[3], r[4])
    }

    /// `Em10Dm00` (0x455BB0): when a hit takes `At_sce_no` below 1 on a
    /// zombie whose `Type` has no 0x40 and whose life is over 0x50, it draws
    /// `At_sce_no` again, `(Rnd & 0xF) + 0x10`. Room 207's four are such
    /// zombies. With 0x40, `Em10_Damage` (0x455780) compares `At_sce_no`
    /// against 0x17 instead of 0: 1 is under it, so it marks the zombie
    /// staggered (`At_obj_no` 1) and `Em10Dm00` hands the hit to `Em10Dm01`,
    /// the knock-back (clip 4 from the front), with no draw.
    /// What a grab did, tick by tick ([`grab_run`]).
    struct Grab {
        /// The zombie's `Routine_2` after each tick.
        steps: Vec<u8>,
        /// `Timer0` after each tick.
        timers: Vec<i32>,
        /// Each `Pl_life_down`: (tick, damage, low).
        bites: Vec<(usize, i64, bool)>,
        /// The player's routines as the grab's first tick set them.
        player: Vec<i64>,
        /// The player's `Routine_2` writes: (tick, value).
        player_steps: Vec<(usize, i64)>,
        /// The zombie's routines at the end.
        routines: Vec<u8>,
    }

    /// `FUN_00453510` from its first tick (`1,3,0,0`), or `1,1,0,0` for a
    /// crawler, for `ticks` ticks. `setup` runs first: `KIND`, `V` (the id's
    /// variant), `BEHIND` (`Cdir_ck`), `PRESS(t)` (`Gacha_ch` on tick `t`,
    /// from 1), `LIFE_DOWN` (what `Pl_life_down` returns) and `STEP`/`TIMER0`/
    /// `COUNT` to start part way. The grab's clip ends on its fifth frame and
    /// the struggle's loops in 38, as the motion banks have them.
    fn grab_run(setup: &str, ticks: usize) -> Grab {
        let (lua, budget) = crate::lua::new_sandboxed_state().unwrap();
        budget.begin();
        let library = include_str!("../../games/re2/lib/zombie.lua");
        lua.load(format!(
            "KIND, V, BEHIND, LIFE_DOWN = 6, {{}}, false, 0
             STEP, TIMER0, COUNT = 0, 0, 0
             function PRESS(t) return false end
             {setup}
             local LENGTHS = {{ [0xB] = 5, [0xC] = 38, [0xD] = 8, [0xE] = 10, [0xF] = 20, [0x10] = 40 }}
             local w = {{ r = {{ [0] = 1, KIND & 1 ~= 0 and 1 or 3, STEP, 0 }}, timers = {{ [0] = TIMER0 }},
                 vars = {{ [1] = 5 }}, clip = 0xC, count = COUNT, tick = 0, pl_dc = 0 }}
             STEPS, TIMERS, BITES, PLAYER, PLAYER_STEPS = {{}}, {{}}, {{}}, {{}}, {{}}
             local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
             function e:routine(i) return w.r[i] end
             function e:set_routine(i, v) w.r[i] = v end
             function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
             function e:kind() return KIND end
             function e:var(i) return w.vars[i] or 0 end
             function e:set_var(i, v) w.vars[i] = v end
             function e:timer(i) return w.timers[i] or 0 end
             function e:set_timer(i, v) w.timers[i] = v end
             function e:clip(n) w.clip = n; w.count = 0 end
             function e:move_no() return w.clip end
             function e:move_cnt() return w.count end
             function e:joint_bank()
                 w.count = w.count + 1
                 if w.count >= (LENGTHS[w.clip] or 30) then
                     w.count = 0
                     return true
                 end
                 return false
             end
             function e:step(ended) if ended then w.r[2] = w.r[2] + 1 end end
             function e:speed() return 0, 0, 0 end
             function e:cdir_player() return BEHIND end
             function e:gacha() return PRESS(w.tick) end
             function e:pl_damage_cnt() return w.pl_dc end
             function e:pl_set_damage_cnt(v) w.pl_dc = v end
             function e:pl_set_routine(a, b, c, d) PLAYER = {{ a, b, c, d }} end
             function e:pl_set_routine_at(i, v) table.insert(PLAYER_STEPS, {{ w.tick, v }}) end
             function e:pl_life_down(damage, low)
                 table.insert(BITES, {{ w.tick, damage, low }})
                 return LIFE_DOWN
             end
             function e:at_em_no() return 0xFF end
             local zombie = (function() {library} end)()
             function TICK(t)
                 w.tick = t
                 zombie.run(e, V)
                 STEPS[t] = w.r[2]
                 TIMERS[t] = w.timers[0] or 0
                 ROUTINES = {{ w.r[0], w.r[1], w.r[2], w.r[3] }}
             end"
        ))
        .exec()
        .unwrap();
        let globals = lua.globals();
        let tick: mlua::Function = globals.get("TICK").unwrap();
        for t in 1..=ticks {
            budget.begin();
            tick.call::<()>(t).unwrap();
        }
        let pairs = |name: &str| -> Vec<(usize, i64)> {
            let rows: Vec<Vec<i64>> = globals.get(name).unwrap();
            rows.iter().map(|row| (row[0] as usize, row[1])).collect()
        };
        let bites: Vec<mlua::Table> = globals.get("BITES").unwrap();
        Grab {
            steps: globals.get("STEPS").unwrap(),
            timers: globals.get("TIMERS").unwrap(),
            bites: bites
                .iter()
                .map(|row| {
                    (
                        row.get::<usize>(1).unwrap(),
                        row.get(2).unwrap(),
                        row.get(3).unwrap(),
                    )
                })
                .collect(),
            player: globals.get("PLAYER").unwrap(),
            player_steps: pairs("PLAYER_STEPS"),
            routines: globals.get("ROUTINES").unwrap(),
        }
    }

    /// The tick of the grab on which the struggle let go (`Routine_2` 4).
    fn released(grab: &Grab) -> usize {
        grab.steps.iter().position(|&step| step == 4).unwrap() + 1
    }

    /// `FUN_00453510`'s struggle: `Timer0` starts at 0x94 on the clip's
    /// first tick and loses 2 a tick, 7 on a tick `Gacha_ch` counts a fresh
    /// press, and the zombie lets go (`Routine_2` 4, the player's too) on the
    /// tick it goes below 0. The grab's clip is the first five ticks, so the
    /// struggle's first tick is the sixth: 75 struggle ticks without a press,
    /// 22 with one on every tick, 33 or 34 with one every other tick.
    #[test]
    fn the_struggle_lets_go_by_the_presses() {
        let none = grab_run("", 120);
        assert_eq!(none.steps[..6], [1, 1, 1, 1, 2, 3]);
        assert_eq!(none.timers[5], 0x94 - 2);
        assert_eq!(released(&none), 5 + 75);
        assert_eq!(none.player_steps, [(80, 4)]);
        let mashed = grab_run("function PRESS(t) return t > 5 end", 60);
        assert_eq!(released(&mashed), 5 + 22);
        // Struggle tick 21 leaves 148 - 7 * 21 = 1.
        assert_eq!(mashed.timers[5 + 20], 1);
        let odd = grab_run("function PRESS(t) return (t - 5) % 2 == 1 end", 60);
        assert_eq!(released(&odd), 5 + 33);
        let even = grab_run(
            "function PRESS(t) return t > 5 and (t - 5) % 2 == 0 end",
            60,
        );
        assert_eq!(released(&even), 5 + 34);
    }

    /// The bite's frame and damage go by `Type & 1` and the tough ids (0x11,
    /// 0x17) alone: a standing 0x13 or 0x1F bites for 0x14 on the struggle's
    /// frame 0x10 (struggle ticks 16 and 54), a tough one for 0x1E, and a
    /// crawler for 5 (10 tough) on frame 1, with `Pl_life_down`'s mode 1.
    /// `Model_type` and the skin play no part.
    #[test]
    fn the_bites_go_by_crawling_and_toughness() {
        for variant in ["{ parts0_y = 0xE66 }", "{ skins = true }"] {
            let grab = grab_run(&format!("V = {variant}"), 80);
            assert_eq!(grab.bites, [(5 + 16, 0x14, false), (5 + 54, 0x14, false)]);
        }
        let tough = grab_run("V = { tough = true }", 30);
        assert_eq!(tough.bites, [(5 + 16, 0x1E, false)]);
        // A crawler's grab clip is ten frames, and its struggle (0xF) bites
        // on frame 1.
        let low = grab_run("KIND = 1", 12);
        assert_eq!(low.bites, [(11, 5, true)]);
        let low = grab_run("KIND = 1; V = { tough = true }", 12);
        assert_eq!(low.bites, [(11, 10, true)]);
    }

    /// The counter's test comes before the bite's on the same tick
    /// (`FUN_00453510` l.88 and l.92): a struggle that runs out on the bite's
    /// frame lets go and still bites.
    #[test]
    fn the_counter_comes_before_the_bite() {
        let grab = grab_run("STEP, TIMER0, COUNT = 3, 1, 0xF", 1);
        assert_eq!(grab.steps, [4]);
        assert_eq!(grab.bites, [(1, 0x14, false)]);
        assert_eq!(grab.player_steps, [(1, 4)]);
    }

    /// `Pl_life_down`'s results: 1 (the player at nothing) lets go at once,
    /// with one more blood (the player's `Timer2`); 2 kills, and the zombie
    /// drops the body (`1,6`) as the player dies in its hands (`5` to `6`,
    /// facing as the grab did).
    #[test]
    fn a_last_bite_lets_go_and_a_lethal_one_kills() {
        let last = grab_run("LIFE_DOWN = 1", 21);
        assert_eq!(released(&last), 21);
        assert_eq!(last.player_steps, [(21, 4)]);
        let lethal = grab_run("LIFE_DOWN, BEHIND = 2, true", 21);
        assert_eq!(lethal.routines, [1, 6, 0, 0]);
        assert_eq!(lethal.player, [6, 1, 0, 0]);
    }

    /// The grab's first tick holds the player (`5`, `Cdir_ck` in
    /// `Routine_1`, plus 2 for a crawler's low hold) and raises the player's
    /// `Damage_cnt` 0x80, which keeps every other zombie's reach off.
    #[test]
    fn a_grab_holds_the_player_front_or_back() {
        assert_eq!(grab_run("", 1).player, [5, 0, 0, 0]);
        assert_eq!(grab_run("BEHIND = true", 1).player, [5, 1, 0, 0]);
        assert_eq!(grab_run("KIND = 1", 1).player, [5, 2, 0, 0]);
        assert_eq!(grab_run("KIND, BEHIND = 1, true", 1).player, [5, 3, 0, 0]);
    }

    /// `FUN_00452930`'s reach: a walking zombie within 0x4B0 that faces the
    /// player grabs (`1,3`) only while the player's `Damage_cnt` has no 0x80,
    /// so a held player is never grabbed by a second zombie.
    #[test]
    fn a_held_player_is_not_reached_for() {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        let library = include_str!("../../games/re2/lib/zombie.lua");
        let walk = |held: u8| -> Vec<u8> {
            lua.globals().set("HELD", held).unwrap();
            lua.load(format!(
                "local w = {{ r = {{ [0] = 1, 1, 1, 0 }}, vars = {{ [1] = 5, [2] = 5 }}, timers = {{ [0] = 9, 9, 9, 9 }} }}
                 local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
                 function e:routine(i) return w.r[i] end
                 function e:set_routine(i, v) w.r[i] = v end
                 function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
                 function e:var(i) return w.vars[i] or 0 end
                 function e:set_var(i, v) w.vars[i] = v end
                 function e:timer(i) return w.timers[i] or 0 end
                 function e:set_timer(i, v) w.timers[i] = v end
                 function e:kind() return 6 end
                 function e:distance() return 1000 end
                 function e:turn_to_player() return 0 end
                 function e:same_floor() return true end
                 function e:player_id() return 0 end
                 function e:player_within() return true end
                 function e:player_life() return 200 end
                 function e:joint_bank() return false end
                 function e:speed() return 0, 0, 0 end
                 function e:pl_damage_cnt() return HELD end
                 local zombie = (function() {library} end)()
                 zombie.run(e, {{}})
                 R = {{ w.r[0], w.r[1] }}"
            ))
            .exec()
            .unwrap();
            lua.globals().get("R").unwrap()
        };
        assert_eq!(walk(0), [1, 3]);
        assert_ne!(walk(0x80)[1], 3);
    }

    /// `FUN_00453510`'s shove-off on its frame 0x16: one draw at Extreme
    /// Battle's level 3, where the zombie falls only when its low two bits
    /// are clear, and two draws in every other game, where it falls unless
    /// the second shifted by the first's low two bits is 2 in its low four.
    /// The fall draws twice more (its `At_sce_no` and its sound).
    #[test]
    fn a_shoved_zombie_falls_by_one_draw_at_level_3() {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        let library = include_str!("../../games/re2/lib/zombie.lua");
        let shove = |level3: bool, draws: &[u8]| -> (Vec<u8>, usize) {
            lua.globals().set("LEVEL3", level3).unwrap();
            lua.globals().set("DRAWS", draws.to_vec()).unwrap();
            lua.load(format!(
                "local w = {{ r = {{ [0] = 1, 3, 8, 0 }}, drawn = 0 }}
                 local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
                 function e:routine(i) return w.r[i] end
                 function e:set_routine(i, v) w.r[i] = v end
                 function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
                 function e:kind() return 6 end
                 function e:move_cnt() return 0x16 end
                 function e:joint_bank() return false end
                 function e:speed() return 0, 0, 0 end
                 function e:same_floor() return true end
                 function e:step() end
                 function e:at_em_no() return 0xFF end
                 function e:level3() return LEVEL3 end
                 function e:rnd() w.drawn = w.drawn + 1 return DRAWS[w.drawn] or 0 end
                 local zombie = (function() {library} end)()
                 zombie.run(e, {{}})
                 R = {{ w.r[0], w.r[1] }}
                 DRAWN = w.drawn"
            ))
            .exec()
            .unwrap();
            (
                lua.globals().get("R").unwrap(),
                lua.globals().get("DRAWN").unwrap(),
            )
        };
        // Level 3: one draw decides.
        assert_eq!(
            shove(true, &[4, 0xFF, 0xFF]),
            (vec![1, 5], 3),
            "low bits clear"
        );
        assert_eq!(shove(true, &[203]), (vec![1, 3], 1), "it holds on");
        // Any other game: two draws.
        assert_eq!(shove(false, &[1, 4]), (vec![1, 3], 2), "4 >> 1 is 2");
        assert_eq!(shove(false, &[4, 0, 0, 0]), (vec![1, 5], 4));
    }

    /// `Em10Dm00` takes the Colt's 20 from `At_sce_no` (`0x5271c7 + 0xD`),
    /// where a handgun takes 15. The Beretta's rows in `Em10_Damage`'s table
    /// are past its end: they are the crawler's `FUN_00457d10`, whose clip is
    /// 6 and which leaves `At_sce_no` alone.
    #[test]
    fn the_colt_staggers_a_zombie_more_and_the_beretta_reads_the_crawlers_row() {
        assert_eq!(weapon_hit(6, 2, 0x30).0, 0, "not staggered");
        assert_eq!(weapon_hit(6, 2, 0x30).1, 0x30 - 15);
        assert_eq!(weapon_hit(6, crate::player2::COLT, 0x30).1, 0x30 - 20);
        let beretta = weapon_hit(6, crate::player2::BERETTA, 0x30);
        assert_eq!((beretta.1, beretta.3), (0x30, 6));
    }

    /// G3's hit (`FUN_00499260`) with the Beretta: `DWORD_0052a77c`'s
    /// `FUN_004995c0`, three bloods of kind 2 (kind 5, row 4, 0x1800, 300
    /// along the part), each at the part of `BYTE_0052a5dc` its `Rnd`
    /// picks, from the table's second half when `Damage_no` isn't a multiple
    /// of 3; then the hit's own two at `HIT_PART`.
    #[test]
    fn g3_sprays_blood_at_drawn_parts_by_weapon() {
        // `(effects, draws)` of one hit by `weapon`, `+0x223` at `gate`
        // before the tick counts it down.
        let hit = |weapon: u8, damage_no: u8, gate: u8| -> (Vec<Vec<i64>>, i64) {
            let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
            let script = &with_spurt(include_str!("../../games/re2/enemy/33/enemy.lua"));
            lua.globals().set("DAMAGE_NO", damage_no).unwrap();
            lua.globals().set("WEAPON", weapon).unwrap();
            lua.globals().set("GATE", gate).unwrap();
            lua.load(format!(
                "local w = {{ r = {{ [0] = 2, WEAPON, 0, 0 }}, vars = {{ [3] = GATE }}, draws = {{ 1, 6, 3 }}, drawn = 0 }}
                 E = {{}}
                 local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
                 function e:routine(i) return w.r[i] end
                 function e:set_routine(i, v) w.r[i] = v end
                 function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
                 function e:var(i) return w.vars[i] or 0 end
                 function e:set_var(i, v) w.vars[i] = v end
                 function e:rnd() w.drawn = w.drawn + 1 return w.draws[w.drawn] or 0 end
                 function e:damage_no() return DAMAGE_NO end
                 function e:easy() return false end
                 function e:effect(kind, row, size, dir, part, x, y, z)
                     E[#E + 1] = {{ kind, row, size, part, x }}
                 end
                 {script}
                 update(e)
                 DRAWN = w.drawn"
            ))
            .exec()
            .unwrap();
            (
                lua.globals().get("E").unwrap(),
                lua.globals().get("DRAWN").unwrap(),
            )
        };
        let effects = |damage_no: u8| hit(0x13, damage_no, 0).0;
        // Draws 1, 6 and 3 pick parts 25, 17 and 27; with the second half
        // (indices 5, 10 and 7, masked by 7), 4, 26 and 11.
        let parts = |calls: &[Vec<i64>]| -> Vec<i64> { calls[..3].iter().map(|c| c[3]).collect() };
        let first = effects(0);
        assert_eq!(parts(&first), [25, 17, 27]);
        assert_eq!(first[0], [5, 4, 0x1800, 25, 300]);
        assert_eq!(parts(&effects(1)), [4, 26, 11]);
        // 0xa and 0x10 bleed six times; the hit's own two bloods follow.
        assert_eq!(hit(0xA, 0, 0).1, 6);
        assert_eq!(hit(0xA, 0, 0).0.len(), 6 + 2);
        assert_eq!(hit(0x10, 0, 1).0.len(), 6 + 2);
        // 0x10 with `+0x223` still counting (2, down to 1 this tick) bleeds
        // nothing and draws nothing.
        assert_eq!(hit(0x10, 0, 2).1, 0);
        assert_eq!(hit(0x10, 0, 2).0.len(), 2);
    }

    /// G3's entrance in room 614 (`FUN_0049a330`), which the room's script
    /// steps with `Sce_free0`: it waits undrawn at -9000, drops by 750 a
    /// tick to the floor under it (here at 100), lands on clip 0xe with ten
    /// ticks' shake, swipes on clip 7 with fifteen ticks of blood, and leaps
    /// on clip 0xd until it is above -9000 again.
    #[test]
    fn g3_drops_into_room_614_strikes_and_leaps_out() {
        let (lua, budget) = crate::lua::new_sandboxed_state().unwrap();
        let script = &with_spurt(include_str!("../../games/re2/enemy/33/enemy.lua"));
        lua.load(format!(
            "local w = {{ r = {{ [0] = 4, 0, 0, 0 }}, vars = {{}}, t = {{ [0] = 0, 0, 0, 0 }}, free = {{ [0] = 0, 0 }},
                 be = 1, y = -9000, s = {{ 0, 0, 0 }}, status = 0, clip = {{}}, seq = 0, over = false, neck = 0 }}
             local log = {{}}
             local idle = {{ spd = 1, add_speed_xz = 1, seq_sound = 1, rnd = 1, morph = 1, direction_to_player = 1 }}
             local e = setmetatable({{}}, {{ __index = function(_, name)
                 assert(idle[name], name)
                 return function() return 0 end
             end }})
             function e:routine(i) return w.r[i] end
             function e:set_routine(i, v) w.r[i] = v end
             function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
             function e:var(i) return w.vars[i] or 0 end
             function e:set_var(i, v) w.vars[i] = v end
             function e:timer(i) return w.t[i] end
             function e:set_timer(i, v) w.t[i] = v end
             function e:sce_free(i) return w.free[i] end
             function e:set_sce_free(i, v) w.free[i] = v end
             function e:be_flg() return w.be end
             function e:set_be_flg(v) w.be = v end
             function e:neck_flags() return w.neck end
             function e:set_neck_flags(v) w.neck = v end
             function e:pos() return 0, w.y, 0 end
             function e:set_pos_y(y) w.y = y end
             function e:ground_under() return 100 end
             function e:speed() return w.s[1], w.s[2], w.s[3] end
             function e:set_speed(x, y, z) w.s = {{ x, y, z }} end
             function e:add_speed_xyz() w.y = w.y + w.s[2] end
             function e:clip(...) w.clip = {{ ... }} end
             function e:joint() return w.over end
             function e:now_seq() return w.seq end
             function e:set_status(bits) w.status = w.status | bits end
             function e:clear_status(bits) w.status = w.status & ~bits end
             function e:sound(n) log[#log + 1] = 'sound ' .. n end
             function e:drawn_part_point(part) return part, 0, 0 end
             function e:effect(_, _, _, _, part) log[#log + 1] = 'blood ' .. part end
             function e:call_effect(_, _, _, _, part) log[#log + 1] = 'blood ' .. part end
             {script}
             function STEP(ticks, free, over, seq)
                 w.free[0], w.over, w.seq, log = free, over, seq, {{}}
                 for _ = 1, ticks do update(e) end
                 return {{ w.r[1], w.r[2], w.y, w.be & 0x400, w.status, w.free[1] }}, w.clip, log
             end
             function SPEED(x, z) w.s[1], w.s[3] = x, z end
             function ENDS() return {{ w.s[1], w.s[3], w.neck }} end"
        ))
        .exec()
        .unwrap();
        let globals = lua.globals();
        let step: mlua::Function = globals.get("STEP").unwrap();
        let step = |ticks: i64, free: i64, over: bool, seq: i64| {
            budget.begin();
            step.call::<(Vec<i64>, Vec<i64>, Vec<String>)>((ticks, free, over, seq))
                .unwrap()
        };
        let check = |got: (Vec<i64>, Vec<i64>, Vec<String>), state, clip, log: &[&str]| {
            let (got_state, got_clip, got_log) = got;
            assert_eq!(<[i64; 6]>::try_from(got_state).unwrap(), state);
            assert_eq!(<[i64; 3]>::try_from(got_clip).unwrap(), clip);
            assert_eq!(got_log, log);
        };
        let wait = [0x10, 0x13, 0xF];
        check(step(5, 0, false, 0), [0, 1, -9000, 0x400, 0, 0], wait, &[]);
        check(step(1, 1, false, 0), [1, 0, -9000, 0x400, 0, 0], wait, &[]);
        check(step(1, 1, false, 0), [1, 1, -8250, 0, 0, 0], wait, &[]);
        // Within 0x3b6 of the floor on the eleventh tick, on it on the next.
        check(step(9, 1, false, 0), [1, 1, -1500, 0, 0, 0], wait, &[]);
        let near = step(1, 1, false, 0);
        check(near, [1, 1, -750, 0, 4, 0], wait, &["sound 8"]);
        let land = [0xE, 0, 0];
        check(step(1, 1, false, 0), [1, 2, 100, 0, 4, 0], land, &[]);
        check(step(7, 1, false, 0), [1, 2, 100, 0, 4, 0], land, &[]);
        check(step(1, 1, false, 0), [1, 2, 100, 0, 0, 0], land, &[]);
        let stand = [0, 0, 0xF];
        check(step(1, 1, true, 0), [1, 3, 100, 0, 0, 0], stand, &[]);
        // The swipe's sound comes once, and with it fifteen ticks of blood.
        let swipe = [7, 0, 0xF];
        check(step(2, 2, false, 0), [2, 1, 100, 0, 0, 0], swipe, &[]);
        let struck = step(1, 2, false, 0x10000);
        let first = ["sound 3", "blood 14", "blood 16"];
        check(struck, [2, 1, 100, 0, 0, 0], swipe, &first);
        let (_, _, blood) = step(20, 2, false, 0x10000);
        assert_eq!(blood, ["blood 14", "blood 16"].repeat(14));
        check(step(1, 2, true, 0), [3, 0, 100, 0, 0, 0], swipe, &[]);
        globals
            .get::<mlua::Function>("SPEED")
            .unwrap()
            .call::<()>((30, 40))
            .unwrap();
        let leap = [0xD, 0, 0xF];
        check(step(2, 3, false, 0), [3, 2, 100, 0, 0, 0], leap, &[]);
        let up = step(1, 3, false, 0x10000);
        check(up, [3, 3, 100, 0, 0, 0], leap, &["sound 6"]);
        check(step(1, 3, true, 0), [3, 3, -650, 0x400, 0, 0], leap, &[]);
        check(step(12, 3, true, 0), [4, 0, -9650, 0x400, 0, 0], leap, &[]);
        check(step(1, 3, true, 0), [4, 1, -9650, 0x400, 0, 1], stand, &[]);
        // The leap keeps its speed along the floor; the neck has been set.
        let ends: Vec<i64> = lua.load("return ENDS()").eval().unwrap();
        assert_eq!(ends, [30, 40, 1]);
    }

    #[test]
    fn a_zombie_without_0x40_draws_its_stagger_counter_again() {
        // The walk's clip 0, its stagger, one draw: 7 & 0xF + 0x10.
        assert_eq!(handgun_hit(6), (0, 0x17, 1, 0, 1));
        assert_eq!(handgun_hit(0x46), (1, 1, 1, 4, 0));
    }

    /// `FUN_00455170` (`Routine_1` 0xD, which room 114's `main_05` sets on
    /// Claire A as it lets its zombie go) begins the zombie again as
    /// `Em10_Init` does: its third draw is `At_sce_no` (0x455235), and it
    /// forgets a stagger (`At_obj_no`, 0x455210), `+0x230` and `D_life`.
    /// There the original's draw left the zombie a stagger for its third
    /// Browning hit where `Em10_Init`'s, kept, knocked it back.
    #[test]
    fn rising_again_forgets_a_stagger_and_draws_its_counter_again() {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        let library = include_str!("../../games/re2/lib/zombie.lua");
        lua.load(format!(
            "local DRAWS = {{ 3, 1, 0x2B }}
             local w = {{ r = {{ [0] = 1, 0xD, 0, 0 }}, vars = {{ [3] = 1, [4] = -14, [11] = 2 }},
                 d_life = 0, drawn = 0 }}
             local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
             function e:routine(i) return w.r[i] end
             function e:set_routine(i, v) w.r[i] = v end
             function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
             function e:var(i) return w.vars[i] or 0 end
             function e:set_var(i, v) w.vars[i] = v end
             function e:set_d_life(v) w.d_life = v end
             function e:kind() return 6 end
             function e:rnd() w.drawn = w.drawn + 1 return DRAWS[w.drawn] or 0 end
             local zombie = (function() {library} end)()
             zombie.run(e, {{}})
             R = {{ w.vars[3], w.vars[4], w.vars[11], w.d_life, w.vars[0], w.drawn }}"
        ))
        .exec()
        .unwrap();
        let r: Vec<i64> = lua.globals().get("R").unwrap();
        // 0x2B & 0xF + 0x10; the walk is clip 2 by the second draw's odd.
        assert_eq!(r, [0, 0x1B, 0, 0xD, 2, 3]);
        // What the counter decides two Browning hits (15 each) later: with 1
        // left, the third staggers (`Em10Dm00`, its walk's clip 0); with 0 or
        // under, it knocks back (`Em10Dm01`, clip 4).
        assert_eq!(weapon_hit(6, 3, 1).0, 0);
        assert_eq!(weapon_hit(6, 3, 1).3, 0);
        assert_eq!(weapon_hit(6, 3, 0).0, 1);
        assert_eq!(weapon_hit(6, 3, 0).3, 4);
    }

    /// `Em10_Init` under the new game's choice: what it leaves as
    /// `(life, flags, At_sce_no, draws)`. `Rnd` gives `draws` in turn and 0
    /// after; the room has one enemy, so the life gets its 15.
    fn zombie_init(setup: &str, draws: &[u8]) -> (i64, i64, i64, i64) {
        let lua = zombie_init_state(setup, draws);
        let r: Vec<i64> = lua.globals().get("R").unwrap();
        (r[0], r[1], r[2], r[3])
    }

    /// [`zombie_init`]'s run, kept for its other globals: `ENEMIES` (the
    /// room's count, 1 unless the setup says) and `MODEL_TYPE` go in, and
    /// `SKIN`, `PARTS0_Y` and `ROUTINES` (the four) come out beside `R`.
    fn zombie_init_state(setup: &str, draws: &[u8]) -> mlua::Lua {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        let library = include_str!("../../games/re2/lib/zombie.lua");
        lua.globals().set("DRAWS", draws.to_vec()).unwrap();
        lua.load(format!(
            "HARD, ARRANGE, ROOM, KIND, V = false, false, 0x11B, 0, {{}}
             ENEMIES, MODEL_TYPE, SKIN, PARTS0_Y, BURNS = 1, 0, 0, 0x1000, 0
             {setup}
             local w = {{ r = {{ [0] = 0, 0, 0, 0 }}, vars = {{}}, flags = 0, life = 0,
                 kind = KIND, drawn = 0 }}
             local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
             function e:routine(i) return w.r[i] end
             function e:set_routine(i, v) w.r[i] = v end
             function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
             function e:rnd() w.drawn = w.drawn + 1 return DRAWS[w.drawn] or 0 end
             function e:life() return w.life end
             function e:set_life(v) w.life = v end
             function e:var(i) return w.vars[i] or 0 end
             function e:set_var(i, v) w.vars[i] = v end
             function e:flags() return w.flags end
             function e:set_flags(v) w.flags = v end
             function e:kind() return w.kind end
             function e:set_kind(v) w.kind = v end
             function e:easy() return false end
             function e:enemies() return ENEMIES end
             function e:hard_mode() return HARD end
             function e:censorship_off() return ARRANGE end
             function e:room_code() return ROOM end
             function e:model_type() return MODEL_TYPE end
             function e:set_skin(v) SKIN = v end
             function e:set_parts0_y(v) PARTS0_Y = v end
             function e:burn_parts() BURNS = BURNS + 1 end
             local zombie = (function() {library} end)()
             zombie.run(e, V)
             R = {{ w.life, w.flags, w.vars[4], w.drawn }}
             ROUTINES = {{ w.r[0], w.r[1], w.r[2], w.r[3] }}"
        ))
        .exec()
        .unwrap();
        lua
    }

    /// `FUN_00456780` darkens the parts unless the work's `Routine_1` (byte
    /// +5) is 0x10, which `Em10_Init` never leaves it at: room 10A's burning
    /// zombie, an 0x10, reads 0x404040 in the original's `zp`, as room 100's
    /// 0x1F do. An unburnt body isn't darkened.
    #[test]
    fn a_burning_0x10_darkens_its_parts_as_every_id_does() {
        let file = include_str!("../../games/re2/enemy/10/enemy.lua");
        let variant = file
            .lines()
            .find_map(|line| line.strip_prefix("local VARIANT <const> = "))
            .unwrap();
        for (kind, burns) in [(0x86, 1), (0x06, 0)] {
            let lua = zombie_init_state(&format!("V = {variant}; KIND = {kind}"), &[]);
            assert_eq!(
                lua.globals().get::<i64>("BURNS").unwrap(),
                burns,
                "Type {kind:#x}"
            );
        }
    }

    /// Room 207's three 0x1F zombies have `Model_type` 1: `Em10_Init`
    /// (0x451A80) still draws the three `Rnd` of the skin roll, since
    /// `Model_type & 0xC0` is clear, and then `& 0x3F` picks skin 1. With
    /// `Type` 6 the routines are 1,1,0,0, and with `Type` 0 they are 1,0,0,0.
    #[test]
    fn a_1f_with_model_type_1_draws_three_for_its_skin_and_wears_skin_1() {
        let file = include_str!("../../games/re2/enemy/1f/enemy.lua");
        assert!(file.contains("VARIANT <const> = { skins = true }"));
        let variant = "V = { skins = true }; MODEL_TYPE = 1; ENEMIES = 4";
        for (kind, routines) in [(6, [1, 1, 0, 0]), (0, [1, 0, 0, 0])] {
            let lua = zombie_init_state(
                &format!("{variant}; KIND = {kind}"),
                &[0, 0, 0, 0, 0, 3, 7, 9],
            );
            let globals = lua.globals();
            let r: Vec<i64> = globals.get("R").unwrap();
            assert_eq!(r[3], 8, "five draws and the skin's three");
            assert_eq!(globals.get::<i64>("SKIN").unwrap(), 1);
            assert_eq!(globals.get::<Vec<i64>>("ROUTINES").unwrap(), routines);
        }
        // `Model_type` 0x40 skips the roll's three draws. The skin isn't
        // asserted: on this path (`& 0xC0` set, `& 0x3F` zero) the original
        // takes it from the low bits of the work's pointer (0x4522A6 to
        // 0x4522F0), which arklay doesn't model.
        let lua = zombie_init_state("V = { skins = true }; MODEL_TYPE = 0x40", &[]);
        let r: Vec<i64> = lua.globals().get("R").unwrap();
        assert_eq!(r[3], 5);
    }

    /// A 0x12 draws twice more for its look: an odd first is the other head
    /// (bit 0 of the skin past 1), an even second the other clothes (bit 1).
    #[test]
    fn a_12_draws_two_for_one_of_its_four_looks() {
        let file = include_str!("../../games/re2/enemy/12/enemy.lua");
        assert!(file.contains("VARIANT <const> = { looks = true }"));
        for (draws, skin) in [([4, 7], 1), ([5, 7], 2), ([4, 6], 3), ([5, 6], 4)] {
            let lua =
                zombie_init_state("V = { looks = true }", &[0, 0, 0, 0, 0, draws[0], draws[1]]);
            let r: Vec<i64> = lua.globals().get("R").unwrap();
            assert_eq!(r[3], 7, "five draws and the look's two");
            assert_eq!(lua.globals().get::<i64>("SKIN").unwrap(), skin);
        }
    }

    /// Room 207's slot 0 is a 0x13: five draws, as every id, and `Parts0_pos_y`
    /// 0xE66, so it stands taller.
    #[test]
    fn a_13_draws_five_and_stands_taller() {
        let variant = include_str!("../../games/re2/enemy/13/enemy.lua");
        assert!(variant.contains("VARIANT <const> = { parts0_y = 0xE66 }"));
        let lua = zombie_init_state("V = { parts0_y = 0xE66 }; KIND = 6", &[]);
        let r: Vec<i64> = lua.globals().get("R").unwrap();
        assert_eq!(r[3], 5);
        assert_eq!(lua.globals().get::<i64>("PARTS0_Y").unwrap(), 0xE66);
        assert_eq!(
            lua.globals().get::<Vec<i64>>("ROUTINES").unwrap(),
            [1, 1, 0, 0]
        );
    }

    /// `Em10_Init` adds 15 to the life only while `BYTE_00989eeb`, the room's
    /// enemy count, is under 4: room 207's four get none.
    #[test]
    fn four_enemies_get_no_life_bonus() {
        assert_eq!(zombie_init("ENEMIES = 4", &[]).0, 70);
        assert_eq!(zombie_init("ENEMIES = 3", &[]).0, 85);
    }

    #[test]
    fn a_hard_zombie_has_five_times_the_life_and_the_quick_step() {
        assert_eq!(zombie_init("", &[]), (85, 0, 0x10, 5));
        assert_eq!(
            zombie_init("HARD = true", &[0, 0, 0, 0, 0, 3]),
            (425, 0x8000, 0x23, 6)
        );
        assert_eq!(zombie_init("HARD, ROOM = true, 0x610", &[]).0, 255);
        assert_eq!(zombie_init("HARD, V = true, { life = 0xFA }", &[]).0, 1250);
        // A crawler halves what HARD gave it, and kind 5 still ends dead.
        assert_eq!(zombie_init("HARD, KIND = true, 1", &[]).0, 212);
        assert_eq!(zombie_init("HARD, KIND = true, 5", &[]).0, -1);
    }

    #[test]
    fn arrange_mode_gives_one_zombie_in_three_the_quick_step() {
        // The roll's two draws, shifted 0: 1 isn't a multiple of 3.
        assert_eq!(
            zombie_init("ARRANGE = true", &[0, 0, 0, 0, 0, 0, 1]),
            (85, 0, 0x10, 7)
        );
        assert_eq!(
            zombie_init("ARRANGE = true", &[0, 0, 0, 0, 0, 0, 3, 5]),
            (85, 0x8000, 0x25, 8)
        );
    }

    #[test]
    fn the_scripts_call_only_what_the_sandbox_has() {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        for script in SCRIPTS {
            for library in ["math.", "os.", "io.", "utf8.", "debug.", "coroutine."] {
                assert!(!script.contains(library), "{library} isn't in the sandbox");
            }
            // The pack's `require`, for the scripts that share `lib/spurt.lua`.
            if script.contains("require(\"/lib/spurt\")") {
                lua.load(with_spurt(script)).exec().unwrap();
            } else {
                lua.load(script).exec().unwrap();
            }
        }
        let method: mlua::Function = lua
            .load("return function(e, name) return e[name] end")
            .eval()
            .unwrap();
        let mut api = Api {
            em: std::ptr::null_mut(),
            l: std::ptr::null_mut(),
        };
        lua.scope(|scope| {
            let e = scope.create_userdata_ref_mut(&mut api)?;
            // Each name once: the lookups share the sandbox's budget.
            let names: std::collections::BTreeSet<String> = SCRIPTS
                .iter()
                .flat_map(|script| script.split("e:").skip(1))
                .map(|call| {
                    call.chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect()
                })
                // The end of a word, in a comment.
                .filter(|name: &String| !name.is_empty())
                .collect();
            for name in names {
                let found: mlua::Value = method.call((&e, name.as_str()))?;
                assert!(!found.is_nil(), "e:{name} has no binding");
            }
            Ok(())
        })
        .unwrap();
    }

    /// A handgun's hit in the first band: the flinch and its blood, then the
    /// leap aside once the clip ends, with no draw.
    #[test]
    fn a_spider_hit_in_the_first_band_leaps_aside() {
        let spider = run_spider_with(0, &[], 4, "ROUTINES = { [0] = 2, 2, 0, 0 }; CLIP_LEN = 3");
        assert_eq!(spider.1, [1]);
        assert_eq!((spider.get("r0"), spider.get("r1")), (1, 9));
        assert_eq!((spider.get("bloods"), spider.get("drawn")), (1, 0));
    }

    /// Past the first band, `BYTE_005286f4` picks the walk, the leap or the
    /// turn.
    #[test]
    fn a_spider_hit_lower_down_picks_its_way_by_rnd() {
        for (draw, routine) in [(0, 1), (1, 9), (5, 5), (7, 5)] {
            let spider = run_spider_with(
                0,
                &[draw],
                4,
                "ROUTINES = { [0] = 2, 2, 0, 0 }; CLIP_LEN = 3; DAMAGE_NO = 4",
            );
            assert_eq!((spider.get("r1"), spider.get("drawn")), (routine, 1));
        }
    }

    /// A magnum's hit takes off the leg `Rnd` picks, its two parts thrown,
    /// while more than two are left, and then it leaps aside.
    #[test]
    fn a_spiders_magnum_hit_takes_a_leg_off() {
        let spider = run_spider_with(
            0,
            &[2],
            4,
            "ROUTINES = { [0] = 2, 5, 0, 0 }; VARS = { [13] = 8 }; CLIP_LEN = 3",
        );
        assert_eq!((spider.get("lost"), spider.get("blown")), (1 << 2, 2));
        assert_eq!((spider.get("r0"), spider.get("r1")), (1, 9));
        let spider = run_spider_with(
            0,
            &[2],
            1,
            "ROUTINES = { [0] = 2, 5, 0, 0 }; VARS = { [13] = 2 }; CLIP_LEN = 3",
        );
        assert_eq!((spider.get("lost"), spider.get("blown")), (0, 0));
        assert_eq!(spider.get("bloods"), 1);
    }

    /// A handgun's hit on a wall: blood 400 out from the wall, then the climb
    /// (`Routine_1` 4) with its quarter turn.
    #[test]
    fn a_wall_spider_hit_climbs_away() {
        let spider = run_spider_with(
            9,
            &[],
            1,
            "ROUTINES = { [0] = 2, 2, 0, 0 }; VARS = { [2] = 3 }; CLIP_LEN = 3",
        );
        assert_eq!((spider.get("r0"), spider.get("r1")), (1, 4));
        assert_eq!((spider.get("bloods"), spider.get("rot_by")), (1, 400));
    }

    /// A handgun's death on the ceiling: 800 down, clip 12 with `Cdir_z`
    /// cleared, then a fall that speeds up by 0x28 a tick until it lies on
    /// `Ground` as a floor spider's body.
    #[test]
    fn a_ceiling_spider_falls_to_the_floor_when_killed() {
        let setup = "ROUTINES = { [0] = 3, 2, 0, 0 }; VARS = { [2] = 1, [30] = 0 }; \
                     POS = { 0, -7200, 0 }; CLIP_LEN = 1000";
        let spider = run_spider_with(0x43, &[0; 8], 1, setup);
        assert_eq!(spider.1, [0xC]);
        assert_eq!((spider.get("r2"), spider.get("pos_y")), (1, -6400));
        assert_eq!((spider.get("cdir_z"), spider.get("bloods")), (0, 1));
        let spider = run_spider_with(0x43, &[0; 8], 40, setup);
        assert_eq!((spider.get("kind_var"), spider.get("pos_y")), (0, 0));
        assert_eq!(spider.get("be") & 0x0400_0042, 0x0400_0042);
    }

    /// A handgun's death in water: it falls on its back, its body floats
    /// at the water's level, and it gets a life of 1 for one more shot.
    #[test]
    fn a_spiders_handgun_death_leaves_a_body_floating() {
        let spider = run_spider_with(
            0,
            &[0x25],
            4,
            "ROUTINES = { [0] = 3, 2, 0, 0 }; CLIP_LEN = 3; SEQ_END = 0x80000; \
             WATER_LEVEL = -180",
        );
        assert_eq!(spider.1, [0xC]);
        assert_eq!((spider.get("r0"), spider.get("life")), (7, 1));
        assert_eq!((spider.get("revived"), spider.get("died")), (1, 1));
        assert_eq!(spider.get("y"), 0x46 - 180);
        // Floating at -110, the body is above the player's 0 too.
        assert_eq!(spider.get("be") & 0x1C00_0000, 0xC00_0000);
        assert_eq!(
            (spider.get("r1"), spider.get("timer2")),
            (1, (0x25 & 0x1F) + 0x1E)
        );
    }

    /// What `FUN_004732a0` sent: each young spider's `Type`, facing and the
    /// init's draw it was given.
    fn sent_young(setup: &str, draws: &[u8]) -> (Vec<(i64, i64, i64)>, i64) {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        lua.load(setup).exec().unwrap();
        let script = include_str!("../../games/re2/enemy/25/enemy.lua");
        lua.globals().set("DRAWS", draws.to_vec()).unwrap();
        lua.globals().set("KIND", 0).unwrap();
        let table = lua
            .load(format!(
                "{SPIDER_STUB}
                 {script}
                 update(e)
                 local sent = {{}}
                 for _, spawn in ipairs(w.spawns) do
                     sent[#sent + 1] = {{ spawn.kind, spawn.angle, spawn.drawn }}
                 end
                 return {{ sent = sent, drawn = drawn }}"
            ))
            .eval::<mlua::Table>()
            .unwrap();
        let sent = table
            .get::<mlua::Table>("sent")
            .unwrap()
            .sequence_values::<Vec<i64>>()
            .map(|spawn| {
                let spawn = spawn.unwrap();
                (spawn[0], spawn[1], spawn[2])
            })
            .collect();
        (sent, table.get("drawn").unwrap())
    }

    /// A magnum's death on the floor sends `(Rnd & 3) + 6` young, each
    /// facing `Rnd << 4` and with its init's draw made after that.
    #[test]
    fn a_spiders_blown_death_sends_young() {
        let setup = "ROUTINES = { [0] = 3, 5, 0, 0 }; FREE = 32; IN_PLAY = 1";
        let mut draws = vec![0x41, 0x12, 0x34, 0x56, 0x78];
        draws.resize(64, 0);
        let (sent, _) = sent_young(setup, &draws);
        // `(0x41 & 3) + 6`.
        assert_eq!(sent.len(), 7);
        assert_eq!(sent[0], (0x2002, 0x12 << 4, 0x134));
        assert_eq!(sent[1], (0x2002, 0x56 << 4, 0x178));
        // Short of works, it sends what it can; with 17 in play, none.
        let (sent, _) = sent_young(&format!("{setup}; FREE = 2"), &draws);
        assert_eq!(sent.len(), 2);
        let (sent, _) = sent_young(
            "ROUTINES = { [0] = 3, 5, 0, 0 }; FREE = 32; IN_PLAY = 17",
            &draws,
        );
        assert!(sent.is_empty());
        // In water, bit 0 picks the swim.
        let (sent, _) = sent_young(&format!("{setup}; VARS = {{ [14] = -180 }}"), &draws);
        assert_eq!(sent[0].0, 0x2003);
    }

    const YOUNG_STUB: &str = "
        w.old = { 0, 0, 0 }
        w.dc = 0
        function e:old_pos() return w.old[1], w.old[2], w.old[3] end
        function e:set_pos(x, y, z) w.pos = { x, y, z } end
        function e:set_kind(v) w.kind = v end
        function e:damage_cnt() return w.dc end
        function e:set_damage_cnt(v) w.dc = v end
        function e:player_at_w() return 450 end
        function e:player_floor() return 0 end
        function e:pl_routine(i) return w.pl[i] end
        w.spl = SPL or { [0] = 1, 0, 0, 0 }
        w.spl_life = 200
        function e:splayer_work_pos() return e:splayer_pos() end
        function e:splayer_at_w() return 250 end
        function e:splayer_floor() return SPL_FLOOR or 0 end
        function e:splayer_routine(i) return w.spl[i] end
        function e:splayer_life_down(down, mode)
            w.spl_life = w.spl_life - down
            w.spl_mode = mode
        end
        function e:kill() w.be = 0; w.r = { [0] = 0, 0, 0, 0 }; w.died = 1 end
        function e:pl_life_down(down)
            w.pl_life = w.pl_life - down
            return 0
        end
    ";

    fn run_young(kind: u16, draws: &[u8], ticks: usize, setup: &str) -> Spider {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        lua.load(setup).exec().unwrap();
        let script = include_str!("../../games/re2/enemy/26/enemy.lua");
        lua.globals().set("DRAWS", draws.to_vec()).unwrap();
        lua.globals().set("KIND", kind).unwrap();
        lua.load(format!(
            "{SPIDER_STUB}
             {YOUNG_STUB}
             {script}
             for _ = 1, {ticks} do update(e) end
             return {{ r0 = w.r[0], r1 = w.r[1], r2 = w.r[2], r3 = w.r[3], life = w.life,
                 be = w.be, kind = w.kind, angle = w.angle, spd = w.spd[1], spd_y = w.spd[2],
                 timer = w.timers[0], drawn = drawn, t21c = w.vars[0] or 0,
                 wobble = w.vars[1] or 0, rate = w.vars[4] or 0, pos_y = w.pos[2],
                 effects = w.bloods, sounds = #w.sounds, died = w.died, pl0 = w.pl[0],
                 pl_life = w.pl_life, pl_dc = w.pl_dc, bit = w.vars[2] or 0,
                 spl_life = w.spl_life, spl_mode = w.spl_mode or -1,
                 to_partner = w.vars[7] or 0 }}"
        ))
        .eval::<mlua::Table>()
        .map(|table| {
            let fields = "r0 r1 r2 r3 life be kind angle spd spd_y timer drawn t21c wobble \
                rate pos_y effects sounds died pl0 pl_life pl_dc bit spl_life spl_mode to_partner"
                .split_whitespace()
                .map(|name| (name.to_string(), table.get::<i64>(name).unwrap()))
                .collect();
            Spider(fields, Vec::new())
        })
        .unwrap()
    }

    /// `FUN_004736a0`: a life of 1, `Routine_1` by `Type`, and the wait
    /// before a jump from `Rnd`, or from the draw the spider made for it.
    #[test]
    fn a_young_spiders_init() {
        let young = run_young(0x2002, &[0x3F], 1, "");
        assert_eq!((young.get("r0"), young.get("r1")), (1, 1));
        assert_eq!((young.get("life"), young.get("t21c")), (1, 0x1F));
        assert_eq!((young.get("wobble"), young.get("drawn")), (0x78, 1));
        assert_eq!(young.get("be"), 0x4C0_0001);
        let young = run_young(0x2002, &[0x3F], 1, "VARS = { [6] = 0x125 }");
        assert_eq!((young.get("t21c"), young.get("drawn")), (5, 0));
        // The room's template only poses.
        let young = run_young(0x2000, &[0], 1, "");
        assert_eq!((young.get("r1"), young.get("life")), (0, -1));
        assert_eq!(young.get("kind"), 0x6000);
        assert_eq!(young.get("be"), 0x4C8_044B);
        // Sent from a wall or the ceiling, it falls; from water, it swims.
        assert_eq!(run_young(0x2004, &[0], 1, "").get("r1"), 2);
        assert_eq!(run_young(0x2003, &[0], 1, "").get("r1"), 4);
    }

    /// The walk's wait counts `(Rnd + 0x1E) & 0x3F`, then the run goes at
    /// `(Rnd & 0x3F) + 0x5A` for `Rnd & 0x4E` ticks, swaying by 0x78.
    #[test]
    fn a_young_spider_waits_then_runs() {
        // Init, then the wait: 2 ticks, and toward the player on draw 1.
        let draws = [0, 0x24, 1, 0x10, 0x0E, 0, 0, 0, 0];
        let young = run_young(0x2002, &draws, 2, "");
        assert_eq!((young.get("r2"), young.get("timer")), (0, 1));
        assert_eq!(young.get("rate"), 0x40);
        let young = run_young(0x2002, &draws, 4, "");
        assert_eq!((young.get("r2"), young.get("r3")), (1, 0));
        let young = run_young(0x2002, &draws, 5, "");
        assert_eq!((young.get("r3"), young.get("spd")), (1, 0x10 + 0x5A));
        assert_eq!(young.get("timer"), 0x0E - 1);
        assert_eq!(young.get("wobble"), -0x78);
        // A draw of 0 for the way runs away, as `1 << 0` is in 0x1111.
        let young = run_young(0x2002, &[0, 0x24, 0], 2, "");
        assert_eq!(young.get("rate"), 0xC0);
    }

    /// With the player in reach and faced, the jump starts at -300 up and
    /// bites once on the way.
    #[test]
    fn a_young_spider_jumps_and_bites() {
        let setup = "DIST = 300; TARGET = 0; POS = { 0, 0, 0 }";
        let young = run_young(0x2002, &[0; 16], 2, setup);
        assert_eq!(young.get("r1"), 3);
        let young = run_young(0x2002, &[0; 16], 3, setup);
        assert_eq!(young.get("spd_y"), -300 + 0x28);
        assert_eq!((young.get("pl0"), young.get("pl_dc")), (2, 0x80));
        assert_eq!((young.get("pl_life"), young.get("bit")), (199, 1));
        assert_eq!(young.get("angle"), 0x800);
    }

    /// The wait picks the nearer of the player and the partner with them
    /// (`+0x218`), the partner when they're as near.
    #[test]
    fn a_young_spider_goes_after_the_nearer_of_the_two() {
        let after = |setup: &str| {
            let setup = format!("DIST = 3000; {setup}");
            run_young(0x2002, &[0; 16], 2, &setup).get("to_partner")
        };
        assert_eq!(after("SPLAYER = { 0, 0, 0 }; L_SPL = 0x400007D0"), 1);
        assert_eq!(after("SPLAYER = { 0, 0, 0 }; L_SPL = 0x40000BB8"), 1);
        assert_eq!(after("SPLAYER = { 0, 0, 0 }; L_SPL = 0x40000BB9"), 0);
        assert_eq!(after("L_SPL = 0x400007D0"), 0);
    }

    /// The jump at the partner is by the whole of `L_spl`, signed: the spider
    /// first on their list never makes it, and the second always does.
    #[test]
    fn a_young_spider_jumps_at_the_partner_by_the_signed_l_spl() {
        let jumps = |l_spl: &str, more: &str| {
            let setup = format!(
                "TARGET = 0; SPLAYER = {{ 0, 0, 0 }}; L_SPL = {l_spl}; VARS = {{ [7] = 1 }}
                 ROUTINES = {{ [0] = 1, 1, 0, 1 }} {more}"
            );
            run_young(0x2002, &[0; 16], 1, &setup).get("r1") == 3
        };
        assert!(!jumps("0x40000320", ""));
        assert!(jumps("0x80002710", ""));
        assert!(jumps("0xC0002710", ""));
        assert!(jumps("0x7CF", ""));
        assert!(!jumps("0x7D0", ""));
        assert!(!jumps("0x80002710", "SPLAYER_DC = 0x80"));
    }

    /// The jump that misses the player bites the partner with them for 1
    /// (`Spl_life_down` with 1), once.
    #[test]
    fn a_young_spider_bites_the_partner() {
        let jump = "SPLAYER = { 0, 0, 0 }; L_SPL = 0x80000103; ROUTINES = { [0] = 1, 3, 1, 0 }
                    POS = { 0, -900, 0 }";
        let young = run_young(0x2002, &[0; 16], 2, jump);
        assert_eq!((young.get("spl_life"), young.get("spl_mode")), (199, 1));
        assert_eq!((young.get("pl_life"), young.get("pl_dc")), (200, 0));
        assert_eq!((young.get("bit"), young.get("angle")), (1, 0x800));
        // Their `At_w` and 10 is as far as it reaches.
        let far = jump.replace("0x80000103", "0x80000104");
        assert_eq!(run_young(0x2002, &[0; 16], 1, &far).get("bit"), 0);
        let hurt = format!("{jump} SPLAYER_DC = 0x80");
        assert_eq!(run_young(0x2002, &[0; 16], 1, &hurt).get("bit"), 0);
    }

    /// The partner kills one they walk or run over, on its floor.
    #[test]
    fn a_young_spider_dies_under_the_partner() {
        let dies = |more: &str| {
            let setup = format!(
                "SPLAYER = {{ 0, 0, 0 }}; L_SPL = 0x400001F3; VARS = {{ [0] = 9 }}
                 ROUTINES = {{ [0] = 1, 1, 0, 1 }}; SPL = {{ [0] = 1, 1, 0, 0 }}; {more}"
            );
            run_young(0x2002, &[0; 16], 1, &setup).get("r0") == 3
        };
        assert!(dies(""));
        assert!(!dies("SPL = { [0] = 1, 0, 0, 0 }"));
        assert!(!dies("L_SPL = 0x400001F4"));
        assert!(!dies("SPL_FLOOR = 1"));
    }

    /// Off the floor it falls at up to 800 a tick and lands on `Ground`.
    #[test]
    fn a_young_spider_falls_to_ground() {
        let young = run_young(0x2004, &[0; 16], 2, "POS = { 0, -500, 0 }");
        assert_eq!((young.get("r1"), young.get("spd_y")), (2, 0x50));
        let young = run_young(0x2004, &[0; 16], 8, "POS = { 0, -500, 0 }");
        assert_eq!((young.get("r1"), young.get("pos_y")), (1, 0));
        assert_eq!(young.get("be") & 0x400_0002, 0x400_0000);
    }

    /// The death: sound 7 and an effect, and the work goes the tick after.
    #[test]
    fn a_young_spider_dies() {
        let setup = "ROUTINES = { [0] = 3, 2, 0, 0 }";
        let young = run_young(0x2002, &[], 1, setup);
        assert_eq!((young.get("sounds"), young.get("effects")), (1, 1));
        assert_eq!(young.get("died"), 0);
        let young = run_young(0x2002, &[], 2, setup);
        assert_eq!((young.get("died"), young.get("be")), (1, 0));
    }

    /// `SPIDER_STUB`'s work with what `enemy/27/enemy.lua` needs on top:
    /// `Goto00` and `Goto00_ck` as the engine's (toward `TARGET`, or toward
    /// `DEST_TARGET` for `Dest`), `Add_speedXYZ` along x, the clip's fields,
    /// and `TIMERS`, `SPEED` and `PL_DC` to start from.
    const EMBRYO_STUB: &str = "
        w.timers = TIMERS or { [0] = 0, 0, 0, 0 }
        w.spd = SPEED or w.spd
        w.move_no, w.move_cnt, w.hokan, w.xz, w.hidden, w.shadow = 0, 0, 0, 0, 0, -1
        w.unseen = UNSEEN or 0
        w.be = BE or w.be
        w.rot_by = -1
        w.oba = -1
        function e:set_oba_count(n) w.oba = n end
        function e:hidden_parts() return w.hidden end
        function e:unseen_parts() return w.unseen end
        function e:set_unseen_parts(v) w.unseen = v end
        w.part_rgb = {}
        function e:set_part_rgb(part, rgb) w.part_rgb[part] = rgb end
        function e:parent_apply(part, x, y, z) return x, y, z end
        function e:parent_part(part) return 0, 0, 0 end
        function e:clip(n, c, h)
            w.clips[#w.clips + 1] = n
            w.move_no, w.move_cnt, w.hokan, w.frame = n, c, h, 0
        end
        function e:move_no() return w.move_no end
        function e:set_move_no(v) w.move_no = v end
        function e:set_hokan(v) w.hokan = v end
        function e:set_kind(v) w.kind = v end
        function e:set_hidden_parts(v) w.hidden = v end
        function e:set_shadow(v) w.shadow = v end
        function e:dest() return 7, 7 end
        function e:goto_ck(x, z, rate)
            local to = (x == 7 and z == 7) and (DEST_TARGET or target) or target
            return turn_within(w.angle, to, rate)
        end
        function e:goto_point(x, z, rate) w.angle = goto_angle(w.angle, target, rate) end
        function e:add_speed_xz() w.xz = w.xz + 1 end
        function e:add_speed_xyz()
            w.pos = { w.pos[1] + w.spd[1], w.pos[2] + w.spd[2], w.pos[3] }
        end
        function e:rot_apply(ax, ay, az, x, y, z) w.rot_by = ay; return x, y, z end
        function e:pl_damage_cnt() return PL_DC or 0 end
        function e:effect() w.blown = w.blown + 1 end
        function e:body_effect() w.bloods = w.bloods + 1 end
        w.size = -1
        function e:set_size(v) w.size = v end
        function e:kill() w.be = 0; w.r = { [0] = 0, 0, 0, 0 }; w.died = 1 end
        for _, name in ipairs({ 'set_damage_cnt', 'set_damage_no', 'set_atd', 'spd' }) do
            e[name] = function() end
        end
    ";

    /// What `run_embryo` leaves, by name.
    fn run_embryo(kind: u16, draws: &[u8], ticks: usize, setup: &str) -> Spider {
        let (lua, budget) = crate::lua::new_sandboxed_state().unwrap();
        lua.load(setup).exec().unwrap();
        // Each tick is a call of its own, with its own budget, as in the game.
        lua.globals()
            .set(
                "refill",
                lua.create_function(move |_, ()| {
                    budget.begin();
                    Ok(())
                })
                .unwrap(),
            )
            .unwrap();
        let script = include_str!("../../games/re2/enemy/27/enemy.lua");
        lua.globals().set("DRAWS", draws.to_vec()).unwrap();
        lua.globals().set("KIND", kind).unwrap();
        lua.globals()
            .set(
                "goto_angle",
                lua.create_function(|_, (angle, to, rate): (u16, u16, i32)| {
                    Ok(goto(angle, to, rate))
                })
                .unwrap(),
            )
            .unwrap();
        lua.globals()
            .set(
                "turn_within",
                lua.create_function(|_, (angle, to, rate): (u16, u16, i32)| {
                    Ok(turn_within(angle, to, rate))
                })
                .unwrap(),
            )
            .unwrap();
        lua.load(format!(
            "{SPIDER_STUB}
             {EMBRYO_STUB}
             {LATCH_STUB}
             {script}
             for _ = 1, {ticks} do refill(); update(e) end
             return {{ r0 = w.r[0], r1 = w.r[1], r2 = w.r[2], r3 = w.r[3], life = w.life,
                 be = w.be, kind = w.kind, angle = w.angle, spd = w.spd[1], spd_y = w.spd[2],
                 timer0 = w.timers[0], timer1 = w.timers[1], timer2 = w.timers[2],
                 timer3 = w.timers[3], drawn = drawn, h0 = w.vars[0] or 0,
                 h5 = w.vars[5] or 0, rgb = w.vars[6] or 0, pos_x = w.pos[1],
                 pos_y = w.pos[2], effects = w.bloods, squash_effects = w.blown,
                 died = w.died, move_no = w.move_no, move_cnt = w.move_cnt,
                 hokan = w.hokan, frame = w.frame, clips = #w.clips, xz = w.xz,
                 hidden = w.hidden, unseen = w.unseen, shadow = w.shadow, rot_by = w.rot_by,
                 oba = w.oba, part0 = w.part_rgb[0] or -1, part9 = w.part_rgb[9] or -1,
                 size = w.size }}"
        ))
        .eval::<mlua::Table>()
        .map(|table| {
            let fields = "r0 r1 r2 r3 life be kind angle spd spd_y timer0 timer1 timer2 \
                timer3 drawn h0 h5 rgb pos_x pos_y effects squash_effects died move_no \
                move_cnt hokan frame clips xz hidden unseen shadow rot_by oba part0 part9 size"
                .split_whitespace()
                .map(|name| (name.to_string(), table.get::<i64>(name).unwrap()))
                .collect();
            Spider(fields, Vec::new())
        })
        .unwrap()
    }

    /// What the latch (`FUN_00475280`) needs of the player on top of
    /// `EMBRYO_STUB`, where the stubs before it don't have it already: their
    /// routines, facing and parts, and the presses.
    const LATCH_STUB: &str = "
        e.pl_routine = e.pl_routine or function(_, i) return w.pl[i] end
        e.pl_set_routine = e.pl_set_routine or function(_, a, b, c, d) w.pl = { [0] = a, b, c, d } end
        e.pl_set_routine_at = e.pl_set_routine_at or function(_, i, v) w.pl[i] = v end
        e.pl_hold = e.pl_hold or function(_) w.held = 1 end
        e.pl_set_sub1 = e.pl_set_sub1 or function() end
        e.player_angle = e.player_angle or function(_) return 0 end
        e.player_part_point = e.player_part_point or function(_, part) return 0, PART_Y or -1000, 0 end
        e.direction_from_player = e.direction_from_player or function(_) return 0 end
        e.gacha = e.gacha or function(_) return PRESS or false end
        e.noise = e.noise or function(_) return 0 end
        e.set_pos = e.set_pos or function(_, x, y, z) w.pos = { x, y, z } end
        e.set_pos_y = e.set_pos_y or function(_, y) w.pos[2] = y end
        e.damage_cnt = e.damage_cnt or function(_) return 0 end
        e.sound = e.sound or function() end
        e.player_life = e.player_life or function(_) return 200 end
    ";

    /// `FUN_00475280`'s `Routine_2` 5: the player is caught when `Timer0`
    /// runs out, and four ticks after the latch climbs on (6).
    #[test]
    fn the_latch_climbs_four_ticks_after_the_catch() {
        let setup = "ROUTINES = { [0] = 1, 4, 5, 0 } TIMERS = { [0] = 0, 0, 0, 0 }";
        let embryo = run_embryo(0x2003, &[0; 16], 4, setup);
        assert_eq!(routines(&embryo), (1, 4, 6, 0));
        let embryo = run_embryo(0x2003, &[0; 16], 3, setup);
        assert_eq!(routines(&embryo), (1, 4, 5, 0));
    }

    fn routines(embryo: &Spider) -> (i64, i64, i64, i64) {
        (
            embryo.get("r0"),
            embryo.get("r1"),
            embryo.get("r2"),
            embryo.get("r3"),
        )
    }

    /// `FUN_004742e0`: a free embryo (`Type` 3) draws its life twice and
    /// crawls; the room's template (`Type` 0) draws once, hides and does
    /// nothing after. A hide is the parts' `Be_flg` `0x4000` (posed, not
    /// drawn), never bit 0: the original's `zp` lists none of its parts
    /// (`sweep_300_claire_a_idle`). The init gives every embryo `nOba` 1, and then the
    /// template and the rider in a host (`Type` 1) 0, so a slot's next
    /// embryo doesn't keep the last one's 0.
    #[test]
    fn an_embryos_init() {
        let embryo = run_embryo(3, &[1, 0], 1, "");
        assert_eq!(routines(&embryo), (1, 1, 0, 0));
        assert_eq!(embryo.get("oba"), 1);
        assert_eq!(run_embryo(2, &[1], 1, "").get("oba"), 1);
        assert_eq!(run_embryo(1, &[1], 1, "").get("oba"), 0);
        assert_eq!((embryo.get("life"), embryo.get("kind")), (2, 0x2003));
        assert_eq!(embryo.get("be") & 0x440_0002, 0x440_0002);
        assert_eq!((embryo.get("spd"), embryo.get("drawn")), (0x50, 2));
        assert_eq!((embryo.get("shadow"), embryo.get("rgb")), (400, 0x80_8080));
        let template = run_embryo(0, &[1], 1, "");
        assert_eq!(routines(&template), (1, 0, 0, 0));
        assert_eq!(template.get("oba"), 0);
        assert_eq!((template.get("life"), template.get("kind")), (2, 0x6000));
        assert_eq!(template.get("be") & 0x400_0000, 0);
        assert_eq!((template.get("unseen"), template.get("shadow")), (0x3FF, 0));
        assert_eq!(template.get("hidden"), 0, "every part stays in play");
        assert_eq!((embryo.get("unseen"), embryo.get("hidden")), (0, 0));
        assert_eq!(template.get("drawn"), 1);
        // The next tick does nothing, not even `Joint_move`.
        let template = run_embryo(0, &[1], 2, "");
        assert_eq!((template.get("drawn"), template.get("frame")), (1, 1));
        assert_eq!(routines(&template), (1, 0, 0, 0));
    }

    /// `FUN_00476060`'s last tick of growing (`Routine_2` 5, `Timer0` out)
    /// takes `Be_flg`'s 0x800 off with `Size` still short of 0x1000: the
    /// embryo is drawn at its full size from then on.
    #[test]
    fn a_spat_embryo_done_growing_is_drawn_whole() {
        let growing = |timer: u8| {
            let setup = format!(
                "ROUTINES = {{ [0] = 1, 6, 5, 0 }}; VARS = {{ [11] = 0xF00 }}
                 BE = 0x4400803; TIMERS = {{ [0] = {timer}, 1, 0, 0 }}"
            );
            run_embryo(0x2002, &[1; 8], 1, &setup)
        };
        let embryo = growing(1);
        assert_eq!((embryo.get("size"), embryo.get("r1")), (0xF30, 6));
        assert_ne!(embryo.get("be") & 0x800, 0);
        let embryo = growing(0);
        assert_eq!((embryo.get("size"), embryo.get("r1")), (0x1000, 1));
        assert_eq!(embryo.get("be") & 0x800, 0);
    }

    /// A `Type` 2 (`FUN_004742e0`) is drawn with parts 0, 2 and 3 only;
    /// its ride (`FUN_00476060`) shows part 1 at `Timer2` 0x3c and the rest
    /// as it drops. Part 0's drawn place is where its `Ground` is found.
    #[test]
    fn a_spat_embryo_shows_its_parts_as_it_comes_out() {
        let rider = run_embryo(2, &[1], 1, "");
        assert_eq!(routines(&rider), (1, 6, 0, 0));
        assert_eq!((rider.get("unseen"), rider.get("hidden")), (0x3F2, 0));
        // It starts at half its `Size`, under `Be_flg`'s 0x800.
        assert_eq!((rider.get("size"), rider.get("be") & 0x800), (0x800, 0x800));
        let setup = "ROUTINES = { [0] = 1, 6, 1, 0 } UNSEEN = 0x3F2";
        let riding = run_embryo(
            0x2002,
            &[0; 4],
            1,
            &format!("{setup} TIMERS = {{ [0] = 0x1E, 0, 0x3D, 0 }}"),
        );
        assert_eq!(riding.get("unseen"), 0x3F2);
        let riding = run_embryo(
            0x2002,
            &[0; 4],
            1,
            &format!("{setup} TIMERS = {{ [0] = 0x1E, 0, 0x3C, 0 }}"),
        );
        assert_eq!((riding.get("unseen"), riding.get("hidden")), (0x3F0, 0));
        let setup = "ROUTINES = { [0] = 1, 6, 2, 0 } UNSEEN = 0x3F0 POS = { 0, -9000, 0 }";
        let dropping = run_embryo(0x2002, &[0; 4], 1, setup);
        assert_eq!((dropping.get("unseen"), dropping.get("r2")), (0, 3));
        assert_eq!(dropping.get("hidden"), 0);
        // The ride's first tick lights all ten parts 0xC0C0C0 and each tick
        // takes 0x10101 off: the colour is on the parts (`Poly_rgb`), which
        // the trace's `zp` sums, not only in the script's count.
        let lit = run_embryo(2, &[1; 8], 2, "");
        assert_eq!(routines(&lit), (1, 6, 1, 0));
        let rgb = lit.get("rgb");
        assert!(rgb == 0xC0_C0C0 || rgb == 0xBF_BFBF, "{rgb:#x}");
        assert_eq!((lit.get("part0"), lit.get("part9")), (rgb, rgb));
        assert_eq!(rider.get("part0"), -1, "the init writes no colour");
    }

    /// The crawl's first tick: `Timer0`, `Timer2`'s refill and `Rnd & 3`,
    /// the speed's steps, the turn by `Timer1`, and a step along the facing
    /// of six ticks before, not the body's.
    #[test]
    fn the_crawl_starts_and_steps() {
        let embryo = run_embryo(3, &[0, 0, 5, 3, 1], 2, "VARS = { [1] = 0x400 }");
        assert_eq!(embryo.get("drawn"), 5);
        assert_eq!(embryo.get("timer0"), 0x19 - 1);
        assert_eq!((embryo.get("timer2"), embryo.get("timer3")), (13, 6));
        // 0x50 - 10, then 13 * 3 as `Timer3` < `Timer2`.
        assert_eq!(embryo.get("spd"), 0x50 - 10 + 39);
        assert_eq!(embryo.get("rot_by"), 0x400);
        assert_eq!(embryo.get("pos_x"), 0x50 - 10 + 39);
        // `Dest` is behind it (0x800), on the left: `Timer1` -4 and -8 more.
        assert_eq!(embryo.get("timer1"), 0xFFF4);
        assert_eq!(embryo.get("angle"), 0xFFF4);
    }

    /// `Timer1` grows by 4 a tick toward `Dest`, and by 12 the other way
    /// while above -0x40 (the original's comparisons, both against -0x40).
    #[test]
    fn the_crawl_turns_by_timer1() {
        let embryo = run_embryo(3, &[1; 16], 4, "DEST_TARGET = 0x400");
        assert_eq!(
            (embryo.get("timer1"), embryo.get("angle")),
            (12, 4 + 8 + 12)
        );
        let embryo = run_embryo(3, &[1; 16], 3, "DEST_TARGET = 0xC00");
        assert_eq!(embryo.get("timer1"), 0x1_0000 - 24);
        assert_eq!(embryo.get("angle"), 0x1_0000 - 36);
    }

    /// After each tick the newest of the history is `Cdir_y` and the oldest
    /// is the facing five ticks before.
    #[test]
    fn the_history_shifts() {
        // `Timer1` -12, -24, -36, -48, -60, -64: the angles after ticks 2 to 7
        // are -12, -36, -72, -120, -180 and -244.
        let embryo = run_embryo(3, &[1; 32], 7, "DEST_TARGET = 0xC00");
        assert_eq!(embryo.get("angle"), 0x1_0000 - 244);
        assert_eq!(embryo.get("h5"), embryo.get("angle"));
        assert_eq!(embryo.get("h0"), 0x1_0000 - 12);
        // Tick 7 stepped along tick 1's facing.
        assert_eq!(embryo.get("rot_by"), 0);
    }

    /// As `Timer0` runs out, an odd draw slides (5), and another odd one
    /// rests (7) instead; an even one keeps crawling. `Timer0` refills.
    #[test]
    fn the_crawl_leaves_for_5_or_7() {
        let setup = "ROUTINES = { [0] = 1, 1, 1, 0 }; TIMERS = { [0] = 1, 0, 5, 2 }";
        let embryo = run_embryo(0x2003, &[1, 1, 1, 5], 1, setup);
        assert_eq!(routines(&embryo), (1, 7, 0, 0));
        assert_eq!((embryo.get("timer0"), embryo.get("drawn")), (0x19, 4));
        let embryo = run_embryo(0x2003, &[1, 1, 0, 5], 1, setup);
        assert_eq!(routines(&embryo), (1, 5, 0, 0));
        let embryo = run_embryo(0x2003, &[1, 0, 5], 1, setup);
        assert_eq!(routines(&embryo), (1, 1, 1, 0));
        assert_eq!((embryo.get("timer0"), embryo.get("drawn")), (0x19, 3));
    }

    /// `FUN_00474690`: within 3000 and facing the player within 0x80, the
    /// jump starts on the same tick.
    #[test]
    fn the_pre_jumps_when_faced_and_near() {
        let embryo = run_embryo(3, &[0; 8], 2, "DIST = 2999; TARGET = 0");
        assert_eq!(routines(&embryo), (1, 2, 1, 0));
        assert_eq!((embryo.get("spd"), embryo.get("spd_y")), (0x50 + 200, -180));
        assert_eq!((embryo.get("move_no"), embryo.get("hokan")), (2, 3));
        assert_eq!(embryo.get("drawn"), 2);
        let embryo = run_embryo(3, &[0; 8], 2, "DIST = 3000; TARGET = 0");
        assert_eq!(embryo.get("r1"), 1);
        let embryo = run_embryo(3, &[0; 8], 2, "DIST = 2999; TARGET = 0x100");
        assert_eq!(embryo.get("r1"), 1);
    }

    /// The jump rises at -180 less 15 a tick more each tick, takes clip 3
    /// once falling, and lands on `Ground` into the crawl or, on an odd
    /// draw, the rest; within 700 of a player who isn't being hurt it
    /// latches on (4).
    #[test]
    fn the_jump_lands_or_latches() {
        let setup = "ROUTINES = { [0] = 1, 2, 0, 0 }";
        let embryo = run_embryo(0x2003, &[0], 5, setup);
        assert_eq!(embryo.get("move_no"), 2);
        let embryo = run_embryo(0x2003, &[0], 6, setup);
        assert_eq!((embryo.get("move_no"), embryo.get("hokan")), (3, 7));
        let embryo = run_embryo(0x2003, &[0], 10, setup);
        assert_eq!((embryo.get("r1"), embryo.get("pos_y")), (2, 0));
        let embryo = run_embryo(0x2003, &[0], 11, setup);
        assert_eq!(routines(&embryo), (1, 1, 0, 0));
        assert_eq!((embryo.get("pos_y"), embryo.get("spd")), (0, 200 - 0x96));
        let embryo = run_embryo(0x2003, &[1], 11, setup);
        assert_eq!(routines(&embryo), (1, 7, 0, 0));
        let embryo = run_embryo(0x2003, &[0], 1, &format!("{setup}; DIST = 699"));
        assert_eq!(routines(&embryo), (1, 4, 0, 0));
        let embryo = run_embryo(0x2003, &[0], 1, &format!("{setup}; DIST = 699; PL_DC = 1"));
        assert_eq!(routines(&embryo), (1, 2, 1, 0));
    }

    /// A player stepping within 400 squashes a crawling, sliding or resting
    /// embryo: three effects and clip 9 from four draws.
    #[test]
    fn a_tread_in_crawl_slide_and_rest() {
        for state in [1, 5, 7] {
            let setup = format!(
                "ROUTINES = {{ [0] = 1, {state}, 1, 0 }}; SPEED = {{ 50, 0, 0 }}; \
                 DIST = 399; NOISE = 2"
            );
            let embryo = run_embryo(0x2003, &[1, 2, 3, 0x0D], 1, &setup);
            assert_eq!(routines(&embryo), (3, 1, 1, 0), "state {state}");
            assert_eq!((embryo.get("spd"), embryo.get("effects")), (0, 3));
            assert_eq!((embryo.get("move_no"), embryo.get("move_cnt")), (9, 5));
            assert_eq!(embryo.get("drawn"), 4);
        }
        for quiet in ["DIST = 399; NOISE = 1", "DIST = 400; NOISE = 2"] {
            let setup = format!("ROUTINES = {{ [0] = 1, 7, 1, 0 }}; {quiet}");
            let embryo = run_embryo(0x2003, &[0; 8], 1, &setup);
            assert_eq!(embryo.get("r0"), 1, "{quiet}");
        }
    }

    /// The slide (5) slows by `2 * Timer0` to a stop, waits, then either
    /// crawls again or turns away speeding up to 100; the rest (7) slows by
    /// `5 * Timer0`, waits, and a near player starts clip 0xD at once.
    #[test]
    fn the_slide_and_the_rest() {
        let setup = "ROUTINES = { [0] = 1, 5, 0, 0 }; SPEED = { 10, 0, 0 }";
        let embryo = run_embryo(0x2003, &[0, 1], 4, setup);
        assert_eq!((embryo.get("r2"), embryo.get("timer0")), (2, 0x1E));
        assert_eq!((embryo.get("spd"), embryo.get("xz")), (-2, 4));
        let embryo = run_embryo(0x2003, &[0, 1], 4 + 31, setup);
        assert_eq!(routines(&embryo), (1, 1, 0, 0));
        let embryo = run_embryo(0x2003, &[0, 0, 0x10], 4 + 31, setup);
        assert_eq!(routines(&embryo), (1, 5, 3, 0));
        let embryo = run_embryo(0x2003, &[0, 0, 0x10], 4 + 31 + 10, setup);
        assert_eq!((embryo.get("r1"), embryo.get("spd")), (5, 98));
        assert_eq!(embryo.get("timer1"), 0x10 + 0x1E);
        let embryo = run_embryo(0x2003, &[0, 0, 0x10], 4 + 31 + 11, setup);
        assert_eq!(routines(&embryo), (1, 1, 0, 0));
        assert_eq!(embryo.get("spd"), 100);

        let setup = "ROUTINES = { [0] = 1, 7, 0, 0 }; SPEED = { 10, 0, 0 }";
        let embryo = run_embryo(0x2003, &[0], 3, setup);
        assert_eq!((embryo.get("r2"), embryo.get("timer0")), (2, 0x3C));
        let embryo = run_embryo(0x2003, &[0], 3 + 60, setup);
        assert_eq!(embryo.get("r1"), 7);
        let embryo = run_embryo(0x2003, &[0], 3 + 61, setup);
        assert_eq!(routines(&embryo), (1, 1, 0, 0));
        assert_eq!(embryo.get("spd"), 0x50);
        let near = format!("{setup}; DIST = 2499; CLIP_LEN = 3");
        let embryo = run_embryo(0x2003, &[0], 4, &near);
        assert_eq!((embryo.get("r2"), embryo.get("move_no")), (3, 0xD));
        let embryo = run_embryo(0x2003, &[0], 6, &near);
        assert_eq!(embryo.get("r2"), 3);
        let embryo = run_embryo(0x2003, &[0], 7, &near);
        assert_eq!(routines(&embryo), (1, 1, 0, 0));
        assert_eq!(embryo.get("spd"), 100);
    }

    /// A trodden embryo: two ticks to a stop, 103 of the squash, the fade's
    /// 111 with the parts at `0x808080`, then `Kill_enemy_work`.
    #[test]
    fn a_trodden_embryo_squashes_and_goes() {
        let setup = "ROUTINES = { [0] = 3, 1, 1, 0 }; TIMERS = { [0] = 0, 0, 0, 5 }; \
            VARS = { [6] = 0x808080 }";
        let embryo = run_embryo(0x2003, &[0], 1, setup);
        assert_eq!((embryo.get("r2"), embryo.get("spd")), (1, 0));
        let embryo = run_embryo(0x2003, &[0], 2, setup);
        assert_eq!((embryo.get("r2"), embryo.get("drawn")), (2, 1));
        let embryo = run_embryo(0x2003, &[0], 104, setup);
        assert_eq!(embryo.get("r2"), 2);
        let embryo = run_embryo(0x2003, &[0], 105, setup);
        assert_eq!(embryo.get("r2"), 3);
        assert_eq!(embryo.get("rgb"), 0x20_8020);
        // `Timer0` 0x1E and 0x3C step the clip on.
        assert_eq!((embryo.get("move_no"), embryo.get("hokan")), (2, 7));
        let embryo = run_embryo(0x2003, &[0], 106, setup);
        assert_eq!(routines(&embryo), (7, 0, 0, 0));
        let embryo = run_embryo(0x2003, &[0], 216, setup);
        assert_eq!((embryo.get("r1"), embryo.get("died")), (2, 0));
        assert_eq!(embryo.get("life"), -1);
        let embryo = run_embryo(0x2003, &[0], 217, setup);
        assert_eq!((embryo.get("died"), embryo.get("be")), (1, 0));
        // With `Timer3` 0 (a body that never crawled) the squash draws three
        // more every 32 ticks for an effect.
        let embryo = run_embryo(
            0x2003,
            &[0; 16],
            105,
            "ROUTINES = { [0] = 3, 1, 1, 0 }; VARS = { [6] = 0x808080 }",
        );
        assert_eq!((embryo.get("squash_effects"), embryo.get("drawn")), (3, 10));
    }

    /// A stand-in for the work, enough for `enemy/23/enemy.lua`'s init, wait,
    /// entry and swim. Each clip ends after `CLIP_LEN` steps.
    const ALLIGATOR_STUB: &str = "
        w = { r = { [0] = 0, 0, 0, 0 }, vars = {}, be = 1, angle = 1024,
            pos = { 5706, 3000, -5316 }, move_no = 0, move_cnt = 0, status = 0,
            cleared = 0, cuts = {}, steps = 0, sce = SCE, moved = 0 }
        e = {}
        function e:routine(i) return w.r[i] end
        function e:set_routine(i, v) w.r[i] = v end
        function e:routines(a, b, c, d) w.r = { [0] = a, b, c, d } end
        function e:var(i) return (w.vars[i] or 0) | (i == 0 and HURT or 0) end
        function e:set_var(i, v) w.vars[i] = v end
        function e:be_flg() return w.be end
        function e:set_be_flg(v) w.be = v end
        function e:set_life(v) w.life = v end
        function e:move_no() return w.move_no end
        function e:move_cnt() return w.move_cnt end
        function e:set_move_no(v) w.move_no = v end
        function e:clip(n, c) w.move_no = n; w.move_cnt = c; w.steps = 0 end
        function e:joint()
            w.steps = w.steps + 1
            w.move_cnt = w.move_cnt + 1
            return w.steps >= CLIP_LEN
        end
        function e:add_speed_xz() w.moved = w.moved + 1 end
        function e:angle() return w.angle end
        function e:set_angle(v) w.angle = v end
        function e:pos() return w.pos[1], w.pos[2], w.pos[3] end
        function e:set_pos(x, y, z) w.pos = { x, y, z } end
        function e:sce_free(i) return w.sce end
        function e:set_status(bits) w.status = w.status | bits end
        function e:clear_status(bits) w.cleared = w.cleared | bits; w.status = w.status & ~bits end
        function e:status(bits) return w.status & bits ~= 0 end
        function e:cut_change(cut) w.cuts[#w.cuts + 1] = cut end
        function e:distance() return DIST end
        function e:now_seq() return 0 end
        function e:neck_flags() return 0 end
        function e:object_pos() return 1836, -1800, -21254 end
        function e:flag() return false end
        w.jaws = {}
        w.pl = { 1, 0, 0, 0 }
        w.downs = {}
        w.draws = 0
        w.effects = 0
        function e:set_jaw(six, seven) w.jaws[#w.jaws + 1] = { six, seven } end
        function e:player_touched() return TOUCH end
        w.dc = 0
        function e:pl_damage_cnt() return w.dc end
        -- The player's own tick sets its `Damage_cnt` as the throw starts.
        function e:pl_hold() w.dc = 0x80 end
        function e:cdir_player() return true end
        function e:pl_set_routine(a, b, c, d) w.pl = { a, b, c, d } end
        function e:pl_set_routine_at(i, v) w.pl[i + 1] = v end
        function e:pl_life_down(down) w.downs[#w.downs + 1] = down return 0 end
        function e:rnd() w.draws = w.draws + 1 return 0 end
        function e:call_effect() w.effects = w.effects + 1 end
        function e:player_pos() return 0, -1800, 20000 end
        function e:direction_from_player() return 0 end
        function e:own_part() return 0, 0, 0 end
        function e:hypot() return 20000 end
        for _, name in ipairs({ 'set_damage_flg', 'set_sce_flg', 'set_neck_flags',
            'set_body_box', 'set_body_ofs_x', 'spd', 'seq_sound', 'sound',
            'player_goto_angle', 'rot_neck_part', 'se_on', 'cut_load',
            'clear_status', 'set_damage_cnt', 'set_flag', 'pl_or_be_flg',
            'pl_clear_be_flg', 'set_kind', 'set_died', 'restore_routine' }) do
            e[name] = e[name] or function() end
        end
        function e:hard_mode() return HARD or false end
        function e:censorship_off() return ARRANGE or false end
    ";

    struct Alligator(std::collections::HashMap<String, i64>, Vec<u8>);

    impl Alligator {
        fn get(&self, name: &str) -> i64 {
            self.0[name]
        }
    }

    fn run_alligator(ticks: usize, setup: &str) -> Alligator {
        let (lua, budget) = crate::lua::new_sandboxed_state().unwrap();
        let script = include_str!("../../games/re2/enemy/23/enemy.lua");
        budget.begin();
        lua.load(format!(
            "SCE = 0 DIST = 20000 CLIP_LEN = 4 TOUCH = false {setup}
             {ALLIGATOR_STUB}
             {script}"
        ))
        .exec()
        .unwrap();
        // A tick at a time, each with its own budget, as the engine runs them.
        for _ in 0..ticks {
            budget.begin();
            lua.load("update(e)").exec().unwrap();
        }
        budget.begin();
        lua.load(
            "return { r0 = w.r[0], r1 = w.r[1], r2 = w.r[2], life = w.life, be = w.be,
                 cuts = w.cuts, angle = w.angle, z = w.pos[3], move_no = w.move_no,
                 status = w.status, cleared = w.cleared, rest = w.vars[15] or 0,
                 moved = w.moved, draws = w.draws, effects = w.effects,
                 pl1 = w.pl[2], down = w.downs[1] or 0, downs = #w.downs,
                 jaw = #w.jaws > 0 and (w.jaws[#w.jaws][1] * 0x10000 + (w.jaws[#w.jaws][2] & 0xFFFF)) or 0 }",
        )
        .eval::<mlua::Table>()
        .map(|table| {
            let cuts = table
                .get::<mlua::Table>("cuts")
                .unwrap()
                .sequence_values()
                .map(Result::unwrap)
                .collect();
            let fields = [
                "r0", "r1", "r2", "life", "be", "angle", "z", "move_no", "status", "cleared",
                "rest", "moved", "draws", "effects", "pl1", "down", "downs", "jaw",
            ]
            .into_iter()
            .map(|name| (name.to_string(), table.get::<i64>(name).unwrap()))
            .collect();
            Alligator(fields, cuts)
        })
        .unwrap()
    }

    /// `FUN_00468a10`: a life of 25300 and `Be_flg`'s `0x1c00004c`; then the
    /// entry waits for the room's scene, with `Mot_play_init`'s `Move_no`
    /// 0xFF from the init's change of routines.
    #[test]
    fn an_alligator_waits_for_the_scene() {
        let alligator = run_alligator(1, "");
        assert_eq!(alligator.get("life"), 25300);
        assert_eq!(alligator.get("be"), 0x1C00_004D);
        assert_eq!(alligator.get("move_no"), 0xFF);
        let alligator = run_alligator(50, "");
        assert_eq!(
            (
                alligator.get("r0"),
                alligator.get("r1"),
                alligator.get("r2")
            ),
            (1, 0, 0)
        );
        assert_eq!(alligator.get("moved"), 0);
    }

    /// `FUN_00468d30`: `Sce_free0` starts clip 6 under `fg_status`'s `0x110`;
    /// its end cuts to camera 1 and puts it at `z` -21212, and clip 3's end
    /// turns it a quarter, clears `0x110` and rests for 110 ticks.
    #[test]
    fn an_alligator_enters_when_the_scene_says() {
        let alligator = run_alligator(3, "SCE = 1");
        assert_eq!(alligator.get("r2"), 1);
        assert_eq!(alligator.get("status"), 0x110);
        assert_eq!(alligator.get("move_no"), 6);
        // Tick 2 starts the entry, and clip 6's fourth step, on tick 6, ends it.
        let alligator = run_alligator(6, "SCE = 1");
        assert_eq!(alligator.get("r2"), 2);
        assert_eq!(alligator.1, [1]);
        assert_eq!(alligator.get("z"), -0x52DC);
        let alligator = run_alligator(10, "SCE = 1");
        assert_eq!(
            (
                alligator.get("r0"),
                alligator.get("r1"),
                alligator.get("r2")
            ),
            (1, 1, 0)
        );
        assert_eq!(alligator.get("angle"), 1024 + 0x400);
        assert_eq!(alligator.get("cleared"), 0x110);
        assert_eq!(alligator.get("rest"), 0x6E - 1);
    }

    /// `FUN_00468e20`: the rest runs out, then it swims (`Routine_1` 2) while
    /// the player is more than 90 away.
    #[test]
    fn an_alligator_swims_once_its_rest_runs_out() {
        let alligator = run_alligator(10 + 0x6D, "SCE = 1");
        assert_eq!(alligator.get("r1"), 1);
        let alligator = run_alligator(10 + 0x6E, "SCE = 1");
        assert_eq!(alligator.get("r1"), 2);
        assert_eq!(alligator.get("move_no"), 1);
        let alligator = run_alligator(10 + 0x6E, "SCE = 1 DIST = 50");
        assert_eq!(alligator.get("r1"), 1);
    }

    /// `FUN_00469480`: once the player has touched it, the jaws open and
    /// close over eight ticks (as the original's `+0x22a` and `+0x228` went
    /// in room 40A), then snap: `FUN_00469630` throws the player on from
    /// behind (`Routine` 5,3) for `Pl_life_down(40)`, and `FUN_0046b1c0`
    /// bleeds on three ticks, four draws of `Rnd` each.
    #[test]
    fn an_alligators_jaws_snap_at_the_player() {
        let jaws = [
            (1, -6),
            (5, -25),
            (11, -56),
            (20, -100),
            (29, -144),
            (35, -175),
            (39, -194),
            (40, -200),
            (38, -189),
        ];
        // The entry ends on tick 10; the rest's first tick, 11, sees the touch.
        for (tick, (six, seven)) in jaws.into_iter().enumerate() {
            let alligator = run_alligator(11 + tick, "SCE = 1 TOUCH = true");
            let jaw = alligator.get("jaw");
            assert_eq!(
                ((jaw >> 16) as i16, jaw as i16),
                (six, seven),
                "tick {tick}"
            );
        }
        let alligator = run_alligator(19, "SCE = 1 TOUCH = true");
        assert_eq!(alligator.get("downs"), 1, "the snap's first tick");
        assert_eq!(alligator.get("down"), 0x28);
        assert_eq!(alligator.get("pl1"), 3);
        assert_eq!((alligator.get("draws"), alligator.get("effects")), (4, 1));
        let alligator = run_alligator(21, "SCE = 1 TOUCH = true");
        assert_eq!((alligator.get("draws"), alligator.get("effects")), (12, 3));
        let alligator = run_alligator(30, "SCE = 1 TOUCH = true");
        assert_eq!(alligator.get("draws"), 12);
    }

    /// `FUN_00469630`: HARD's snap takes 0x50 and ARRANGE's 0x3C where
    /// NORMAL's takes 0x28, all halved once a hit has taken its life below
    /// 25000 (`+0x218`'s 0x20).
    #[test]
    fn an_alligators_snap_takes_the_difficultys_life() {
        for (mode, whole, hurt) in [
            ("", 0x28, 0x14),
            ("ARRANGE = true", 0x3C, 0x1E),
            ("HARD = true", 0x50, 0x28),
        ] {
            let setup = format!("SCE = 1 TOUCH = true {mode}");
            assert_eq!(run_alligator(19, &setup).get("down"), whole, "{mode}");
            assert_eq!(
                run_alligator(19, &format!("{setup} HURT = 0x20")).get("down"),
                hurt,
                "{mode}, hurt"
            );
        }
    }

    /// `FUN_0046af30`: a blast and the spark shot darken 0x17 parts
    /// (`FUN_0046b840`), a bullet none.
    #[test]
    fn a_blast_darkens_an_alligator() {
        let (lua, budget) = crate::lua::new_sandboxed_state().unwrap();
        let script = include_str!("../../games/re2/enemy/23/enemy.lua");
        budget.begin();
        let darkened: Vec<i64> = lua
            .load(format!(
                "SCE = 0 DIST = 20000 CLIP_LEN = 1000 TOUCH = false
                 {ALLIGATOR_STUB}
                 {script}
                 function e:set_part_rgb(part, rgb)
                     assert(rgb == 0x606060)
                     w.dark = (w.dark or 0) | 1 << part
                 end
                 function e:drawn_part_point() return 0, 0, 0 end
                 function e:effect() end
                 function e:life() return 25300 end
                 function e:player_life() return 200 end
                 function e:set_move_cnt(v) w.move_cnt = v end
                 update(e)
                 local out = {{}}
                 for weapon = 2, 0x13 do
                     w.dark = 0
                     w.vars = {{ [28] = 0, [6] = 1 }}
                     w.r = {{ [0] = 2, weapon, 0, 0 }}
                     update(e)
                     out[#out + 1] = w.dark
                 end
                 return out"
            ))
            .eval()
            .unwrap();
        for (index, dark) in darkened.into_iter().enumerate() {
            let weapon = index + 2;
            let blast = matches!(weapon, 9..=0xB | 0xE | 0x10 | 0x11 | 0x13);
            assert_eq!(
                dark,
                if blast { 0x7F_FFFF } else { 0 },
                "weapon {weapon:#x}"
            );
        }
    }

    /// The dives' ends: `FUN_0046a2a0` splashes (`0x20e0001`) as clip 7 ends,
    /// and `FUN_0046a430` leaves its wider `Atd[1]` once it's gone.
    #[test]
    fn the_alligators_dives_splash_and_leave_a_box() {
        let (lua, budget) = crate::lua::new_sandboxed_state().unwrap();
        let script = include_str!("../../games/re2/enemy/23/enemy.lua");
        budget.begin();
        let (splashes, boxed, gone): (Vec<i64>, i64, i64) = lua
            .load(format!(
                "SCE = 0 DIST = 20000 CLIP_LEN = 3 TOUCH = false
                 {ALLIGATOR_STUB}
                 {script}
                 local splashes = {{}}
                 function e:se_on(word) splashes[#splashes + 1] = word end
                 function e:damage_cnt() return 0 end
                 function e:kind() return 0 end
                 function e:rot_neck_point() end
                 update(e)
                 w.vars = {{ [28] = 2 }}
                 w.r = {{ [0] = 2, 0xFF, 2, 0 }}
                 for _ = 1, 6 do update(e) end
                 w.vars = {{ [28] = 3 }}
                 w.r = {{ [0] = 2, 0xFF, 2, 0 }}
                 local boxed = 0
                 for _ = 1, 6 do
                     update(e)
                     boxed = boxed + (w.vars[24] or 0)
                     if w.r[0] == 1 then break end
                 end
                 return splashes, boxed, w.r[1]"
            ))
            .eval()
            .unwrap();
        assert_eq!(splashes, [0x20E_0001]);
        assert_eq!((boxed, gone), (1, 6));
    }

    /// `FUN_004697f0`: once its swim reaches the gas tank, it raises
    /// `fg_room`'s 0x1d, opens its jaws over 13 ticks pushing the tank ahead,
    /// takes it in them and settles it 1750 ahead and 210 up on part 6 over
    /// 26 more.
    #[test]
    fn an_alligator_takes_the_gas_tank_in_its_jaws() {
        let (lua, budget) = crate::lua::new_sandboxed_state().unwrap();
        let script = include_str!("../../games/re2/enemy/23/enemy.lua");
        budget.begin();
        lua.load(format!(
            "SCE = 0 DIST = 20000 CLIP_LEN = 4 TOUCH = false
             {ALLIGATOR_STUB}
             {script}
             w.flags = {{}}
             w.tank = {{ -22816, -1984, -14000 }}
             function e:flag() return false end
             function e:set_flag(bank, index, on) w.flags[#w.flags + 1] = bank * 0x100 + index end
             function e:object_pos() return w.tank[1], w.tank[2], w.tank[3] end
             function e:set_object_pos(_, x, y, z) w.tank = {{ x, y, z }} end
             function e:hang_object(index, part)
                 w.hung = index * 0x100 + part
                 w.tank = {{ w.tank[1] - 1000, w.tank[2], -1650 }}
             end
             update(e)
             w.pos = {{ -24299, -1800, -18000 }}
             w.r = {{ [0] = 1, 1, 0, 0 }}
             w.vars[7] = 1"
        ))
        .exec()
        .unwrap();
        let state = |lua: &mlua::Lua| -> (i64, i64, i64, i64) {
            lua.load("return w.vars[7], w.tank[3], w.tank[1], w.tank[2]")
                .eval()
                .unwrap()
        };
        budget.begin();
        lua.load("update(e)").exec().unwrap();
        // Pushed to 0x1FA4 ahead of it, and `fg_room`'s 0x1d raised.
        assert_eq!(state(&lua), (2, -18000 + 0x1FA4, -22816, -1984));
        assert_eq!(lua.load("return w.flags[1]").eval::<i64>().unwrap(), 0x51D);
        for _ in 0..12 {
            budget.begin();
            lua.load("update(e)").exec().unwrap();
        }
        // Hung on part 6 on the 13th tick, its place the part's from there.
        assert_eq!(state(&lua), (3, -1650, -22816 - 1000, -1984));
        assert_eq!(lua.load("return w.hung").eval::<i64>().unwrap(), 0x106);
        for _ in 0..26 {
            budget.begin();
            lua.load("update(e)").exec().unwrap();
        }
        assert_eq!(state(&lua).0, 7);
        budget.begin();
        lua.load("update(e)").exec().unwrap();
        let (_, z, x, y) = state(&lua);
        assert_eq!(z, -1650, "only its x and y settle");
        // Settling on 1750 and -210, by 100 and 0x1E a tick.
        assert!(x > -23816 && y > -1984, "{x} {y}");
        // Where the original's jaws (`+0x22a`, `+0x228`) rest with the tank.
        let jaws: (i64, i64) = lua.load("return w.vars[10], w.vars[9]").eval().unwrap();
        assert_eq!(jaws, (34, -161));
    }

    /// `Em_2D`'s world: `DIST` is `L_pl`, the player stands at `PLAYER`
    /// (x, z) in the way `TARGET` from the body, `PARTS` gives the parts'
    /// places (x, z), a clip lasts `CLIP_LEN` frames, and `ROUTINES`, `VARS`,
    /// `ANGLE`, `TIMER`, `FRAME`, `GROAN`, `ROOM_ENEMY` and `PL_DC` start it
    /// past its init.
    const EM2D_STUB: &str = "
        local draws, drawn = DRAWS, 0
        local clip_len = CLIP_LEN or 1000
        local parts = PARTS or {}
        local player = PLAYER or { 0, 20000 }
        w = { r = ROUTINES or { [0] = 0, 0, 0, 0 }, vars = VARS or {}, timer = TIMER or 0,
            be = 1, kind = KIND, angle = ANGLE or 0, spd = { 0, 0, 0 }, pos = POS or { 0, 0, 0 },
            clips = {}, move_no = -1, frame = FRAME or 0, hokan = -1, hidden = -1, dc = 0,
            life = 0, sounds = {}, groan = GROAN or 0, room_enemy = ROOM_ENEMY or 0,
            pl_dc = PL_DC or 0, box = 0, joints = 0, pl_xz = { 0, 0 },
            pl_r = PL_R or { [0] = 1, 0, 0, 0 }, held = 0, sub1 = 0 }
        e = {}
        function e:routine(i) return w.r[i] end
        function e:set_routine(i, v) w.r[i] = v end
        function e:routines(a, b, c, d) w.r = { [0] = a, b, c, d } end
        function e:var(i) return w.vars[i] or 0 end
        function e:set_var(i, v) w.vars[i] = v end
        function e:timer(i) return w.timer end
        function e:set_timer(i, v) w.timer = v & 0xFFFF end
        function e:rnd() drawn = drawn + 1; return draws[drawn] end
        function e:be_flg() return w.be end
        function e:set_be_flg(v) w.be = v end
        function e:kind() return w.kind end
        function e:set_life(v) w.life = v end
        function e:set_damage_cnt(v) w.dc = v end
        function e:damage_cnt() return w.dc end
        function e:clip(n, c, h)
            w.clips[#w.clips + 1] = n; w.move_no = n; w.frame = c; w.hokan = h
        end
        function e:joint()
            w.joints = w.joints + 1; w.frame = w.frame + 1; return w.frame >= clip_len
        end
        function e:move_cnt() return w.frame end
        function e:step(ended) if ended then w.r[2] = w.r[2] + 1 end end
        function e:angle() return w.angle end
        function e:set_angle(v) w.angle = v end
        function e:set_speed(x, y, z) w.spd = { x, y, z } end
        function e:add_speed_xz_at(dir)
            local dx, dz = rotate((w.angle + dir) & 0xFFFF, w.spd[1], w.spd[3])
            w.pos = { w.pos[1] + dx, w.pos[2], w.pos[3] + dz }
        end
        function e:pos() return w.pos[1], w.pos[2], w.pos[3] end
        function e:set_pos(x, y, z) w.pos = { x, y, z } end
        function e:distance() return DIST or 20000 end
        function e:player_pos() return player[1], 0, player[2] end
        function e:goto_ck(x, z, rate)
            local error = ((TARGET or 0) - w.angle + rate) & 0xFFF
            if error < rate * 2 then return 0 end
            return error > 0x800 and -rate or rate
        end
        function e:angle_to_player() return ((TARGET or 0) - w.angle) & 0xFFF end
        function e:set_player_xz(x, z) w.pl_xz = { x, z } end
        function e:pl_set_routine(a, b, c, d) w.pl_r = { [0] = a, b, c, d } end
        function e:pl_set_routine_at(i, v) w.pl_r[i] = v end
        function e:pl_hold() w.held = 1 end
        function e:pl_set_sub1() w.sub1 = 1 end
        function e:gacha() return GACHA ~= nil and GACHA[w.timer] == true end
        function e:own_part(p)
            local at = parts[p] or { 0, 0 }
            return at[1], -2000, at[2]
        end
        function e:hypot(x, z) return math_hypot(x, z) end
        function e:set_hidden_parts(v) w.hidden = v end
        function e:sound(n) w.sounds[#w.sounds + 1] = n end
        function e:groan_wait() return w.groan end
        function e:set_groan_wait(v) w.groan = v & 0xFF end
        function e:room_enemy() return w.room_enemy end
        function e:set_room_enemy(v) w.room_enemy = v end
        function e:pl_damage_cnt() return w.pl_dc end
        function e:pl_set_damage_cnt(v) w.pl_dc = v end
        function e:set_body_box(y, at_w, at_h, wide) w.box = at_w end
        for _, name in ipairs({ 'set_d_life', 'set_damage_flg', 'set_sce_flg', 'clear_neck',
            'set_body_ofs_x' }) do
            e[name] = function() end
        end
    ";

    /// What `run_em2d` leaves: its fields by name, its clips and its sounds.
    struct Em2d(std::collections::HashMap<String, i64>, Vec<i64>, Vec<i64>);

    impl Em2d {
        fn get(&self, name: &str) -> i64 {
            self.0[name]
        }
    }

    /// `Em_2D`'s script on the stub for `ticks` ticks, with `setup`'s globals.
    fn run_em2d(kind: u16, draws: &[u8], ticks: usize, setup: &str) -> Em2d {
        let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
        lua.load(setup).exec().unwrap();
        let script = include_str!("../../games/re2/enemy/2d/enemy.lua");
        lua.globals().set("DRAWS", draws.to_vec()).unwrap();
        lua.globals().set("KIND", kind).unwrap();
        lua.globals()
            .set(
                "math_hypot",
                lua.create_function(|_, (x, z): (i32, i32)| Ok(square_root0(x * x + z * z)))
                    .unwrap(),
            )
            .unwrap();
        lua.globals()
            .set(
                "rotate",
                lua.create_function(|_, (angle, x, z): (i64, i32, i32)| {
                    Ok(player2::rotate(angle as u16, x, z))
                })
                .unwrap(),
            )
            .unwrap();
        lua.load(format!(
            "{EM2D_STUB}
             {script}
             for _ = 1, {ticks} do update(e) end
             return {{ r0 = w.r[0], r1 = w.r[1], r2 = w.r[2], r3 = w.r[3], life = w.life,
                 be = w.be, angle = w.angle, x = w.pos[1], z = w.pos[3], timer = w.timer,
                 hidden = w.hidden, groan = w.groan, room_enemy = w.room_enemy,
                 move_no = w.move_no, frame = w.frame, hokan = w.hokan, dc = w.dc,
                 pl_dc = w.pl_dc, drawn = drawn, box = w.box, joints = w.joints,
                 home_angle = w.vars[0] or 0, home_x = w.vars[1] or 0,
                 home_z = w.vars[2] or 0, seen = w.vars[3] or 0, clips = w.clips,
                 sounds = w.sounds, pl_x = w.pl_xz[1], pl_z = w.pl_xz[2], pl_r0 = w.pl_r[0],
                 pl_r2 = w.pl_r[2], held = w.held, sub1 = w.sub1 }}"
        ))
        .eval::<mlua::Table>()
        .map(|table| {
            let list = |name: &str| {
                table
                    .get::<mlua::Table>(name)
                    .unwrap()
                    .sequence_values()
                    .map(Result::unwrap)
                    .collect()
            };
            let fields = "r0 r1 r2 r3 life be angle x z timer hidden groan room_enemy move_no \
                frame hokan dc pl_dc drawn box joints home_angle home_x home_z seen pl_x pl_z pl_r0 \
                pl_r2 held sub1"
                .split_whitespace()
                .map(|name| (name.to_string(), table.get::<i64>(name).unwrap()))
                .collect();
            Em2d(fields, list("clips"), list("sounds"))
        })
        .unwrap()
    }

    /// Past the init and armed (`Routine_2` 2), pushed back into the wall
    /// from its home, then `setup`.
    fn em2d_armed(setup: &str) -> String {
        format!(
            "ROUTINES = {{ [0] = 1, 0, 2, 0 }}; ANGLE = 1024; POS = {{ -12100, -2480, -6600 }};
             VARS = {{ [0] = 1024, -12100, -7000, 0 }}; TARGET = 1024; {setup}"
        )
    }

    /// `FUN_00483eb0`: one draw for `Timer0`, the home, life 250, both bodies
    /// hidden and `Be_flg` `0x0C001407`.
    #[test]
    fn an_em2d_init_hides_both_bodies_and_draws_its_wait() {
        for kind in [0x10, 1] {
            let setup = "ANGLE = 1024; POS = { -12100, -2480, -7000 }; GROAN = 9; ROOM_ENEMY = 9";
            let em = run_em2d(kind, &[0x2B], 1, setup);
            let routines = [em.get("r0"), em.get("r1"), em.get("r2"), em.get("r3")];
            assert_eq!(routines, [1, 0, 0, 0]);
            assert_eq!((em.get("timer"), em.get("drawn")), (0xB, 1));
            assert_eq!((em.get("life"), em.get("be")), (250, 0x0C00_1407));
            assert_eq!(em.get("hidden"), 0x7FFE);
            let home = (em.get("home_angle"), em.get("home_x"), em.get("home_z"));
            assert_eq!(home, (1024, -12100, -7000));
            assert_eq!(em.get("seen"), 0);
            // A leader counts down before the init clears them.
            assert_eq!((em.get("groan"), em.get("room_enemy")), (0, 0));
            assert_eq!(em.1, vec![0]);
            assert_eq!(
                (em.get("hokan"), em.get("joints"), em.get("box")),
                (0, 1, 800)
            );
        }
    }

    /// `FUN_004842b0`'s step 0: home, then 400 back into the wall, and the
    /// timer counts down to the arming.
    #[test]
    fn an_em2d_backs_into_the_wall_then_arms() {
        let wall = "ANGLE = 1024; POS = { -12100, -2480, -7000 }";
        let em = run_em2d(0x10, &[0x2B], 2, wall);
        assert_eq!((em.get("x"), em.get("z")), (-12100, -6600));
        assert_eq!(
            (em.get("r2"), em.get("dc"), em.get("timer")),
            (1, 0x80, 0xA)
        );
        assert_eq!((em.get("move_no"), em.get("hokan")), (0, 0xF));
        let west = "ANGLE = 0; POS = { -27150, -2580, -12350 }";
        let em = run_em2d(0x10, &[0x2B], 2, west);
        assert_eq!((em.get("x"), em.get("z")), (-27550, -12350));
        // Armed on the tick its count passes 0: `Timer0 + 1` ticks of the wait.
        let em = run_em2d(0x10, &[0x2B], 1 + 0xB, wall);
        assert_eq!(em.get("r2"), 1);
        let em = run_em2d(0x10, &[0x2B], 1 + 0xB + 1, wall);
        assert_eq!((em.get("r2"), em.get("timer")), (2, 0xFFFF));
    }

    /// `FUN_004841c0`'s second branch: under 3000 and in front, it comes out
    /// and walks 50 a tick on clip 0, from the frame the wait left.
    #[test]
    fn an_armed_em2d_emerges_within_3000_in_front() {
        for (kind, shown) in [(0, 0x7F00), (1, 0x00FE)] {
            let em = run_em2d(kind, &[], 1, &em2d_armed("DIST = 2800; FRAME = 1"));
            assert_eq!((em.get("r1"), em.get("r2")), (0, 3));
            assert_eq!((em.get("hidden"), em.get("be")), (shown, 1));
            assert_eq!((em.get("seen"), em.get("dc")), (1, 0));
            assert!(em.2.is_empty() && em.1.is_empty());
            assert_eq!((em.get("frame"), em.get("z")), (2, -6650));
        }
        // From frame 11 on, it no longer moves.
        let em = run_em2d(0, &[], 1, &em2d_armed("DIST = 2800; FRAME = 10"));
        assert_eq!(em.get("z"), -6600);
        // At 3000, or off its facing by 0x2f8 or more, it stays in.
        let em = run_em2d(0, &[], 1, &em2d_armed("DIST = 3000"));
        assert_eq!(em.get("r2"), 2);
        let em = run_em2d(0, &[], 1, &em2d_armed("DIST = 2800; TARGET = 1024 + 0x2F8"));
        assert_eq!(em.get("r2"), 2);
        let em = run_em2d(0, &[], 1, &em2d_armed("DIST = 2800; TARGET = 1024 + 0x2F7"));
        assert_eq!(em.get("r2"), 3);
        // Not yet armed.
        let setup = em2d_armed("DIST = 2800; ROUTINES = { [0] = 1, 0, 1, 0 }; TIMER = 5");
        assert_eq!(run_em2d(0, &[], 1, &setup).get("r2"), 1);
    }

    /// `FUN_004841c0`'s first branch, and the head turn's three or four draws
    /// on the same tick. A second wake groans unless the room's wait runs.
    #[test]
    fn an_em2d_turns_its_head_within_2500() {
        let setup = em2d_armed("DIST = 2400; ROUTINES = { [0] = 1, 0, 3, 0 }");
        let em = run_em2d(0, &[1, 0x05, 3, 1], 1, &setup);
        let routines = [em.get("r0"), em.get("r1"), em.get("r2"), em.get("r3")];
        assert_eq!(routines, [1, 1, 1, 0]);
        assert_eq!((em.get("x"), em.get("z")), (-12100, -7000));
        assert_eq!((em.get("move_no"), em.get("hokan")), (2, 0xF));
        assert_eq!(em.get("timer"), 0x3C + 5 - 1);
        assert_eq!((em.get("drawn"), em.2.clone()), (4, vec![0]));
        assert_eq!(em.get("seen"), 1);
        // An even third draw plays nothing; an even fourth plays sound 1.
        let em = run_em2d(0, &[0, 0, 2, 0], 1, &setup);
        assert_eq!((em.get("move_no"), em.get("drawn"), em.2.len()), (1, 3, 0));
        let em = run_em2d(0, &[0, 0, 1, 2], 1, &setup);
        assert_eq!(em.2, vec![1]);
        // Woken before: the groan, and the room's wait before the next.
        let seen = em2d_armed("DIST = 2400; VARS = { [0] = 1024, -12100, -7000, 1 }");
        let em = run_em2d(0, &[0, 0, 0], 1, &seen);
        assert_eq!((em.2.clone(), em.get("groan")), (vec![4], 0x3C));
        let em = run_em2d(0, &[0, 0, 0], 1, &format!("{seen}; GROAN = 5"));
        assert_eq!((em.2.len(), em.get("groan")), (0, 5));
        // Off its facing by 0x400, no.
        let em = run_em2d(0, &[0, 0, 0], 1, &format!("{setup}; TARGET = 1024 + 0x400"));
        assert_eq!(em.get("r1"), 0);
    }

    /// `FUN_00484430`'s turn: 0x20 a tick, and never more than 0x180 from
    /// home, compared signed on the facing unmasked.
    #[test]
    fn an_em2d_head_turn_is_clamped_around_home() {
        let turning = |home: i64, target: i64, ticks: usize| {
            let setup = format!(
                "ROUTINES = {{ [0] = 1, 1, 1, 0 }}; ANGLE = {home}; TIMER = 500;
                 VARS = {{ [0] = {home}, 0, 0, 1 }}; TARGET = {target}; PLAYER = {{ 5000, 0 }}"
            );
            run_em2d(0, &[], ticks, &setup).get("angle")
        };
        assert_eq!(turning(0, 0xC00, 1), 0xFFE0);
        assert_eq!(turning(0, 0xC00, 12), 0xFE80);
        assert_eq!(turning(0, 0xC00, 13), 0xFE80);
        assert_eq!(turning(0, 0xC00, 40), 0xFE80);
        assert_eq!(turning(1024, 0x800, 40), 1024 + 0x180);
        assert_eq!(turning(1024, 0, 40), 1024 - 0x180);
        // A facing past the other side of home, as the reach's unclamped turn
        // can leave it, is clamped to that side.
        let setup = "ROUTINES = { [0] = 1, 1, 1, 0 }; ANGLE = 0xF80; TIMER = 500;
            VARS = { [0] = 0, 0, 0, 1 }; TARGET = 0xF80; PLAYER = { 5000, 0 }";
        assert_eq!(run_em2d(0, &[], 1, setup).get("angle"), 0x180);
        // The timer's end goes to the retreat.
        let setup = "ROUTINES = { [0] = 1, 1, 1, 0 }; TIMER = 0";
        assert_eq!(run_em2d(0, &[], 1, setup).get("r1"), 5);
    }

    /// `FUN_004843d0`: the player within 900 of the arm, part 3 or 10.
    #[test]
    fn an_em2d_reaches_when_the_player_is_within_900_of_its_arm() {
        for (kind, part) in [(0, 3), (1, 10)] {
            let at = |distance: i64| {
                let setup = format!(
                    "ROUTINES = {{ [0] = 1, 1, 1, 0 }}; TIMER = 50; PLAYER = {{ 0, 0 }};
                     PARTS = {{ [{part}] = {{ {distance}, 0 }} }}"
                );
                run_em2d(kind, &[], 1, &setup)
            };
            // `SquareRoot0` comes from a table, so the edges are approximate.
            let em = at(880);
            assert_eq!((em.get("r1"), em.get("r2")), (3, 1));
            assert_eq!(
                (em.get("move_no"), em.get("hokan"), em.get("frame")),
                (3, 0xF, 1)
            );
            assert_eq!(at(920).get("r1"), 1);
        }
    }

    /// `FUN_00484780`: sound 6, clip 4 and 30 a tick back, then hidden at
    /// `Life` -1 for good.
    #[test]
    fn an_em2d_retreats_and_ends() {
        let setup = "ROUTINES = { [0] = 1, 5, 0, 0 }; ANGLE = 1024; POS = { 0, 0, -7000 };
            CLIP_LEN = 3";
        let em = run_em2d(0, &[0x07], 1, setup);
        assert_eq!(
            (em.2.clone(), em.get("move_no"), em.get("hokan")),
            (vec![6], 4, 0xF)
        );
        assert_eq!((em.get("z"), em.get("dc"), em.get("r1")), (-6970, 0x80, 5));
        let em = run_em2d(0, &[0x07], 3, setup);
        assert_eq!(em.get("z"), -6910);
        assert_eq!(
            (em.get("timer"), em.get("hidden"), em.get("be")),
            (0x07 + 0x1E, 0x7FFE, 3)
        );
        let routines = [em.get("r0"), em.get("r1"), em.get("r2"), em.get("r3")];
        assert_eq!((routines, em.get("life")), ([1, 7, 0, 0], -1));
        let later = run_em2d(0, &[0x07], 10, setup);
        assert_eq!((later.get("z"), later.get("joints")), (-6910, 3));
    }

    /// `Em_2D`: only a body with `Type`'s 0x10 counts the room's two
    /// globals down.
    #[test]
    fn an_em2d_leader_counts_the_room_globals_down() {
        let setup = "ROUTINES = { [0] = 1, 7, 0, 0 }; ROOM_ENEMY = 5; GROAN = 3";
        let em = run_em2d(0x10, &[], 1, setup);
        assert_eq!((em.get("room_enemy"), em.get("groan")), (4, 2));
        let em = run_em2d(0x10, &[], 5, setup);
        assert_eq!((em.get("room_enemy"), em.get("groan")), (0, 0));
        let em = run_em2d(0x01, &[], 1, setup);
        assert_eq!((em.get("room_enemy"), em.get("groan")), (5, 3));
    }

    /// `FUN_00484530`: within 600 of the arm, past frame 4 and with no
    /// room wait, it takes the player, or waits while another body has them.
    #[test]
    fn an_em2d_grab_check_needs_600_a_late_frame_and_no_cooldown() {
        let at = |extra: &str| {
            let setup = format!(
                "ROUTINES = {{ [0] = 1, 3, 1, 0 }}; PLAYER = {{ 0, 0 }};
                 PARTS = {{ [3] = {{ 580, 0 }} }}; {extra}"
            );
            run_em2d(0, &[], 1, &setup)
        };
        let em = at("FRAME = 5");
        assert_eq!((em.get("r1"), em.get("pl_dc")), (4, 0x80));
        let em = at("FRAME = 5; PL_DC = 0x80");
        assert_eq!((em.get("r1"), em.get("r2"), em.get("move_no")), (6, 1, 5));
        assert_eq!(at("FRAME = 4").get("r1"), 3);
        assert_eq!(at("FRAME = 5; ROOM_ENEMY = 2").get("r1"), 3);
        assert_eq!(at("FRAME = 5; PARTS = { [3] = { 620, 0 } }").get("r1"), 3);
    }

    /// `FUN_00484850`: each step ends the tick, and the head turn follows
    /// once the player is free.
    #[test]
    fn an_em2d_holds_while_another_body_grabs() {
        let setup = "ROUTINES = { [0] = 1, 6, 0, 0 }; PL_DC = 0x80";
        let em = run_em2d(0, &[], 1, setup);
        assert_eq!(
            (em.get("r2"), em.get("move_no"), em.get("joints")),
            (1, 5, 0)
        );
        let em = run_em2d(0, &[], 3, setup);
        assert_eq!((em.get("r2"), em.get("joints")), (1, 2));
        let setup = "ROUTINES = { [0] = 1, 6, 1, 0 }";
        let em = run_em2d(0, &[], 1, setup);
        assert_eq!((em.get("r2"), em.get("joints")), (2, 1));
        let em = run_em2d(0, &[], 2, setup);
        assert_eq!((em.get("r1"), em.get("r2")), (1, 0));
    }

    /// `FUN_00484640`: the grab puts the player at its arm in routine 5, on
    /// its clips, with `Timer1` 150, and plays clip 5 from the next tick,
    /// with a cry on its first frame.
    #[test]
    fn an_em2d_grab_takes_the_player_to_its_arm() {
        let setup = "ROUTINES = { [0] = 1, 4, 0, 0 }; PARTS = { [3] = { -12300, -8100 } }";
        let em = run_em2d(0, &[], 1, setup);
        assert_eq!(
            (em.get("r2"), em.get("move_no"), em.get("joints")),
            (1, 5, 0)
        );
        assert_eq!((em.get("pl_x"), em.get("pl_z")), (-12300, -8100));
        assert_eq!((em.get("pl_r0"), em.get("held"), em.get("sub1")), (5, 1, 1));
        assert_eq!(em.get("timer"), 0x96);
        let em = run_em2d(0, &[1], 2, setup);
        assert_eq!(
            (em.get("joints"), em.get("timer"), em.get("drawn")),
            (1, 0x95, 1)
        );
        assert_eq!(em.2, vec![5]);
        let em = run_em2d(0, &[2], 2, setup);
        assert_eq!(em.2, vec![7]);
    }

    /// `FUN_00484640`'s step 1: `Timer1` counts down by one, and two more for
    /// a press; below 0 it sets the player's `Routine_2` to 2, and the next
    /// tick starts `fg_room_enemy`'s 120 and the retreat.
    #[test]
    fn an_em2d_grab_lets_go_when_its_timer_runs_out() {
        let setup =
            "ROUTINES = { [0] = 1, 4, 1, 0 }; FRAME = 1; TIMER = 1; PL_R = { [0] = 5, 0, 1, 0 }";
        let em = run_em2d(0, &[], 1, setup);
        assert_eq!((em.get("r2"), em.get("timer"), em.get("pl_r2")), (1, 0, 1));
        let em = run_em2d(0, &[], 2, setup);
        assert_eq!(
            (em.get("r2"), em.get("timer"), em.get("pl_r2")),
            (2, 0xFFFF, 2)
        );
        let em = run_em2d(0, &[], 3, setup);
        assert_eq!(
            (em.get("r1"), em.get("r2"), em.get("room_enemy")),
            (5, 0, 0x78)
        );
        // A press at `Timer1` 3 takes it to 0.
        let setup = format!("{setup}; TIMER = 3; GACHA = {{ [3] = true }}");
        let em = run_em2d(0, &[], 1, &setup);
        assert_eq!((em.get("r2"), em.get("timer")), (1, 0));
    }

    /// `FUN_004845d0`'s `Goto00` steps the facing without masking it to 12
    /// bits.
    #[test]
    fn an_em2d_reach_turn_is_left_unmasked() {
        let setup = "ROUTINES = { [0] = 1, 3, 1, 0 }; ANGLE = 0x10; TARGET = 0xF00";
        let em = run_em2d(0, &[], 1, setup);
        assert_eq!(em.get("angle"), 0xFFE0);
        let setup = "ROUTINES = { [0] = 1, 3, 1, 0 }; ANGLE = 0xFFE0; TARGET = 0xFF0";
        assert_eq!(run_em2d(0, &[], 1, setup).get("angle"), 0xFF0);
    }

    /// A cockroach for `enemy/29/enemy.lua`: `DRAWS` feeds `Rnd`, a clip
    /// ends on its `CLIP_LEN`th frame, the player stands at `PLAYER` with
    /// `Damage_cnt` `PL_DC` and the keys `KEYS` new this tick, an attach
    /// point is at `PART_AT` (or nowhere), and `Sca_ck_hit` finds `GROUND`
    /// under a ceiling at `CEILING`. The player's routines, hold and life
    /// go to `w.pl`. `Esp_call`s at a point go to `w.effects` and those on
    /// a part to `w.parts`; `Old_x` is where the body was when the tick
    /// began. The turns, the trigonometry and `SquareRoot0` are the engine's
    /// own.
    const ROACH_STUB: &str = "
        local draws, drawn = DRAWS or {}, 0
        local clip_len = CLIP_LEN or 1000
        w = { r = ROUTINES or { [0] = 0, 0, 0, 0 }, vars = VARS or {},
            timers = { [0] = 0, 0, 0 }, be = 1, kind = 0, life = 0, angle = ANGLE or 0,
            cdir = { 0, 0 }, spd = { 0, 0, 0 }, pos = POS or { -15372, -3600, -25133 },
            clip = -1, frame = 0, hidden = 0, sounds = {}, faced = {},
            swarm = SWARM or { [0] = 0, 0, 0, 0 } }
        local player = PLAYER or { -7824, 0, -25140 }
        w.pl = { r = { [0] = 1, 0, 1, 0 }, dc = PL_DC or 0, life = 200 }
        local e = {}
        function e:pl_damage_cnt() return w.pl.dc end
        function e:pl_set_damage_cnt(v) w.pl.dc = v end
        function e:pl_set_routine(a, b, c, d) w.pl.r = { [0] = a, b, c, d } end
        function e:pl_hold() w.pl.held = true end
        function e:pl_set_sub1() w.pl.sub1 = true end
        function e:set_player_life(v) w.pl.life = v end
        function e:key_trg() return KEYS or 0 end
        function e:pl_routine(i) return w.pl.r[i] end
        function e:distance() return DIST or 20000 end
        function e:damage_no() return w.dno or 0 end
        function e:set_damage_no(v) w.dno = v end
        function e:set_move_cnt(v) w.frame = v end
        function e:call_effect(...) w.effects = w.effects or {}; w.effects[#w.effects + 1] = { ... } end
        function e:effect(...) w.parts = w.parts or {}; w.parts[#w.parts + 1] = { ... } end
        function e:old_pos() return w.old[1], w.old[2], w.old[3] end
        function e:set_super_part(part) w.super_part = part end
        function e:sca_ck_hit(x, y, z, radius, mask)
            w.probe = { x, y, z, radius, mask }
            return GROUND or 0, CEILING or 0
        end
        function e:routine(i) return w.r[i] end
        function e:set_routine(i, v) w.r[i] = v end
        function e:routines(a, b, c, d) w.r = { [0] = a, b, c, d } end
        function e:var(i) return w.vars[i] or 0 end
        function e:set_var(i, v) w.vars[i] = v end
        function e:timer(i) return w.timers[i] end
        function e:set_timer(i, v) w.timers[i] = i == 2 and v & 0xFF or v & 0xFFFF end
        function e:rnd() drawn = drawn + 1; return draws[drawn] + 0 end
        function e:be_flg() return w.be end
        function e:set_be_flg(v) w.be = v end
        function e:kind() return w.kind end
        function e:set_kind(v) w.kind = v end
        function e:set_life(v) w.life = v end
        function e:swarm(i) return w.swarm[i] end
        function e:set_swarm(i, v) w.swarm[i] = v end
        function e:move_no() return w.clip end
        function e:clip(n) w.clip = n; w.frame = 0 end
        function e:joint() w.frame = w.frame + 1; return w.frame >= clip_len end
        function e:hidden_parts() return w.hidden end
        function e:set_hidden_parts(v) w.hidden = v end
        function e:init_super() w.super = nil end
        function e:set_super(x, y, z) w.super = { x, y, z } end
        function e:angle() return w.angle end
        function e:set_angle(v) w.angle = v & 0xFFFF end
        function e:cdir() return w.cdir[1], w.cdir[2] end
        function e:set_cdir(x, z) w.cdir = { x, z } end
        function e:pos() return w.pos[1], w.pos[2], w.pos[3] end
        function e:set_pos(x, y, z) w.pos = { x, y, z } end
        function e:speed() return w.spd[1], w.spd[2], w.spd[3] end
        function e:set_speed(x, y, z) w.spd = { i16(x), i16(y), i16(z) } end
        function e:sound(n) w.sounds[#w.sounds + 1] = n end
        function e:player_pos() return player[1], player[2], player[3] end
        function e:player_part_point(part, x, y, z)
            w.part = part
            if PART_AT then return PART_AT[1], PART_AT[2], PART_AT[3] end
            return nil, nil, nil
        end
        function e:direction(x0, z0, x1, z1) return rs_direction(x0, z0, x1, z1) end
        function e:rsin(a) return rs_rsin(a) end
        function e:rcos(a) return rs_rcos(a) end
        function e:turn_to(to, rate) return rs_turn(w.angle, to, rate) end
        function e:rotate(a, x, z) return rs_rotate(a, x, z) end
        function e:hypot(x, z) return rs_hypot(x, z) end
        function e:goto_point(x, z, rate)
            w.faced[#w.faced + 1] = rate
            w.angle = rs_goto(w.pos[1], w.pos[3], w.angle, x, z, rate)
        end
        function e:add_speed_xz()
            local dx, dz = rs_rotate(w.angle, w.spd[1], w.spd[3])
            w.pos = { w.pos[1] + dx, w.pos[2], w.pos[3] + dz }
        end
        for _, name in ipairs({ 'set_damage_flg', 'set_sce_flg', 'set_body_box', 'set_shadow',
            'seq_sound' }) do
            e[name] = function() end
        end
        E = e
        function drawn_count() return drawn end
    ";

    /// The roach's script on `ROACH_STUB`, with `setup`'s globals set first.
    struct Roach {
        lua: mlua::Lua,
        budget: std::rc::Rc<crate::lua::Budget>,
    }

    impl Roach {
        fn eval<T: mlua::FromLuaMulti>(&self, code: &str) -> T {
            self.budget.begin();
            self.lua.load(code).eval().unwrap()
        }

        fn run(&self, code: &str) {
            self.budget.begin();
            self.lua.load(code).exec().unwrap();
        }
    }

    fn spawn_roach(draws: &[u8], setup: &str) -> Roach {
        let (lua, budget) = crate::lua::new_sandboxed_state().unwrap();
        let globals = lua.globals();
        let set = |name: &str, function: mlua::Function| globals.set(name, function).unwrap();
        set(
            "rs_direction",
            lua.create_function(|_, (a, b, c, d): (i32, i32, i32, i32)| {
                Ok(direction_ck(a, b, c, d))
            })
            .unwrap(),
        );
        set(
            "rs_rsin",
            lua.create_function(|_, a: i32| Ok(player2::rsin(a)))
                .unwrap(),
        );
        set(
            "rs_rcos",
            lua.create_function(|_, a: i32| Ok(player2::rcos(a)))
                .unwrap(),
        );
        set(
            "rs_turn",
            lua.create_function(|_, (a, to, rate): (i64, i64, i32)| {
                Ok(turn_within(a as u16, to as u16, rate))
            })
            .unwrap(),
        );
        set(
            "rs_rotate",
            lua.create_function(|_, (a, x, z): (i64, i32, i32)| {
                Ok(player2::rotate(a as u16, x, z))
            })
            .unwrap(),
        );
        set(
            "rs_hypot",
            lua.create_function(|_, (x, z): (i32, i32)| {
                Ok(square_root0(
                    x.wrapping_mul(x).wrapping_add(z.wrapping_mul(z)),
                ))
            })
            .unwrap(),
        );
        set(
            "rs_goto",
            lua.create_function(
                |_, (x, z, a, tx, tz, rate): (i32, i32, i64, i32, i32, i32)| {
                    Ok(goto(a as u16, direction_ck(x, z, tx, tz), rate))
                },
            )
            .unwrap(),
        );
        globals.set("DRAWS", draws.to_vec()).unwrap();
        lua.load(setup).exec().unwrap();
        let script = include_str!("../../games/re2/enemy/29/enemy.lua");
        lua.load(format!(
            "local function i16(v) v = v & 0xFFFF; return v >= 0x8000 and v - 0x10000 or v end
             {ROACH_STUB}
             {script}
             function tick(n)
                 for _ = 1, n or 1 do
                     w.old = {{ w.pos[1], w.pos[2], w.pos[3] }}
                     update(E)
                 end
             end"
        ))
        .exec()
        .unwrap();
        Roach { lua, budget }
    }

    const ROUTINES: &str = "return { w.r[0], w.r[1], w.r[2], w.r[3] }";

    /// `FUN_0047c0e0`: the wait's routines, a life of 10, `Type`'s `0x2000`,
    /// the wings hidden, one draw for `Cdir_y`, the work's fields and the
    /// swarm's cleared, and the body on the pipe's wall at the angle it was
    /// at from the axis.
    #[test]
    fn a_roachs_init() {
        let roach = spawn_roach(
            &[0x37],
            "VARS = { [0] = 5, 6, 7, 8, 9, 10, 11, 12, 13, 14 }; SWARM = { [0] = 1, 2, 3, 4 }",
        );
        roach.run("tick()");
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [1, 0, 0, 0]);
        let (life, kind, angle): (i64, i64, i64) = roach.eval("return w.life, w.kind, w.angle");
        assert_eq!((life, kind, angle), (10, 0x2000, 0x370));
        let (be, hidden, drawn): (i64, i64, i64) =
            roach.eval("return w.be, w.hidden, drawn_count()");
        assert_eq!(be & 0x1E80_0002, 0x1E80_0002);
        assert_eq!((hidden, drawn), (0xC, 1));
        let swarm: Vec<i64> =
            roach.eval("return { w.swarm[0], w.swarm[1], w.swarm[2], w.swarm[3] }");
        assert_eq!(swarm, [0; 4]);
        let vars: Vec<i64> = roach.eval(
            "return { w.vars[1], w.vars[2], w.vars[3], w.vars[4], w.vars[5], w.vars[6],
                w.vars[7], w.vars[8], w.vars[9] }",
        );
        assert_eq!(vars, [0; 9]);
        // From (-15372, -3600, -25133), onto the circle, each coordinate
        // rounded toward zero.
        let (x, y, z, a, surface): (i32, i32, i32, i32, Vec<i64>) =
            roach.eval("return w.pos[1], w.pos[2], w.pos[3], w.vars[0], w.super");
        assert_eq!(a, i32::from(direction_ck(-25200, -1800, -25133, -3600)));
        assert_eq!(x, -15372);
        assert_eq!(z, player2::rcos(a) * 1800 / 4096 - 25200);
        assert_eq!(y, -1800 - player2::rsin(a) * 1800 / 4096);
        assert_eq!(surface, [0, 0xC00, i64::from((0xC00 - a) as i16)]);
    }

    /// The wait: clip 1, then a draw picks the crawl or clip 0, which a
    /// draw ends unless it has ended itself.
    #[test]
    fn a_roach_waits_then_crawls() {
        let wait = |draws: &[u8], sub: u8, clip_len: u8| -> ([u8; 4], i64) {
            let roach = spawn_roach(
                draws,
                &format!("ROUTINES = {{ [0] = 1, 0, {sub}, 0 }}; CLIP_LEN = {clip_len}"),
            );
            roach.run("tick()");
            (roach.eval(ROUTINES), roach.eval("return drawn_count()"))
        };
        assert_eq!(wait(&[0], 0, 1), ([1, 1, 0, 0], 1));
        assert_eq!(wait(&[2], 0, 1), ([1, 0, 1, 0], 1));
        assert_eq!(wait(&[], 0, 5), ([1, 0, 0, 0], 0));
        // Clip 0 not ended: a draw of 2 goes back to clip 1, of 0 crawls.
        assert_eq!(wait(&[2], 1, 5), ([1, 0, 0, 0], 1));
        assert_eq!(wait(&[0], 1, 5), ([1, 1, 0, 0], 1));
        // Clip 0's end draws nothing.
        assert_eq!(wait(&[], 1, 1), ([1, 0, 0, 0], 0));
    }

    /// The crawl's decision costs one, two or three draws: a jump only from
    /// the pipe's upper half.
    #[test]
    fn a_roachs_crawl_decides() {
        let decide = |draws: &[u8], y: i32| -> ([u8; 4], i64, i64, i64) {
            let roach = spawn_roach(
                draws,
                &format!(
                    "ROUTINES = {{ [0] = 1, 1, 0, 0 }}; POS = {{ -15000, {y}, -25200 }}; ANGLE = 0x100"
                ),
            );
            roach.run("tick()");
            let (drawn, sounds, heading) =
                roach.eval("return drawn_count(), #w.sounds, w.vars[2] or 0");
            (roach.eval(ROUTINES), drawn, sounds, heading)
        };
        assert_eq!(decide(&[0, 0], -3000), ([1, 2, 0, 0], 2, 0, 0));
        assert_eq!(decide(&[0, 1], -3000), ([1, 0, 0, 0], 2, 0, 0));
        assert_eq!(decide(&[0], -600), ([1, 0, 0, 0], 1, 0, 0));
        let heading = (0x50 * 8 - 0x400 + 0x100) & 0xFFFF;
        let (routines, drawn, sounds, to) = decide(&[1, 2, 0x50], -600);
        assert_eq!((routines[1], drawn, sounds, to), (1, 3, 1, heading));
        assert_eq!(decide(&[1, 1, 0x50], -600).2, 0);
    }

    /// The crawl's step: the speed builds by 0x14 to 140, the heading turns
    /// by 0x20 with `Goto01_ck`'s window, and the angle round the pipe moves
    /// by the arc's length, toward zero.
    #[test]
    fn a_roachs_crawl_steps_along_the_pipe() {
        let roach = spawn_roach(
            &[],
            "ROUTINES = { [0] = 1, 1, 2, 0 }; VARS = { [2] = 0x800 }",
        );
        let speeds: Vec<i64> = (0..9)
            .map(|_| roach.eval("tick(); return w.spd[1]"))
            .collect();
        assert_eq!(speeds, [20, 40, 60, 80, 100, 120, 140, 140, 140]);
        // Within the window it goes back to the decision.
        let edge = |heading: i64| -> (i64, i64) {
            spawn_roach(
                &[],
                &format!(
                    "ROUTINES = {{ [0] = 1, 1, 2, 0 }}; ANGLE = 0x400; VARS = {{ [2] = {heading} }}"
                ),
            )
            .eval("tick(); return w.r[2], w.angle")
        };
        assert_eq!(edge(0x400 - 0x20), (1, 0x400));
        assert_eq!(edge(0x400 + 0x20), (2, 0x420));
        // Facing -z at 140, `vz` is -140: the step is -50, not -51.
        let roach = spawn_roach(
            &[],
            "ROUTINES = { [0] = 1, 1, 2, 0 }; ANGLE = 0x800; VARS = { [0] = 0x810, [2] = 0x800 }",
        );
        roach.run("w.spd = { 120, 0, 0 }; tick()");
        let (step, angle): (i64, i32) = roach.eval("return w.vars[1], w.vars[0]");
        assert_eq!((step, angle), (-50, 0x810 - 50));
        // Where `rcos` is negative, z and y still round toward zero.
        let (y, z): (i32, i32) = roach.eval("return w.pos[2], w.pos[3]");
        assert!(player2::rcos(angle) < 0);
        assert_eq!(z, player2::rcos(angle) * 1800 / 4096 - 25200);
        assert_eq!(y, -1800 - player2::rsin(angle) * 1800 / 4096);
        // The angle round the pipe wraps at 0xFFF.
        let roach = spawn_roach(
            &[],
            "ROUTINES = { [0] = 1, 1, 2, 0 }; ANGLE = 0; VARS = { [0] = 0x10, [2] = 0 }",
        );
        roach.run("w.spd = { 120, 0, 0 }; tick()");
        assert_eq!(roach.eval::<i64>("return w.vars[0]"), 0x10 + 50);
        let roach = spawn_roach(
            &[],
            "ROUTINES = { [0] = 1, 1, 2, 0 }; ANGLE = 0x800; VARS = { [0] = 0x10, [2] = 0x800 }",
        );
        roach.run("w.spd = { 120, 0, 0 }; tick()");
        assert_eq!(roach.eval::<i64>("return w.vars[0]"), 0x1000 + 0x10 - 50);
    }

    /// `Pos_x` stays within the pipe's ends while the roach is on it.
    #[test]
    fn a_roach_on_the_pipe_is_held_between_its_ends() {
        let x = |flags: i64, x: i64| -> i64 {
            spawn_roach(
                &[],
                &format!(
                    "ROUTINES = {{ [0] = 1, 9, 0, 0 }}; VARS = {{ [3] = {flags} }}; POS = {{ {x}, 0, 0 }}"
                ),
            )
            .eval("tick(); return w.pos[1]")
        };
        assert_eq!(
            (x(8, -7000), x(8, -28000), x(8, -9000)),
            (-7300, -27000, -9000)
        );
        assert_eq!((x(0, -7000), x(0, -28000)), (-7000, -28000));
    }

    /// `Em_29`'s tread: a roach on the pipe within 0x226 of the player, no
    /// more than 0x20 above its feet, while the player walks or runs
    /// (`Routine_1` 1 to 4), is trodden once: routine 3, `FLAGS`' 4, a life of
    /// -1 and `Be_flg`'s `0xA`. `FUN_0047cd20` then sets `Routine_1` to 0xFF
    /// and `Damage_no` 1, and `FUN_0047cef0` plays sound 2, shows the wings,
    /// calls the splat (kind 0, row 0x10, size 0xC00) at the body and holds
    /// clip 4's first frame.
    #[test]
    fn a_roach_underfoot_is_trodden() {
        let trod = |dist: i64, y: i64, walk: u8, trod: u8| -> [u8; 4] {
            spawn_roach(
                &[],
                &format!(
                    "ROUTINES = {{ [0] = 1, 9, 0, 0 }}; VARS = {{ [3] = 8, [8] = {trod} }};
                     POS = {{ -9000, {y}, -25200 }}; PLAYER = {{ -9000, 0, -25200 }}; DIST = {dist}"
                ),
            )
            .eval(&format!("w.pl.r[1] = {walk}; tick(); {ROUTINES}"))
        };
        assert_eq!(trod(0x225, -0x1F, 1, 0), [3, 0, 0, 0]);
        assert_eq!(trod(0x225, 0, 4, 0), [3, 0, 0, 0]);
        assert_eq!(trod(0x226, 0, 1, 0), [1, 9, 0, 0]);
        assert_eq!(trod(0x225, -0x20, 1, 0), [1, 9, 0, 0]);
        assert_eq!(trod(0x225, 0, 0, 0), [1, 9, 0, 0]);
        assert_eq!(trod(0x225, 0, 5, 0), [1, 9, 0, 0]);
        assert_eq!(trod(0x225, 0, 1, 1), [1, 9, 0, 0]);
        let roach = spawn_roach(
            &[],
            "ROUTINES = { [0] = 1, 9, 0, 0 }; VARS = { [3] = 8 }; POS = { -9000, 0, -25200 };
             PLAYER = { -9000, 0, -25200 }; DIST = 0",
        );
        roach.run("w.pl.r[1] = 2; tick()");
        let (flags, trodden, life, be): (i64, i64, i64, i64) =
            roach.eval("return w.vars[3], w.vars[8], w.life, w.be");
        assert_eq!((flags, trodden, life, be & 0xA), (0xC, 1, -1, 0xA));
        roach.run("w.hidden = 0xC; tick()");
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [3, 0xFF, 1, 0]);
        let (dno, sounds, hidden, clip): (i64, Vec<i64>, i64, i64) =
            roach.eval("return w.dno, w.sounds, w.hidden, w.clip");
        assert_eq!((dno, sounds, hidden, clip), (1, vec![2], 0, 4));
        let effect: Vec<i64> = roach.eval("return w.effects[1]");
        assert_eq!(effect, [0, 0x10, 0xC00, 0, -9000, 0, -25200]);
        // Each tick after starts clip 4 again from its first frame.
        roach.run("tick(); tick()");
        let (sounds, effects, frame): (Vec<i64>, i64, i64) =
            roach.eval("return w.sounds, #w.effects, w.frame");
        assert_eq!((sounds, effects, frame), (vec![2], 1, 1));
    }

    /// `FUN_0047d150`: `Rnd >> 3` among the free points, else the scan, which
    /// sets the index in the mask and not its bit.
    #[test]
    fn a_roach_picks_a_free_attach_point() {
        let pick = |draws: &[u8], taken: u32| -> (i64, i64, i64) {
            spawn_roach(
                draws,
                &format!("ROUTINES = {{ [0] = 1, 2, 0, 0 }}; SWARM = {{ [0] = 0, 0, {taken}, 0 }}"),
            )
            .eval("tick(); return w.vars[7], w.swarm[2], drawn_count()")
        };
        assert_eq!(pick(&[0x18], 0), (3, 0x8, 1));
        assert_eq!(pick(&[0x18, 0x20], 0x8), (4, 0x18, 2));
        assert_eq!(pick(&[0; 32], 0xFFFF_FFF7), (3, 0xFFFF_FFF7, 32));
        assert_eq!(pick(&[0; 32], 0xFFFF_FFFF), (0x20, 0xFFFF_FFFF, 32));
    }

    /// The jump: its first tick shows the wings, picks the point and plays
    /// clip 2 at once, and the clip's end faces the player. The flight speeds
    /// up by `Timer1`, climbs toward the point at up to 100 a tick, falls once
    /// `Timer0` reaches 0x5A, and beats its wings every 16 ticks.
    #[test]
    fn a_roachs_jump_flies_at_the_player() {
        let roach = spawn_roach(
            &[0x18],
            "ROUTINES = { [0] = 1, 2, 0, 0 }; CLIP_LEN = 1; POS = { -10000, -3500, -25200 }",
        );
        roach.run("w.hidden = 0xC; tick()");
        let (sub, hidden, clip, faced, sounds): (i64, i64, i64, Vec<i64>, Vec<i64>) =
            roach.eval("return w.r[2], w.hidden, w.clip, w.faced, w.sounds");
        assert_eq!(
            (sub, hidden, clip, faced, sounds),
            (2, 0, 2, vec![0x800], vec![3])
        );
        assert_eq!(
            roach.eval::<(i64, i64)>("return w.vars[3], w.be & 0x2000"),
            (9, 0x2000)
        );
        roach.run("PART_AT = { -12000, -500, -25200 }");
        let (speeds, climbs): (Vec<i64>, Vec<i64>) = (0..25)
            .map(|_| roach.eval::<(i64, i64)>("tick(); return w.spd[1], w.spd[2]"))
            .unzip();
        assert_eq!(&speeds[..5], [0, 1, 3, 6, 10]);
        assert_eq!(*speeds.last().unwrap(), 210);
        assert_eq!(climbs[0], 100);
        assert_eq!(roach.eval::<Vec<i64>>("return w.sounds"), [3, 3]);
        // `Timer0` stops at 0x5A, and then it falls.
        let roach = roach_flying("POS = { -10000, -1800, -25200 }");
        roach.run("w.timers[0] = 0x59");
        assert_eq!(
            roach.eval::<(i64, i64)>("tick(); return w.timers[0], w.spd[2]"),
            (0x5A, 1)
        );
        assert_eq!(
            roach.eval::<(i64, i64)>("tick(); return w.timers[0], w.spd[2]"),
            (0x5A, 2)
        );
    }

    /// A roach in the flight, its point far off.
    fn roach_flying(setup: &str) -> Roach {
        spawn_roach(
            &[],
            &format!(
                "ROUTINES = {{ [0] = 1, 2, 2, 0 }}; PART_AT = {{ -10000, -1800, -15200 }};
                 VARS = {{ [3] = 9, [7] = 4 }}; SWARM = {{ [0] = 0, 0, 0x30, 0 }}; {setup}"
            ),
        )
    }

    /// Beyond the radius it slides along the wall, or once `Timer0` is past
    /// 0x59 goes back onto it, its point freed.
    #[test]
    fn a_roachs_flight_ends_on_the_wall() {
        let roach = roach_flying("POS = { -10000, -1800, -27100 }");
        roach.run("w.timers[0] = 0x10; tick()");
        let (z, move_kind): (i64, i64) = roach.eval("return w.pos[3], w.r[1]");
        // Back on the circle, within `SquareRoot0`'s error.
        assert_eq!(move_kind, 2);
        assert!((-27002..=-26998).contains(&z), "{z}");
        let roach = roach_flying("POS = { -10000, -1800, -27100 }");
        roach.run("w.timers[0] = 0x5A; tick()");
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [1, 0, 0, 0]);
        let (hidden, taken, flags, z): (i64, i64, i64, i64) =
            roach.eval("return w.hidden, w.swarm[2], w.vars[3], w.pos[3]");
        assert_eq!((hidden, taken, flags & 3, z), (0xC, 0x20, 0, -27000));
    }

    const PLAYER_ROUTINES: &str = "return { w.pl.r[0], w.pl.r[1], w.pl.r[2], w.pl.r[3] }";

    /// Within 200 of the point it lands: attached, counted, and the
    /// player's struggle started from its beginning, held by this roach on
    /// its model's second bank.
    #[test]
    fn a_roach_lands_on_its_attach_point() {
        let landing = "POS = { -10000, -1000, -25200 }; PART_AT = { -10050, -900, -25150 }";
        let roach = roach_flying(landing);
        roach.run("w.be = 0x2001; tick()");
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [1, 3, 0, 0]);
        let (flags, on, be): (i64, i64, i64) = roach.eval("return w.vars[3], w.swarm[1], w.be");
        assert_eq!((flags, on, be), (3, 1, 1));
        assert_eq!(roach.eval::<[u8; 4]>(PLAYER_ROUTINES), [5, 0, 0, 0]);
        assert_eq!(
            roach.eval::<(bool, bool, i64)>("return w.pl.held, w.pl.sub1, w.pl.life"),
            (true, true, 200)
        );
        // A player whose `Damage_cnt` is up only gets the count.
        let roach = roach_flying(&format!("{landing}; PL_DC = 0x10"));
        roach.run("tick()");
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [1, 3, 0, 0]);
        assert_eq!(roach.eval::<[u8; 4]>(PLAYER_ROUTINES), [1, 0, 1, 0]);
        assert_eq!(roach.eval::<i64>("return w.swarm[1]"), 1);
        assert!(roach.eval::<Option<bool>>("return w.pl.held").is_none());
    }

    /// A landing once three or more have been on the player for more than
    /// 0xE1 ticks kills: routines 3, 0, 0, 0, life -1, `Damage_cnt` 0x80
    /// and the swarm's kill, which sends every roach without a point jumping.
    #[test]
    fn the_swarm_kills_the_player() {
        let roach = roach_flying(
            "POS = { -10000, -1000, -25200 }; PART_AT = { -10050, -900, -25150 };
             SWARM = { [0] = 0xE2, 3, 0x30, 0 }",
        );
        roach.run("tick()");
        assert_eq!(roach.eval::<[u8; 4]>(PLAYER_ROUTINES), [3, 0, 0, 0]);
        let (life, dc, killed): (i64, i64, i64) =
            roach.eval("return w.pl.life, w.pl.dc, w.swarm[3]");
        assert_eq!((life, dc, killed), (-1, 0x80, 1));
        // This one holds a point, so it stays on the player.
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [1, 3, 0, 0]);
        // One that holds none jumps.
        let free = spawn_roach(
            &[],
            "ROUTINES = { [0] = 1, 0, 0, 0 }; SWARM = { [0] = 0, 0, 0, 1 }",
        );
        free.run("tick()");
        assert_eq!(free.eval::<[u8; 4]>(ROUTINES), [1, 2, 0, 0]);
    }

    /// A roach on attach point 5 (part 1), routines 1, 3, 0, with `Timer0`
    /// drawn from `draw`.
    fn roach_on(draw: u8, setup: &str) -> Roach {
        spawn_roach(
            &[draw],
            &format!(
                "ROUTINES = {{ [0] = 1, 3, 0, 0 }}; VARS = {{ [3] = 3, [7] = 5 }};
                 SWARM = {{ [0] = 0, 1, 0x20, 0 }}; {setup}"
            ),
        )
    }

    /// `0x47c9b0`: the point's turn and part, `Timer0` from `(Rnd >> 4) +
    /// 0x5A`, and in the same tick the point's offset as `Pos`, clip 2 and
    /// the first step of `Timer0`.
    #[test]
    fn a_roach_on_the_player_takes_its_points_place() {
        let roach = roach_on(0x47, "");
        roach.run("w.be = 1; tick()");
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [1, 3, 1, 0]);
        let (be, part, timer): (i64, i64, i64) =
            roach.eval("return w.be, w.super_part, w.timers[0]");
        assert_eq!((be, part, timer), (0x300_0001, 1, (0x47 >> 4) + 0x5A - 1));
        let (cdir, angle, pos): (Vec<i64>, i64, Vec<i64>) =
            roach.eval("return w.cdir, w.angle, w.pos");
        assert_eq!(
            (cdir, angle, pos),
            (vec![3546, 2846], 2160, vec![134, -168, -194])
        );
        assert_eq!(
            roach.eval::<(i64, Vec<i64>)>("return w.clip, w.sounds"),
            (2, vec![3])
        );
        // It stays, back on its offset each tick.
        roach.run("w.pos = { 0, 0, 0 }; tick()");
        assert_eq!(roach.eval::<Vec<i64>>("return w.pos"), [134, -168, -194]);
        assert_eq!(
            roach.eval::<i64>("return w.timers[0]"),
            (0x47 >> 4) + 0x5A - 2
        );
        assert_eq!(roach.eval::<usize>("return drawn_count()"), 1);
    }

    /// A new key press takes 8 off `Timer0`, not 1. When it runs out the
    /// roach falls; the last one off frees the player.
    #[test]
    fn mashing_shakes_the_roaches_off() {
        let roach = roach_on(0, "KEYS = 0x80");
        roach.run("tick()");
        assert_eq!(roach.eval::<i64>("return w.timers[0]"), 0x5A - 8);
        roach.run("tick(10)");
        assert_eq!(roach.eval::<i64>("return w.timers[0]"), 0x5A - 8 * 11);
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [1, 3, 1, 0]);
        roach.run("tick()");
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [1, 4, 0, 0]);
        assert_eq!(roach.eval::<i64>("return w.swarm[1]"), 0);
        assert_eq!(roach.eval::<[u8; 4]>(PLAYER_ROUTINES), [1, 0, 0, 0]);
        // With another still on, the player stays held.
        let roach = roach_on(0, "KEYS = 0x80; SWARM = { [0] = 0, 2, 0x20, 0 }");
        roach.run("tick(12)");
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [1, 4, 0, 0]);
        assert_eq!(roach.eval::<i64>("return w.swarm[1]"), 1);
        assert_eq!(roach.eval::<[u8; 4]>(PLAYER_ROUTINES), [1, 0, 1, 0]);
        // After the swarm's kill none falls.
        let roach = roach_on(0, "KEYS = 0x80; SWARM = { [0] = 0, 1, 0x20, 1 }");
        roach.run("tick(20)");
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [1, 3, 1, 0]);
    }

    /// `0x689590` counts the ticks with more than two on the player; with
    /// fewer it goes back to 0.
    #[test]
    fn the_swarm_counts_the_ticks_three_are_on() {
        let roach = roach_on(0x80, "SWARM = { [0] = 7, 3, 0x20, 0 }");
        roach.run("tick(3)");
        assert_eq!(roach.eval::<i64>("return w.swarm[0]"), 10);
        roach.run("w.swarm[1] = 2; tick()");
        assert_eq!(roach.eval::<i64>("return w.swarm[0]"), 0);
    }

    /// `FUN_0047cd20` for a shot that kills (`Routine_0` 3, `Routine_1` the
    /// handgun): `FUN_0047d1b0` bleeds it at part 0 (kind 0, row 0x10, size
    /// 0x1000, turned by a signed draw), then `Damage_no` 0 runs
    /// `FUN_0047cd90`: it drops from 0x32 faster each tick, lands on a ground
    /// above -7200, and sinks onto the pipe's wall until its z holds.
    #[test]
    fn a_shot_roach_bleeds_and_drops() {
        let roach = spawn_roach(
            &[0x90],
            "ROUTINES = { [0] = 3, 2, 0, 0 }; VARS = { [3] = 8, [12] = 0x800 };
             POS = { -9000, -3600, -25200 }; GROUND = 0",
        );
        roach.run("w.hidden = 0x1C; tick()");
        assert_eq!(roach.eval::<i64>("return w.hidden"), 0x1C);
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [3, 0xFF, 1, 0]);
        let (dno, part): (i64, Vec<i64>) = roach.eval("return w.dno, w.parts[1]");
        assert_eq!((dno, part), (0, vec![0, 0x10, 0x1000, -0x700, 0, 0, 0, 0]));
        let (y, sy, timer, super_z): (i32, i32, i64, i64) =
            roach.eval("return w.pos[2], w.spd[2], w.timers[0], w.super[3]");
        // Its surface's turn steps away from 0xC00, as the fall off the
        // player's does.
        assert_eq!((y, sy, timer, super_z), (-3600 + 0x34, 0x34, 2, 0x7F0));
        roach.run("tick()");
        assert_eq!(roach.eval::<i32>("return w.pos[2]"), -3600 + 0x34 + 0x38);
        let ticks: i64 = roach
            .eval("local n = 0; repeat tick(); n = n + 1 until w.r[2] ~= 1 or n > 50; return n");
        assert!(ticks < 20);
        let (r2, y, sy, probe): (u8, i32, i32, Vec<i64>) =
            roach.eval("return w.r[2], w.pos[2], w.spd[2], w.probe");
        assert_eq!((r2, y, sy), (2, 0, 0x14));
        assert_eq!(probe[3..], [1, 0x400]);
        // The landing brings its wings out (parts 2 and 3 on).
        assert_eq!(roach.eval::<i64>("return w.hidden"), 0x10);
        // At the pipe's foot the wall holds it where it is, so its z holds.
        roach.run("tick()");
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [3, 0xFF, 3, 0]);
        assert_eq!(
            roach.eval::<(i32, i32)>("return w.pos[2], w.pos[3]"),
            (0, -25200)
        );
        assert_eq!(roach.eval::<i64>("return w.clip"), 4);
        roach.run("tick(3)");
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [3, 0xFF, 4, 0]);
        assert_eq!(roach.eval::<i64>("return #w.parts + drawn_count()"), 2);
    }

    /// The shot death lands only on a ground above -7200, and on the lowest
    /// top rising past the body (`DWORD_00695e74`) when that is higher.
    #[test]
    fn a_shot_roach_lands_above_minus_7200() {
        let fall = |ground: i32, ceiling: i32| -> (u8, i32) {
            let roach = spawn_roach(
                &[0],
                &format!(
                    "ROUTINES = {{ [0] = 3, 2, 0, 0 }}; VARS = {{ [3] = 8 }};
                     POS = {{ -9000, -7100, -25200 }}; GROUND = {ground}; CEILING = {ceiling}"
                ),
            );
            roach.eval("tick(); return w.r[2], w.pos[2]")
        };
        let falling = (1, -7100 + 0x34);
        assert_eq!(fall(-7200, 0), falling);
        assert_eq!(fall(-7199, 0), (2, -7199));
        assert_eq!(fall(-7000, 0), falling);
        assert_eq!(fall(-7000, -7150), (2, -7150));
        assert_eq!(fall(-7100, -7250), falling);
    }

    /// `FUN_0047d1b0` by weapon: blood (kind 0, row 0x10) for the handguns,
    /// the magnums, the shotguns, the Colt, the sub-machine gun and the
    /// gatling; kind 5, row 4 for the grenades, the flame rounds, the
    /// flamethrower, the rocket and 0x13; kind 4, row 9 for acid; none for
    /// the knife, the bowgun or a tread. The spark shot (0xE) sets the flame
    /// count to 7 instead, and the sparks (kind 6, row 0, size 0xC00) start
    /// on its last tick, six after the hit.
    #[test]
    fn a_roachs_hit_effects_follow_the_weapon() {
        let effect = |weapon: u8| -> Option<Vec<i64>> {
            let roach = spawn_roach(
                &[0x10],
                &format!(
                    "ROUTINES = {{ [0] = 3, {weapon}, 0, 0 }}; POS = {{ -9000, -3600, -25200 }}"
                ),
            );
            roach.eval("tick(); return w.parts and w.parts[1]")
        };
        let blood = Some(vec![0, 0x10, 0x1000, 0x100, 0, 0, 0, 0]);
        let burn = Some(vec![5, 4, 0x1300, 0x100, 0, 0, 0, 0]);
        for weapon in [2, 3, 4, 5, 6, 7, 8, 0xD, 0xF, 0x12] {
            assert_eq!(effect(weapon), blood, "weapon {weapon:#x}");
        }
        for weapon in [9, 0xA, 0x10, 0x11, 0x13] {
            assert_eq!(effect(weapon), burn, "weapon {weapon:#x}");
        }
        assert_eq!(effect(0xB), Some(vec![4, 9, 0x800, 0x100, 0, 0, 0, 0]));
        for weapon in [0, 1, 0xC, 0xE, 0x14] {
            assert_eq!(effect(weapon), None, "weapon {weapon:#x}");
        }
        // A hit the roach lives through (`Routine_0` 2) runs the same.
        let roach = spawn_roach(&[0x10], "ROUTINES = { [0] = 2, 0xB, 0, 0 }");
        assert_eq!(roach.eval::<i64>("tick(); return #w.parts"), 1);

        let roach = spawn_roach(
            &[0xF0],
            "ROUTINES = { [0] = 3, 0xE, 0, 0 }; POS = { -9000, -3600, -25200 }",
        );
        roach.run("tick()");
        assert_eq!(
            roach.eval::<(i64, i64)>("return w.vars[9], drawn_count()"),
            (6, 0)
        );
        roach.run("tick(5)");
        assert_eq!(
            roach.eval::<(i64, Option<i64>)>("return w.vars[9], w.parts"),
            (1, None)
        );
        roach.run("tick()");
        let (count, part): (i64, Vec<i64>) = roach.eval("return w.vars[9], w.parts[1]");
        assert_eq!((count, part), (0, vec![6, 0, 0xC00, -0x100, 0, 0, 0, 0]));
        roach.run("tick(3)");
        assert_eq!(roach.eval::<i64>("return #w.parts"), 1);
    }

    /// `0x47caf0`: off the point's place, away from the player and up, then
    /// falling faster each tick with its surface turning away from 0xC00,
    /// down to the ground and back onto the pipe, its point freed.
    #[test]
    fn a_roach_falls_off_the_player() {
        let roach = spawn_roach(
            &[],
            "ROUTINES = { [0] = 1, 4, 0, 0 }; VARS = { [3] = 3, [7] = 5 };
             SWARM = { [0] = 0, 0, 0x20, 0 }; PART_AT = { -7900, -1900, -25140 }; GROUND = 0",
        );
        roach.run("w.be = 0x3000001; w.super_part = 1; w.hidden = 0; tick()");
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [1, 4, 1, 0]);
        let (be, part, angle): (i64, Option<i64>, i64) =
            roach.eval("return w.be, w.super_part, w.angle");
        assert_eq!((be, part, angle), (0x200_0001, None, 0));
        // 0x32 away from the player at (-7824, -25140), straight along -x.
        let away = player2::rotate(direction_ck(-7824, -25140, -7900, -25140), 0x32, 0);
        let (x, y, z): (i32, i32, i32) = roach.eval("return w.pos[1], w.pos[2], w.pos[3]");
        assert_eq!((x, z), (-7900 + away.0, -25140 + away.1));
        assert_eq!(y, -1900 + 0x14 + 2);
        assert_eq!(
            roach.eval::<(i64, Vec<i64>)>("return w.timers[0], w.super"),
            (2, vec![0, 0, -0x10])
        );
        roach.run("tick()");
        assert_eq!(roach.eval::<i32>("return w.pos[2]"), -1900 + 0x16 + 0x1A);
        assert_eq!(roach.eval::<Vec<i64>>("return w.super"), [0, 0, -0x20]);
        roach.run("tick(40)");
        assert_eq!(roach.eval::<[u8; 4]>(ROUTINES), [1, 0, 0, 0]);
        let (hidden, taken, flags, sounds): (i64, i64, i64, Vec<i64>) =
            roach.eval("return w.hidden, w.swarm[2], w.vars[3], w.sounds");
        assert_eq!((hidden, taken, flags & 1, sounds), (0xC, 0, 0, vec![1]));
        assert_eq!(
            roach.eval::<(i64, i64)>("return w.probe[4], w.probe[5]"),
            (1, 0x400)
        );
    }

    /// The sub-machine gun's (0xF) and the flamethrower's (0x10) hits on the zombies, lib/zombie.lua.
    mod smg_flame_zombie {
        // SMG_FLAME_ZOMBIE_TESTS

        /// A body for lib/zombie.lua: `w.rnds` are `Rnd`'s draws (0 after),
        /// `EFFECTS` its `Esp_call`s (kind, row, size, dir, part, x, y, z),
        /// `FLAMES` `FUN_00456780`'s fires (size, part, x, y, z). It is hit
        /// by the sub-machine gun on the head (`Routine_1` 0xF, `Damage_no`
        /// 1), faces 0x100 with the player at 0x300 and 1000 away, and its
        /// moan is still waiting.
        pub(super) const STUB: &str = "
            local w = { r = { [0] = 2, 0xF, 0, 0 }, vars = { [1] = 5, [4] = 0x20 }, timers = {},
                kind = 0, flags = 0, no = 1, hidden = 0, angle = 0x100, dir = 0x300,
                dist = 1000, turn = 0, rnds = {}, drawn = 0, burns = 0, push = -1, toward = -1,
                clip = { -1, -1, -1 }, spd = { 0, 7, 0 } }
            EFFECTS, FLAMES = {}, {}
            local e = setmetatable({}, { __index = function() return function() return 0 end end })
            function e:routine(i) return w.r[i] end
            function e:set_routine(i, v) w.r[i] = v end
            function e:routines(a, b, c, d) w.r = { [0] = a, b, c, d } end
            function e:var(i) return w.vars[i] or 0 end
            function e:set_var(i, v) w.vars[i] = v end
            function e:timer(i) return w.timers[i] or 0 end
            function e:set_timer(i, v) w.timers[i] = v end
            function e:kind() return w.kind end
            function e:set_kind(v) w.kind = v end
            function e:flags() return w.flags end
            function e:set_flags(v) w.flags = v end
            function e:damage_no() return w.no end
            function e:hidden_parts() return w.hidden end
            function e:angle() return w.angle end
            function e:set_angle(v) w.angle = v end
            function e:direction_to_player() return w.dir end
            function e:distance() return w.dist end
            function e:turn_to_player() return w.turn end
            function e:partner() return false end
            function e:joint_bank() return false end
            function e:move_no() return 9 end
            function e:clip(n, c, h) w.clip = { n, c, h } end
            function e:speed() return w.spd[1], w.spd[2], w.spd[3] end
            function e:set_speed(x, y, z) w.spd = { x, y, z } end
            function e:add_speed_xz_at(d) w.push = d end
            function e:goto_player(r) w.toward = r end
            function e:part_offset() return 0, 0, 0 end
            function e:burn_parts() w.burns = w.burns + 1 end
            function e:rnd()
                w.drawn = w.drawn + 1
                return w.rnds[w.drawn] or 0
            end
            function e:effect(kind, row, size, dir, part, x, y, z)
                EFFECTS[#EFFECTS + 1] = { kind, row, size, dir, part, x, y, z }
            end
            function e:light_flame(size, part, x, y, z)
                FLAMES[#FLAMES + 1] = { size, part, x, y, z }
            end
        ";

        /// One tick of the script on [`STUB`] after `setup`, then `result`'s
        /// values.
        pub(super) fn tick(setup: &str, result: &str) -> Vec<i64> {
            let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
            let library = include_str!("../../games/re2/lib/zombie.lua");
            lua.load(format!(
                "{STUB}\n{setup}\nlocal zombie = (function() {library} end)()
                 zombie.run(e, {{}})
                 R = {{ {result} }}"
            ))
            .exec()
            .unwrap();
            lua.globals().get("R").unwrap()
        }

        /// The effects of [`tick`]: `EFFECTS` and `FLAMES`.
        pub(super) fn effects(setup: &str) -> (Vec<Vec<i64>>, Vec<Vec<i64>>) {
            let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
            let library = include_str!("../../games/re2/lib/zombie.lua");
            lua.load(format!(
                "{STUB}\n{setup}\nlocal zombie = (function() {library} end)()
                 zombie.run(e, {{}})"
            ))
            .exec()
            .unwrap();
            let globals = lua.globals();
            (
                globals.get("EFFECTS").unwrap(),
                globals.get("FLAMES").unwrap(),
            )
        }

        /// `0x5270f0`, the sub-machine gun's row of `Em10_Damage`'s table, is
        /// `Em10Dm08`: clip `0x458260`'s `[0x1d, 0x1c, 0x1e, 0x1c, 0x1c, 0x1d,
        /// 0x1c, 0x1e][Rnd & 7]` (hokan 7), a head shot's blood at `(0x100 -
        /// 2r, 0x138 - 4r, 0x100 - 2r)` on part 0, size `r * 8 + 7000` and row
        /// `Rnd & 1`, toward the player; then `Spd_x = (Rnd & 0x3f) + 0x14`,
        /// `Spd_z = 0x40 - (Rnd & 0x7f)` pushed along the player's way plus
        /// 0x800, `Cdir_y += 0x40 - (Rnd & 0x7f)` and `Goto00` at 0x10. No
        /// stagger: `At_sce_no` stays.
        #[test]
        fn the_smg_jerks_a_zombie_back_by_em10dm08() {
            let setup = "w.rnds = { 5, 10, 20, 30, 40, 1, 0x50, 0x60, 0x70 }";
            let r = tick(
                setup,
                "w.clip[1], w.clip[2], w.clip[3], w.spd[1], w.spd[2], w.spd[3], w.push, w.angle, \
                 w.toward, w.r[2], w.timers[0], w.vars[4], w.drawn",
            );
            assert_eq!(
                r,
                [
                    0x1D, 0, 7, 0x24, 7, -32, 0xA00, 0xD0, 0x10, 1, 0x300, 0x20, 9
                ]
            );
            let (blood, _) = effects(setup);
            assert_eq!(blood, [vec![0, 1, 7320, 0x300, 0, 236, 232, 196]]);
        }

        /// `Em10Dm08` on the body (`Damage_no` 0): `(0x7f - r, 0x39f - r,
        /// 0x7f - r)` on part 1, size `r * 8 + 0x17d0`.
        #[test]
        fn the_smg_bleeds_a_body_shot_from_part_1() {
            let (blood, _) = effects("w.no = 0; w.rnds = { 0, 10, 20, 30, 40, 0 }");
            assert_eq!(blood, [vec![0, 0, 6416, 0x300, 1, 117, 907, 97]]);
        }

        /// `Em10Dm08`'s step 2: it walks (`1,1`) or, on `Rnd & 1`, wanders
        /// (`1,2`), and facing the player within 0x200, under 5000 away and
        /// free, one in eight grabs (`1,0xB`).
        #[test]
        fn after_the_smg_it_walks_on_or_grabs() {
            let step2 = "w.r = { [0] = 2, 0xF, 2, 0 }; w.rnds = { 1, 9 }";
            assert_eq!(tick(step2, "w.r[0], w.r[1], w.drawn"), [1, 2, 2]);
            let grab = "w.r = { [0] = 2, 0xF, 2, 0 }; w.rnds = { 0, 0 }";
            assert_eq!(tick(grab, "w.r[0], w.r[1], w.drawn"), [1, 0xB, 2]);
            let far = "w.r = { [0] = 2, 0xF, 2, 0 }; w.dist = 5000";
            assert_eq!(tick(far, "w.r[0], w.r[1], w.drawn"), [1, 1, 1]);
        }

        /// `Em10Dm00` with `Routine_1` 0x10: no blood, `Timer3` 2 in place of
        /// 0x18, and one more at `+0x23a`; `At_sce_no` loses 0
        /// (`0x5271c7 + 0x10`).
        #[test]
        fn a_flame_hit_draws_no_blood_and_leans_less() {
            let setup = "w.r[1] = 0x10; w.vars[12] = 3";
            let r = tick(
                setup,
                "w.timers[3], w.vars[12], w.vars[4], w.kind, w.flags, w.burns",
            );
            assert_eq!(r, [2, 4, 0x20, 0, 0, 0]);
            assert_eq!(effects(setup), (vec![], vec![]));
        }

        /// Once `+0x23a` is over 8, `Em10Dm00`'s next flame hit calls
        /// `FUN_00456780`: `Type |= 0x80`, the fires on parts 0, 3 and 6 (or
        /// 0, 8 and 3), each drawn part's only, and no darker parts for
        /// 0x10; and `+0x21a |= 0x800`, so it burns as it walks.
        #[test]
        fn the_tenth_flame_hit_sets_a_zombie_alight() {
            let lit = "w.r[1] = 0x10; w.vars[12] = 9";
            let r = tick(lit, "w.kind, w.flags, w.burns, w.vars[12]");
            assert_eq!(r, [0x80, 0x800, 0, 10]);
            let (_, flames) = effects(lit);
            assert_eq!(
                flames,
                [
                    vec![10000, 0, 0, 0, 0],
                    vec![5000, 3, 0, 200, 0],
                    vec![5096, 6, 0, -200, 0],
                ]
            );
            let (_, flames) =
                effects("w.r[1] = 0x10; w.vars[12] = 9; w.rnds = { 1 }; w.hidden = 1 << 8");
            assert_eq!(
                flames,
                [vec![10000, 0, 0, 200, 0], vec![5096, 3, 0, 200, 0]]
            );
            let ninth = tick(
                "w.r[1] = 0x10; w.vars[12] = 8",
                "w.kind, w.flags, w.vars[12]",
            );
            assert_eq!(ninth, [0, 0, 9]);
            let burnt = tick("w.r[1] = 0x10; w.vars[12] = 9; w.kind = 0x80", "w.flags");
            assert_eq!(burnt, [0]);
        }

        /// `FUN_00457d10`, a hit while crawling, counts and lights as
        /// `Em10Dm00` does.
        #[test]
        fn a_crawler_is_set_alight_too() {
            let r = tick(
                "w.kind = 1; w.r[1] = 0x10; w.vars[12] = 9",
                "w.kind, w.flags, w.vars[12], w.clip[1]",
            );
            assert_eq!(r, [0x81, 0x800, 10, 6]);
        }

        /// `FUN_00457e60`, a hit while getting up: `Timer3` (`+0x16b`) is 2
        /// for 0x10, 0xF and 0x12, where it's 0x18, and 0x10 counts and
        /// lights.
        #[test]
        fn a_rising_zombie_leans_less_from_the_smg_and_the_flamethrower() {
            let rising = |weapon: &str| {
                tick(
                    &format!("w.flags = 0x10; w.r[1] = {weapon}; w.vars[12] = 9"),
                    "w.timers[3], w.vars[12], w.kind",
                )
            };
            assert_eq!(rising("0xF"), [2, 9, 0]);
            assert_eq!(rising("0x10"), [2, 10, 0x80]);
            assert_eq!(rising("2"), [0x18, 9, 0]);
        }

        /// `0x5273fc`, the flamethrower's row of `funcs_458795`, is
        /// `FUN_004587b0`, which with `Routine_1` 0x10 calls `FUN_00456780`
        /// on a body not yet burnt; the sub-machine gun's (`0x5273d8`) is the
        /// same death with no fire.
        #[test]
        fn a_flame_kills_a_zombie_alight() {
            let die = |setup: &str| {
                let (blood, flames) = effects(&format!("w.r = {{ [0] = 3, 0x10, 0, 0 }}; {setup}"));
                (blood.len(), flames.len())
            };
            assert_eq!(die(""), (1, 3));
            assert_eq!(die("w.kind = 0x80"), (1, 0));
            assert_eq!(die("w.r[1] = 0xF"), (1, 0));
            let r = tick(
                "w.r = { [0] = 3, 0x10, 0, 0 }",
                "w.kind, w.flags & 0x800, w.burns",
            );
            assert_eq!(r, [0x80, 0, 0]);
        }

        /// `Em10_Die` counts the body among the kills (`0x98E9B8`) on its
        /// first tick alone: `+0x21a`'s 0x4000 marks it counted.
        #[test]
        fn a_dying_zombie_is_counted_once() {
            let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
            let library = include_str!("../../games/re2/lib/zombie.lua");
            lua.load(format!(
                "{STUB}\nw.r = {{ [0] = 3, 0x10, 0, 0 }}; w.kills = 0
                 function e:count_kill() w.kills = w.kills + 1 end
                 local zombie = (function() {library} end)()
                 zombie.run(e, {{}})
                 zombie.run(e, {{}})
                 R = {{ w.kills, w.flags & 0x4000 }}"
            ))
            .exec()
            .unwrap();
            let r: Vec<i64> = lua.globals().get("R").unwrap();
            assert_eq!(r, [1, 0x4000]);
        }
    }

    /// The spark shot's (0xE) hits on the zombies, lib/zombie.lua.
    mod spark_zombie {
        use super::smg_flame_zombie::{effects, tick};

        /// `FUN_00456b00` on all-zero draws, facing 0x100: kind 6 at `(0x80,
        /// 0x80, 0x80)` on part 0 four times, kind 4 row 0xC on part 0, kind 6
        /// on parts 9 and 3.
        fn sparks() -> Vec<Vec<i64>> {
            let at = |kind, row, size, part, offset| {
                vec![kind, row, size, 0x100, part, offset, offset, offset]
            };
            vec![
                at(6, 0, 0x13E8, 0, 0x80),
                at(6, 0, 0x1000, 0, 0x80),
                at(6, 0, 0x1000, 0, 0x80),
                at(6, 0, 0xC18, 0, 0x80),
                at(4, 0xC, 0x1000, 0, 0),
                at(6, 0, 0xC18, 9, 0x80),
                at(6, 0, 0xC18, 3, 0x80),
            ]
        }

        /// `0x5270cc`, the spark shot's row of `Em10_Damage`'s table, is
        /// `Em10Dm00`, whose first tick calls `FUN_00456b00` after its blood
        /// and `Goto00`: for each of four sparks `0x80 - Rnd` on x, y and z,
        /// then `Rnd * 8` over 0x13e8, 0x1000, 0x1000 and 0xc18 (`| 0x6000000`)
        /// on part 0; `Rnd * 8 + 0x1000 | 0x40c0000` on part 0 with no vector;
        /// and `Rnd * 8 + 0xc18 | 0x6000000` on parts 9 and 3 at the last
        /// vector. No stagger (`0x5271c7 + 0xe` is 0).
        #[test]
        fn a_spark_hit_sparks_on_a_zombie_by_em10dm00() {
            let setup = "w.r[1] = 0xE; w.rnds = { 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, \
                         15, 16, 17, 18, 19 }";
            assert_eq!(
                tick(setup, "w.r[2], w.vars[4], w.timers[3], w.drawn"),
                [1, 0x20, 0x18, 19]
            );
            let (fx, flames) = effects(setup);
            assert!(flames.is_empty());
            assert_eq!(
                fx,
                [
                    vec![0, 0, 0x17D0, 0x100, 0, -100, 300, 0],
                    vec![6, 0, 0x13E8 + 32, 0x100, 0, 127, 126, 125],
                    vec![6, 0, 0x1000 + 64, 0x100, 0, 123, 122, 121],
                    vec![6, 0, 0x1000 + 96, 0x100, 0, 119, 118, 117],
                    vec![6, 0, 0xC18 + 128, 0x100, 0, 115, 114, 113],
                    vec![4, 0xC, 0x1000 + 136, 0x100, 0, 0, 0, 0],
                    vec![6, 0, 0xC18 + 144, 0x100, 9, 115, 114, 113],
                    vec![6, 0, 0xC18 + 152, 0x100, 3, 115, 114, 113],
                ]
            );
        }

        /// `Em10_Die`'s row for the rocket launcher (0x11) on `Damage_no` 1
        /// is `FUN_00458d40`, which blows the head off behind the body
        /// (`Be_flg |= 0x4a`: at 400 and up at 100, `Parts_bomb` slowing it
        /// by 50 a tick) rather than hiding it, before the blood on it.
        #[test]
        fn a_torn_zombies_head_flies_off_behind_it() {
            let setup = "w.r = { [0] = 3, 0x11, 0, 0 }; w.no = 1; BLOWN = {}; \
                         function e:blow_part(...) BLOWN = { ... } end; \
                         function e:hide_part(part) HIDDEN = part end";
            assert_eq!(
                tick(
                    setup,
                    "BLOWN[1], BLOWN[2], BLOWN[3], BLOWN[4], BLOWN[5], BLOWN[6], BLOWN[7], \
                     HIDDEN or -1"
                ),
                [8, 0x900, 400, -100, 10, 0x101030, 50, -1]
            );
            let (fx, _) = effects(setup);
            let blood = fx
                .iter()
                .find(|call| call[..3] == [0, 0, 3000])
                .expect("the blood");
            assert_eq!(blood[4..], [8, 0, 0, 0], "on the head");
        }

        /// What a tick after `setup` does to the parts: each `blow_part`'s
        /// arguments, the parts hidden and each part given a colour.
        fn parts(setup: &str, result: &str) -> Vec<i64> {
            let calls = "BLOWN, HIDDEN, RGB = {}, {}, {}; \
                         function e:blow_part(...) BLOWN[#BLOWN + 1] = { ... } end; \
                         function e:hide_part(part) HIDDEN[#HIDDEN + 1] = part end; \
                         function e:set_part_rgb(part, rgb) RGB[part] = rgb end";
            tick(&format!("{setup}; {calls}"), result)
        }

        /// The magnums' `FUN_00459460`: the head flies off away from the
        /// player (`Be_flg |= 0x4a`, at 400 and up at 100, slowing by 50 a
        /// tick), dark red, and stays in play.
        #[test]
        fn a_magnums_head_shot_throws_the_head() {
            let setup = "w.r = { [0] = 3, 5, 0, 0 }; w.no = 1";
            assert_eq!(
                parts(setup, "#BLOWN, #HIDDEN, table.unpack(BLOWN[1])"),
                [1, 0, 8, 0xB00, 400, -100, 10, 0x101040, 50]
            );
        }

        /// `Em10Dm05` with every draw odd tears off a leg and the hips: parts
        /// 3, 5 and 6 rise 10 a tick from where they are, dark red, and what
        /// hangs from them (4 and 7) is gone.
        #[test]
        fn torn_legs_rise_off_the_body() {
            let setup = "w.r = { [0] = 3, 5, 0, 0 }; w.no = 0; \
                         w.rnds = { 1, 1, 1, 1, 1, 1, 1, 1 }";
            assert_eq!(
                parts(
                    setup,
                    "#BLOWN, BLOWN[1][1], BLOWN[2][1], BLOWN[3][1], #HIDDEN, HIDDEN[1], HIDDEN[2]"
                ),
                [3, 3, 5, 6, 2, 4, 7]
            );
            for part in 1..=3 {
                let blown = parts(setup, &format!("table.unpack(BLOWN[{part}], 2)"));
                assert_eq!(blown, [0x900, 0, -10, 0, 0x10104F, 0]);
            }
        }

        /// `FUN_00456a00`: a grenade's death leaves ten parts darker, however
        /// the zombie was (`FUN_004587b0`, `FUN_00458bf0` crawling and
        /// `FUN_00459b60` getting up), and smokes twice; burnt already
        /// (`Type`'s 0x80), it does neither.
        #[test]
        fn a_grenade_leaves_a_dead_zombie_darker() {
            let colours = "RGB[0], RGB[1], RGB[2], RGB[3] or 0, RGB[5], RGB[8] or 0, RGB[9], \
                           RGB[10], RGB[11], RGB[12], RGB[13], RGB[14]";
            for state in ["w.no = 3", "w.kind = 1", "w.flags = 0x10"] {
                let setup = format!("w.r = {{ [0] = 3, 9, 0, 0 }}; {state}");
                assert_eq!(
                    parts(&setup, colours),
                    [
                        0x404040, 0x484848, 0x707070, 0, 0x707070, 0, 0x505050, 0x484848, 0x404040,
                        0x505050, 0x404040, 0x404040
                    ],
                    "{state}"
                );
                let smoke = |setup: &str| {
                    let (fx, _) = effects(setup);
                    fx.iter().filter(|call| call[..2] == [5, 3]).count()
                };
                assert_eq!(smoke(&setup), 2, "{state}");
                let burnt = format!("{setup}; w.kind = w.kind | 0x80");
                assert_eq!(parts(&burnt, "next(RGB) and 1 or 0"), [0], "{state}");
                assert_eq!(smoke(&burnt), 0, "{state}");
            }
        }

        /// `Water`: `FUN_004587b0` and `Em10Dm05` leave a zombie that falls
        /// in it dead, where one in four, and every one shot off its legs,
        /// crawls on out of it.
        #[test]
        fn a_zombie_shot_down_in_water_stays_down() {
            for die in ["w.no = 3", "w.r[1] = 5; w.no = 0"] {
                let setup = format!("w.r = {{ [0] = 3, 3, 2, 0 }}; {die}");
                assert_eq!(tick(&setup, "w.r[0]"), [1], "{die}");
                let wet = format!("{setup}; function e:water() return -300 end");
                assert_eq!(tick(&wet, "w.r[0], w.r[1]"), [7, 0], "{die}");
            }
        }

        /// `Em10Dm00` sparks again as its step 1 ends (step 2, `Timer0`
        /// 0x10), and at the top of step 3, before its choices' draws.
        #[test]
        fn em10dm00_sparks_again_at_steps_2_and_3() {
            let step1 = "w.r = { [0] = 2, 0xE, 1, 0 }; w.timers[0] = 3";
            assert_eq!(tick(step1, "w.r[2], w.timers[0], w.drawn"), [2, 0x10, 19]);
            assert_eq!(effects(step1).0, sparks());
            let early = "w.r = { [0] = 2, 0xE, 1, 0 }; w.timers[0] = 2";
            assert_eq!(tick(early, "w.r[2], w.drawn"), [1, 0]);
            // Then `Rnd & 0xf` (1: no grab) and `Rnd & 1` (1: wander).
            let mut draws = vec!["0"; 19];
            draws.extend(["1", "1"]);
            let step3 = format!(
                "w.r = {{ [0] = 2, 0xE, 3, 0 }}; w.rnds = {{ {} }}",
                draws.join(", ")
            );
            assert_eq!(
                tick(&step3, "w.r[0], w.r[1], w.r[2], w.drawn"),
                [1, 2, 0, 21]
            );
            assert_eq!(effects(&step3).0, sparks());
        }

        /// `FUN_00457d10` (crawling) and `FUN_00457e60` (getting up) call
        /// `FUN_00456b00` at the end of their first tick, after the blood.
        #[test]
        fn a_crawling_or_rising_zombie_sparks_too() {
            for (setup, drawn) in [("w.kind = 1", 20), ("w.flags = 0x10", 19)] {
                let setup = format!("w.r[1] = 0xE; {setup}");
                assert_eq!(tick(&setup, "w.drawn"), [drawn], "{setup}");
                let (fx, _) = effects(&setup);
                assert_eq!(fx.len(), 8, "{setup}");
                assert_eq!(fx[0][0], 0, "{setup}");
                assert_eq!(fx[1..], sparks(), "{setup}");
            }
        }

        /// `funcs_458795`'s row for 0xE is `FUN_004587b0`, which sparks after
        /// its blood and last moan; so do `FUN_00458bf0` (crawling),
        /// `FUN_00459b60` (getting up) and `Em10_Die`'s lying body, which then
        /// goes to `7,9`.
        #[test]
        fn a_spark_kill_sparks_on_every_death() {
            for (setup, drawn) in [
                ("", 21),
                ("w.kind = 1", 20),
                ("w.flags = 0x10", 20),
                ("w.flags = 2", 20),
            ] {
                let setup = format!("w.r = {{ [0] = 3, 0xE, 0, 0 }}; {setup}");
                assert_eq!(tick(&setup, "w.drawn"), [drawn], "{setup}");
                let (fx, _) = effects(&setup);
                assert_eq!(fx.len(), 8, "{setup}");
                assert_eq!(fx[1..], sparks(), "{setup}");
            }
            assert_eq!(
                tick(
                    "w.r = { [0] = 3, 0xE, 0, 0 }; w.flags = 2",
                    "w.r[0], w.r[1]"
                ),
                [7, 9]
            );
        }
    }

    /// The grenade launcher's flame rounds (0xA) on the zombies, lib/zombie.lua.
    mod flame_rounds_zombie {
        use super::smg_flame_zombie::{effects, tick};

        /// A body on fire and alight, walking far from the player: `Life` and
        /// what a burn's kill writes.
        const WALKER: &str =
            "w.r = { [0] = 1, 1, 1, 0 }; w.kind = 0x80; w.flags = 0x800; w.dist = 20000
            function e:life() return w.life end
            function e:set_life(v) w.life = v end
            function e:set_damage_no(v) w.no = v end
            function e:damage_cnt() return w.cnt or 0 end
            function e:set_damage_cnt(v) w.cnt = v end";

        /// `0x52703c`, the flame rounds' row of `Em10_Damage`'s table, is
        /// `Em10Dm01` for `Damage_no` 0 to 2, the round itself: clip 4 (hokan
        /// 3), and with `Routine_1` 0xA `FUN_00456780` on a body not yet
        /// burnt, with its darker parts, and `+0x21a |= 0x800`. The other
        /// cells, the blast's, are `Em10Dm00`, which lights nothing until
        /// the body is staggered (`At_obj_no` 1) and it hands over to
        /// `Em10Dm01`.
        #[test]
        fn a_flame_round_knocks_a_zombie_back_and_lights_it() {
            let result = "w.clip[1], w.clip[3], w.kind, w.flags, w.burns, w.r[2]";
            assert_eq!(tick("w.r[1] = 0xA", result), [4, 3, 0x80, 0x800, 1, 1]);
            // The hit's blood and the first of the knock-back's, then the fire.
            let (blood, flames) = effects("w.r[1] = 0xA");
            assert_eq!(blood.len(), 2);
            assert_eq!(
                flames,
                [
                    vec![10000, 0, 0, 0, 0],
                    vec![5000, 3, 0, 200, 0],
                    vec![5096, 6, 0, -200, 0],
                ]
            );
            // Every cell of the row: `Em10Dm00` keeps the walk's clip (0).
            for no in 0..9 {
                let hit = format!("w.r[1] = 0xA; w.no = {no}");
                let cell = tick(&hit, "w.clip[1], w.kind, w.flags");
                let expected = if no < 3 { [4, 0x80, 0x800] } else { [0, 0, 0] };
                assert_eq!(cell, expected, "Damage_no {no}");
            }
            let staggered = "w.r[1] = 0xA; w.no = 4; w.vars[3] = 1";
            assert_eq!(
                tick(staggered, "w.clip[1], w.kind, w.flags"),
                [4, 0x80, 0x800]
            );
            let burnt = tick("w.r[1] = 0xA; w.kind = 0x80", "w.flags, w.burns");
            assert_eq!(burnt, [0, 0]);
            // The handgun's row has `Em10Dm00` in the same cell.
            assert_eq!(tick("w.r[1] = 2", "w.clip[1], w.kind"), [0, 0]);
        }

        /// `FUN_00457d10`, a hit while crawling, lights for the round and for
        /// its blast; `FUN_00457e60`, a hit while getting up, only for the
        /// round (`Damage_no` under 3).
        #[test]
        fn a_flame_round_lights_a_crawler_and_a_rising_zombie() {
            let crawler = tick("w.kind = 1; w.r[1] = 0xA; w.no = 7", "w.kind, w.flags");
            assert_eq!(crawler, [0x81, 0x800]);
            let rising = |no: u8| {
                tick(
                    &format!("w.flags = 0x10; w.r[1] = 0xA; w.no = {no}"),
                    "w.kind, w.flags, w.timers[3]",
                )
            };
            assert_eq!(rising(2), [0x80, 0x810, 0x18]);
            assert_eq!(rising(3), [0, 0x10, 0x18]);
            // `Em10_Damage` gets a lying body up (`1, 5, 6`) before it reads
            // `Routine_1` for the table, so no round lights it.
            let lying = tick(
                "w.flags = 2; w.r[1] = 0xA",
                "w.r[0], w.r[1], w.r[2], w.kind, w.flags & 0x800, w.burns",
            );
            assert_eq!(lying, [1, 5, 6, 0, 0, 0]);
        }

        /// `0x527324`, the flame rounds' row of `funcs_458795`, is
        /// `FUN_004587b0` in every cell, which calls `FUN_00456780` on a body
        /// not yet burnt, as do `FUN_00458bf0` (crawling), `FUN_00459b60`
        /// (getting up) and `Em10_Die`'s lying body; none sets it alight.
        #[test]
        fn a_flame_rounds_kill_lights_every_death() {
            for setup in ["", "w.kind = 1", "w.flags = 0x10", "w.flags = 2"] {
                for no in 0..9 {
                    let dying = format!("w.r = {{ [0] = 3, 0xA, 0, 0 }}; w.no = {no}; {setup}");
                    let (_, flames) = effects(&dying);
                    assert_eq!(flames.len(), 3, "{setup}, Damage_no {no}");
                    let r = tick(&dying, "w.kind & 0x80, w.flags & 0x800, w.burns");
                    assert_eq!(r, [0x80, 0, 1], "{setup}, Damage_no {no}");
                    let (_, flames) = effects(&format!("{dying}; w.kind = w.kind | 0x80"));
                    assert_eq!(flames.len(), 0, "{setup}, Damage_no {no}");
                }
            }
        }

        /// `FUN_00452ba0`'s burns: a body alight loses one life on the ticks
        /// where the count `Em_Zombie` keeps at `+0x236` is a multiple of 8,
        /// and the count goes up after every tick's routine.
        #[test]
        fn a_zombie_alight_burns_every_eighth_tick() {
            let burn = |ticks: u8| {
                tick(
                    &format!("{WALKER}; w.life = 50; w.vars[13] = {ticks}"),
                    "w.life, w.vars[13], w.r[0]",
                )
            };
            assert_eq!(burn(8), [49, 9, 1]);
            assert_eq!(burn(9), [50, 10, 1]);
            assert_eq!(burn(15), [50, 16, 1]);
            assert_eq!(burn(16), [49, 17, 1]);
            let out = tick(
                &format!("{WALKER}; w.life = 50; w.vars[13] = 8; w.flags = 0"),
                "w.life",
            );
            assert_eq!(out, [50], "burnt, but no longer alight");
        }

        /// The burn that takes `Life` under 0 starts `Em10_Die` as a flame
        /// round's kill (`3, 0xA`), or an acid round's (`3, 0xB`) when
        /// `+0x21a` has 0x1000, with `Damage_no` 4, `Damage_cnt |= 0x80` and
        /// `+0x21a |= 0x2000`, by which `FUN_004587b0` falls on its back.
        #[test]
        fn the_burns_kill_a_zombie_as_a_flame_rounds_hit() {
            let result = "w.r[0], w.r[1], w.r[2], w.no, w.cnt, w.flags, w.life";
            let dead = tick(&format!("{WALKER}; w.life = 0; w.vars[13] = 8"), result);
            assert_eq!(dead, [3, 0xA, 0, 4, 0x80, 0x2800, -1]);
            let acid = tick(
                &format!("{WALKER}; w.life = 0; w.vars[13] = 8; w.flags = 0x1800"),
                "w.r[0], w.r[1], w.flags",
            );
            assert_eq!(acid, [3, 0xB, 0x3800]);
            // The chase (`FUN_00453240`) burns the same way.
            let chasing = tick(
                &format!("{WALKER}; w.r[1] = 2; w.life = 0; w.vars[13] = 8"),
                result,
            );
            assert_eq!(chasing, [3, 0xA, 0, 4, 0x80, 0x2800, -1]);
            // `FUN_004587b0`: `Rnd & 1` would have it fall forward (clip 2).
            let fall = |flags: u32| {
                tick(
                    &format!("w.r = {{ [0] = 3, 0xA, 0, 0 }}; w.rnds = {{ 1 }}; w.flags = {flags}"),
                    "w.clip[1]",
                )
            };
            assert_eq!(fall(0), [2]);
            assert_eq!(fall(0x2000), [1]);
        }
    }

    /// The grenade launcher's acid rounds (0xB) on the zombies.
    mod acid_rounds_zombie {
        use super::smg_flame_zombie::{effects, tick};

        /// `MELTS` takes each `melt_part` as `part << 8 | ticks`, and `RGB`
        /// each `set_part_rgb` as `part << 24 | rgb`.
        const LOG: &str = "MELTS, RGB = {}, {}
            function e:melt_part(part, ticks) MELTS[#MELTS + 1] = part << 8 | ticks end
            function e:set_part_rgb(part, rgb) RGB[#RGB + 1] = part << 24 | rgb end";

        /// The acid's smoke (`Esp_call` kind 4, row 0xF) of a tick: size and part.
        fn smoke(setup: &str) -> Vec<(i64, i64)> {
            let (all, _) = effects(setup);
            all.iter()
                .filter(|e| e[0] == 4 && e[1] == 0xF)
                .map(|e| (e[2], e[4]))
                .collect()
        }

        /// `FUN_00456920`'s smoke: 6000 off the body, 4000 off parts 12 and 3.
        const HIT: [(i64, i64); 3] = [(6000, 0), (4000, 12), (4000, 3)];

        /// `0x527060`, the acid rounds' row of `Em10_Damage`'s table, is
        /// `Em10Dm01` for `Damage_no` 0 to 2 (clip 4) and `Em10Dm00` after.
        /// With `Routine_1` 0xB `Em10Dm01` calls `FUN_00456920`: `+0x21a |=
        /// 0x1800`, seven parts' colours and the smoke, on parts 12 and 3
        /// only while they're drawn.
        #[test]
        fn an_acid_round_knocks_a_zombie_back_and_burns_it() {
            for no in 0..9 {
                // `Rnd & 1` set: no arm goes.
                let hit =
                    format!("{LOG}; w.r[1] = 0xB; w.no = {no}; w.rnds = {{ 1, 1, 1, 1, 1, 1 }}");
                let cell = tick(&hit, "w.clip[1], w.flags, #MELTS");
                let expected = if no < 3 { [4, 0x1800, 0] } else { [0, 0, 0] };
                assert_eq!(cell, expected, "Damage_no {no}");
            }
            let odd = "w.r[1] = 0xB; w.rnds = { 1, 1, 1, 1, 1, 1 }";
            assert_eq!(smoke(odd), HIT);
            let colours = tick(&format!("{LOG}; {odd}"), "table.unpack(RGB)");
            assert_eq!(
                colours,
                [
                    0x304040, 0x1304040, 0x2405050, 0x5405050, 0x8304040, 0x9506060, 0xC506060
                ]
            );
            let hidden = format!("{odd}; w.hidden = 1 << 12 | 1 << 3");
            assert_eq!(smoke(&hidden), [(6000, 0)]);
            // A blast on a body already staggered (`At_obj_no` 1): `Em10Dm00`
            // hands over to `Em10Dm01`, and the acid with it.
            let staggered = format!("{LOG}; {odd}; w.no = 4; w.vars[3] = 1");
            assert_eq!(tick(&staggered, "w.clip[1], w.flags"), [4, 0x1800]);
            // The handgun's row has `Em10Dm00` in the same cell.
            assert_eq!(tick("w.r[1] = 2", "w.clip[1], w.flags"), [0, 0]);
        }

        /// `Em10Dm01` with `+0x21a`'s 0x1000 clear draws `Rnd`: even, and two
        /// more draws (`Rnd >> (Rnd & 3) & 1`) pick the arm, `+0x21a`'s 0x20
        /// for parts 10 and 11 or 0x40 for 13 and 14, which go to `Parts_ryu`
        /// for 0x32 draws at `0x304040` with smoke of 3000 and 2000. A body
        /// with 0x1000 draws nothing and keeps its arms.
        #[test]
        fn an_acid_rounds_first_hit_eats_an_arm_one_time_in_two() {
            let result = "w.flags, w.drawn, table.unpack(MELTS)";
            // Every draw 0: the arm of 0x20.
            let near = tick(&format!("{LOG}; w.r[1] = 0xB"), result);
            let draws = near[1];
            assert_eq!(near[0], 0x1820);
            assert_eq!(near[2..], [10 << 8 | 0x32, 11 << 8 | 0x32]);
            let mut expected = vec![(3000, 10), (2000, 11)];
            expected.extend(HIT);
            assert_eq!(smoke("w.r[1] = 0xB"), expected);
            let rgb = tick(&format!("{LOG}; w.r[1] = 0xB"), "RGB[1], RGB[2]");
            assert_eq!(rgb, [0xA304040, 0xB304040]);
            // The acid's three draws: the first is the one that, odd, keeps the arm.
            let rnds = |first: usize, acid: [u8; 3]| {
                let mut all = vec![0; first - 1];
                all.extend(acid);
                let all: Vec<String> = all.iter().map(u8::to_string).collect();
                format!("{LOG}; w.r[1] = 0xB; w.rnds = {{ {} }}", all.join(", "))
            };
            let first = (1..=draws as usize)
                .find(|&at| tick(&rnds(at, [1, 0, 0]), "w.flags") == [0x1800])
                .expect("the acid's draw");
            assert_eq!(tick(&rnds(first, [1, 0, 0]), "w.drawn"), [draws - 2]);
            // Even, then a shift of 1 of a draw of 2: the other arm.
            let far = tick(&rnds(first, [0, 1, 2]), result);
            assert_eq!((far[0], far[1]), (0x1840, draws));
            assert_eq!(far[2..], [13 << 8 | 0x32, 14 << 8 | 0x32]);
            let near = tick(&rnds(first, [0, 2, 2]), result);
            assert_eq!(near[0], 0x1820);
            let again = tick(&format!("{LOG}; w.r[1] = 0xB; w.flags = 0x1000"), result);
            assert_eq!(again, [0x1800, draws - 3]);
        }

        /// `FUN_00457d10`, a hit while crawling, calls `FUN_00456920` for the
        /// round and for its blast; `FUN_00457e60`, a hit while getting up,
        /// only for the round (`Damage_no` under 3). Neither eats a part.
        #[test]
        fn an_acid_round_burns_a_crawler_and_a_rising_zombie() {
            let crawler = format!("{LOG}; w.kind = 1; w.r[1] = 0xB; w.no = 7");
            assert_eq!(tick(&crawler, "w.flags, #MELTS"), [0x1800, 0]);
            assert_eq!(smoke("w.kind = 1; w.r[1] = 0xB; w.no = 7"), HIT);
            let rising = |no: u8| {
                tick(
                    &format!("{LOG}; w.flags = 0x10; w.r[1] = 0xB; w.no = {no}"),
                    "w.flags, w.timers[3], #MELTS",
                )
            };
            assert_eq!(rising(2), [0x1810, 0x18, 0]);
            assert_eq!(rising(3), [0x10, 0x18, 0]);
        }

        /// `0x527348`, the acid rounds' row of `funcs_458795`, is
        /// `FUN_004587b0` in every cell: `FUN_00456920`, then `Rnd & 1` set
        /// gives the head (part 8) to `Parts_ryu` for 0x1E draws with smoke
        /// of 4000 and sets `Timer3`, by which the body stays down.
        #[test]
        fn an_acid_rounds_kill_eats_a_standing_zombies_head_one_time_in_two() {
            for no in 0..9 {
                let dying = format!("w.r = {{ [0] = 3, 0xB, 0, 0 }}; w.no = {no}");
                let odd = format!("{dying}; w.rnds = {{ 1, 1, 1, 1, 1, 1, 1, 1 }}");
                let eaten = tick(
                    &format!("{LOG}; {odd}"),
                    "w.flags & 0x1800, w.timers[3], MELTS[1], #MELTS",
                );
                assert_eq!(eaten, [0x1800, 1, 8 << 8 | 0x1E, 1], "Damage_no {no}");
                let mut expected = HIT.to_vec();
                expected.push((4000, 8));
                assert_eq!(smoke(&odd), expected, "Damage_no {no}");
                let kept = tick(
                    &format!("{LOG}; {dying}"),
                    "w.flags & 0x1800, w.timers[3], #MELTS",
                );
                assert_eq!(kept, [0x1800, 0, 0], "Damage_no {no}");
                assert_eq!(smoke(&dying), HIT, "Damage_no {no}");
            }
        }

        /// `FUN_00459b60` (getting up) always gives the head to `Parts_ryu`;
        /// `FUN_00458bf0` (crawling) calls `FUN_00456920` only with `+0x21a`'s
        /// 0x1000 clear, and `Em10_Die`'s lying body always; neither of those
        /// two eats a part.
        #[test]
        fn an_acid_rounds_kill_on_the_floor() {
            let dying = "w.r = { [0] = 3, 0xB, 0, 0 }";
            let result = "w.flags & 0x1800, #MELTS, MELTS[1] or 0";
            let rising = tick(&format!("{LOG}; {dying}; w.flags = 0x10"), result);
            assert_eq!(rising, [0x1800, 1, 8 << 8 | 0x1E]);
            let mut expected = HIT.to_vec();
            expected.push((4000, 8));
            assert_eq!(smoke(&format!("{dying}; w.flags = 0x10")), expected);
            let crawler = tick(&format!("{LOG}; {dying}; w.kind = 1"), result);
            assert_eq!(crawler, [0x1800, 0, 0]);
            assert_eq!(smoke(&format!("{dying}; w.kind = 1")), HIT);
            let burning = format!("{dying}; w.kind = 1; w.flags = 0x1000");
            assert_eq!(smoke(&burning), []);
            assert_eq!(tick(&format!("{LOG}; {burning}"), result), [0x1000, 0, 0]);
            let lying = tick(&format!("{LOG}; {dying}; w.flags = 2"), result);
            assert_eq!(lying, [0x1800, 0, 0]);
            assert_eq!(smoke(&format!("{dying}; w.flags = 2")), HIT);
        }
    }

    /// The grenade launcher's grenade rounds (9) on the zombies.
    mod grenade_rounds_zombie {
        use super::smg_flame_zombie::{effects, tick};

        /// `0x527018`, the grenade rounds' row of `Em10_Damage`'s table:
        /// `Em10Dm05` for `Damage_no` 0 (clip 1, thrown down), `Em10Dm01`
        /// for 1 and 2 (clip 4, knocked back), and `Em10Dm00` for the blast's
        /// six cells, which keeps the walk's clip.
        #[test]
        fn a_grenade_round_throws_a_zombie_down_or_knocks_it_back() {
            for no in 0..9 {
                let clip = tick(&format!("w.r[1] = 9; w.no = {no}"), "w.clip[1]");
                let expected = match no {
                    0 => 1,
                    1 | 2 => 4,
                    _ => 0,
                };
                assert_eq!(clip, [expected], "Damage_no {no}");
            }
            // The handgun's row has `Em10Dm00` in every cell.
            assert_eq!(tick("w.r[1] = 2; w.no = 0", "w.clip[1]"), [0]);
        }

        /// `FUN_00456a00`, on a kill by the grenade rounds (9) or the rocket
        /// (0x11) of a body that isn't burnt: smoke of 10000 off the body and
        /// 5096 off part 3 while it's drawn, 200 up, and ten parts' darker
        /// colours. `FUN_004587b0` calls it, and so do `FUN_00458bf0`
        /// (crawling), `FUN_00459b60` (getting up) and `Em10_Die`'s own
        /// branch for a lying body.
        #[test]
        fn a_blasts_kill_smokes_and_darkens_the_body_standing_or_not() {
            let log = "RGB = {}
                function e:set_part_rgb(part, rgb) RGB[#RGB + 1] = part << 24 | rgb end";
            for weapon in [9, 0x11] {
                for setup in ["", "w.kind = 1", "w.flags = 0x10", "w.flags = 2"] {
                    // Cell 7 is `FUN_004587b0` in both rows.
                    let dying = format!("w.r = {{ [0] = 3, {weapon}, 0, 0 }}; w.no = 7; {setup}");
                    let smoke = |setup: &str| -> Vec<Vec<i64>> {
                        let (all, _) = effects(setup);
                        all.into_iter().filter(|e| e[0] == 5).collect()
                    };
                    let at = format!("{weapon:#x}, {setup}");
                    assert_eq!(
                        smoke(&dying),
                        [
                            vec![5, 3, 10000, 0x100, 0, 0, 200, 0],
                            vec![5, 3, 5096, 0x100, 3, 0, 200, 0]
                        ],
                        "{at}"
                    );
                    let colours = tick(&format!("{log}; {dying}"), "table.unpack(RGB)");
                    assert_eq!(
                        colours,
                        [
                            0x404040, 0x1484848, 0x2707070, 0x5707070, 0x9505050, 0xA484848,
                            0xB404040, 0xC505050, 0xD404040, 0xE404040
                        ],
                        "{at}"
                    );
                    let hidden = format!("{dying}; w.hidden = 1 << 3");
                    assert_eq!(smoke(&hidden).len(), 1, "{at}");
                    let burnt = format!("{log}; {dying}; w.kind = w.kind | 0x80");
                    assert!(smoke(&burnt).is_empty(), "{at}");
                    assert_eq!(tick(&burnt, "#RGB"), [0], "{at}");
                }
            }
        }

        /// `Em10Dm05`'s legs (`0x457a30`): on an odd draw part 3 bursts
        /// (`Be_flg |= 0x4a`, away from the facing with no speed, a rise of
        /// 10, `Poly_rgb` `0x10104f`) and part 4's `Be_flg` is cleared; on a
        /// second odd draw parts 5 and 6 burst too and part 7 is cleared.
        #[test]
        fn em10dm05_bursts_the_legs_it_tears_off() {
            let log = "BLOWN, HID = {}, {}
                function e:blow_part(part, dir, speed, up, gravity, rgb, slowing)
                    for _, v in ipairs({ part, dir, speed, up, gravity, rgb, slowing }) do
                        BLOWN[#BLOWN + 1] = v
                    end
                end
                function e:hide_part(part) HID[#HID + 1] = part end
                w.r[1] = 9; w.no = 0";
            let burst = |part: i64| [part, 0x900, 0, -10, 0, 0x10104F, 0];
            // The first draw is the clip's start (`speed_at_random`).
            let torn = |rnds: &str, result: &str| tick(&format!("{log}; w.rnds = {rnds}"), result);
            assert!(torn("{ 0, 0 }", "table.unpack(BLOWN)").is_empty());
            assert!(torn("{ 0, 0 }", "table.unpack(HID)").is_empty());
            assert_eq!(torn("{ 0, 1, 0 }", "table.unpack(BLOWN)"), burst(3));
            assert_eq!(torn("{ 0, 1, 0 }", "table.unpack(HID)"), [4]);
            let both = [burst(3), burst(5), burst(6)].concat();
            assert_eq!(torn("{ 0, 1, 1 }", "table.unpack(BLOWN)"), both);
            assert_eq!(torn("{ 0, 1, 1 }", "table.unpack(HID)"), [4, 7]);
        }

        /// `funcs_458795`'s row for the grenade rounds (`0x527300`) has
        /// `FUN_00458d40` in cells 1 and 2. A blast always passes its first
        /// exit, and the rounds alone have a second: thrown down whole
        /// (`FUN_00459780`, `+0x219` 1) unless `Rnd >> (Rnd & 7) & 3` is 0,
        /// and torn then. Both exits come after `FUN_00456a00`'s smoke, which
        /// cell 0's `Em10Dm05` never calls.
        #[test]
        fn a_grenade_rounds_kill_tears_the_body_or_throws_it_down() {
            let smoke = |setup: &str| effects(setup).0.iter().filter(|e| e[0] == 5).count();
            let result = "w.clip[1], w.clip[2], w.clip[3], w.vars[5] or 0, w.r[2]";
            for no in [1, 2] {
                let dying = format!("w.r = {{ [0] = 3, 9, 0, 0 }}; w.no = {no}");
                assert_eq!(tick(&dying, result), [4, 0, 3, 0, 1], "cell {no}");
                assert_eq!(smoke(&dying), 2, "cell {no}");
                let thrown = format!("{dying}; w.rnds = {{ 0, 0, 1 }}");
                assert_eq!(tick(&thrown, result), [1, 0xF, 0xF, 1, 1], "cell {no}");
                assert_eq!(smoke(&thrown), 2, "cell {no}");
                // A shift that takes the draw's low bits away tears it too.
                let shifted = format!("{dying}; w.rnds = {{ 0, 2, 3 }}");
                assert_eq!(tick(&shifted, result), [4, 0, 3, 0, 1], "cell {no}");
            }
            assert_eq!(smoke("w.r = { [0] = 3, 9, 0, 0 }; w.no = 0"), 0);
        }

        /// `FUN_00458d40` gives each arm it still counts the fall's flags
        /// (`Be_flg |= 0x1062`). The arm `FUN_00453510` pulled off (parts 12
        /// to 14) is counted as the other one lost (`0x200000`), so the torn
        /// body clears parts 9 to 11 and sets part 12's flags: its last
        /// landing cleared `Be_flg`'s bit 0, which stays clear, and no arm
        /// falls.
        #[test]
        fn a_torn_body_leaves_an_arm_that_has_gone() {
            let log = "THROWN, HID = {}, {}
                function e:throw_kept_arm(part, ...) THROWN[#THROWN + 1] = part end
                function e:drop_part(part) HID[#HID + 1] = part end
                w.r = { [0] = 3, 9, 0, 0 }; w.no = 1";
            let arms = |setup: &str, result: &str| tick(&format!("{log}; {setup}"), result);
            assert_eq!(arms("", "table.unpack(THROWN)"), [9, 12]);
            let pulled = "w.flags = 0x20; w.hidden = 7 << 12";
            assert!(arms(pulled, "table.unpack(THROWN)").is_empty());
            assert_eq!(arms(pulled, "table.unpack(HID)"), [9, 10, 11]);
            // The other arm, when `Em10_Damage` took the first.
            assert_eq!(arms("w.flags = 0x20", "table.unpack(THROWN)"), [12]);
            assert_eq!(arms("w.hidden = 7 << 9", "table.unpack(THROWN)"), [12]);
        }
    }

    /// `Em10Dm02` keeps `Ground`, what `Game_loop` found under the body, not
    /// the body's own height: it is where the bounces and the crawl after it
    /// are.
    #[test]
    fn em10dm02_lands_on_the_ground_not_at_its_own_height() {
        let blast = "function e:shot_high() return false end
            function e:pos() return 0, -1700, 0 end
            function e:ground() return -1800 end
            w.r = { [0] = 3, 7, 0, 0 }; w.no = 1";
        assert_eq!(
            smg_flame_zombie::tick(blast, "w.vars[6], w.vars[5] or 0"),
            [-1800, 0]
        );
    }

    /// The sub-machine gun's (0xF) and the flamethrower's (0x10) hits on the lickers and the dog.
    mod smg_flame_licker_dog {
        // SMG_FLAME_LICKER_DOG_TESTS

        /// The first tick of `Em22_Damage` (or `Em_24`'s `FUN_0046dd40`) on
        /// a licker on the floor, hit by `weapon`: `(Damage_no, the draws,
        /// the effects' kind, row and size, +0x233 and +0x23c's callback)`.
        fn licker_hit(script: &str, weapon: u8) -> (i64, i64, Vec<Vec<i64>>, i64, i64) {
            let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
            let licker: mlua::Table = lua
                .load(include_str!("../../games/re2/lib/licker.lua"))
                .eval()
                .unwrap();
            lua.globals().set("LICKER", licker).unwrap();
            lua.globals().set("WEAPON", weapon).unwrap();
            lua.load(format!(
                "local w = {{ r = {{ [0] = 2, WEAPON, 0, 0 }}, vars = {{}}, be = 0, flags = 0,
                     damage_no = 0xFF, drawn = 0 }}
                 E = {{}}
                 local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
                 function e:routine(i) return w.r[i] end
                 function e:set_routine(i, v) w.r[i] = v end
                 function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
                 function e:var(i) return w.vars[i] or 0 end
                 function e:set_var(i, v) w.vars[i] = v end
                 function e:be_flg() return w.be end
                 function e:set_be_flg(v) w.be = v end
                 function e:flags() return w.flags end
                 function e:set_flags(v) w.flags = v end
                 function e:damage_no() return w.damage_no end
                 function e:set_damage_no(v) w.damage_no = v end
                 function e:rnd() w.drawn = w.drawn + 1 return 5 end
                 function e:effect(kind, row, size) E[#E + 1] = {{ kind, row, size }} end
                 function e:pos() return 0, 0, 0 end
                 function e:speed() return 0, 0, 0 end
                 function e:rotate() return 0, 0 end
                 function e:joint() return false end
                 function e:cdir_player() return false end
                 function e:tongue_owner() return -1 end
                 local function require() return LICKER end
                 {script}
                 update(e)
                 R = {{ w.damage_no, w.drawn, w.vars[6] or 0, w.vars[7] or 0 }}"
            ))
            .exec()
            .unwrap();
            let r: Vec<i64> = lua.globals().get("R").unwrap();
            (r[0], r[1], lua.globals().get("E").unwrap(), r[2], r[3])
        }

        /// `FUN_00467040` (and `Em_24`'s `FUN_0046ddc0`) by the bytes of its
        /// jump table (`0x467154`, `0x46de7c`): the sub-machine gun knocks it
        /// back (`Damage_no` 1) with no draw, the flames barely hurt it (0).
        /// `DAT_00527c90`'s (and `DAT_00528360`'s) rows then bleed once for
        /// 0xF (kind 0, row 6, 0x2000) and six times for 0x10 (kind 5, row
        /// 4, 0x1800), one draw each.
        #[test]
        fn the_smg_knocks_a_licker_back_and_the_flames_barely_hurt_it() {
            for script in [
                include_str!("../../games/re2/enemy/22/enemy.lua"),
                include_str!("../../games/re2/enemy/24/enemy.lua"),
            ] {
                let (damage_no, drawn, effects, ..) = licker_hit(script, crate::player2::SMG);
                assert_eq!((damage_no, drawn), (1, 1));
                assert_eq!(effects, [vec![0, 6, 0x2000]]);
                let (damage_no, drawn, effects, ..) =
                    licker_hit(script, crate::player2::FLAMETHROWER);
                assert_eq!((damage_no, drawn), (0, 6));
                assert_eq!(effects, vec![vec![5, 4, 0x1800]; 6]);
            }
        }

        /// The spark shot's hit (`FUN_004671f0`'s 0xE) calls `FUN_00467370`
        /// itself, which sets `+0x233` going and itself as `+0x23c`'s
        /// callback, and `Em_22` (and `Em_24`) runs that after the routine
        /// the same tick: `DAT_00527ba8`'s record 0, which draws nothing, is
        /// the hit tick's, so `+0x233` is 2.
        #[test]
        fn a_spark_hit_sets_a_lickers_sparks_going_at_once() {
            for script in [
                include_str!("../../games/re2/enemy/22/enemy.lua"),
                include_str!("../../games/re2/enemy/24/enemy.lua"),
            ] {
                let (_, drawn, effects, count, after) = licker_hit(script, 0xE);
                assert_eq!((count, after), (2, 2));
                let sparks = effects.iter().filter(|effect| effect[0] == 6).count();
                assert_eq!(sparks, 0, "record 0 has none");
                assert_eq!(
                    drawn,
                    effects.len() as i64,
                    "a draw a blood, none for record 0"
                );
            }
        }

        /// One tick of the dog with `Routine_0` `zero`, `Routine_1`
        /// `weapon`, `Routine_2` `two`, `Damage_no` `damage_no`, standing
        /// tall (`Be_flg` 0x8000000) on the floor, after `setup`: `(Routine_1,
        /// Routine_2, Spd_x, Spd_y, +0x219, +0x223, Damage_cnt, the draws,
        /// the effects)`.
        fn dog_hit(zero: u8, weapon: u8, two: u8, damage_no: u8, setup: &str) -> Vec<i64> {
            dog_tick(zero, weapon, two, damage_no, setup)
                .globals()
                .get("R")
                .unwrap()
        }

        /// `dog_hit`'s tick, for what it left in the globals: `R`, each
        /// `set_part_rgb` as `{ part, rgb }` in `RGB`, each `blow_part`'s
        /// arguments in `BLOWN` and each effect's part, kind and row in `BLED`.
        fn dog_tick(zero: u8, weapon: u8, two: u8, damage_no: u8, setup: &str) -> mlua::Lua {
            let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
            let script = include_str!("../../games/re2/enemy/20/enemy.lua");
            lua.load(format!(
                "local w = {{ r = {{ [0] = {zero}, {weapon}, {two}, 0 }}, vars = {{}}, timers = {{}},
                     be = 0x8000000, spd = {{ 0, 0, 0 }}, cnt = 0, drawn = 0, effects = 0 }}
                 local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
                 function e:routine(i) return w.r[i] end
                 function e:set_routine(i, v) w.r[i] = v end
                 function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
                 function e:var(i) return w.vars[i] or 0 end
                 function e:set_var(i, v) w.vars[i] = v end
                 function e:timer(i) return w.timers[i] or 0 end
                 function e:set_timer(i, v) w.timers[i] = v end
                 function e:be_flg() return w.be end
                 function e:set_be_flg(v) w.be = v end
                 function e:speed() return w.spd[1], w.spd[2], w.spd[3] end
                 function e:set_speed(x, y, z) w.spd = {{ x, y, z }} end
                 function e:speed_x() return w.spd[1] end
                 function e:set_speed_x(v) w.spd[1] = v end
                 function e:damage_no() return {damage_no} end
                 function e:damage_cnt() return w.cnt end
                 function e:set_damage_cnt(v) w.cnt = v end
                 function e:rnd() w.drawn = w.drawn + 1 return 1 end
                 RGB, BLOWN, BLED = {{}}, {{}}, {{}}
                 function e:effect(kind, row, size, dir, part)
                     w.effects = w.effects + 1
                     BLED[#BLED + 1] = {{ part, kind, row }}
                 end
                 function e:set_part_rgb(part, rgb) RGB[#RGB + 1] = {{ part, rgb }} end
                 function e:blow_part(...) BLOWN[#BLOWN + 1] = {{ ... }} end
                 function e:angle() return 0x345 end
                 function e:body_box() return 0, 0, 0, 0 end
                 function e:joint() return false end
                 function e:pos() return 0, 0, 0 end
                 function e:hard_mode() return HARD or false end
                 function e:splayer_pos() end
                 {setup}
                 {script}
                 update(e)
                 R = {{ w.r[1], w.r[2], w.spd[1], w.spd[2], w.vars[4] or 0, w.vars[10] or 0, w.cnt,
                     w.drawn, w.effects }}"
            ))
            .exec()
            .unwrap();
            lua
        }

        /// `Em20_Hurt`'s table (`0x52766c`) sends 0xF to the blasts' case
        /// (0x45ED50): thrown up (`Spd_y` -140, `Spd_x` 0xF0, which
        /// `hurt_start` halves as it's in the air) into `Routine_2` 1, with
        /// one blood.
        #[test]
        fn the_smg_throws_a_dog_into_the_air() {
            let r = dog_hit(2, crate::player2::SMG, 0, 1, "");
            assert_eq!(r, [0xF, 1, 0x78, -140, 1, 1, 0, 2, 1]);
        }

        /// HARD's top speed is 0x118 (0x45EDA0), halved in the air as 0xF0 is.
        #[test]
        fn the_smg_throws_a_hard_dog_faster() {
            let r = dog_hit(2, crate::player2::SMG, 0, 1, "HARD = true");
            assert_eq!((r[2], r[3]), (0x118 >> 1, -140));
        }

        /// `Em20_Init` (0x45C2C0): HARD doubles the life drawn from the table
        /// and `Rnd & 3`.
        #[test]
        fn a_hard_dog_has_twice_the_life() {
            for (hard, life) in [("false", 85 + 1), ("true", (85 + 1) * 2)] {
                let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
                let script = include_str!("../../games/re2/enemy/20/enemy.lua");
                let got: i64 = lua
                    .load(format!(
                        "local w = {{ r = {{ [0] = 0, 0, 0, 0 }}, life = 0 }}
                         local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
                         function e:routine(i) return w.r[i] end
                         function e:set_routine(i, v) w.r[i] = v end
                         function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
                         function e:rnd() return 1 end
                         function e:easy() return false end
                         function e:hard_mode() return {hard} end
                         function e:life() return w.life end
                         function e:set_life(v) w.life = v end
                         function e:body_box() return 0, 0, 0, 0 end
                         function e:joint() return false end
                         function e:pos() return 0, 0, 0 end
                         {script}
                         update(e)
                         return w.life"
                    ))
                    .eval()
                    .unwrap();
                assert_eq!(got, life, "hard {hard}");
            }
        }

        /// Runs `body` after the dog's script, in its chunk, so it can call
        /// the script's local functions; `e` answers 0 to all but the bite's
        /// reads, and records `Pl_life_down`'s damage in `w.down`.
        fn dog_locals(hard: bool, body: &str) -> Vec<i64> {
            let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
            let script = include_str!("../../games/re2/enemy/20/enemy.lua");
            lua.load(format!(
                "local w = {{ spd = {{ 0, 0, 0 }}, timers = {{}}, r = {{ [0] = 0, 0, 0, 0 }} }}
                 local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
                 function e:hard_mode() return {hard} end
                 function e:splayer_pos() end
                 function e:routine(i) return w.r[i] end
                 function e:set_routine(i, v) w.r[i] = v end
                 function e:speed() return w.spd[1], w.spd[2], w.spd[3] end
                 function e:speed_x() return w.spd[1] end
                 function e:set_speed_x(v) w.spd[1] = v end
                 function e:timer(i) return w.timers[i] or 0 end
                 function e:set_timer(i, v) w.timers[i] = v end
                 function e:same_floor() return true end
                 function e:point_within() return true end
                 function e:pos() return 0, 0, 0 end
                 function e:cdir_player() return false end
                 function e:player_life() return 200 end
                 function e:pl_life_down(d) w.down = d return 1 end
                 {script}
                 {body}"
            ))
            .exec()
            .unwrap();
            lua.globals().get("R").unwrap()
        }

        /// The leap's bite (`FUN_0045f7f0`) takes 0xC, or 0x18 under HARD
        /// (0x45F8A8).
        #[test]
        fn a_hard_dogs_bite_takes_twice_as_much() {
            for (hard, down) in [(false, 0xC), (true, 0x18)] {
                let r = dog_locals(hard, "R = { bite_ck(e), w.down }");
                assert_eq!(r, [1, down], "hard {hard}");
            }
        }

        /// Beside the player with the partner within the jaws' reach, after
        /// `setup`: `bite_ck`'s answer, the damage and mode of
        /// `Spl_life_down`, the partner's routines, `+0x1D3` and `Be_flg`,
        /// and the dog's `Routine_2`.
        fn bitten_partner(hard: bool, setup: &str) -> Vec<i64> {
            let body = format!(
                "local s = {{ life = 200, r = {{ 1, 0, 0, 0 }}, cnt = 0, be = 1, behind = false }}
                 w.vars = {{}}
                 function e:var(i) return w.vars[i] or 0 end
                 function e:set_var(i, v) w.vars[i] = v end
                 function e:point_within(x, z, px) return px == 500 end
                 function e:splayer_pos() return 500, 0, 0 end
                 function e:splayer_life() return s.life end
                 function e:splayer_damage_cnt() return s.cnt end
                 function e:cdir_splayer() return s.behind end
                 function e:splayer_life_down(d, mode)
                     s.life, w.down, w.mode = s.life - d, d, mode
                     return s.life < 0 and 2 or 0
                 end
                 function e:splayer_set_routine(a, b) s.r = {{ a, b }} end
                 function e:splayer_set_damage_cnt(v) s.cnt = v end
                 function e:splayer_or_be_flg(v) s.be = s.be | v end
                 {setup}
                 local bit = bite_ck(e)
                 R = {{ bit, w.down or -1, w.mode or -1, s.r[1], s.r[2], s.cnt, s.be, w.r[2] }}"
            );
            dog_locals(hard, &body)
        }

        /// `FUN_0045f7f0(e, 1)`: the jaws that miss the player take 0xC (0x18
        /// under HARD) from the partner with them, who staggers from in front
        /// or behind and can't be bitten again.
        #[test]
        fn a_dogs_leap_bites_the_partner_when_it_misses_the_player() {
            let front = [1, 0xC, 0, 2, 2, 0x80, 1, 3];
            assert_eq!(bitten_partner(false, ""), front);
            let hard = [1, 0x18, 0, 2, 2, 0x80, 1, 3];
            assert_eq!(bitten_partner(true, ""), hard);
            let behind = [1, 0xC, 0, 2, 3, 0x80, 1, 3];
            assert_eq!(bitten_partner(false, "s.behind = true"), behind);
            let missed = [0, -1, -1, 1, 0, 0, 1, 0];
            let alone = "function e:splayer_pos() end";
            assert_eq!(bitten_partner(false, alone), missed);
            let hurt = [0, -1, -1, 1, 0, 0x80, 1, 0];
            assert_eq!(bitten_partner(false, "s.cnt = 0x80"), hurt);
            // The player in reach is bitten first, and the partner isn't.
            let both = "function e:point_within() return true end";
            assert_eq!(bitten_partner(false, both)[..3], [1, 0xC, -1]);
        }

        /// The bite that takes the partner's last life starts their death. From
        /// in front, by a dog that was after the player (`+0x227` 0), it
        /// answers 2 and holds them as it would the player (`+0x1D3` 0xFF,
        /// `Be_flg`'s 10).
        #[test]
        fn a_dogs_bite_kills_the_partner() {
            let after_partner = "s.life = 5 w.vars[24] = 1";
            let killed = [1, 0xC, 0, 3, 0, 0, 1, 3];
            assert_eq!(bitten_partner(false, after_partner), killed);
            assert_eq!(bitten_partner(false, "s.life = 5 s.behind = true"), killed);
            let held = [2, 0xC, 0, 1, 0, 0xFF, 11, 0];
            assert_eq!(bitten_partner(false, "s.life = 5"), held);
        }

        /// `FUN_0045fb90`: the partner when the dog is first on their list, or
        /// second, nearer them than the player, and they have over 0x14 of
        /// life; never when they aren't with the player.
        #[test]
        fn a_dog_goes_after_the_partner_by_their_list() {
            let after = |with: bool, l_spl: u32, life: i32| -> i64 {
                let at = if with { "return 0, 0, 0" } else { "" };
                let body = format!(
                    "w.vars = {{ [24] = 1 }}
                     function e:var(i) return w.vars[i] or 0 end
                     function e:set_var(i, v) w.vars[i] = v end
                     function e:splayer_pos() {at} end
                     function e:splayer_life() return {life} end
                     function e:l_spl() return {l_spl} end
                     function e:distance() return 3000 end
                     choose_target(e)
                     R = {{ w.vars[24] }}"
                );
                dog_locals(false, &body)[0]
            };
            assert_eq!(after(true, 1 << 30 | 9000, 200), 1);
            assert_eq!(after(false, 1 << 30 | 9000, 200), 0);
            assert_eq!(after(true, 2 << 30 | 2999, 0x15), 1);
            assert_eq!(after(true, 2 << 30 | 2999, 0x14), 0);
            assert_eq!(after(true, 2 << 30 | 3000, 200), 0);
            assert_eq!(after(true, 3 << 30 | 10, 200), 0);
            assert_eq!(after(true, 10, 200), 0);
        }

        /// A dog circling as one of a pack (0x45CC44) measures its target's
        /// way by their `Pos_y` where the z belongs, whoever it is after.
        #[test]
        fn a_circling_dog_takes_its_targets_height_for_a_z() {
            for (partner, aim) in [(0, [11, 22]), (1, [44, 55])] {
                let body = format!(
                    "w.vars = {{ [24] = {partner}, [17] = 5 }} w.aims = {{}}
                     function e:var(i) return w.vars[i] or 0 end
                     function e:set_var(i, v) w.vars[i] = v end
                     function e:player_pos() return 11, 22, 33 end
                     function e:splayer_work_pos() return 44, 55, 66 end
                     function e:goto_ck(x, z) w.aims[#w.aims + 1] = {{ x, z }} return 0 end
                     w.r[3] = 1
                     CHASE[3](e)
                     R = w.aims[2]"
                );
                assert_eq!(dog_locals(false, &body), aim, "partner {partner}");
            }
        }

        /// `normal_0B` (0x45DA10) goes to the partner with the player when
        /// their life is 0 exactly, and to the player otherwise.
        #[test]
        fn a_restless_dog_goes_to_a_partner_with_no_life_left() {
            let goal = |life: i32, with: bool| {
                let at = if with { "return 44, 55, 66" } else { "" };
                let body = format!(
                    "w.vars, w.r[2] = {{}}, 1
                     function e:var(i) return w.vars[i] or 0 end
                     function e:player_pos() return 11, 22, 33 end
                     function e:splayer_pos() {at} end
                     function e:splayer_life() return {life} end
                     function e:root_ck(x, z) R = {{ x, z }} end
                     normal_0b(e)"
                );
                dog_locals(false, &body)
            };
            assert_eq!(goal(0, true), [44, 66]);
            assert_eq!(goal(1, true), [11, 33]);
            assert_eq!(goal(-1, true), [11, 33]);
            assert_eq!(goal(0, false), [11, 33]);
        }

        /// A dog that dies in its leap staggers the player it was after
        /// (0x45EFA0), and nobody when it was after the partner.
        #[test]
        fn a_dog_that_dies_in_its_leap_staggers_only_the_player() {
            for (partner, staggers) in [(0, 1), (1, 0)] {
                let body = format!(
                    "w.vars = {{ [AIR] = 1, [LEAPT] = 1, [TO_PARTNER] = {partner} }} w.hurt = 0
                     function e:var(i) return w.vars[i] or 0 end
                     function e:set_var(i, v) w.vars[i] = v end
                     function e:rnd() return 1 end
                     function e:pl_set_routine() w.hurt = w.hurt + 1 end
                     function e:splayer_set_routine() w.hurt = w.hurt + 10 end
                     die_leap(e)
                     R = {{ w.r[2], w.hurt }}"
                );
                assert_eq!(dog_locals(false, &body), [1, staggers], "{partner}");
            }
        }

        /// The run's speed up to the top (0x45C9C5 and the others), the
        /// landing's slow down to it (0x45D09D) and the circling's set
        /// (0x45DE47) all take HARD's 0x118 for 0xF0.
        #[test]
        fn a_hard_dog_runs_up_to_0x118() {
            let body = "w.spd[1] = 0x100; speed_up(e, 0x28, top_speed(e)); local up = w.spd[1]
                        w.spd[1] = 0x130; slow_down(e, 0x40, top_speed(e)); local down = w.spd[1]
                        w.spd[1] = 0; circling(e)
                        R = { up, down, w.spd[1] }";
            assert_eq!(dog_locals(false, body), [0x100, 0xF0, 0xF0]);
            assert_eq!(dog_locals(true, body), [0x118, 0x118, 0x118]);
        }

        /// `Em20_Dead` (0x45F470): on the first dead tick `Routine_1` goes to
        /// 1, `Be_flg` takes 2 and `FUN_0045f490` colours the shadow, sets
        /// `+0x221` (var 8) to 1 and `Timer3` to 0x5A; on that tick and each
        /// after, both halves grow by 8 and `Timer3` counts down, and at 0
        /// var 8 goes to 2 and the pool stays.
        #[test]
        fn a_dead_dogs_pool_spreads_for_0x5a_ticks() {
            let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
            let script = include_str!("../../games/re2/enemy/20/enemy.lua");
            let ticks: Vec<Vec<i64>> = lua
                .load(format!(
                    "local w = {{ r = {{ [0] = 7, 0, 0, 0 }}, vars = {{}}, timers = {{}}, pool = 0, be = 0, rgb = -1 }}
                     local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
                     function e:routine(i) return w.r[i] end
                     function e:set_routine(i, v) w.r[i] = v end
                     function e:var(i) return w.vars[i] or 0 end
                     function e:set_var(i, v) w.vars[i] = v end
                     function e:timer(i) return w.timers[i] or 0 end
                     function e:set_timer(i, v) w.timers[i] = v end
                     function e:pool() return w.pool end
                     function e:set_pool(v) w.pool = v end
                     function e:be_flg() return w.be end
                     function e:set_be_flg(v) w.be = v end
                     function e:set_shadow_color(v) w.rgb = v end
                     {script}
                     local ticks = {{}}
                     for _ = 1, 0x5A + 2 do
                         update(e)
                         ticks[#ticks + 1] = {{ w.pool, w.timers[3], w.vars[8], w.rgb, w.r[1], w.be }}
                     end
                     return ticks"
                ))
                .eval()
                .unwrap();
            assert_eq!(ticks.len(), 0x5A + 2);
            for (tick, got) in ticks.iter().enumerate() {
                let grown = (tick + 1).min(0x5A) as i64;
                let state = if tick + 1 >= 0x5A { 2 } else { 1 };
                assert_eq!(
                    got,
                    &[8 * grown, 0x5A - grown, state, 0xBF_BF10, 1, 2],
                    "tick {tick}"
                );
            }
        }

        /// `Em20_Init` takes a new shadow (`Kage_work_set`, 0x45C1DD): a dog
        /// put back in a work whose last dog spread its pool starts with its
        /// shadow's own colour, no pool, and the pool's step at 0.
        #[test]
        fn a_new_dog_in_an_old_work_has_no_pool() {
            let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
            let script = include_str!("../../games/re2/enemy/20/enemy.lua");
            let got: Vec<i64> = lua
                .load(format!(
                    "local w = {{ r = {{ [0] = 0, 0, 0, 0 }}, vars = {{ [8] = 2 }}, pool = 720, rgb = 0xBFBF10, own = false }}
                     local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
                     function e:routine(i) return w.r[i] end
                     function e:set_routine(i, v) w.r[i] = v end
                     function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
                     function e:var(i) return w.vars[i] or 0 end
                     function e:set_var(i, v) w.vars[i] = v end
                     function e:pool() return w.pool end
                     function e:set_pool(v) w.pool = v end
                     function e:own_pool() w.own = true end
                     function e:set_shadow_color(v) w.rgb = v end
                     function e:rnd() return 1 end
                     function e:easy() return false end
                     function e:hard_mode() return false end
                     function e:body_box() return 0, 0, 0, 0 end
                     function e:joint() return false end
                     function e:pos() return 0, 0, 0 end
                     {script}
                     update(e)
                     return {{ w.pool, w.vars[8], w.rgb == nil and 1 or 0, w.own and 1 or 0 }}"
                ))
                .eval()
                .unwrap();
            assert_eq!(got, [0, 0, 1, 1]);
        }

        /// 0x10 is 0xA's case (0x45EBD0): `4 - Damage_no / 3` bloods, though
        /// each takes one off the count it's checked against (`0x45f9a0`), so
        /// two; `Damage_cnt`'s 0x80 held, and on as `Routine_1` 1 to
        /// `hurt_start`'s own blood.
        #[test]
        fn the_flames_bleed_a_dog_and_hold_the_hit() {
            let r = dog_hit(2, crate::player2::FLAMETHROWER, 0, 2, "");
            assert_eq!((r[0], r[1], r[6]), (1, 2, 0x80));
            assert_eq!((r[7], r[8]), (6, 3));
        }

        /// Hit again (`+0x223` negative) in `Routine_2` 4, `0x5276e0`'s
        /// fifth cell is past its four: `0x5276f0`'s first, 0x45ED70, the
        /// blast's start, which throws it up and runs `hurt_start`; that
        /// counts the SMG's three more bloods (`FUN_0045e900`) and, in the
        /// air, goes to `Routine_2` 1. The three bloods of `0x45e8a0` follow.
        #[test]
        fn a_dog_hit_again_in_routine_2_4_starts_as_a_blast() {
            let r = dog_hit(2, crate::player2::SMG, 4, 1, "w.vars[10] = 0x81");
            assert_eq!(r, [0xF, 1, 0xF0, -140, 1, 0x81, 0, 8, 3]);
        }

        /// `FUN_0045ee20`'s table for `Routine_2` 0 (`0x527754`): 0xF is the
        /// plain death (0x45EE70, `hurt_start`'s one blood), 0x10 is 0xA's
        /// `FUN_0045f2a0`, whose six bloods 0x10 has whatever `Damage_no`.
        #[test]
        fn a_dog_killed_by_the_flames_bleeds_six_times() {
            let effects = |weapon: u8| dog_hit(3, weapon, 0, 4, "")[8];
            assert_eq!(effects(crate::player2::SMG), 1);
            assert_eq!(effects(crate::player2::FLAMETHROWER), 7);
            assert_eq!(effects(0xA), 1);
        }

        /// Every `set_part_rgb` of a tick, as `(part, rgb)`.
        fn dog_colours(lua: &mlua::Lua) -> Vec<(i64, i64)> {
            let rgb: Vec<Vec<i64>> = lua.globals().get("RGB").unwrap();
            rgb.into_iter().map(|call| (call[0], call[1])).collect()
        }

        /// The deaths' colours, each on parts 0 to 16 (the loops to `0xB6C`):
        /// `FUN_0045f2a0`'s 0x202020 with its six bloods (0xA, the bowgun's,
        /// under `Damage_no` 3, and 0x10 always), `FUN_0045f310`'s 0x3F2F
        /// under `Damage_no` 3 (0xB, the flame rounds') and `FUN_0045f3f0`'s
        /// 0x3F203F (0xE, the spark shot's).
        #[test]
        fn a_dead_dogs_parts_take_the_colour_of_what_killed_it() {
            let all = |rgb: i64| (0..=16).map(|part| (part, rgb)).collect::<Vec<_>>();
            let colours =
                |weapon: u8, damage_no: u8| dog_colours(&dog_tick(3, weapon, 0, damage_no, ""));
            assert_eq!(colours(0xA, 2), all(0x202020));
            assert_eq!(colours(0xA, 3), []);
            assert_eq!(colours(crate::player2::FLAMETHROWER, 4), all(0x202020));
            assert_eq!(colours(0xB, 2), all(0x3F2F));
            assert_eq!(colours(0xB, 3), []);
            assert_eq!(colours(0xE, 4), all(0x3F203F));
            assert_eq!(colours(crate::player2::SMG, 0), []);
        }

        /// A flame round's hit (`switchD_0045e447::caseD_b`) colours the one
        /// part it draws, 0x3F2F, and that part bleeds `DAT_005277e8`'s row 9
        /// (kind 4, row 15).
        #[test]
        fn a_flame_rounds_hit_colours_the_part_it_draws() {
            let lua = dog_tick(
                2,
                0xB,
                0,
                2,
                "function e:rnd() w.drawn = w.drawn + 1 return 0x25 end",
            );
            assert_eq!(dog_colours(&lua), [(5, 0x3F2F)]);
            let bled: Vec<Vec<i64>> = lua.globals().get("BLED").unwrap();
            assert_eq!(bled[0], [5, 4, 15]);
        }

        /// `FUN_0045f200`, the burst (5, 6, 9, 0x11 and 0x13 in
        /// `FUN_0045ee20`'s table): `FUN_0045f050` sends `BYTE_005277bc`'s
        /// seven parts off the way the dog faces at 800 and up at 150,
        /// falling by 10 and slowing by 100, in 0x101040. The shotgun's (9)
        /// draws a part to bleed row 7 (kind 5, row 3), which a part that flew off doesn't
        /// (its `Be_flg`'s `0x4A`), and nor then is its blood's own draw
        /// made; from `Damage_no` 3 on the shotgun's is the plain death.
        #[test]
        fn a_burst_dog_throws_seven_parts() {
            let blown = |lua: &mlua::Lua| -> Vec<Vec<i64>> { lua.globals().get("BLOWN").unwrap() };
            let parts = [2, 3, 4, 7, 8, 9, 10];
            let rows = |lua: &mlua::Lua| -> Vec<(i64, i64)> {
                let bled: Vec<Vec<i64>> = lua.globals().get("BLED").unwrap();
                bled.into_iter().map(|call| (call[1], call[2])).collect()
            };
            for weapon in [5, 6, 9, 0x11, 0x13] {
                let lua = dog_tick(3, weapon, 0, 2, "");
                let expected: Vec<Vec<i64>> = parts
                    .iter()
                    .map(|&part| vec![part, 0x345, 800, -150, 10, 0x101040, 100])
                    .collect();
                assert_eq!(blown(&lua), expected, "weapon {weapon:#x}");
            }
            // The stub's draw is 1, a part that stays: its row 7 follows `hurt_start`'s blood.
            let stays = dog_tick(3, 9, 0, 2, "");
            assert!(rows(&stays).contains(&(5, 3)));
            let draws: Vec<i64> = stays.globals().get("R").unwrap();
            // Part 3 flew off: no row 7, and one draw fewer.
            let flew = dog_tick(
                3,
                9,
                0,
                2,
                "function e:rnd() w.drawn = w.drawn + 1 return 3 end",
            );
            assert!(!rows(&flew).contains(&(5, 3)));
            let fewer: Vec<i64> = flew.globals().get("R").unwrap();
            assert_eq!(fewer[7], draws[7] - 1);
            assert_eq!(blown(&dog_tick(3, 9, 0, 3, "")), Vec::<Vec<i64>>::new());
            // Killed in its leap at the player (`caseD_4`): the same seven, and not at `Damage_no` 3.
            let leap = "w.vars[4] = 1 w.vars[9] = 1";
            assert_eq!(blown(&dog_tick(3, 7, 0, 2, leap)).len(), parts.len());
            assert_eq!(blown(&dog_tick(3, 7, 0, 3, leap)), Vec::<Vec<i64>>::new());
        }

        /// `FUN_0045f9a0`'s row 4, the kill's blood, starts from the player's
        /// part 8 (`Workm.t`), not the player's root.
        #[test]
        fn the_kills_blood_comes_from_the_players_part() {
            let lua = dog_tick(
                1,
                7,
                0,
                0,
                "w.r[3] = 1 w.vars[6] = 9
                 POINTS, AT = {}, {}
                 function e:player_part_point(part) POINTS[#POINTS + 1] = part return 11, 22, 33 end
                 function e:player_root_point() ROOT = true return 1, 2, 3 end
                 function e:call_effect(kind, row, size, dir, x, y, z) AT[#AT + 1] = { x, y, z } end",
            );
            let points: Vec<i64> = lua.globals().get("POINTS").unwrap();
            let at: Vec<Vec<i64>> = lua.globals().get("AT").unwrap();
            assert_eq!(points, [8, 8]);
            assert_eq!(at, [[11, 22, 33], [11, 22, 33]]);
            assert!(!lua.globals().get::<bool>("ROOT").unwrap_or(false));
        }
    }

    /// The sub-machine gun's (0xF) and the flamethrower's (0x10) hits on the crow, the alligator and the spiders, embryos and cockroaches.
    mod smg_flame_small {
        // SMG_FLAME_SMALL_TESTS
        use super::*;
        use crate::player2::{FLAMETHROWER, SMG};

        /// What one tick left: each `Esp_call` as `{ kind, row, size, part }`
        /// (part -1 for `call_effect`'s, at a point, and -2 for
        /// `body_effect`'s, on the work's own `M`), the draws, the routines
        /// and the clips.
        pub(super) struct Tick {
            pub(super) effects: Vec<Vec<i64>>,
            pub(super) drawn: i64,
            pub(super) routines: Vec<i64>,
            pub(super) clips: Vec<i64>,
        }

        /// Records the effects and the clips over whatever stub ran before.
        const RECORD: &str = "
            CALLED, CLIPPED = {}, {}
            function e:effect(kind, row, size, dir, part)
                CALLED[#CALLED + 1] = { kind, row, size, part }
            end
            function e:call_effect(kind, row, size)
                CALLED[#CALLED + 1] = { kind, row, size, -1 }
            end
            function e:body_effect(kind, row, size)
                CALLED[#CALLED + 1] = { kind, row, size, -2 }
            end
            local clip = e.clip
            function e:clip(n, c, h)
                CLIPPED[#CLIPPED + 1] = n
                if clip then clip(self, n, c, h) end
            end
        ";

        fn list<T: mlua::FromLua>(table: &mlua::Table, name: &str) -> Vec<T> {
            table
                .get::<mlua::Table>(name)
                .unwrap()
                .sequence_values::<T>()
                .map(Result::unwrap)
                .collect()
        }

        /// One `update` of `script` on `stub` (which defines `e`, and the
        /// local `drawn` when `counted`), with `setup`'s globals and `DRAWS`
        /// (zeros after).
        pub(super) fn tick(script: &str, stub: &str, setup: &str, draws: &[u8]) -> Tick {
            let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
            lua.load(setup).exec().unwrap();
            let mut draws = draws.to_vec();
            draws.resize(256, 0);
            lua.globals().set("DRAWS", draws).unwrap();
            lua.globals()
                .set(
                    "math_hypot",
                    lua.create_function(|_, (x, z): (i32, i32)| Ok(square_root0(x * x + z * z)))
                        .unwrap(),
                )
                .unwrap();
            let table = lua
                .load(format!(
                    "{stub}
                     {RECORD}
                     {script}
                     update(e)
                     local r = w.r
                     return {{ effects = CALLED, clips = CLIPPED, drawn = drawn,
                         routines = {{ r[0], r[1], r[2], r[3] }} }}"
                ))
                .eval::<mlua::Table>()
                .unwrap();
            Tick {
                effects: list(&table, "effects"),
                drawn: table.get("drawn").unwrap(),
                routines: list(&table, "routines"),
                clips: list(&table, "clips"),
            }
        }

        /// A work whose every other method returns zeros, for the crow and
        /// the alligator: `ROUTINES`, `VARS`, and `Rnd` from `DRAWS`.
        pub(super) const ZEROS: &str = "
            local w = { r = ROUTINES, vars = VARS or {} }
            local drawn = 0
            local e = setmetatable({}, { __index = function()
                return function() return 0, 0, 0, 0 end
            end })
            function e:routine(i) return w.r[i] end
            function e:set_routine(i, v) w.r[i] = v end
            function e:routines(a, b, c, d) w.r = { [0] = a, b, c, d } end
            function e:var(i) return w.vars[i] or 0 end
            function e:set_var(i, v) w.vars[i] = v end
            function e:rnd() drawn = drawn + 1; return DRAWS[drawn] end
        ";

        const CROW: &str = include_str!("../../games/re2/enemy/21/enemy.lua");

        /// The crow's hit by `weapon`: its clips and its effects.
        fn crow_hit(weapon: u8) -> (Vec<i64>, Vec<Vec<i64>>) {
            let setup = format!("ROUTINES = {{ [0] = 2, {weapon}, 0, 0 }}");
            let hit = tick(CROW, ZEROS, &setup, &[]);
            (hit.clips, hit.effects)
        }

        /// The crow's init (0x45FD50): life 10, or 20 under HARD (0x45FDEA).
        #[test]
        fn a_hard_crow_has_twice_the_life() {
            for (hard, life) in [(false, 10), (true, 20)] {
                let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
                let got: i64 = lua
                    .load(format!(
                        "ROUTINES = {{ [0] = 0, 0, 0, 0 }}
                         {ZEROS}
                         local life
                         function e:hard_mode() return {hard} end
                         function e:set_life(v) life = v end
                         {CROW}
                         update(e)
                         return life"
                    ))
                    .eval()
                    .unwrap();
                assert_eq!(got, life);
            }
        }

        /// The owner's peck (0x4617A9): 5, or 10 under HARD.
        #[test]
        fn a_hard_crows_peck_takes_twice_as_much() {
            for (hard, down) in [(false, 5), (true, 10)] {
                let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
                let got: i64 = lua
                    .load(format!(
                        "ROUTINES = {{ [0] = 1, 14, 1, 0 }}
                         VARS = {{ [13] = 4 }}
                         DRAWS = setmetatable({{}}, {{ __index = function() return 0 end }})
                         {ZEROS}
                         local down
                         function e:hard_mode() return {hard} end
                         function e:pl_life_down(d) down = d return 0 end
                         {CROW}
                         update(e)
                         return down"
                    ))
                    .eval()
                    .unwrap();
                assert_eq!(got, down);
            }
        }

        /// `DAT_00527978[0xF]` and `[0x10]` are `FUN_00461a00`, the
        /// handguns' fall to the floor (clip 9), not `FUN_00461d00`'s burst.
        #[test]
        fn the_smg_and_the_flamethrower_knock_a_crow_down() {
            let handgun = crow_hit(2);
            assert_eq!(handgun.0[0], 9);
            assert_eq!(crow_hit(SMG), handgun);
            assert_eq!(crow_hit(FLAMETHROWER), handgun);
            assert_ne!(crow_hit(9).0.first(), Some(&9), "weapon 9 bursts it");
        }

        pub(super) const ALLIGATOR: &str = include_str!("../../games/re2/enemy/23/enemy.lua");

        /// `FUN_0046af30`'s jump table (`0x46b02c`): 0xF one blood of row 6
        /// (`FUN_0046b080`, two draws); 0x10 the blasts' four of effect 5,
        /// row 4 about the head (`FUN_0046b540`, eight draws).
        #[test]
        fn the_alligator_bleeds_once_for_the_smg_and_burns_for_the_flamethrower() {
            // `+0x22e` still counting: no flinch, and no draw for one.
            let hit = |weapon: u8| {
                let setup =
                    format!("ROUTINES = {{ [0] = 2, {weapon}, 0, 0 }}; VARS = {{ [12] = 9 }}");
                tick(ALLIGATOR, ZEROS, &setup, &[])
            };
            let smg = hit(SMG);
            assert_eq!(smg.effects, [[0, 6, 0x2800, -1]]);
            assert_eq!(smg.drawn, 2);
            let flame = hit(FLAMETHROWER);
            assert_eq!(flame.effects.len(), 4);
            assert_eq!(flame.effects[0], [5, 4, 0x2000, 7]);
            assert_eq!(flame.effects[3], [5, 4, 0x2800, 7]);
            assert_eq!(flame.drawn, 8);
        }

        /// `FUN_00469e90`'s blast with the tank held: the room bank's 0xF
        /// (`Snd_se_on(0x20F0001)`), the tank left where it was last drawn
        /// (placed once, on the blast's tick, and not after), and taken out
        /// (`Be_flg` 0) when `Timer3`'s 9 has counted out. The six blasts are
        /// on the tank's matrix (`FUN_0046abd0`), and the body shrinks from
        /// `0xE5E` by 0x14 a tick.
        #[test]
        fn the_alligators_blast_sounds_and_leaves_the_tank_where_it_was() {
            let (lua, budget) = crate::lua::new_sandboxed_state().unwrap();
            budget.begin();
            lua.load(format!(
                "ROUTINES = {{ [0] = 2, 2, 0, 0 }}; VARS = {{ [7] = 7 }}
                 DRAWS = {{}}
                 for i = 1, 256 do DRAWS[i] = 0 end
                 {ZEROS}
                 SE, PLACED, HIDDEN, TIMER = {{}}, 0, 0, 0
                 BLASTS, SIZES = {{}}, {{}}
                 function e:object_effect(...)
                     BLASTS[#BLASTS + 1] = table.concat({{ ... }}, ',')
                 end
                 function e:set_size(v) SIZES[#SIZES + 1] = v end
                 function e:se_on(word) SE[#SE + 1] = word end
                 function e:free_object() PLACED = PLACED + 1 end
                 function e:hide_object() HIDDEN = HIDDEN + 1 end
                 function e:timer() return TIMER end
                 function e:set_timer(_, v) TIMER = v end
                 function e:player_life() return 100 end
                 -- Clip 9 plays on through the count.
                 function e:joint() return false end
                 {ALLIGATOR}
                 E = e"
            ))
            .exec()
            .unwrap();
            let update = || {
                budget.begin();
                lua.load("update(E)").exec().unwrap();
                lua.load("return SE[1] or 0, #SE, PLACED, HIDDEN")
                    .eval::<(i64, i64, i64, i64)>()
                    .unwrap()
            };
            // The blast's tick: the sound, and the tank placed once.
            assert_eq!(update(), (0x20F_0001, 1, 1, 0));
            for _ in 0..8 {
                assert_eq!(update(), (0x20F_0001, 1, 1, 0), "left where it was");
            }
            // Nine ticks after the blast, it is taken out.
            assert_eq!(update(), (0x20F_0001, 1, 1, 1));
            let blasts: Vec<String> = lua.load("return BLASTS").eval().unwrap();
            assert_eq!(blasts.len(), 6, "once");
            assert_eq!(blasts[0], "1,3,15,8192,0,0,-2800,0");
            assert_eq!(blasts[5], "1,3,15,12288,0,-500,-400,200");
            let sizes: Vec<i64> = lua.load("return SIZES").eval().unwrap();
            let shrinking: Vec<i64> = (1..=10).map(|tick| 0xE5E - 0x14 * tick).collect();
            assert_eq!(sizes, shrinking);
        }

        const SPIDER: &str = include_str!("../../games/re2/enemy/25/enemy.lua");

        /// A part thrown off, among [`Tick::effects`]: this, how far, its gravity
        /// and the part.
        const THROWN: i64 = -1;

        /// The giant spider on the floor, `ROUTINES` and `VARS` from `setup`,
        /// the legs' parts shown unless `HIDDEN` has their bits.
        pub(super) fn spider(setup: &str, draws: &[u8]) -> Tick {
            let stub = format!(
                "{SPIDER_STUB}
                 function e:hidden_parts() return HIDDEN or 0 end
                 function e:throw_part(part, along, up, gravity)
                     CALLED[#CALLED + 1] = {{ {THROWN}, along, gravity, part }}
                 end"
            );
            tick(SPIDER, &stub, &format!("KIND = 0; {setup}"), draws)
        }

        /// `DWORD_00528694[0xF]` is `FUN_00471840`, weapon 4's bleeding
        /// flinch: two bloods of row 3, then the flinch's clip 1.
        #[test]
        fn the_smg_makes_a_spider_bleed_as_weapon_4() {
            let hit = |weapon: u8| {
                spider(
                    &format!("ROUTINES = {{ [0] = 2, {weapon}, 0, 0 }}"),
                    &[1, 2],
                )
            };
            let smg = hit(SMG);
            // The flinch's own blood (row 0) follows.
            let row_3 = [0, 9, 0x1000, -1];
            assert_eq!(smg.effects, [row_3, row_3, [0, 0x19, 0x2000, -1]]);
            assert_eq!((smg.drawn, smg.clips.as_slice()), (2, [1].as_slice()));
            let four = hit(4);
            assert_eq!(
                (four.effects, four.drawn, four.clips),
                (smg.effects, 2, smg.clips)
            );
        }

        /// The hits of `DWORD_00528694` and the deaths of `DWORD_00528724`
        /// cover every weapon: one without a routine would leave the spider
        /// standing in the hit for good.
        #[test]
        fn every_weapon_has_a_hit_and_a_death_on_a_spider() {
            for weapon in 1..=0x13 {
                for zero in [2, 3] {
                    let tick = spider(
                        &format!("ROUTINES = {{ [0] = {zero}, {weapon}, 0, 0 }}"),
                        &[],
                    );
                    let moved = !tick.clips.is_empty() || tick.routines[0] == 1;
                    assert!(moved, "{weapon:#x} {zero}");
                }
            }
        }

        /// A grenade (`FUN_004718e0`) flinches it as a magnum does, and burns
        /// two of its legs' parts in the first band, one in the second. A flame
        /// round (`FUN_00471980`) burns five and flinches it as a handgun does.
        #[test]
        fn a_grenade_and_a_flame_round_burn_a_spiders_legs() {
            let hit = |weapon: u8, damage_no: u8, draws: &[u8]| {
                spider(
                    &format!("ROUTINES = {{ [0] = 2, {weapon}, 0, 0 }}; DAMAGE_NO = {damage_no}"),
                    draws,
                )
            };
            let burn = |part: i64| vec![5, 4, 0x1000, part];
            let blood = vec![0, 0x19, 0x2800, -1];
            let near = hit(9, 0, &[0, 0x13, 0x0E]);
            assert_eq!(near.effects, [blood.clone(), burn(6), burn(17)]);
            assert_eq!((near.routines[1], near.clips), (7, vec![1]));
            assert_eq!(hit(9, 3, &[0, 0x13]).effects, [blood.clone(), burn(6)]);
            assert_eq!(hit(9, 6, &[0]).effects, [blood]);
            let flame = hit(0xA, 0, &[0, 1, 2, 3, 4]);
            assert_eq!(flame.effects[..5], [3, 4, 5, 6, 7].map(burn));
            assert_eq!((flame.routines[1], flame.clips), (2, vec![1]));
        }

        /// An acid round (`FUN_004719f0`) drops the lower part of a leg while
        /// more than two are left; the upper stays on, and can still burn.
        #[test]
        fn an_acid_round_eats_a_spiders_leg() {
            let hit = |legs: u8, lost: u8| {
                let setup = format!(
                    "ROUTINES = {{ [0] = 2, 0xB, 0, 0 }}; VARS = {{ [12] = {lost}, [13] = {legs} }}"
                );
                spider(&setup, &[9]).effects
            };
            let (drop, acid) = (vec![THROWN, 100, 0x1E, 6], vec![4, 0xF, 0x1400, 5]);
            let blood = vec![0, 0x19, 0x2000, -1];
            assert_eq!(hit(8, 0), [drop, acid.clone(), blood.clone()]);
            assert_eq!(hit(2, 0), [acid.clone(), blood.clone()]);
            assert_eq!(hit(8, 2), [acid, blood]);
            // Leg 1 lost its lower part (6) alone: parts 5, then 6.
            let burnt = spider(
                "ROUTINES = { [0] = 2, 0x10, 0, 0 }; VARS = { [12] = 2, [34] = 2 }",
                &[2, 3, 2, 3, 3],
            );
            assert_eq!(
                burnt.effects,
                [vec![5, 4, 0x1000, 5], vec![5, 4, 0x1000, 5]]
            );
        }

        /// A grenade's death (`FUN_004724e0`) burns the body and three draws
        /// of its legs' parts before it throws the body off. An acid round's
        /// (`FUN_00472630`) melts the body, and throws nothing.
        #[test]
        fn a_grenade_and_an_acid_round_kill_a_spider() {
            let grenade = spider("ROUTINES = { [0] = 3, 9, 0, 0 }", &[0, 1, 2]).effects;
            assert_eq!(grenade[0], [5, 3, 0x1400, 0]);
            for (index, part) in [3, 4, 5].into_iter().enumerate() {
                assert_eq!(grenade[1 + 2 * index], [5, 3, 0x1400, part]);
                assert_eq!(grenade[2 + 2 * index], [5, 4, 0x1000, part]);
            }
            assert_eq!(grenade[7], [0, 0x19, 0x2800, -1], "then `FUN_004721a0`'s");
            let acid = spider("ROUTINES = { [0] = 3, 0xB, 0, 0 }", &[]);
            assert_eq!(
                acid.effects,
                [
                    [4, 0xF, 0x1400, 0x13],
                    [4, 0xF, 0xC00, 0],
                    [4, 0xF, 0xC00, 1],
                    [0, 0x19, 0x2000, -1]
                ]
            );
        }

        /// The knife's entries are the handguns': the flinch, without its
        /// blood, and the death.
        #[test]
        fn the_knife_makes_a_spider_flinch_and_kills_it() {
            let on = |zero: u8, weapon: u8| {
                let routines = format!("ROUTINES = {{ [0] = {zero}, {weapon}, 0, 0 }}");
                spider(&routines, &[1, 2, 3, 4])
            };
            let hurt = on(2, 1);
            assert_eq!((hurt.clips.as_slice(), hurt.effects.len()), (&[1][..], 0));
            let (knife, handgun) = (on(3, 1), on(3, 2));
            assert!(!knife.clips.is_empty());
            assert_eq!(knife.clips, handgun.clips);
        }

        /// `FUN_00471b10`: with `+0x23d` at 0, five draws of a leg's part,
        /// each still on the body burning (row 5: effect 5, row 4 on its
        /// matrix), and `+0x23d` at 30; then it carries on with `+0x233`'s
        /// routines in the move, `Routine_0` 1, without a clip of the hit.
        #[test]
        fn the_flamethrower_burns_a_spiders_legs_and_doesnt_stop_it() {
            // The rest (`Routine_1` 0) as it was; leg 1 (parts 5 and 6) is
            // off, and part 8 isn't drawn.
            let setup = "ROUTINES = { [0] = 2, 0x10, 0, 0 }; VARS = { [12] = 2 }; HIDDEN = 1 << 8";
            // Parts 3, 8, 18, 5 and 4.
            let hit = spider(setup, &[0x00, 0x05, 0x1F, 0x02, 0x01]);
            let burns: Vec<i64> = hit
                .effects
                .iter()
                .filter(|call| call[..3] == [5, 4, 0x1000])
                .map(|call| call[3])
                .collect();
            assert_eq!(burns, [3, 18, 4]);
            assert_eq!(hit.routines[0], 1);
            assert!(!hit.clips.contains(&1), "no flinch");
            // Still counting down: no burn.
            let setup = "ROUTINES = { [0] = 2, 0x10, 0, 0 }; VARS = { [11] = 5 }";
            let hit = spider(setup, &[]);
            assert!(hit.effects.iter().all(|call| call[..2] != [5, 4]));
            assert_eq!(hit.routines[0], 1);
        }

        /// `DWORD_00528724[0xF]` is the handguns' `FUN_00471c10`; `[0x10]`
        /// is `FUN_00472580`: row 4 (effect 5, row 3) on the body, then four
        /// draws of a leg's part taking row 4 and row 5, before the handguns'
        /// death and its blood (row 0). In water (`Water`) row 5 takes 4's
        /// place; a body shot again doesn't burn.
        #[test]
        fn the_flamethrower_kills_a_spider_burning() {
            let death = |weapon: u8, vars: &str| {
                let setup =
                    format!("ROUTINES = {{ [0] = 3, {weapon}, 0, 0 }}; VARS = {{ {vars} }}");
                spider(&setup, &[0x00, 0x13, 0x0E, 0x01])
            };
            let smg = death(SMG, "");
            assert_eq!(smg.effects, [[0, 0x19, 0x2000, -1]]);
            assert_eq!((smg.drawn, smg.clips.as_slice()), (0, [0xC].as_slice()));
            let flame = death(FLAMETHROWER, "");
            let mut expected = vec![vec![5, 3, 0x1400, 0]];
            for part in [3, 6, 17, 4] {
                expected.push(vec![5, 3, 0x1400, part]);
                expected.push(vec![5, 4, 0x1000, part]);
            }
            expected.push(vec![0, 0x19, 0x2000, -1]);
            assert_eq!(flame.effects, expected);
            assert_eq!((flame.drawn, flame.clips), (4, smg.clips));
            let in_water = death(FLAMETHROWER, "[14] = -180");
            assert_eq!(in_water.effects[0], [5, 4, 0x1000, 0]);
            assert_eq!(in_water.effects[1], [5, 4, 0x1000, 3]);
            let again = death(FLAMETHROWER, "[16] = 1");
            assert!(again.effects.iter().all(|call| call[..2] != [5, 3]));
        }

        /// `FUN_00471c10`'s end in water: weapons 9, 10 and 0x10 (not the
        /// SMG) put their flames out there, row 7 (effect 4, row 0xF) on
        /// part 0, before the body floats.
        #[test]
        fn a_burning_spider_that_dies_in_water_puts_out_its_flames() {
            let death = |weapon: u8| {
                let setup = format!(
                    "ROUTINES = {{ [0] = 3, {weapon}, 0, 0 }}; VARS = {{ [14] = -180 }};
                     CLIP_LEN = 1; SEQ_END = 0x80000"
                );
                spider(&setup, &[])
            };
            let out = [4, 0xF, 0x1400, 0];
            let flame = death(FLAMETHROWER);
            assert!(flame.effects.iter().any(|call| call == &out));
            assert_eq!(flame.routines[0], 7);
            assert!(!death(SMG).effects.iter().any(|call| call == &out));
        }

        /// `0x528893 + 0x10` is 3: a young spider the flamethrower kills
        /// burns (effect 5, row 4) as weapon 0xA's does; the SMG's is row 0.
        #[test]
        fn a_young_spider_burns_to_the_flamethrower() {
            let script = include_str!("../../games/re2/enemy/26/enemy.lua");
            let stub = format!("{SPIDER_STUB}\n{YOUNG_STUB}");
            let death = |weapon: u8| {
                let setup = format!("KIND = 0x2002; ROUTINES = {{ [0] = 3, {weapon}, 0, 0 }}");
                tick(script, &stub, &setup, &[]).effects
            };
            assert_eq!(death(FLAMETHROWER), [[5, 4, 0x1000, -1]]);
            assert_eq!(death(0xA), death(FLAMETHROWER));
            assert_eq!(death(SMG), [[0, 0x19, 0x1000, -1]]);
        }

        /// `0x4767c0`'s `Routine_2` 0, the shot's death: clip 9 at the
        /// frame `Rnd & 7` picks (`Hokan_flg` 0xF), blood (effect 0, row 8)
        /// on part 0, a life of -1 and sound 3, then the slide this tick.
        /// The flamethrower (as 9, 10 and 0x11) also burns it (effect 5,
        /// row 4, `Rnd * 4 + 0xC18`) on its own `M`, which slides on with it,
        /// and sets `Timer3`; the SMG doesn't.
        #[test]
        fn a_shot_embryo_dies_and_the_flamethrower_burns_it() {
            let script = include_str!("../../games/re2/enemy/27/enemy.lua");
            let stub = format!(
                "{SPIDER_STUB}
                  {EMBRYO_STUB}"
            );
            let death = |weapon: u8| {
                let setup = format!(
                    "KIND = 3; ROUTINES = {{ [0] = 3, {weapon}, 0, 0 }}; SPEED = {{ 0x50, 0, 0 }}"
                );
                tick(script, &stub, &setup, &[0x0B, 0x10])
            };
            let smg = death(SMG);
            assert_eq!(smg.effects, [[0, 8, 0x17D0, 0]]);
            assert_eq!((smg.drawn, smg.clips.as_slice()), (1, [9].as_slice()));
            assert_eq!(smg.routines, [3, i64::from(SMG), 1, 0]);
            let flame = death(FLAMETHROWER);
            assert_eq!(
                flame.effects,
                [vec![0, 8, 0x17D0, 0], vec![5, 4, 0x10 * 4 + 0xC18, -2]]
            );
            assert_eq!(flame.drawn, 2);
        }
    }

    /// The sub-machine gun's (0xF) and the flamethrower's (0x10) hits on Mr. X, room 205's bodies, the ivy and its vines.
    mod smg_flame_tyrant_ivy {
        // SMG_FLAME_TYRANT_IVY_TESTS

        /// A stub `e` on the fields `w`: its routines, vars, `Timer0` to
        /// `Timer3`, `Damage_no`, `Be_flg`, the room's enemy flags and `Rnd`'s
        /// draws (`w.draws`, then 0). Every other method returns 0 and logs
        /// its call in `LOG` as `name(args)`; a part's place is its number.
        pub(super) const STUB: &str = "
            LOG = {}
            w = { r = { [0] = 0, 0, 0, 0 }, vars = {}, timers = { [0] = 0, 0, 0, 0 },
                draws = {}, drawn = 0, damage_no = 1, be = 0, room_enemy = 0xFF, life = 100 }
            local function log(name, ...)
                local args = {}
                for i = 1, select('#', ...) do args[i] = tostring((select(i, ...))) end
                LOG[#LOG + 1] = name .. '(' .. table.concat(args, ',') .. ')'
            end
            e = setmetatable({}, { __index = function(_, name)
                return function(_, ...) log(name, ...) return 0 end
            end })
            function e:routine(i) return w.r[i] end
            function e:set_routine(i, v) w.r[i] = v end
            function e:routines(a, b, c, d) w.r = { [0] = a, b, c, d } end
            function e:var(i) return w.vars[i] or 0 end
            function e:set_var(i, v) w.vars[i] = v end
            function e:timer(i) return w.timers[i] end
            function e:set_timer(i, v) w.timers[i] = v end
            function e:rnd() w.drawn = w.drawn + 1 return w.draws[w.drawn] or 0 end
            function e:damage_no() return w.damage_no end
            function e:set_damage_no(v) w.damage_no = v end
            function e:last_routine(i) return (w.last or { [0] = 0, 0, 0, 0 })[i] end
            function e:be_flg() return w.be end
            function e:set_be_flg(v) w.be = v end
            function e:room_enemy() return w.room_enemy end
            function e:set_room_enemy(v) w.room_enemy = v end
            function e:life() return w.life end
            function e:set_life(v) w.life = v end
            function e:own_part(p) return p, 0, 0 end
            function e:splayer_pos() end
            function e:hard_mode() return w.hard or false end
            function e:censorship_off() return w.censorship_off or false end
            function e:flag(bank, index) return (w.flags or {})[bank * 256 + index] or false end
            function e:hidden_parts() return w.hidden or 0 end
            function e:set_hidden_parts(v) w.hidden = v log('set_hidden_parts', v) end
            function e:unseen_parts() return w.unseen or 0 end
            function e:set_unseen_parts(v) w.unseen = v log('set_unseen_parts', v) end
            function e:part_rgb(part) return (w.rgb or {})[part] or 0x808080 end
            function e:set_part_rgb(part, rgb)
                w.rgb = w.rgb or {}
                w.rgb[part] = rgb
                log('set_part_rgb', part, rgb)
            end
        ";

        /// `script` (which defines `update`) on [`STUB`] after `setup`, for
        /// `ticks` ticks: the state, to read with `eval`, and the calls whose
        /// names start with one of `names`.
        pub(super) fn run(
            script: &str,
            setup: &str,
            ticks: usize,
            names: &[&str],
        ) -> (mlua::Lua, Vec<String>) {
            let (lua, budget) = crate::lua::new_sandboxed_state().unwrap();
            lua.load(STUB).exec().unwrap();
            lua.load(setup).exec().unwrap();
            lua.load(script).exec().unwrap();
            for _ in 0..ticks {
                budget.begin();
                lua.load("update(e)").exec().unwrap();
            }
            let log: Vec<String> = lua.globals().get("LOG").unwrap();
            let log = log
                .into_iter()
                .filter(|call| names.iter().any(|name| call.starts_with(name)))
                .collect();
            (lua, log)
        }

        pub(super) fn eval<T: mlua::FromLuaMulti>(lua: &mlua::Lua, code: &str) -> T {
            lua.load(code).eval().unwrap()
        }

        /// The colours (`Poly_rgb`) the rounds leave a spider in: a leg's two
        /// parts as acid eats it (`0x4719f0`), every part as it dies by acid
        /// (`0x472630`) or flames (`0x472580`), and the parts a shot blows
        /// off, a leg's (`0x4731a0`) and the body (`0x472450`).
        #[test]
        fn the_rounds_colour_a_spiders_parts() {
            let script = include_str!("../../games/re2/enemy/25/enemy.lua");
            let coloured = |setup: &str, name: &str| {
                let setup = format!("{setup} function e:pos() return 0, 0, 0 end");
                run(script, &setup, 1, &[name]).1
            };
            let hit = coloured(
                "w.r = { [0] = 2, 0xB, 0, 0 } w.vars[13] = 8",
                "set_part_rgb",
            );
            assert_eq!(hit, ["set_part_rgb(4,1056575)", "set_part_rgb(3,1060687)"]);
            for (weapon, rgb) in [(0xB, 0x101F3F), (0xA, 0x202F2F), (0x10, 0x202F2F)] {
                let every: Vec<_> = (0..=0x13)
                    .map(|part| format!("set_part_rgb({part},{rgb})"))
                    .collect();
                let death = format!("w.r = {{ [0] = 3, {weapon}, 0, 0 }}");
                assert_eq!(coloured(&death, "set_part_rgb"), every, "{weapon:#x}");
            }
            let body = coloured("w.r = { [0] = 3, 9, 0, 0 }", "blow_part(19");
            assert!(body[0].ends_with(&format!(",{})", 0x2F2F2F)), "{body:?}");
            let legs = coloured("w.r = { [0] = 2, 6, 0, 0 } w.vars[13] = 8", "blow_part");
            assert!(
                !legs.is_empty()
                    && legs
                        .iter()
                        .all(|leg| leg.ends_with(&format!(",{})", 0x2F2F2F))),
                "{legs:?}"
            );
        }

        /// The ivy (`lib/ivy.lua`) as `update`, for [`run`].
        pub(super) fn ivy() -> String {
            format!(
                "function e:part_rot() return 1, 2, 3 end
                 IVY = (function() {} end)()
                 function update(e) IVY.update(e) end",
                include_str!("../../games/re2/lib/ivy.lua")
            )
        }

        /// `FUN_00487800`: the parts a kill blows off the ivy, its head's (6
        /// to 8) at every third `Damage_no` and its body's (12 and 13) at
        /// the others, turn `0x104010`; weapon 0x11's kill takes a side's
        /// six with them.
        #[test]
        fn the_ivys_blown_off_parts_turn_dark_green() {
            let blown = |weapon: u8, setup: &str| -> Vec<i64> {
                let setup = format!(
                    "w.r = {{ [0] = 3, {weapon}, 0, 0 }} {setup}
                     function e:angle() return 7 end"
                );
                let (_, log) = run(&ivy(), &setup, 1, &["blow_part"]);
                log.iter()
                    .map(|call| {
                        let args = call.strip_prefix("blow_part(").unwrap();
                        let (part, rest) = args.split_once(',').unwrap();
                        assert_eq!(rest, "7,300,-150,10,1064976)");
                        part.parse().unwrap()
                    })
                    .collect()
            };
            assert_eq!(blown(6, "w.damage_no = 3"), [6, 7, 8]);
            assert_eq!(blown(6, "w.damage_no = 4"), [12, 13]);
            let torn = blown(0x11, "w.damage_no = 4");
            assert_eq!(torn[..2], [12, 13]);
            assert!([14, 20].contains(&torn[2]), "{torn:?}");
            assert_eq!(torn[2..], (torn[2]..torn[2] + 6).collect::<Vec<_>>());
        }

        /// One tick of the ivy's `Routine_0` `zero` for `weapon`: the effects,
        /// sounds and routine sets, and `Rnd`'s draws.
        fn ivy_tick(zero: u8, weapon: u8, setup: &str) -> (Vec<String>, i64) {
            let setup = format!("w.r = {{ [0] = {zero}, {weapon}, 0, 0 }} {setup}");
            let (lua, log) = run(&ivy(), &setup, 1, &["effect", "call_effect", "sound"]);
            (log, eval(&lua, "return w.drawn"))
        }

        /// A hit ivy's head keeps its twist too (`FUN_00487010`), and an
        /// untwisted one's parts are left alone (`FUN_004883d0`).
        #[test]
        fn a_hit_ivy_keeps_its_head_twisted() {
            for (held, turned) in [(1, 3), (0, 0)] {
                let setup =
                    format!("w.r = {{ [0] = 2, 2, 0, 0 }} w.vars = {{ [2] = {held}, [3] = 8 }}");
                let (_, log) = run(&ivy(), &setup, 1, &["set_part_rot"]);
                assert_eq!(log.len(), turned);
            }
        }

        /// State 11 (`0x486ee0`): the ivy shuts in on clip 0xC played from
        /// its end (`Joint_move`'s 0x10040) under the neck's 2, its vines on
        /// command 8, until flag 4:95.
        #[test]
        fn a_shut_ivy_waits_for_flag_4_95() {
            let (lua, log) = run(
                &ivy(),
                "w.r = { [0] = 1, 11, 0, 0 }",
                1,
                &["clip", "joint", "set_neck_flags"],
            );
            assert_eq!(log, ["set_neck_flags(2)", "clip(12,0,0)", "joint(65600)"]);
            let shut: (i64, i64, i64, i64) =
                eval(&lua, "return w.r[2], w.r[3], w.vars[8], w.vars[9]");
            assert_eq!(shut, (0, 1, 8, 3));
            let (lua, _) = run(
                &ivy(),
                "w.r = { [0] = 1, 11, 0, 1 } w.flags = { [4 * 256 + 0x5F] = true }",
                1,
                &[],
            );
            let out: (i64, i64) = eval(&lua, "return w.r[2], w.r[3]");
            assert_eq!(out, (1, 0));
        }

        /// State 11's second step (`0x486f50`) waits for the scene's
        /// `+0x1d4`, then walks (`Routine_1` 1) with the kind's top nibble
        /// clear (`+0x10f &= 0xF`).
        #[test]
        fn a_let_out_ivy_walks_on_the_scenes_word() {
            let setup = "w.r = { [0] = 1, 11, 1, 2 } KIND = 0x6007
                         function e:kind() return KIND end
                         function e:set_kind(v) KIND = v end
                         function e:sce_free(i) return FREE end
                         function e:joint() return false end";
            let (lua, _) = run(&ivy(), &format!("{setup} FREE = 0"), 1, &[]);
            let waiting: (i64, i64) = eval(&lua, "return w.r[1], KIND");
            assert_eq!(waiting, (11, 0x6007));
            let (lua, _) = run(&ivy(), &format!("{setup} FREE = 1"), 1, &[]);
            let out: (i64, i64, i64, i64, i64) =
                eval(&lua, "return w.r[1], w.r[2], w.r[3], KIND, w.vars[6]");
            assert_eq!(out, (1, 0, 0, 7, 0x2D));
        }

        /// `FUN_00484c90`'s life: the EASY table's first 89 doubled under
        /// HARD (`0x484d4c`, after either table) before 4:164's 0x14.
        #[test]
        fn a_hard_ivy_doubles_its_life_on_either_table() {
            for (easy, hard, life) in [(true, false, 69), (true, true, 158), (false, true, 144)] {
                let setup = format!(
                    "w.r = {{ [0] = 0, 0, 0, 0 }} w.hard = {hard}
                     function e:easy() return {easy} end
                     function e:common_a4() return true end"
                );
                let (lua, _) = run(&ivy(), &setup, 1, &[]);
                assert_eq!(
                    eval::<i64>(&lua, "return w.life"),
                    life,
                    "easy {easy} hard {hard}"
                );
            }
        }

        /// The lash's whip takes 0xF, or under `hard_mode` 0x1E (`0x485c95`).
        #[test]
        fn a_hard_ivys_lash_takes_twice_as_much() {
            for (hard, whip) in [(false, 0xF), (true, 0x1E)] {
                let setup = format!("w.r = {{ [0] = 1, 4, 0, 0 }} w.hard = {hard}");
                let (lua, _) = run(&ivy(), &setup, 1, &[]);
                assert_eq!(eval::<i64>(&lua, "return w.vars[13]"), whip);
            }
        }

        /// A lash that takes the player's last life (`Pl_life_down`'s 2)
        /// kills them (`FUN_0048a170`): the player's routines 3, 0, 0, 0.
        #[test]
        fn the_ivys_lash_kills() {
            let setup = "w.r = { [0] = 1, 4, 1, 0 } w.vars[13] = 0xF
                         function e:now_seq() return 0x10000 end
                         function e:point_within() return true end
                         function e:same_floor() return true end
                         function e:pl_damage_cnt() return 0 end
                         function e:player_life() return 0 end
                         function e:pl_life_down() return 2 end
                         function e:joint() return false end";
            let (_, log) = run(&ivy(), setup, 1, &["pl_set_routine", "pl_set_damage_cnt"]);
            assert_eq!(log, ["pl_set_routine(3,0,0,0)"]);
        }

        /// The walk's choice (`0x48577d`): a player on their last legs with
        /// no life left, near and faced, is killed (state 6), their life -1
        /// without `Die` yet.
        #[test]
        fn an_ivy_kills_a_player_left_at_0() {
            let setup = "w.r = { [0] = 1, 1, 1, 0 } w.room_enemy = 0x20 w.vars[14] = 1
                         function e:part_rot() return 0, 0, 0 end";
            let (lua, log) = run(&ivy(), setup, 1, &["set_player_life", "set_damage_cnt"]);
            assert_eq!(log, ["set_player_life(-1,false)", "set_damage_cnt(128)"]);
            let state: (i64, i64, i64) = eval(&lua, "return w.r[1], w.r[2], w.r[3]");
            assert_eq!(state, (6, 0, 0));
        }

        /// State 6's first step (`0x4861f0`) takes hold of the player
        /// (`Routine_0` 6) at 0x64 a tick, and its third (`0x486430`) hides
        /// their part 8 on clip 10's `0x10000` frame, with sound 7 and row 8
        /// at it.
        #[test]
        fn the_ivys_kill_pulls_the_player_in_and_eats_them() {
            let calls = [
                "pl_set_routine",
                "pl_set_speed_xz",
                "sound",
                "pl_hold",
                "set_player_xz",
            ];
            let (lua, log) = run(
                &ivy(),
                "w.r = { [0] = 1, 6, 0, 0 } function e:distance() return 2000 end
                 function e:player_pos() return 0, 0, 0 end function e:pos() return 3000, 0, 0 end
                 function e:rotate() return 100, 0 end",
                1,
                &calls,
            );
            assert_eq!(
                log[..4],
                [
                    "pl_hold()",
                    "pl_set_routine(6,0,0,0)",
                    "pl_set_speed_xz(100,0)",
                    "sound(12)"
                ]
            );
            assert!(log[4].starts_with("set_player_xz("), "{log:?}");
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.vars[8], w.vars[9]"),
                (5, 3)
            );
            let setup = "w.r = { [0] = 1, 6, 2, 0 } function e:now_seq() return 0x10000 end
                         function e:joint() return false end";
            let (_, log) = run(
                &ivy(),
                setup,
                1,
                &["clip", "pl_hide_part", "sound", "player_part_effect"],
            );
            assert_eq!(log[..3], ["clip(10,0,63)", "pl_hide_part(8)", "sound(7)"]);
            assert_eq!(log[3], "player_part_effect(4,15,5120,0,8,0,0,0)");
        }

        /// The squeeze (`0x486b50`) of a player on their last legs eats them
        /// (state 6's last step at once, theirs 6, 2), and under `hard_mode`
        /// it takes 0x14, not 0x28.
        #[test]
        fn the_ivys_squeeze_eats_a_player_on_their_last_legs() {
            let (lua, log) = run(
                &ivy(),
                "w.r = { [0] = 1, 10, 1, 2 } w.room_enemy = 0x20 function e:joint() return false end",
                1,
                &["pl_set_routine", "pl_start_die", "clip"],
            );
            assert_eq!(
                log,
                ["clip(10,0,63)", "pl_start_die()", "pl_set_routine(6,2,0,0)"]
            );
            let state: (i64, i64, i64) = eval(&lua, "return w.r[1], w.r[2], w.r[3]");
            assert_eq!(state, (6, 2, 1));
            for (hard, down) in [(false, 0x28), (true, 0x14)] {
                let setup = format!(
                    "w.r = {{ [0] = 1, 10, 1, 3 }} w.room_enemy = 0 w.hard = {hard} w.timers[2] = 1 w.timers[3] = 1"
                );
                let (_, log) = run(&ivy(), &setup, 1, &["pl_life_down"]);
                assert_eq!(log, [format!("pl_life_down({down},false)")]);
            }
        }

        /// Under `hard_mode` or `censorship_off` the hurt takes `0x529f14`,
        /// where the shotguns and the magnum (5 to 8) hit as the handgun
        /// does: no flinch.
        #[test]
        fn a_hard_ivy_takes_the_magnum_as_the_handgun() {
            let hurt = |weapon: u8, extra: &str| {
                let setup = format!(
                    "w.r = {{ [0] = 2, {weapon}, 0, 0 }} w.vars[26] = 1 w.vars[27] = 4 {extra}"
                );
                let (lua, log) = run(
                    &ivy(),
                    &setup,
                    1,
                    &["effect", "call_effect", "sound", "clip"],
                );
                (
                    log,
                    eval::<(i64, i64, i64, i64)>(&lua, "return w.r[0], w.r[1], w.r[2], w.r[3]"),
                )
            };
            assert_ne!(hurt(6, ""), hurt(2, ""));
            assert_eq!(hurt(6, "w.hard = true"), hurt(2, "w.hard = true"));
            assert_eq!(
                hurt(6, "w.censorship_off = true"),
                hurt(2, "w.censorship_off = true")
            );
        }

        /// `funcs_487037`'s 0xF cell (`0x529f00`) is `caseD_5`, weapon 4's:
        /// row 0's blood at one of `0x529f64`'s parts, sound 2, and back to
        /// the routines it was in.
        #[test]
        fn the_ivy_takes_the_smgs_hit_as_weapon_4s() {
            let setup = "w.draws = { 3 } w.vars[26] = 1 w.vars[27] = 4";
            let smg = ivy_tick(2, 0xF, setup);
            assert_eq!(smg, ivy_tick(2, 4, setup));
            // `0x529f64`[3] is part 20; row 0 is (0, 0x11, 0x1800).
            assert_eq!(smg.0[0], "call_effect(0,17,6144,0,20,0,0)");
            assert!(smg.0.contains(&"sound(2)".to_string()), "{:?}", smg.0);
        }

        /// `caseD_11` (`0x487580`): the flame sprays six of row 2's blood
        /// from `0x529e08`'s draw (`FUN_00487450`), sets `+0x23f` to 0x3c, and
        /// then hits as `caseD_2` does, without its sound. While `+0x23f`
        /// counts, only `caseD_2`'s blood comes, and one draw fewer.
        #[test]
        fn the_flame_sprays_the_ivy_once_in_0x3c_ticks() {
            let (log, drawn) = ivy_tick(2, 0x10, "w.damage_no = 0 w.draws = { 3, 1 }");
            // `0x529e08` from 3: parts 14, 5, 10, 20, 17 and 2, row 2 (5, 4,
            // 0x1000); then part 7 (`Rnd` 1, the head) in row 1.
            let parts: Vec<&str> = log.iter().map(|call| &call[..]).collect();
            assert_eq!(
                parts,
                [
                    "effect(5,4,4096,0,14,0,0,0)",
                    "effect(5,4,4096,0,5,0,0,0)",
                    "effect(5,4,4096,0,10,0,0,0)",
                    "effect(5,4,4096,0,20,0,0,0)",
                    "effect(5,4,4096,0,17,0,0,0)",
                    "effect(5,4,4096,0,2,0,0,0)",
                    "call_effect(0,17,4096,0,7,0,0)",
                ]
            );
            let (lua, _) = run(
                &ivy(),
                "w.r = { [0] = 2, 0x10, 0, 0 } w.damage_no = 0",
                1,
                &[],
            );
            assert_eq!(eval::<i64>(&lua, "return w.vars[23]"), 0x3C);
            // `Em_2E` counts `+0x23f` down before the hit: 1 lets it spray.
            let (waiting, waiting_drawn) = ivy_tick(2, 0x10, "w.damage_no = 0 w.vars[23] = 2");
            assert_eq!(waiting, ["call_effect(0,17,4096,0,3,0,0)"]);
            assert_eq!(waiting_drawn, drawn - 1);
            let (ready, _) = ivy_tick(2, 0x10, "w.damage_no = 0 w.vars[23] = 1");
            assert_eq!(ready.len(), 7);
        }

        /// `0x529f6c`'s 0xF cell (`0x529fa8`) is `FUN_00487600`, the
        /// handguns' death: row 1's blood at part 10.
        #[test]
        fn the_ivy_dies_of_the_smg_as_of_the_handgun() {
            let smg = ivy_tick(3, 0xF, "");
            assert_eq!(smg, ivy_tick(3, 2, ""));
            assert_eq!(smg.0, ["call_effect(0,17,4096,0,10,0,0)"]);
        }

        /// `FUN_00487980`, the flame's death: two sprays of row 3's blood,
        /// the fall, the vines' command 7 to both (`+0x225`, `+0x227`) and
        /// `+0x238` 1.
        #[test]
        fn the_flame_burns_the_ivy_down() {
            let setup = "w.r = { [0] = 3, 0x10, 0, 0 } w.draws = { 0, 5 }";
            let (lua, log) = run(&ivy(), setup, 1, &["effect", "call_effect"]);
            let rows: Vec<&str> = log.iter().map(|call| &call[..12]).collect();
            assert_eq!(rows, ["effect(5,1,4"; 12]);
            // `0x529e08` from 0 and from 5.
            let parts: Vec<i64> = log
                .iter()
                .map(|call| call.split(',').nth(4).unwrap().parse().unwrap())
                .collect();
            assert_eq!(parts, [0, 1, 9, 14, 5, 10, 10, 20, 17, 2, 21, 10]);
            let state: (u8, u8, i64, i64, i64, i64, i64) = eval(
                &lua,
                "return w.r[0], w.r[2], w.vars[8], w.vars[9], w.vars[16], w.be, w.room_enemy",
            );
            assert_eq!(state, (3, 1, 7, 3, 1, 4, 0xBF));
        }

        /// With `+0x23d` the flame's death stands: `Routine_2` 1, `Timer0`
        /// 0x78 and the sprays, then `Routine_0` 7 when `Timer0` runs out.
        #[test]
        fn a_burning_ivy_with_0x23d_stands_0x78_ticks() {
            let setup = "w.r = { [0] = 3, 0x10, 0, 0 } w.vars[21] = 1";
            let (lua, log) = run(&ivy(), setup, 1, &["effect", "call_effect"]);
            assert_eq!(log.len(), 12);
            let state: (u8, u8, i64, i64) =
                eval(&lua, "return w.r[0], w.r[2], w.timers[0], w.vars[8]");
            assert_eq!(state, (3, 1, 0x78, 7));
            let (lua, log) = run(&ivy(), setup, 0x78, &["effect", "call_effect"]);
            assert_eq!(log.len(), 12);
            assert_eq!(
                eval::<(u8, i64)>(&lua, "return w.r[0], w.timers[0]"),
                (3, 1)
            );
            let (lua, _) = run(&ivy(), setup, 0x79, &[]);
            assert_eq!(eval::<u8>(&lua, "return w.r[0]"), 7);
        }

        /// Mr. X after `ticks` ticks from a hit by `weapon` (`setup` first):
        /// his `e:effect` calls' kind, row and size, `+0x220` (the SMG's
        /// callback, 0xF) and `+0x228`.
        fn mr_x(weapon: u8, setup: &str, ticks: usize) -> (Vec<String>, i64, i64) {
            let setup = format!("w.r = {{ [0] = 2, {weapon}, 0, 0 }} {setup}");
            let script = include_str!("../../games/re2/enemy/2a/enemy.lua");
            let (lua, log) = run(script, &setup, ticks, &["effect("]);
            let log = log
                .iter()
                .map(|call| {
                    call["effect(".len()..]
                        .splitn(4, ',')
                        .take(3)
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .collect();
            let (bleeding, count) = eval(&lua, "return w.vars[9] or 0, w.vars[10] or 0");
            (log, bleeding, count)
        }

        /// `FUN_0047fea0`'s 0xF case, `FUN_00480130`: a drop of the
        /// handguns' blood, and `+0x220` keeps it running each tick, the hit's
        /// too, until `+0x228` reaches 10. Its drops on 4, 7 and 10 come only
        /// while fire is held (`Key & 0x40`).
        #[test]
        fn the_smg_keeps_mr_x_bleeding_for_ten_ticks() {
            let (log, bleeding, count) = mr_x(0xF, "", 1);
            assert_eq!(log, ["0,6,4096"]);
            assert_eq!((bleeding, count), (0xF, 2));
            assert_eq!(mr_x(0xF, "", 9).1, 0xF);
            let (log, bleeding, count) = mr_x(0xF, "", 10);
            assert_eq!((log.len(), bleeding, count), (1, 0, 11));
        }

        /// With fire held the SMG's callback draws a drop on each of its
        /// counts 4, 7 and 10, by the reaction the first drop was placed by;
        /// another key held draws none.
        #[test]
        fn the_smgs_later_drops_come_while_fire_is_held() {
            let held = "function e:key() return 0x140 end";
            assert_eq!(mr_x(0xF, held, 3).0.len(), 1);
            assert_eq!(mr_x(0xF, held, 4).0.len(), 2);
            assert_eq!(mr_x(0xF, held, 7).0.len(), 3);
            let (log, bleeding, count) = mr_x(0xF, held, 10);
            assert_eq!(log, ["0,6,4096"; 4]);
            assert_eq!((bleeding, count), (0, 11));
            let aimed = "function e:key() return 0x100 end";
            assert_eq!(mr_x(0xF, aimed, 10).0.len(), 1);
        }

        /// `e:sca_touch` asks on the body's own floor unless the script names
        /// one (Mr. X's look names the player's), and takes its low five
        /// bits.
        #[test]
        fn sca_touch_asks_on_the_floor_the_script_names() {
            use super::super::touch_floor;
            assert_eq!(touch_floor(3, None), 3);
            assert_eq!(touch_floor(3, Some(2)), 2);
            assert_eq!(touch_floor(3, Some(0x22)), 2);
            assert_eq!(touch_floor(3, Some(0)), 0);
        }

        /// `FUN_0047dbf0`'s first look: a player below 71 life, in front and
        /// within 2000, is shoved (`Routine_1` 6) when `Sca_ck_info` finds a
        /// wall behind them: asked at the point `At_w + 300` past the player,
        /// on the player's floor, with mask 0x8000 and no reach.
        /// `Sca_ck_info` tests a triangle, the diamond or a circle where the
        /// running work stands, not at the point, so a record whose outline
        /// holds the point is not a wall by that alone (room 20D's circle):
        /// he goes on to the next look, the big swing below 51 life (3).
        #[test]
        fn mr_x_shoves_only_against_a_wall_sca_ck_info_counts() {
            let script = include_str!("../../games/re2/enemy/2a/enemy.lua");
            let look = |touch: bool| -> (u8, Vec<String>) {
                let setup = format!(
                    "w.r = {{ [0] = 1, 1, 1, 0 }} w.life = 20300
                     function e:player_life() return 40 end
                     function e:distance() return 1500 end
                     function e:direction_to_player() return 0x400 end
                     function e:angle() return 0x400 end
                     function e:player_pos() return 1000, 0, 2000 end
                     function e:player_at_w() return 450 end
                     function e:player_floor() return 2 end
                     function e:rotate(dir, x, z) return x, dir end
                     function e:sca_list() return {{ 1 }} end
                     function e:sca_touch(...)
                         LOG[#LOG + 1] = 'touch(' .. table.concat({{ ... }}, ',') .. ')'
                         return {touch}
                     end"
                );
                let (lua, log) = run(script, &setup, 1, &["touch("]);
                (eval(&lua, "return w.r[1]"), log)
            };
            let (routine, log) = look(false);
            assert_eq!(log, ["touch(1750,0,3024,0,32768,2)"]);
            assert_eq!(routine, 3, "an outline alone is no wall");
            assert_eq!(look(true).0, 6);
        }

        /// `FUN_00480560`, a hit that is not the one in four: he goes on with
        /// the routines the shot found him in (`+0x1fc`), all four, and from
        /// a flinch (`Routine_0` 2) back to the walk's start.
        #[test]
        fn a_hit_mr_x_shrugs_off_puts_back_the_routines_the_shot_found() {
            let script = include_str!("../../games/re2/enemy/2a/enemy.lua");
            let after = |last: &str| -> (u8, u8, u8, u8) {
                let setup = format!(
                    "w.r = {{ [0] = 2, 2, 0, 0 }} w.life = 20100 w.last = {last}
                     w.vars[12] = 4 w.vars[13] = 0
                     function e:joint() return false end"
                );
                let (lua, _) = run(script, &setup, 1, &[]);
                eval(&lua, "return w.r[0], w.r[1], w.r[2], w.r[3]")
            };
            // Standing for a script (`Routine_1` 0x11), which only waits.
            assert_eq!(after("{ [0] = 1, 0x11, 1, 3 }"), (1, 0x11, 1, 3));
            // In a flinch from behind, whatever its step.
            assert_eq!(after("{ [0] = 2, 0xFF, 0, 1 }"), (1, 1, 0, 0));
        }

        /// The SMG's later drops are placed by the `Damage_no` its first drop
        /// had (`DWORD_006895a0`), not by what `FUN_00480370` has written
        /// over it since, which is back in place after each. He was shot
        /// standing for a script, so the hit leaves him waiting there.
        #[test]
        fn the_smgs_later_drops_keep_the_hits_height() {
            let script = include_str!("../../games/re2/enemy/2a/enemy.lua");
            let setup = "w.r = { [0] = 2, 0xF, 0, 0 } w.life = 20100 w.damage_no = 5
                         w.draws = { 1, 1 } w.vars[12] = 4 w.vars[13] = 0
                         w.last = { [0] = 1, 0x11, 1, 0 }
                         function e:cdir_player() return false end
                         function e:key() return 0x40 end
                         function e:joint() return false end";
            let (lua, log) = run(script, setup, 4, &["effect("]);
            assert_eq!(log, ["effect(0,6,4096,16384,8,200,-300,-100)"; 2]);
            assert_eq!(eval::<u8>(&lua, "return w.damage_no"), 4);
        }

        /// `FUN_00480010` places a hit's blood by `Damage_no` (`+0x1d2`), which
        /// `Weapon_at_ck` wrote as the band times 3 plus the height's third:
        /// the third picks six of the table's points, on the back half when
        /// the player faces as he does. `FUN_00480370` then writes how he
        /// takes the hit over it: 4, a hit that is not the one in four.
        #[test]
        fn mr_xs_blood_is_placed_by_the_hits_height() {
            let script = include_str!("../../games/re2/enemy/2a/enemy.lua");
            let hit = |damage_no: u8, behind: bool| -> (Vec<String>, u8) {
                let setup = format!(
                    "w.r = {{ [0] = 2, 2, 0, 0 }} w.life = 20100 w.damage_no = {damage_no}
                     w.draws = {{ 1, 0 }} w.vars[12] = 4 w.vars[13] = 0
                     function e:cdir_player() return {behind} end"
                );
                let (lua, log) = run(script, &setup, 1, &["effect("]);
                (log, eval(&lua, "return w.damage_no"))
            };
            // The low, middle and high thirds of the front, by the second
            // point of each (`Rnd` draws 1).
            assert_eq!(hit(0, false).0, ["effect(0,6,4096,16384,0,200,600,300)"]);
            assert_eq!(hit(1, false).0, ["effect(0,6,4096,16384,0,200,200,-100)"]);
            assert_eq!(hit(2, false).0, ["effect(0,6,4096,16384,8,200,-300,-100)"]);
            // The band doesn't move it, and the back half is 18 points on.
            assert_eq!(hit(7, false).0, hit(1, false).0);
            assert_eq!(hit(1, true).0, ["effect(0,6,4096,18500,8,-300,0,200)"]);
            assert_eq!(hit(5, false).1, 4);
        }

        /// `FUN_0047fea0`'s 0xA case, `FUN_00480220`: seven flames of kind 5's
        /// row 4 on `DAT_00529420`'s parts, turned as he is, with no `Rnd`
        /// draw and no callback.
        #[test]
        fn the_flame_rounds_set_seven_flames_on_mr_x() {
            let setup = "w.r = { [0] = 2, 0xA, 0, 0 } w.life = 20100
                         function e:angle() return 0x9000 end";
            let script = include_str!("../../games/re2/enemy/2a/enemy.lua");
            let (lua, log) = run(script, setup, 1, &["effect("]);
            assert_eq!(
                log,
                [
                    "effect(5,4,6834,-28672,8,330,100,200)",
                    "effect(5,4,5734,-28672,8,290,-300,-300)",
                    "effect(5,4,6476,-28672,2,300,0,0)",
                    "effect(5,4,6476,-28672,2,-400,0,0)",
                    "effect(5,4,6476,-28672,6,-300,-400,0)",
                    "effect(5,4,6476,-28672,5,300,-100,0)",
                    "effect(5,4,5256,-28672,13,100,100,0)",
                ]
            );
            let state: (i64, i64, i64) =
                eval(&lua, "return w.vars[9] or 0, w.vars[10] or 0, w.drawn");
            assert_eq!(state, (0, 0, 0));
        }

        /// Mr. X's stub for a blow: the clip on `frame`, his hand and the
        /// player at the same place, and the player standing free.
        fn mr_x_blow(one: u8, frame: u8, hard: bool) -> Vec<String> {
            let setup = format!(
                "w.r = {{ [0] = 1, {one}, 0, 0 }} w.hard = {hard}
                 function e:move_cnt() return {frame} end
                 function e:hand() return 0, 0, 0 end
                 function e:pos() return 0, 0, 0 end
                 function e:player_pos() return 0, 0, 0 end
                 function e:player_old() return 0, 0 end
                 function e:joint() return false end"
            );
            let script = include_str!("../../games/re2/enemy/2a/enemy.lua");
            run(script, &setup, 1, &["pl_life_down"]).1
        }

        /// `FUN_0047e870`: the shove's hit draws `Esp_call(0x2400)` at his
        /// hand and `Esp_call(0x2b00)` 100 under it.
        #[test]
        fn mr_xs_shove_draws_its_second_effect_100_under_the_first() {
            let setup = "w.r = { [0] = 1, 6, 0, 0 }
                 function e:move_cnt() return 0x30 end
                 function e:hand() return 0, -2000, 0 end
                 function e:pos() return 0, 0, 0 end
                 function e:player_pos() return 0, 0, 0 end
                 function e:player_old() return 0, 0 end
                 function e:joint() return false end";
            let script = include_str!("../../games/re2/enemy/2a/enemy.lua");
            let log = run(script, setup, 1, &["call_effect"]).1;
            assert_eq!(
                log,
                [
                    "call_effect(0,0,9216,0,0,-2000,0)",
                    "call_effect(0,0,11008,0,0,-1900,0)"
                ]
            );
        }

        /// What each of Mr. X's blows takes: `Routine_1` 3 to 8 at a frame
        /// that hits. HARD (`hard_mode`) raises all but the right hand's
        /// swing (`Routine_1` 4, `0x47e568`), which takes less.
        #[test]
        fn hard_mode_changes_what_mr_xs_blows_take() {
            let blows = [
                (3, 0x38, 0x32, 0x50),
                (4, 5, 0x1E, 0x14),
                (5, 5, 0x14, 0x1E),
                (6, 0x30, 0x28, 0x3C),
                (7, 0xE, 10, 0x14),
                (8, 0x15, 0x1E, 0x28),
            ];
            for (one, frame, normal, hard) in blows {
                assert_eq!(
                    mr_x_blow(one, frame, false),
                    [format!("pl_life_down({normal})")],
                    "Routine_1 {one}"
                );
                assert_eq!(
                    mr_x_blow(one, frame, true),
                    [format!("pl_life_down({hard})")],
                    "Routine_1 {one} on HARD"
                );
            }
        }

        /// `MrX_init`: HARD adds 0x96 to the life, the room's too, and
        /// `FUN_0047dbf0` starts the big swing on a player with under 0x51
        /// life whatever they are doing, where NORMAL waits for under 0x33
        /// and a player not already hit.
        #[test]
        fn hard_mode_gives_mr_x_more_life_and_an_earlier_big_swing() {
            let script = include_str!("../../games/re2/enemy/2a/enemy.lua");
            let life = |hard: bool, room: u16| -> i64 {
                let setup = format!(
                    "w.hard = {hard}
                     function e:easy() return false end
                     function e:room_code() return {room} end"
                );
                eval(&run(script, &setup, 1, &[]).0, "return w.life")
            };
            assert_eq!(life(false, 0), 0x4F1A);
            assert_eq!(life(true, 0), 0x4F1A + 0x96);
            assert_eq!(life(false, 0x20D), 20300);
            assert_eq!(life(true, 0x20D), 20450);
            let looked = |hard: bool| -> (u8, u8) {
                let setup = format!(
                    "w.r = {{ [0] = 1, 1, 0, 0 }} w.hard = {hard}
                     function e:player_life() return 0x48 end
                     function e:pl_damage_cnt() return 5 end
                     function e:pos() return 0, 0, 0 end
                     function e:player_pos() return 0, 0, 0 end
                     function e:hit_side() return nil end
                     function e:joint() return false end"
                );
                eval(&run(script, &setup, 1, &[]).0, "return w.r[0], w.r[1]")
            };
            assert_eq!(looked(false), (1, 1));
            assert_eq!(looked(true), (1, 3));
        }

        /// `FUN_0047fac0`, `Routine_1` 0x11 (`Type` 7, room 612): its first
        /// tick raises `Attribute`'s 0x80 (var 23) and `Be_flg`'s 8, and it
        /// waits for the script's `Sce_free0`.
        #[test]
        fn mr_x_standing_for_a_script_raises_attribute_0x80() {
            let script = include_str!("../../games/re2/enemy/2a/enemy.lua");
            let setup = "w.r = { [0] = 1, 0x11, 0, 0 } function e:joint() return false end";
            let (lua, _) = run(script, setup, 3, &[]);
            let state: (i64, i64, u8) = eval(&lua, "return w.vars[23], w.be, w.r[2]");
            assert_eq!(state, (0x80, 8, 1));
        }

        /// A hit while the SMG's callback runs sets `+0x228` back to 0, and
        /// the callback then draws its first drop again.
        #[test]
        fn a_hit_during_the_smgs_bleed_starts_it_again() {
            let (log, bleeding, count) = mr_x(2, "w.vars[9] = 0xF w.vars[10] = 5", 1);
            assert_eq!(log.len(), 2);
            assert_eq!((bleeding, count), (0xF, 1));
        }

        /// The flame's case: five of kind 5's row 4 at 0x1600, and no
        /// callback.
        #[test]
        fn the_flame_draws_mr_xs_kind_5_blood() {
            let (log, bleeding, count) = mr_x(0x10, "", 1);
            assert_eq!(log, ["5,4,5632"; 5]);
            assert_eq!((bleeding, count), (0, 0));
        }

        /// Room 205's body after a tick of `Routine_0` `zero` by `weapon`
        /// with `Damage_no` `damage_no` and `Rnd` `draw`: its routines,
        /// `Damage_cnt`'s 0x80, its life, and its effects and sounds.
        fn wall_body(
            zero: u8,
            weapon: u8,
            damage_no: u8,
            kind: u16,
            draw: u8,
        ) -> (Vec<u8>, i64, i64, Vec<String>) {
            let setup = format!(
                "w.r = {{ [0] = {zero}, {weapon}, 0, 0 }} w.damage_no = {damage_no}
                 w.draws = {{ {draw} }} w.life = -5
                 function e:kind() return {kind} end
                 function e:damage_cnt() return w.dc or 0 end
                 function e:set_damage_cnt(v) w.dc = v end"
            );
            let script = include_str!("../../games/re2/enemy/2d/enemy.lua");
            let (lua, log) = run(script, &setup, 1, &["effect", "sound"]);
            let (r0, r1, r2, r3, dc, life) = eval(
                &lua,
                "return w.r[0], w.r[1], w.r[2], w.r[3], w.dc or 0, w.life",
            );
            (vec![r0, r1, r2, r3], dc, life, log)
        }

        /// `FUN_004848b0` and `FUN_00484910`: every weapon's hit and death
        /// send the body back into the wall (`0x501`), the death with blood
        /// at its kind's first part and its life back to 250; `Rnd`'s low bit
        /// picks sound 3 or 2. `Damage_no` 2's cells are 0.
        #[test]
        fn room_205s_bodies_take_the_smg_and_the_flame_as_any_hit() {
            for weapon in [2, 0xF, 0x10] {
                let hurt = wall_body(2, weapon, 0, 0, 0);
                assert_eq!(
                    hurt,
                    (vec![1, 5, 0, 0], 0x80, -5, vec!["sound(3)".to_string()])
                );
                let died = wall_body(3, weapon, 1, 1, 1);
                assert_eq!(
                    died,
                    (
                        vec![1, 5, 0, 0],
                        0x80,
                        250,
                        vec![
                            "effect(0,2,4096,0,8,0,0,0)".to_string(),
                            "sound(2)".to_string()
                        ]
                    )
                );
            }
            assert_eq!(wall_body(2, 0x10, 2, 0, 0).0, [2, 0x10, 0, 0]);
            assert_eq!(wall_body(3, 0x10, 5, 0, 0).2, -5);
        }
    }

    /// The sub-machine gun's (0xF) and the flamethrower's (0x10) hits on G1, G2 and G3.
    mod smg_flame_birkin {
        // SMG_FLAME_BIRKIN_TESTS

        /// One tick of `script` with `Routine_0` `zero` and `Routine_1`
        /// `weapon`, `Damage_no` 1 and the vars `vars` (a Lua table's
        /// fields): `(e:effect calls as kind, row, size, part, x;
        /// e:call_effect calls as kind, row, size, x; Rnd draws)`.
        pub(super) fn birkin_tick(
            script: &str,
            zero: u8,
            weapon: u8,
            damage_no: u8,
            vars: &str,
        ) -> (Vec<Vec<i64>>, Vec<Vec<i64>>, i64) {
            let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
            lua.globals().set("ZERO", zero).unwrap();
            lua.globals().set("WEAPON", weapon).unwrap();
            lua.globals().set("DAMAGE_NO", damage_no).unwrap();
            lua.load(format!(
                "local w = {{ r = {{ [0] = ZERO, WEAPON, 0, 0 }}, vars = {{ {vars} }}, drawn = 0 }}
                 E = {{}}
                 C = {{}}
                 local e = setmetatable({{}}, {{ __index = function() return function() return 0 end end }})
                 function e:routine(i) return w.r[i] end
                 function e:set_routine(i, v) w.r[i] = v end
                 function e:routines(a, b, c, d) w.r = {{ [0] = a, b, c, d }} end
                 function e:var(i) return w.vars[i] or 0 end
                 function e:set_var(i, v) w.vars[i] = v end
                 function e:rnd() w.drawn = w.drawn + 1 return 1 end
                 function e:damage_no() return DAMAGE_NO end
                 function e:easy() return false end
                 function e:angle() return 0x123 end
                 function e:pos() return 0, 0, 0 end
                 function e:rot_apply() return 0, 0, 0 end
                 function e:speed() return 0, 0, 0 end
                 function e:drawn_part_point(part) return part * 10, 0, 0 end
                 function e:effect(kind, row, size, dir, part, x, y, z)
                     E[#E + 1] = {{ kind, row, size, part, x }}
                 end
                 function e:call_effect(kind, row, size, dir, x, y, z)
                     C[#C + 1] = {{ kind, row, size, x }}
                 end
                 {script}
                 update(e)
                 DRAWN = w.drawn"
            ))
            .exec()
            .unwrap();
            let g = lua.globals();
            (
                g.get("E").unwrap(),
                g.get("C").unwrap(),
                g.get("DRAWN").unwrap(),
            )
        }

        /// G1's hit (`FUN_0048dc70`) with the flamethrower: no drops of its
        /// own, but `FUN_0048e060`'s four bloods of kind 5, row 4 at parts
        /// 2, 0, 5 and 15, each `Rnd * 4` over its size, once in 0x2d ticks
        /// (`+0x22c`, var 5). Its death (`FUN_0048f050`, shot again once
        /// dead) bleeds so whatever `+0x22c` holds.
        #[test]
        fn g1_bleeds_at_four_parts_from_a_flame() {
            let script = include_str!("../../games/re2/enemy/30/enemy.lua");
            // `FLAGS` 0x80 (var 3): mid flinch, so the hit goes on with it.
            let (effects, drops, drawn) = birkin_tick(script, 2, 0x10, 1, "[3] = 0x80, [5] = 1");
            assert_eq!(
                effects,
                [
                    vec![5, 4, 0x17D0 + 4, 2, 0],
                    vec![5, 4, 0x1FA0 + 4, 0, 0],
                    vec![5, 4, 0x1000 + 4, 5, 0],
                    vec![5, 4, 0x1000 + 4, 15, 0],
                ]
            );
            assert!(drops.is_empty());
            // `+0x22c` 2 counts down to 1 this tick: no blood, four fewer draws.
            let (held, _, held_drawn) = birkin_tick(script, 2, 0x10, 1, "[3] = 0x80, [5] = 2");
            assert!(held.is_empty());
            assert_eq!(drawn - held_drawn, 4);
            // The SMG adds no flame blood: the hit's own two drops.
            let (smg, smg_drops, _) = birkin_tick(script, 2, crate::player2::SMG, 1, "[3] = 0x80");
            assert!(smg.is_empty());
            assert_eq!(smg_drops.len(), 2);
            // Dead (`FLAGS` 0x10) and shot again, `+0x22c` still counting.
            let (dead, dead_drops, _) = birkin_tick(script, 3, 0x10, 1, "[3] = 0x10, [5] = 9");
            assert_eq!(dead.len(), 4);
            assert!(dead_drops.is_empty());
        }

        /// G2's hit (`FUN_00494440`) with the flamethrower: no drops of its
        /// own, and `FUN_00494940`'s seven bloods once in 0x2d ticks
        /// (`+0x22e`, var 11). Its death (`FUN_00495bc0`) bleeds so at
        /// every flame, even while `FLAGS` lacks 0x100 and it only goes on
        /// with 10 life.
        #[test]
        fn g2_bleeds_at_seven_parts_from_a_flame() {
            let script = include_str!("../../games/re2/enemy/31/enemy.lua");
            // `FLAGS` 0x200 (var 4): mid flinch, so the hit goes on with it.
            let (effects, drops, drawn) = birkin_tick(script, 2, 0x10, 1, "[4] = 0x200, [11] = 1");
            assert_eq!(
                effects,
                [
                    vec![5, 4, 0x3AF8 + 4, 2, 0],
                    vec![5, 4, 0x2770 + 4, 0, 0],
                    vec![5, 4, 0x1000 + 4, 5, 0],
                    vec![5, 4, 0x1FA0 + 4, 15, 0],
                    vec![5, 4, 0x17D0 + 4, 13, 0],
                    vec![5, 4, 0x1000 + 4, 10, 0],
                    vec![4, 0xF, 0x17D0 + 4, 3, 0],
                ]
            );
            assert!(drops.is_empty());
            let (held, _, held_drawn) = birkin_tick(script, 2, 0x10, 1, "[4] = 0x200, [11] = 2");
            assert!(held.is_empty());
            assert_eq!(drawn - held_drawn, 7);
            let (smg, smg_drops, _) = birkin_tick(script, 2, crate::player2::SMG, 1, "[4] = 0x200");
            assert!(smg.is_empty());
            assert_eq!(smg_drops.len(), 4);
            let (dead, dead_drops, _) = birkin_tick(script, 3, 0x10, 1, "[11] = 9");
            assert_eq!(dead.len(), 7);
            assert!(dead_drops.is_empty());
        }

        /// G3's hit (`FUN_00499260`) with the SMG: `DWORD_0052a77c`'s
        /// `FUN_00499570`, one blood of `BYTE_0052a5c3`'s kind 1 (kind 0,
        /// row 1, 0x2000 at the part's point) at `BYTE_0052a5dc[Damage_no %
        /// 3 * 4 + (Rnd & 3)]`, then the hit's own two at `HIT_PART`.
        #[test]
        fn g3_bleeds_at_a_spot_from_the_smg() {
            let script = &super::with_spurt(include_str!("../../games/re2/enemy/33/enemy.lua"));
            let smg = |damage_no: u8| birkin_tick(script, 2, crate::player2::SMG, damage_no, "");
            // `Rnd` 1 picks index 1, 5 and 9 (past the spray's eight):
            // parts 25, 4 and 3.
            for (damage_no, part) in [(0, 25), (1, 4), (2, 3)] {
                let (effects, drops, drawn) = smg(damage_no);
                assert!(effects.is_empty());
                assert_eq!(drops.len(), 3);
                assert_eq!(drops[0], [0, 1, 0x2000, part * 10]);
                assert_eq!(drawn, 1);
            }
        }
    }

    /// The spark shot's (0xE) hits on the alligator, the giant spider, Mr. X,
    /// the ivy and G1 to G3.
    /// G2 over room 500's cable car (`Type` 2): `funcs_49091B` and
    /// `funcs_490932`.
    mod g2_roof {
        /// The enemy API as far as the roof routines use it: `w` is the work
        /// and `LOG` the calls.
        const STUB: &str = r#"
            -- A stub of the enemy API for G2's roof routines: `w` is the work, `LOG` the calls.
            w = { r = { [0] = 1, 0, 0, 0 }, vars = {}, t = { [0] = 0, 0, 0, 0 }, kind = 2, life = 5000, free = 0, pos = { 0, -5000, 0 },
                  angle = 0, dc = 0, unseen = 0, cnt = 0, seq = 0, claws = { 0, 0, 0 }, pl = { 0, 0, 0 }, pl_dc = 0, pl_life = 200,
                  drawn = 0, be = 0, room = 0x500, joint_end = false }
            LOG = {}
            local function log(s) LOG[#LOG + 1] = s end
            e = setmetatable({}, { __index = function() return function() return 0 end end })
            function e:routine(i) return w.r[i] end
            function e:set_routine(i, v) w.r[i] = v end
            function e:routines(a, b, c, d) w.r = { [0] = a, b, c, d } end
            function e:var(i) return w.vars[i] or 0 end
            function e:set_var(i, v) w.vars[i] = v end
            function e:timer(i) return w.t[i] end
            function e:set_timer(i, v) w.t[i] = v end
            function e:kind() return w.kind end
            function e:set_kind(v) w.kind = v end
            function e:life() return w.life end
            function e:set_life(v) w.life = v end
            function e:be_flg() return w.be end
            function e:set_be_flg(v) w.be = v end
            function e:easy() return false end
            function e:hard_mode() return w.hard or false end
            function e:rnd() w.drawn = w.drawn + 1 return (w.rnds or {})[w.drawn] or 1 end
            function e:sce_free(i) return w.free end
            function e:set_sce_free(i, v) w.free = v end
            function e:pos() return w.pos[1], w.pos[2], w.pos[3] end
            function e:set_pos(x, y, z) w.pos = { x, y, z } end
            function e:add_pos(x, y, z) w.pos = { w.pos[1] + x, w.pos[2] + y, w.pos[3] + z } end
            function e:angle() return w.angle end
            function e:set_angle(v) w.angle = v & 0xFFFF end
            function e:goto_player(rate) log("goto_player(" .. rate .. ") at " .. w.angle) end
            function e:damage_cnt() return w.dc end
            function e:set_damage_cnt(v) w.dc = v end
            function e:clip(no, cnt, hokan) w.clip = no w.cnt = cnt w.hokan = hokan log("clip(" .. no .. ")") end
            function e:joint(rate) w.cnt = w.cnt + 1 return w.joint_end end
            function e:joint_bank(bank, rate)
                log("joint_bank(" .. bank .. "," .. rate .. ")")
                w.cnt = w.cnt + 1
                return w.joint_end
            end
            function e:speed_x() return w.spd_x or 0 end
            function e:set_speed_x(v) w.spd_x = v end
            function e:set_speed_z(v) w.spd_z = v end
            function e:add_speed_xz() w.pos[1] = w.pos[1] + (w.spd_x or 0) end
            function e:move_cnt() return w.cnt end
            function e:now_seq() return w.seq end
            function e:sound(n) log("sound(" .. n .. ")") end
            function e:set_part_rgb(part, rgb) log(string.format("set_part_rgb(%d,%x)", part, rgb)) end
            function e:unseen_parts() return w.unseen end
            function e:set_unseen_parts(v) w.unseen = v end
            function e:room_code() return w.room end
            function e:part_point(part, x, y, z) return w.claws[1] + x, w.claws[2] + y, w.claws[3] + z end
            function e:drawn_part_point(part, x, y, z) return 0, 0, 0 end
            function e:rot_apply() return 0, 0, 0 end
            function e:speed() return 0, 0, 0 end
            function e:player_pos() return w.pl[1], w.pl[2], w.pl[3] end
            function e:hypot(x, z)
                local n, r = x * x + z * z, 0
                while (r + 1) * (r + 1) <= n do r = r + 1 end
                return r
            end
            function e:pl_damage_cnt() return w.pl_dc end
            function e:pl_set_damage_cnt(v) w.pl_dc = v end
            function e:pl_life_down(n, flag)
                w.pl_life = w.pl_life - n
                log("pl_life_down(" .. n .. ")")
                return w.pl_life < 0 and 2 or 0
            end
            function e:pl_set_routine(a, b, c, d) log("pl_set_routine(" .. a .. "," .. b .. ")") end
            function e:pl_set_sub1() log("pl_set_sub1") end
            function e:pose_part(part, ...) log("pose_part(" .. table.concat({ part, ... }, ",") .. ")") end
            function e:set_shadow(half) w.shadow = half end
            function e:effect(kind, row, size, dir, part, x, y, z)
                log(string.format("effect(%d,%d,%x,%d)", kind, row, size, part))
            end
            function e:player_part_effect(kind, row, size, dir, part, x, y, z)
                log(string.format("player_part_effect(%d,%d,%x,%d)", kind, row, size, part))
            end
        "#;

        /// The script on [`STUB`], then `code`, whose value comes back.
        fn roof<T: mlua::FromLuaMulti>(code: &str) -> T {
            let (lua, _budget) = crate::lua::new_sandboxed_state().unwrap();
            lua.load(STUB).exec().unwrap();
            lua.load(include_str!("../../games/re2/enemy/31/enemy.lua"))
                .exec()
                .unwrap();
            lua.load(code).eval().unwrap()
        }

        /// `FUN_004903f0`'s end: the scene types start with every part's
        /// `Be_flg` 0x4000 (posed, not drawn), no shadow (`pKage_work`'s
        /// `Be_flg` 0) and 5000 life, `Type` 2 above the roof on its wait
        /// (`Routine_2` 3, `Timer0` 0x3C) and `Type` 3 in routine 9.
        #[test]
        fn the_scene_types_start_with_every_part_unseen() {
            let (r1, r2, timer, life, unseen, shadow): (u8, u8, i64, i64, u32, i64) = roof(
                "w.r = { [0] = 0, 0, 0, 0 } w.kind = 2 update(e)
                 return w.r[1], w.r[2], w.t[0], w.life, w.unseen, w.shadow",
            );
            assert_eq!((r1, r2, timer, life, unseen), (0, 3, 0x3C, 5000, 0x3FFFF));
            assert_eq!(shadow, 0);
            let (r1, r2, life, unseen, shadow): (u8, u8, i64, u32, i64) = roof(
                "w.r = { [0] = 0, 0, 0, 0 } w.kind = 3 update(e)
                 return w.r[1], w.r[2], w.life, w.unseen, w.shadow",
            );
            assert_eq!((r1, r2, life, unseen, shadow), (9, 0, 5000, 0x3FFFF, 0));
        }

        /// `funcs_4908D2`'s routine 9 (`0x494140`), room 505's arm: it waits
        /// unseen and still for `Sce_free0`'s bit 0 with the arm's colours
        /// set, then plays the room's clip 0, showing part 4 on frame 0x11,
        /// part 5 on 0xe and the claws on 0xb, and past frame 10 goes 0x46 a
        /// tick faster.
        #[test]
        fn the_trains_arm_waits_for_the_script_and_comes_in_on_the_rooms_clip() {
            let start = "w.kind = 3 w.r = { [0] = 1, 9, 0, 0 } w.unseen = 0x3FFFF";
            let (sub, log, work): (u8, String, Vec<i64>) = roof(&format!(
                "{start} w.spd_x = 5 w.spd_z = 7 w.cnt = 3 w.free = 2 update(e)
                 return w.r[2], table.concat(LOG, ' '), {{ w.t[1], w.spd_x, w.spd_z, w.clip, w.cnt, w.hokan }}"
            ));
            assert_eq!(sub, 0, "bit 0 is the script's word, and 2 hasn't it");
            assert_eq!(log, "clip(0) set_part_rgb(4,404040) set_part_rgb(5,606060)");
            assert_eq!(work, [5, 0, 0, 0, 0, 7], "`Timer1`, the speeds, the clip");
            let (sub, unseen, x, speed, log): (u8, Vec<u32>, i64, i64, String) = roof(&format!(
                "{start} w.free = 3 update(e) LOG = {{}}
                 local unseen = {{}}
                 for _, cnt in ipairs({{ 0, 0xB, 0xE, 0x11 }}) do
                     w.cnt = cnt update(e) unseen[#unseen + 1] = w.unseen
                 end
                 return w.r[2], unseen, w.pos[1], w.spd_x, LOG[1]"
            ));
            assert_eq!(sub, 1);
            assert_eq!(log, "joint_bank(2,512)");
            let all = 0x3FFFF;
            assert_eq!(
                unseen,
                [all, all & !0x1C0, all & !0x1E0, all & !0x1F0],
                "the claws, part 5, part 4"
            );
            // Frames 0xc, 0xf and 0x12 are past 10: three steps faster, and
            // the first two of them moved it.
            assert_eq!((speed, x), (3 * 0x46, 0x46 + 2 * 0x46));
            // The frame the clip's step leaves is the one tested: 10 isn't
            // past 10, 11 is.
            let speeds: Vec<i64> = roof(&format!(
                "{start} w.r[2] = 1 w.cnt = 9 w.spd_x = 0 update(e) local at_ten = w.spd_x
                 update(e) return {{ at_ten, w.spd_x }}"
            ));
            assert_eq!(speeds, [0, 0x46]);
            // The clip's end: it still moves that tick, on the room's clip 1
            // from its start, whose frame 0 isn't past 10.
            let (sub, work): (u8, Vec<i64>) = roof(&format!(
                "{start} w.r[2] = 1 w.cnt = 0x14 w.spd_x = 0x200 w.pos = {{ 0, 0, 0 }} w.t[1] = 0
                 w.joint_end = true update(e)
                 return w.r[2], {{ w.clip, w.cnt, w.hokan, w.t[0], w.t[1], w.pos[1], w.spd_x }}"
            ));
            assert_eq!(sub, 2);
            assert_eq!(work, [1, 0, 7, 10, 5, 0x200, 0x200]);
        }

        /// The swipe's clang (`0x490d50`'s end) shakes the screen: each tick
        /// `fg_status`'s 8 goes down, and up again while `Timer1` counts. The
        /// change (`0x492390`) takes it down as it starts.
        #[test]
        fn the_claws_clang_shakes_the_screen_while_it_counts() {
            let any = "setmetatable(e, { __index = function() return function() return 0 end end })
                 local status = {}
                 function e:clear_status(bits) w.status = (w.status or 0) & ~bits end
                 function e:set_status(bits) w.status = (w.status or 0) | bits end";
            let shakes: Vec<i64> = roof(&format!(
                "{any} w.kind = 0 w.r = {{ [0] = 1, 2, 1, 0 }} w.t[1] = 2 w.status = 0x108
                 for _ = 1, 3 do update(e) status[#status + 1] = w.status end
                 return status"
            ));
            assert_eq!(shakes, [0x108, 0x108, 0x100]);
            let change: i64 = roof(&format!(
                "{any} w.kind = 0 w.r = {{ [0] = 1, 6, 0, 0 }} w.status = 0x108 update(e)
                 return w.status"
            ));
            assert_eq!(change, 0x100);
        }

        /// A strike on a wall (`0x490d50`): the claws' `Workm` goes to the point
        /// 1000 along them that it checked, on this tick's pose, and the four
        /// sparks start on that. A hit's blood starts on this tick's pose too.
        #[test]
        fn the_claws_sparks_and_blood_start_on_this_ticks_pose() {
            let log: String = roof(
                "w.kind = 0 w.r = { [0] = 1, 2, 1, 0 } w.seq = 0x10000 w.t[2] = 1
                 local struck
                 function e:sca_struck(...) struck = table.concat({ ... }, ',') return true end
                 function e:hokan() return 0 end
                 function e:distance() return 5000 end
                 function e:hypot() return 5000 end
                 function e:clear_status() end
                 function e:set_status() end
                 function e:player_root_point() end
                 update(e)
                 LOG[#LOG + 1] = struck
                 return table.concat(LOG, ' ')",
            );
            let sparks = ["effect(1,6,1fa0,6)"; 4].join(" ");
            let want = format!(
                "pose_part(6,0,1000,0) {sparks} sound(7) pose_part(6) effect(0,0,1004,6) \
                 player_part_effect(0,0,1004,0) 0,1000,0,600,32768"
            );
            assert!(log.ends_with(&want), "{log}");
        }

        /// The shaking: 11 ticks, each `Rnd` twice, the first for x and the
        /// second for z, 0x10 less the draw's low five bits. The last of
        /// them stops it and turns it back.
        #[test]
        fn the_trains_arm_shakes_for_eleven_ticks() {
            let (places, end): (Vec<Vec<i64>>, Vec<i64>) = roof(
                "w.kind = 3 w.r = { [0] = 1, 9, 2, 0 } w.t[0] = 10 w.spd_x = 0x200 w.pos = { 0, 0, 0 }
                 w.rnds = { 3, 0x1F, 0x25, 0 }
                 local places = {}
                 for _ = 1, 2 do update(e) places[#places + 1] = { w.pos[1], w.pos[2], w.pos[3] } end
                 for _ = 3, 10 do update(e) end
                 local shaking, before = w.r[2], w.pos[1]
                 update(e)
                 return places, { shaking, w.r[2], w.t[0], w.spd_x, w.drawn, w.pos[1] - before }",
            );
            assert_eq!(places, [[13, 0, -15], [13 + 11, 0, -15 + 16]]);
            // The stub's later draws are 1: 15 in x on the last tick too.
            assert_eq!(end, [2, 3, -1, 0, 22, 15]);
        }

        /// The room's clip 1 takes it back out from a stop, 4 a tick faster
        /// each tick, the tick's move made with the speed it began with.
        /// Parts 4 and 5 go unseen on frames 0x19 and 0x1e. The clip's end
        /// is one more such tick, and the claws go unseen on the next, where
        /// it waits for the script again.
        #[test]
        fn the_trains_arm_goes_back_out_on_the_rooms_clip() {
            let (rows, log): (Vec<Vec<i64>>, String) = roof(
                "w.kind = 3 w.r = { [0] = 1, 9, 3, 0 } w.unseen = 0x3FE0F w.pos = { 0, 0, 0 } w.spd_x = 0
                 w.clip = 9
                 local rows = {}
                 local function row()
                     rows[#rows + 1] = { w.r[2], w.pos[1], w.spd_x, w.unseen, w.clip, w.cnt, w.hokan or -1 }
                 end
                 for _, cnt in ipairs({ 0, 0x18, 0x1D }) do w.cnt = cnt update(e) row() end
                 w.cnt = 0x27 w.joint_end = true update(e) w.joint_end = false row()
                 update(e) row()
                 return rows, table.concat(LOG, ' ')",
            );
            assert_eq!(
                rows,
                [
                    [3, 0, -4, 0x3FE0F, 9, 1, -1],
                    [3, -4, -8, 0x3FE1F, 9, 0x19, -1],
                    [3, -12, -12, 0x3FE3F, 9, 0x1E, -1],
                    [4, -24, -16, 0x3FE3F, 1, 0, 7],
                    [0, -24, -16, 0x3FFFF, 1, 0, 7],
                ]
            );
            let played = ["joint_bank(2,512)"; 4].join(" ");
            assert_eq!(log, format!("{played} clip(1)"));
        }

        /// `FUN_00492820`: the script's `Sce_free0` 0x10 sends the claw to
        /// the roof place its low bits name (`WORD_0052a518`), and the strike
        /// (`FUN_004929a0`) starts the same tick: clip 0x10, sound 3, the
        /// arm's colours, and its turn away from the player. The arm's parts
        /// show from frame 4, and it comes down 300 a tick on frames 5 to 9.
        #[test]
        fn the_claw_goes_to_the_place_the_script_names_and_comes_down() {
            let (r, x, z, log, unseen, shown, y): (Vec<u8>, i64, i64, String, u32, u32, i64) = roof(
                "w.r = { [0] = 1, 0, 1, 0 } w.unseen = 0x3FFFF w.free = 0x12 update(e)
                 local r, log, unseen = { w.r[1], w.r[2] }, table.concat(LOG, ' '), w.unseen
                 w.cnt = 3 update(e)
                 local shown = w.unseen
                 for cnt = 4, 9 do w.cnt = cnt update(e) end
                 return r, w.pos[1], w.pos[3], log, unseen, shown, w.pos[2]",
            );
            assert_eq!(r, [1, 1]);
            assert_eq!((x, z), (-16020, -23040));
            assert_eq!(
                log,
                "clip(16) sound(3) set_part_rgb(4,404040) set_part_rgb(5,606060) goto_player(128) at 63488"
            );
            assert_eq!((unseen, shown), (0x3FFFF, 0x3FFFF & !0x1F0));
            assert_eq!(y, -5000 + 5 * 300, "frames 5 to 9");
        }

        /// The hit of `FUN_004929a0`'s routine 1: on the clip's hit frames a
        /// player within 800 of the claws loses 5 and 5 more and staggers;
        /// then five ticks of blood, each `FUN_00490060`'s pose written to the
        /// claws' `Workm` before the `Esp_call` on it, one more on the
        /// player's part 8, and eight `Rnd`s. A player still reeling isn't
        /// hit, nor one 800 away.
        #[test]
        fn the_claws_hit_takes_life_and_bleeds_from_this_ticks_pose() {
            let hit =
                "w.r = { [0] = 1, 1, 1, 0 } w.cnt = 9 w.seq = 0x10000 w.claws = { 100, -2400, 0 }";
            let (log, timer, drawn, life): (String, i64, i64, i64) = roof(&format!(
                "{hit} w.pl = {{ 899, 0, 0 }} update(e)
                 return table.concat(LOG, ' '), w.t[2], w.drawn, w.pl_life"
            ));
            assert_eq!(
                log,
                "goto_player(128) at 63488 pl_life_down(5) pl_life_down(5) pl_set_routine(2,2) sound(2) \
                 pose_part(6) effect(0,0,c1c,6) player_part_effect(0,0,1004,8)"
            );
            assert_eq!((timer, drawn, life), (4, 8, 190));
            let (ticks, drawn): (i64, i64) = roof(&format!(
                "{hit} w.pl = {{ 899, 0, 0 }} update(e) w.seq = 0
                 local ticks = 1
                 while w.t[2] ~= 0 do update(e) ticks = ticks + 1 end
                 update(e)
                 return ticks, w.drawn"
            ));
            assert_eq!((ticks, drawn), (5, 40));
            for miss in ["w.pl = { 900, 0, 0 }", "w.pl = { 899, 0, 0 } w.pl_dc = 1"] {
                let life: i64 = roof(&format!("{hit} {miss} update(e) return w.pl_life"));
                assert_eq!(life, 200, "{miss}");
            }
            let hard: i64 = roof(&format!(
                "{hit} w.pl = {{ 899, 0, 0 }} w.hard = true update(e) return w.pl_life"
            ));
            assert_eq!(hard, 185);
        }

        /// The hold on clip 0x12 (`Routine_2` 3) draws back toward the player
        /// on frames 0x15 to 0x21 and hits within 500 for 5 and 2. A shot
        /// sends the arm up at once on clip 0x11, 300 a tick for five ticks,
        /// out of a shot's reach (`Damage_cnt`'s 0x80); at the clip's end the
        /// script's 0x10 is cleared, the arm is unseen again and the claw
        /// waits (`Timer0` 0x3C).
        #[test]
        fn a_shot_sends_the_arm_back_up_through_the_roof() {
            let (turned, life, r2, dc, y, log): (String, i64, u8, u8, i64, String) = roof(
                "w.r = { [0] = 1, 1, 3, 0 } w.unseen = 0x3FE0F w.free = 0x12 w.cnt = 0x15 update(e)
                 local turned = table.concat(LOG, ' ') LOG = {}
                 w.seq = 0x20000 w.claws = { 0, 0, 0 } w.pl = { 499, 0, 0 } w.cnt = 0x30 update(e)
                 local life = w.pl_life LOG = {}
                 w.seq = 0 w.t[2] = 0 w.dc = 3 update(e)
                 return turned, life, w.r[2], w.dc, w.pos[2], table.concat(LOG, ' ')",
            );
            assert_eq!(turned, "goto_player(8) at 63488");
            assert_eq!(life, 193);
            assert_eq!((r2, dc, y, log.as_str()), (5, 0x83, -5300, "clip(17)"));
            let (y, r, free, unseen, timer): (i64, Vec<u8>, u16, u32, i64) = roof(
                "w.r = { [0] = 1, 1, 4, 0 } w.unseen = 0x3FE0F w.free = 0x12
                 for _ = 1, 7 do update(e) end
                 local y = w.pos[2]
                 w.joint_end = true update(e) w.joint_end = false update(e)
                 return y, { w.r[1], w.r[2] }, w.free, w.unseen, w.t[0]",
            );
            assert_eq!(y, -5000 - 5 * 300);
            assert_eq!((r, free, unseen, timer), (vec![0, 0], 2, 0x3FFFF, 0x3C));
        }

        /// `FUN_00494440` with `Type` 2: a hit's blood is on the arm, two
        /// drops on part 5 (rows 1 and 0, the second a little higher) and one
        /// on part 6 at the second's vector, each its own size from a `Rnd`,
        /// with `Snd_se_enem` 4, whatever the weapon.
        #[test]
        fn a_shot_at_the_claw_bleeds_on_the_arm() {
            let (log, drawn): (String, i64) = roof(
                "function e:effect(kind, row, size, dir, part, x, y, z)
                     LOG[#LOG + 1] = string.format('%d:%d:%x on %d at %d,%d,%d', kind, row, size, part, x, y, z)
                 end
                 w.rnds = { 2, 4, 1, 3, 1, 2 }
                 w.r = { [0] = 2, 0xC, 0, 0 } update(e)
                 return table.concat(LOG, ' '), w.drawn",
            );
            assert_eq!(
                log,
                "0:1:17d8 on 5 at 63,0,62 0:0:17d8 on 5 at 63,61,62 0:0:17e0 on 6 at 63,61,62 sound(4)"
            );
            assert_eq!(drawn, 6);
        }

        /// ticks more (`Routine_2` 7 and 8), the arm sinks only 10 a tick,
        /// and the wait it goes back to is `Routine_2` 2, which takes it out
        /// of play: `Type`'s 0x4000 and no life.
        #[test]
        fn the_last_strike_holds_on_and_ends_the_scene() {
            let (r2, held, y, r, kind, life): (u8, i64, i64, Vec<u8>, u16, i64) = roof(
                "w.r = { [0] = 1, 1, 3, 0 } w.free = 0x32 w.cnt = 0x30 w.joint_end = true update(e)
                 local r2 = w.r[2]
                 w.joint_end = false
                 local held = 0
                 while w.r[2] ~= 4 do update(e) held = held + 1 end
                 for _ = 1, 3 do update(e) end
                 local y = w.pos[2]
                 w.joint_end = true update(e) w.joint_end = false update(e)
                 local r = { w.r[1], w.r[2] }
                 update(e)
                 return r2, held, y, r, w.kind, w.life",
            );
            assert_eq!((r2, held), (7, 21), "`Timer0` from 0x14 to 0");
            assert_eq!(y, -5000 - 3 * 10);
            assert_eq!(r, [0, 2]);
            assert_eq!((kind, life), (0x4002, -1));
        }

        /// `FUN_00492860`: after a strike the claw moves between the first
        /// three roof places, with three `Rnd`s a move for the place, the
        /// wait (15 to 30 ticks) and its facing, out of a shot's reach.
        #[test]
        fn the_claw_moves_between_three_roof_places_as_it_waits() {
            let (x, z, timer, angle, drawn, dc, kind): (i64, i64, i64, u16, i64, u8, u16) = roof(
                "w.r = { [0] = 1, 0, 0, 0 } w.kind = 0x4002 w.rnds = { 4, 0x13, 0x21 }
                 for _ = 1, 6 do update(e) end
                 return w.pos[1], w.pos[3], w.t[1], w.angle, w.drawn, w.dc, w.kind",
            );
            assert_eq!((x, z), (-20574, -23130), "place 4 % 3");
            assert_eq!((timer, angle, drawn), ((0x13 & 0xF) + 0xF, 0x210, 3));
            assert_eq!((dc, kind), (0x80, 2));
        }
    }

    mod spark_others {
        use super::smg_flame_birkin::birkin_tick;
        use super::smg_flame_small::{ALLIGATOR, ZEROS, spider, tick};
        use super::smg_flame_tyrant_ivy::{eval, ivy, run};

        /// `FUN_0046af30`'s 0xE case calls `FUN_0046b750`, whose first call
        /// only sets `+0x234` (var 22, 4) and `+0x231` (var 17, 1); `Em_23`
        /// then runs it the same tick: `DAT_00527fc0`'s first record, a
        /// spark of kind 6 sized `Rnd * 2 + 0x1800`.
        #[test]
        fn a_spark_hit_sets_the_alligator_sparking() {
            let hit = tick(
                ALLIGATOR,
                ZEROS,
                "ROUTINES = { [0] = 2, 0xE, 0, 0 }; VARS = { [12] = 9 }",
                &[3],
            );
            assert_eq!(hit.effects, [[6, 0, 0x1800 + 6, 0]]);
            assert_eq!(hit.drawn, 1);
        }

        /// The alligator's sparks over the ticks after: a record a tick,
        /// those with `+10`'s bit 2 skipped without a draw, the records
        /// again after the 21st, and the last at `+0x231` 0x18, which then
        /// stops (0x19, `+0x234` 0).
        #[test]
        fn the_alligators_sparks_follow_dat_00527fc0() {
            let sparks = |count: u8| {
                let setup = format!(
                    "w.r = {{ [0] = 3, 0, 0, 0 }} w.vars[0] = 2 w.vars[22] = 4 w.vars[17] = {count}"
                );
                let script = include_str!("../../games/re2/enemy/23/enemy.lua");
                let (lua, log) = run(script, &setup, 1, &["effect"]);
                let state: (i64, i64, i64) =
                    eval(&lua, "return w.vars[22] or 0, w.vars[17] or 0, w.drawn");
                (log, state)
            };
            assert_eq!(
                sparks(1),
                (
                    vec!["effect(6,0,6144,0,0,3100,-800,0)".to_string()],
                    (4, 2, 1)
                )
            );
            assert_eq!(sparks(2), (vec![], (4, 3, 0)));
            assert_eq!(sparks(10).0, ["effect(6,0,6144,0,5,900,600,800)"]);
            // 22 is the first record again.
            assert_eq!(sparks(22).0, ["effect(6,0,6144,0,0,3100,-800,0)"]);
            assert_eq!(
                sparks(0x18),
                (
                    vec!["effect(6,0,6144,0,7,2500,-100,-200)".to_string()],
                    (0, 0x19, 1)
                )
            );
        }

        /// `DWORD_00528694[0xE]`, `FUN_00471ae0`: `+0x23b` (var 31) at 0x14,
        /// `FUN_00472df0`'s row 10 (kind 4, row 0xC on part 0's matrix), and
        /// the hard flinch as `Routine_1` 7. Then `Em_25`'s `FUN_00473530`
        /// counts it down, sparking (row 9) on every odd count left.
        #[test]
        fn a_spark_hit_flinches_the_spider_hard_and_sets_it_sparking() {
            let hit = spider("ROUTINES = { [0] = 2, 0xE, 0, 0 }", &[]);
            assert_eq!(hit.effects[0], [4, 0xC, 0x1000, 0]);
            let row_9: Vec<_> = hit
                .effects
                .iter()
                .filter(|call| call[..3] == [6, 0, 0x1000])
                .collect();
            // 0x13 left: three draws of `BYTE_00528848`, all 0: part 0.
            assert_eq!(row_9, [&vec![6, 0, 0x1000, 0]; 3]);
            let hard = spider("ROUTINES = { [0] = 2, 7, 0, 0 }", &[]);
            assert_eq!(hit.clips, hard.clips);
        }

        /// `FUN_00473530` alone: on an odd count left, three of
        /// `BYTE_00528848`'s parts by `Rnd & 7`, each still drawn and, for a
        /// leg's, not lost.
        #[test]
        fn the_spiders_sparks_skip_parts_that_are_off() {
            let sparks = |setup: &str, draws: &[u8]| {
                let hit = spider(
                    &format!("ROUTINES = {{ [0] = 4, 0, 0, 0 }}; {setup}"),
                    draws,
                );
                let parts: Vec<i64> = hit.effects.iter().map(|call| call[3]).collect();
                (parts, hit.drawn)
            };
            assert_eq!(
                sparks("VARS = { [31] = 2 }", &[1, 7, 5]),
                (vec![3, 0x13, 0], 3)
            );
            assert_eq!(sparks("VARS = { [31] = 3 }", &[1, 7, 5]), (vec![], 0));
            assert_eq!(sparks("VARS = { [31] = 0 }", &[1, 7, 5]), (vec![], 0));
            // Part 19 hidden, leg 0 (parts 3 and 4) lost.
            let off = "VARS = { [31] = 2, [12] = 1 }; HIDDEN = 1 << 0x13";
            assert_eq!(sparks(off, &[1, 7, 5]), (vec![0], 3));
        }

        /// `DWORD_00528724[0xE]`, `FUN_004726d0`: row 10 on parts 19 and 0,
        /// `+0x23b` at 0x1e, then the handguns' death (`Routine_1` 2) with its
        /// blood; and the first of `FUN_00473530`'s sparks.
        #[test]
        fn a_spark_kills_the_spider_sparking() {
            let death = spider("ROUTINES = { [0] = 3, 0xE, 0, 0 }", &[]);
            assert_eq!(
                death.effects[..3],
                [
                    vec![4, 0xC, 0x1000, 0x13],
                    vec![4, 0xC, 0x1000, 0],
                    vec![0, 0x19, 0x2000, -1]
                ]
            );
            assert_eq!(death.effects[3..], vec![vec![6, 0, 0x1000, 0]; 3]);
            assert_eq!(death.routines[1], 2);
            // A body that died once takes no sparks.
            let again = spider(
                "ROUTINES = { [0] = 3, 0xE, 0, 0 }; VARS = { [16] = 1 }",
                &[],
            );
            assert!(
                again
                    .effects
                    .iter()
                    .all(|call| call[0] != 4 && call[0] != 6)
            );
        }

        /// Mr. X's `FUN_0047fea0` 0xE case, `FUN_00480280`: its first call
        /// sets `+0x220` (var 9) and `+0x228` (var 10) going, and `Em_2A` runs
        /// it the same tick; then `DAT_00529478`'s records, a spark of kind 6
        /// (`Rnd * 2 + 0x1000`) each tick but for the skipped, until the 24th.
        #[test]
        fn a_spark_hit_keeps_mr_x_sparking_for_24_ticks() {
            let mr_x = |ticks: usize| {
                let script = include_str!("../../games/re2/enemy/2a/enemy.lua");
                let (lua, log) = run(script, "w.r = { [0] = 2, 0xE, 0, 0 }", ticks, &["effect("]);
                let state: (i64, i64) = eval(&lua, "return w.vars[9] or 0, w.vars[10] or 0");
                (log, state)
            };
            assert_eq!(mr_x(1), (vec![], (0xE, 2)));
            assert_eq!(mr_x(3).0, ["effect(6,0,4096,0,0,-500,0,0)"]);
            let (log, state) = mr_x(23);
            assert_eq!(log.len(), 8);
            assert_eq!(log[7], "effect(6,0,4096,0,4,350,500,100)");
            assert_eq!(state, (0xE, 0x18));
            assert_eq!(mr_x(24).1, (0, 0x19));
        }

        /// The ivy's `funcs_487037[0xE]`, `caseD_f`: two of row 10 (kind 4,
        /// row 0xC, 0x1800) at `0x529e08`'s parts, `+0x23c` (var 20) at 0xF,
        /// then `caseD_2`'s blood and sound; and `Em_2E`'s first of row 9's.
        #[test]
        fn a_spark_hit_sets_the_ivy_sparking() {
            let setup = "w.r = { [0] = 2, 0xE, 0, 0 } w.draws = { 3, 5, 7 }";
            let (lua, log) = run(&ivy(), setup, 1, &["effect", "call_effect", "sound"]);
            assert_eq!(
                log,
                [
                    "effect(4,12,6144,0,14,0,0,0)",
                    "effect(4,12,6144,0,10,0,0,0)",
                    "call_effect(0,17,4096,0,10,0,0)",
                    "sound(2)",
                    "effect(6,0,4096,0,17,0,0,0)",
                ]
            );
            assert_eq!(eval::<i64>(&lua, "return w.vars[20]"), 0xE);
        }

        /// `0x529f6c[0xE]`, `FUN_00487ac0`: the fall, three of row 10, `+0x23c`
        /// at 0x2d, the vines' command 7 and `+0x238`; `Rot_neck_em` turns
        /// `Neck_no` 0.
        #[test]
        fn a_spark_kills_the_ivy_sparking() {
            let setup = "w.r = { [0] = 3, 0xE, 0, 0 } w.draws = { 1, 2, 4 }";
            let (lua, log) = run(
                &ivy(),
                setup,
                1,
                &["effect", "call_effect", "rot_neck_joint"],
            );
            assert_eq!(
                log[..3],
                [
                    "effect(4,12,6144,0,1,0,0,0)",
                    "effect(4,12,6144,0,9,0,0,0)",
                    "effect(4,12,6144,0,5,0,0,0)",
                ]
            );
            assert!(log[3].starts_with("rot_neck_joint(0,"), "{log:?}");
            assert_eq!(log[4..], ["effect(6,0,4096,0,0,0,0,0)"]);
            let state: (i64, i64, i64, i64) =
                eval(&lua, "return w.vars[20], w.vars[8], w.vars[16], w.r[2]");
            assert_eq!(state, (0x2C, 7, 1, 1));
            let (_, plain) = run(&ivy(), "w.r = { [0] = 3, 2, 0, 0 }", 1, &["rot_neck_joint"]);
            assert!(plain[0].starts_with("rot_neck_joint(9,"), "{plain:?}");
        }

        /// The kind 6 sparks of G1's `FUN_0048e5e0` and G2's `FUN_00494f70`
        /// (`Rnd` 1: sizes 8 over their bases, x 0x7f), then their three of
        /// kind 4, row 0xF (4 over 0x1000) with no offset.
        fn sparks(parts: &[(i64, i64)], tails: [i64; 3]) -> Vec<Vec<i64>> {
            let mut calls: Vec<Vec<i64>> = parts
                .iter()
                .map(|&(part, base)| vec![6, 0, base + 8, part, 0x7F])
                .collect();
            calls.extend(tails.iter().map(|&part| vec![4, 0xF, 0x1004, part, 0]));
            calls
        }

        /// G1's hit (`FUN_0048dc70`), its death (`FUN_0048f2b0`) and a dead
        /// G1 shot again (`FUN_0048f050`) call `FUN_0048e5e0` for 0xE.
        #[test]
        fn g1_sparks_from_the_spark_shot() {
            let script = include_str!("../../games/re2/enemy/30/enemy.lua");
            let expected = sparks(
                &[
                    (2, 0x17D0),
                    (2, 0x17D0),
                    (0, 0x1BB8),
                    (1, 0x1BB8),
                    (13, 0x13E8),
                    (7, 0x13E8),
                    (4, 0x13E8),
                ],
                [1, 10, 4],
            );
            let (effects, drops, drawn) = birkin_tick(script, 2, 0xE, 1, "[3] = 0x80");
            assert_eq!(effects, expected);
            assert_eq!(drops.len(), 2);
            let (smg, _, smg_drawn) = birkin_tick(script, 2, crate::player2::SMG, 1, "[3] = 0x80");
            assert!(smg.is_empty());
            assert_eq!(drawn - smg_drawn, 31);
            let (death, _, _) = birkin_tick(script, 3, 0xE, 1, "");
            assert_eq!(death, expected);
            let (again, again_drops, _) = birkin_tick(script, 3, 0xE, 1, "[3] = 0x10");
            assert_eq!(again[..10], expected[..]);
            assert_eq!(again_drops.len(), 2);
        }

        /// G2's hit (`FUN_00494440`) and death (`FUN_00495bc0`) call
        /// `FUN_00494f70` for 0xE, and so does its flinch (`FUN_00495ad0`) at
        /// frame 15 while `Routine_1` is still 0xE.
        #[test]
        fn g2_sparks_from_the_spark_shot() {
            let script = include_str!("../../games/re2/enemy/31/enemy.lua");
            let expected = sparks(
                &[
                    (2, 0x17D0),
                    (2, 0x17D0),
                    (0, 0x1BB8),
                    (1, 0x1BB8),
                    (12, 0x13E8),
                    (13, 0x13E8),
                    (10, 0x13E8),
                    (4, 0x13E8),
                    (16, 0x13E8),
                ],
                [1, 12, 4],
            );
            let (effects, drops, _) = birkin_tick(script, 2, 0xE, 1, "[4] = 0x200");
            assert_eq!(effects, expected);
            assert_eq!(drops.len(), 4);
            let (death, _, _) = birkin_tick(script, 3, 0xE, 1, "");
            assert_eq!(death, expected);
            let flinch = |weapon: u8| {
                let setup = format!(
                    "w.r = {{ [0] = 2, {weapon}, 1, 0 }}
                     function e:joint() return false end
                     function e:move_cnt() return 0xF end"
                );
                let (lua, log) = run(script, &setup, 1, &["effect("]);
                (log.len(), eval::<i64>(&lua, "return w.r[1]"))
            };
            assert_eq!(flinch(0xE), (12, 1));
            assert_eq!(flinch(2), (0, 1));
        }

        /// G3's `DWORD_0052a77c[0xE]`, `FUN_004996c0`: in a hit, `+0x219`
        /// (var 0) at 0xF and two of kind 4 at `BYTE_0052a5e4`'s parts; in
        /// the death 0x2d, two of kind 4 and one of kind 8. `Em_33` then
        /// counts `+0x219` down with two of kind 7 at `BYTE_0052a5de`'s.
        #[test]
        fn g3_sparks_from_the_spark_shot() {
            let script = &super::with_spurt(include_str!("../../games/re2/enemy/33/enemy.lua"));
            // `Rnd` 1: `BYTE_0052a5e4[1]` is part 3, `BYTE_0052a5de[1]` 27;
            // the matrix's kinds sit 300 along x.
            let four = vec![4, 0xF, 0x1000, 3, 300];
            let seven = vec![6, 0, 0x1000, 27, 300];
            let (hit, drops, _) = birkin_tick(script, 2, 0xE, 1, "");
            assert_eq!(
                hit,
                [four.clone(), four.clone(), seven.clone(), seven.clone()]
            );
            assert_eq!(drops.len(), 2);
            let (death, _, _) = birkin_tick(script, 3, 0xE, 1, "");
            let sparks: Vec<_> = death
                .iter()
                .filter(|call| call[0] == 4 || call[..2] == [6, 0])
                .collect();
            assert_eq!(
                sparks,
                [&four, &four, &vec![4, 0xC, 0x1800, 3, 300], &seven, &seven]
            );
            let (after, _, drawn) = birkin_tick(script, 2, 2, 1, "[0] = 2");
            assert_eq!(after.iter().filter(|call| **call == seven).count(), 2);
            let (_, _, plain_drawn) = birkin_tick(script, 2, 2, 1, "");
            assert_eq!(drawn - plain_drawn, 2);
        }
    }

    /// The gatling gun's (0x12) hits and deaths, against the original's tables.
    mod gatling {
        use super::smg_flame_small::spider;
        use super::smg_flame_tyrant_ivy::{eval, ivy, run};
        use super::smg_flame_zombie::{effects, tick};
        use crate::player2::{GATLING, SMG};

        /// `0x52715c`, the gatling gun's row of `Em10_Damage`'s table, is the
        /// SMG's `Em10Dm08` (`0x458260`): the same clip, blood, push and turn
        /// from the same draws, where the handguns' `Em10Dm00` staggers.
        #[test]
        fn the_gatling_gun_jerks_a_zombie_back_by_em10dm08() {
            let draws = "w.rnds = { 5, 10, 20, 30, 40, 1, 0x50, 0x60, 0x70 }";
            let gatling = format!("w.r[1] = {GATLING} {draws}");
            let result = "w.clip[1], w.clip[2], w.clip[3], w.spd[1], w.spd[2], w.spd[3], \
                          w.push, w.angle, w.toward, w.r[2], w.timers[0], w.vars[4], w.drawn";
            let hit = tick(&gatling, result);
            assert_eq!(hit, tick(draws, result));
            assert_eq!(hit[0], 0x1D);
            assert_eq!(effects(&gatling), effects(draws));
        }

        /// The ivy's hit (`Routine_0` 2) or death (3) by `weapon` on `Rnd`'s
        /// `draws`: its effects and sounds, and the draws taken.
        fn ivy_tick(zero: u8, weapon: u8, draws: &str) -> (Vec<String>, i64) {
            let setup = format!(
                "w.r = {{ [0] = {zero}, {weapon}, 0, 0 }} w.draws = {{ {draws} }}
                 w.vars[26] = 1 w.vars[27] = 4"
            );
            let (lua, log) = run(&ivy(), &setup, 1, &["effect", "call_effect", "sound"]);
            (log, eval(&lua, "return w.drawn"))
        }

        /// `funcs_487037`'s 0x12 cell (`0x529f0c`) is `caseD_5`, weapon 4's,
        /// which for 0x12 alone adds a second drop of row 1 (0, 0x11, 0x1000)
        /// at another of `0x529f64`'s parts, from a second `Rnd`.
        #[test]
        fn the_gatling_gun_bleeds_the_ivy_twice() {
            let four = ivy_tick(2, 4, "3, 6");
            assert_eq!(four.1, 1);
            let gatling = ivy_tick(2, GATLING, "3, 6");
            // `0x529f64`[3] is part 20, [6] part 5.
            assert_eq!(
                gatling,
                (
                    vec![
                        "call_effect(0,17,6144,0,20,0,0)".to_string(),
                        "call_effect(0,17,4096,0,5,0,0)".to_string(),
                        "sound(2)".to_string(),
                    ],
                    2
                )
            );
            assert_eq!(gatling.0[0], four.0[0]);
        }

        /// `0x529f6c`'s 0x12 cell (`0x529fb4`) is `FUN_00487600`, the
        /// handguns' death: row 1's blood at part 10.
        #[test]
        fn the_ivy_dies_of_the_gatling_gun_as_of_the_handgun() {
            let gatling = ivy_tick(3, GATLING, "");
            assert_eq!(gatling, ivy_tick(3, 2, ""));
            assert_eq!(gatling.0, ["call_effect(0,17,4096,0,10,0,0)"]);
        }

        /// The rocket launcher's entries (`0x529f08`, `0x529fb0`) are the
        /// Beretta's: `FUN_00487160`'s flinch and `FUN_00487bf0`'s tearing.
        #[test]
        fn the_rocket_launcher_hurts_and_kills_the_ivy_as_the_beretta() {
            for zero in [2, 3] {
                let rocket = ivy_tick(zero, crate::player2::ROCKET, "");
                assert_eq!(rocket, ivy_tick(zero, crate::player2::BERETTA, ""));
                assert_ne!(rocket, ivy_tick(zero, 0x14, ""), "{zero}");
            }
        }

        /// `DWORD_00528694[0x12]` is `FUN_00471840`, the SMG's and weapon
        /// 4's bleeding flinch, and `DWORD_00528724[0x12]` the handguns'
        /// `FUN_00471c10`, as the SMG's.
        #[test]
        fn the_gatling_gun_hurts_and_kills_a_spider_as_the_smg() {
            let tick = |zero: u8, weapon: u8| {
                let hit = spider(
                    &format!("ROUTINES = {{ [0] = {zero}, {weapon}, 0, 0 }}"),
                    &[1, 2],
                );
                (hit.effects, hit.drawn, hit.clips)
            };
            let hit = tick(2, GATLING);
            assert_eq!(hit, tick(2, SMG));
            let row_3 = vec![0, 9, 0x1000, -1];
            assert_eq!(hit.0[..2], [row_3.clone(), row_3]);
            assert_eq!(hit.2, [1]);
            let death = tick(3, GATLING);
            assert_eq!(death, tick(3, SMG));
            assert_eq!(death.0, [[0, 0x19, 0x2000, -1]]);
            assert_eq!(death.2, [0xC]);
        }
    }

    /// The G adult's (`Em_28`) death, `FUN_0047b5b0`, on the stub `e`.
    mod adult_death {
        use super::smg_flame_tyrant_ivy::{eval, run};

        /// `Em_28` as `update`, with `joint` and `joint2` ending its clip when
        /// `w.ended`, and its place at (1, 2, 3).
        fn adult() -> String {
            format!(
                "function e:joint() return w.ended end
                 function e:joint2() return w.ended end
                 function e:pos() return 1, 2, 3 end
                 {}",
                include_str!("../../games/re2/enemy/28/enemy.lua")
            )
        }

        /// `FUN_0047b5b0`'s case 2, every third tick: parts 1, 2 and 4 go
        /// toward 0x406040, red and blue a step while red isn't 0x40 and
        /// green a step while it isn't 0x60. Case 3 takes every part but
        /// part 1 out of play (`Be_flg` 0 on all 23, then 1 on part 1), which
        /// the trace's `zp` lists as `7ffffd`.
        #[test]
        fn the_death_darkens_three_parts_and_takes_the_body_out_of_play() {
            let swelling = |t0: i64, setup: &str| -> Vec<i64> {
                let setup = format!(
                    "w.r = {{ [0] = 3, 2, 2, 0 }} w.vars[26] = 1 \
                     w.timers = {{ [0] = {t0}, 0, 5, -1 }} {setup}"
                );
                let (lua, _) = run(&adult(), &setup, 1, &[]);
                eval(
                    &lua,
                    "return { e:part_rgb(1), e:part_rgb(2), e:part_rgb(4), e:part_rgb(3) }",
                )
            };
            assert_eq!(swelling(3, ""), [0x7F7F7F, 0x7F7F7F, 0x7F7F7F, 0x808080]);
            assert_eq!(
                swelling(4, ""),
                [0x808080; 4],
                "two ticks in three: nothing"
            );
            let near = "w.rgb = { [1] = 0x406040, [2] = 0x416041, [4] = 0x406140 }";
            assert_eq!(swelling(6, near), [0x406040, 0x406040, 0x406040, 0x808080]);

            let setup = "w.r = { [0] = 3, 2, 3, 0 } w.vars[26] = 1 w.unseen = 4 \
                         w.timers = { [0] = 1, 0, 5, -1 }";
            let (lua, _) = run(&adult(), setup, 1, &[]);
            let parts: (i64, i64) = eval(&lua, "return w.hidden, w.unseen");
            assert_eq!(parts, (0x7FFFFD, 0));
        }

        /// The fall (sub 1) and what follows it (sub 2) step through
        /// `Joint_move2` (`J_seq2`), not the `Joint_move` of the adult's
        /// other states.
        #[test]
        fn the_death_plays_its_clips_through_joint_move2() {
            let script = format!(
                "{}
                 function e:joint2(late) LOG[#LOG + 1] = 'joint2(' .. late .. ')' return w.ended end",
                adult()
            );
            for sub in [1, 2] {
                let setup = format!(
                    "w.r = {{ [0] = 3, 2, {sub}, 0 }} w.vars[26] = 1 w.timers = {{ [0] = 1, 0, 5, -1 }}"
                );
                let (_, log) = run(&script, &setup, 1, &["joint"]);
                assert_eq!(log, ["joint2(64)"], "sub {sub}");
            }
        }

        /// A death while the arm is off (`+0x21e` bit 1, the break-up's
        /// state 1) clears that bit, so the break-up draws nothing that same
        /// tick; `Timer3` keeps the arm's parts out of the fall's resize.
        #[test]
        fn a_death_stops_the_arms_break_up_at_once() {
            let setup = "w.r = { [0] = 3, 2, 0, 0 } w.vars[4] = 2 w.vars[11] = 1 w.vars[12] = 5";
            let (lua, _) = run(&adult(), setup, 1, &[]);
            let (b21e, count, timer3, drawn): (i64, i64, i64, i64) =
                eval(&lua, "return w.vars[4], w.vars[12], w.timers[3], w.drawn");
            // Only the eye's two draws (`Move_cnt & 0xf` is 0).
            assert_eq!((b21e, count, timer3, drawn), (0, 5, 1, 2));
            let (sub, flags): (i64, i64) = eval(&lua, "return w.r[2], w.vars[5]");
            assert_eq!((sub, flags & 0x40), (1, 0x40));
        }

        /// A death by an acid round (`Routine_1` 0xB) smokes on parts 2, 0,
        /// 5 and 16 on its first tick (`FUN_00479f50`), as its hit does,
        /// before the eye's two draws.
        #[test]
        fn an_acid_death_smokes_on_four_parts() {
            let setup = "w.r = { [0] = 3, 11, 0, 0 } function e:angle() return 0x40 end
                         w.draws = { 1, 2, 3, 4 }";
            let (lua, log) = run(&adult(), setup, 1, &["effect"]);
            assert_eq!(
                log,
                [
                    "effect(4,15,6100,64,2,0,0,0)",
                    "effect(4,15,8104,64,0,0,0,0)",
                    "effect(4,15,4108,64,5,0,0,0)",
                    "effect(4,15,4112,64,16,0,0,0)",
                ]
            );
            let drawn: i64 = eval(&lua, "return w.drawn");
            assert_eq!(drawn, 6);
        }

        /// Sub 2: the boxes shrink by 6, part 1's second weight swells by 10,
        /// and past 0x1000 it is held there and the young come next (sub 3).
        #[test]
        fn the_swell_past_0x1000_ends_the_fall() {
            let setup = "w.r = { [0] = 3, 2, 2, 0 } w.timers = { [0] = 1, 0, 5, -1 }
                         w.vars[26] = 1 w.vars[25] = 0xFF8";
            let (lua, log) = run(&adult(), setup, 1, &["set_atd", "effect"]);
            let (sub, swell, shrink, timer0): (i64, i64, i64, i64) =
                eval(&lua, "return w.r[2], w.vars[25], w.vars[27], w.timers[0]");
            assert_eq!((sub, swell, shrink, timer0), (3, 0x1000, 1, 2));
            assert_eq!(log, ["set_atd(0,0,-1500,1294,1500,1294)"]);
        }

        /// Sub 2 every third `Timer0`: four draws for the blood from part 1;
        /// a throb's step takes twice its `THROB` from the weight.
        #[test]
        fn the_fall_bleeds_every_third_tick_and_throbs() {
            let setup = "w.r = { [0] = 3, 2, 2, 0 } w.timers = { [0] = 3, 0, 0, 0 }
                         w.vars[26] = 1 w.vars[25] = 0x800 w.draws = { 4, 1, 2, 3, 5 }";
            let (lua, log) = run(&adult(), setup, 1, &["effect"]);
            let (swell, timer2, timer3): (i64, i64, i64) =
                eval(&lua, "return w.vars[25], w.timers[2], w.timers[3]");
            // `Timer2` 0: a new throb, `(4 & 0x1f) + 0xc` to the next.
            assert_eq!((swell, timer2, timer3), (0x800 + 10 - 2 * 0x1F, 0x10, 1));
            assert_eq!(log, ["effect(0,9,2136,48,1,1016,-200,1008)"]);
        }

        /// Sub 3 lays `4 - enemies` young (`Em_27` `Type` 3) where it lies,
        /// each turned by a draw, then throbs for 500 ticks (sub 4).
        #[test]
        fn the_dead_adult_lays_the_young() {
            let setup = "w.r = { [0] = 3, 2, 3, 0 } w.vars[26] = 1 w.vars[25] = 0x1000
                         w.draws = { 1, 2, 3, 4 }
                         function e:enemies() return 1 end";
            let (lua, log) = run(&adult(), setup, 1, &["spawn", "place_spawn"]);
            // The stub logs a table as its address: compare up to it.
            let calls: Vec<&str> = log
                .iter()
                .map(|call| &call[..call.find("table").unwrap()])
                .collect();
            assert_eq!(
                calls,
                [
                    "spawn(39,3,",
                    "place_spawn(1,2,3,16,",
                    "spawn(39,3,",
                    "place_spawn(1,2,3,32,",
                    "spawn(39,3,",
                    "place_spawn(1,2,3,48,",
                ]
            );
            let (sub, timer0, timer1, swell): (i64, i64, i64, i64) =
                eval(&lua, "return w.r[2], w.timers[0], w.timers[1], w.vars[25]");
            assert_eq!(
                (sub, timer0, timer1, swell),
                (4, 499, 0x1000, 0x1000 + 3 * 0x1F)
            );
        }

        /// Sub 4's end: the wobble stops and the body lies still (sub 5).
        #[test]
        fn the_throb_ends_after_500_ticks() {
            let setup = "w.r = { [0] = 3, 2, 4, 0 } w.timers = { [0] = 0, 0x1000, 3, -1 }
                         w.vars[5] = 1";
            let (lua, _) = run(&adult(), setup, 1, &[]);
            let (sub, flags, drawn): (i64, i64, i64) =
                eval(&lua, "return w.r[2], w.vars[5], w.drawn");
            assert_eq!((sub, flags & 1, drawn), (5, 0, 0));
        }
    }

    /// The G adult's (`Em_28`) birth, state 8 (0x478460), on the stub `e`.
    mod adult_birth {
        use super::smg_flame_tyrant_ivy::{eval, run};

        /// `Em_28` as `update`, with `joint` ending its clip when `w.ended`
        /// and `Sce_free0` as `w.free`.
        fn adult() -> String {
            format!(
                "function e:joint() return w.ended end
                 function e:sce_free() return w.free or 0 end
                 function e:kind() return w.kind or 0 end
                 function e:set_kind(v) w.kind = v end
                 {}",
                include_str!("../../games/re2/enemy/28/enemy.lua")
            )
        }

        /// The birth state's vars as `FUN_004771d0` leaves a `Type` 0: part
        /// 1's first weight full and the parts at their first sizes.
        const BORN: &str = "w.r = { [0] = 1, 8, 0, 0 } w.vars[28] = 1 w.vars[10] = 0x1000
            w.vars[26] = 1 w.vars[25] = 0 w.vars[29] = 0x200 w.vars[30] = 0 w.vars[31] = 0
            w.vars[32] = 0 w.vars[33] = 0xC00 w.vars[34] = 0x400 w.vars[35] = 0xC00
            w.vars[36] = 0x800";

        /// `Type` 0's init: the body's `Type` 0x4000, part 1's first weight
        /// full, clip 0xc's first frame backwards, and the birth (state 8).
        #[test]
        fn a_type_0_adult_starts_as_the_body() {
            let (lua, log) = run(&adult(), "", 1, &["clip", "joint", "morph"]);
            let (r1, kind, weighted, weight): (i64, i64, i64, i64) =
                eval(&lua, "return w.r[1], w.kind, w.vars[28], w.vars[10]");
            assert_eq!((r1, kind, weighted, weight), (8, 0x4000, 1, 0x1000));
            assert_eq!(
                log,
                [
                    "clip(1,0,0)",
                    "morph(1,4096,0)",
                    "morph_all(1,4096,0)",
                    "clip(12,0,0)",
                ]
            );
            let sizes: (i64, i64, i64, i64) = eval(
                &lua,
                "return w.vars[33], w.vars[34], w.vars[35], w.vars[36]",
            );
            assert_eq!(sizes, (0xC00, 0x400, 0xC00, 0x800));
        }

        /// Sub 0 draws once a tick for `Timer3` until the scene sets
        /// `Sce_free0`, then counts it down (sub 1).
        #[test]
        fn the_body_draws_once_a_tick_until_the_scene_frees_it() {
            let (lua, _) = run(&adult(), BORN, 3, &[]);
            let (sub, drawn): (i64, i64) = eval(&lua, "return w.r[2], w.drawn");
            assert_eq!((sub, drawn), (0, 3));
            let setup = format!("{BORN} w.free = 1 w.draws = {{ 0x0B }}");
            let (lua, _) = run(&adult(), &setup, 1, &[]);
            let (sub, timer2, timer3): (i64, i64, i64) =
                eval(&lua, "return w.r[2], w.timers[2], w.timers[3]");
            assert_eq!((sub, timer2, timer3), (1, 5, (0x0B & 7) + 7));
        }

        /// The init stops part 2 being drawn (`0x4774fb`), and every tick of
        /// sub 0 does the same to parts 4 and 0xd to 0xf and tints the eleven
        /// parts that grow (`Poly_rgb` 0x608060 on 2, 4 and 9 to 0x11): with
        /// 23 parts the trace's sum is `a2b8a20`, as the original's in room
        /// 309 (`sweep_309_claire_a_idle`).
        #[test]
        fn the_waiting_body_is_tinted_and_part_shown() {
            let (lua, _) = run(&adult(), "", 1, &[]);
            assert_eq!(eval::<i64>(&lua, "return w.unseen"), 1 << 2);
            let (lua, _) = run(&adult(), "", 2, &[]);
            let unseen: i64 = eval(&lua, "return w.unseen");
            assert_eq!(unseen, 1 << 2 | 1 << 4 | 0xE000);
            let rgb: Vec<i64> = eval(
                &lua,
                "local t = {} for part = 0, 22 do t[#t + 1] = e:part_rgb(part) end return t",
            );
            let tinted = [2, 4, 9, 10, 11, 12, 13, 14, 15, 16, 17];
            for (part, &rgb) in rgb.iter().enumerate() {
                let want = if tinted.contains(&part) {
                    0x608060
                } else {
                    0x808080
                };
                assert_eq!(rgb, want, "part {part}");
            }
            assert_eq!(rgb.iter().sum::<i64>(), 0xa2b8a20);
        }

        /// The growth's colours and shows, by `Timer0`: past 0x3c parts 0xd
        /// to 0xf are drawn, past 0xa0 part 4; a group brightens by 0x10001 a
        /// tick, parts 2 and 4 past 0xe6 while part 4 still grows, 9 to 0xc
        /// (past 100) and 0xd to 0xf once they are full size, 0x10 and 0x11
        /// full size and past 200; each stops when its first part's red is
        /// 0x80 (`sweep_309_claire_a_probe`, from tick 744).
        #[test]
        fn the_growing_parts_are_shown_and_brighten() {
            const TINTED: &str = "w.rgb = {} for _, part in ipairs({ 2, 4, 9, 10, 11, 12, 13, \
                14, 15, 16, 17 }) do w.rgb[part] = 0x608060 end w.unseen = 0xE014";
            let colours = |setup: &str| -> (Vec<i64>, i64) {
                let setup = format!("{BORN} {TINTED} w.r[2] = 3 {setup}");
                let (lua, _) = run(&adult(), &setup, 1, &[]);
                eval(
                    &lua,
                    "return { w.rgb[2], w.rgb[4], w.rgb[9], w.rgb[12], w.rgb[13], w.rgb[15], \
                     w.rgb[16], w.rgb[17] }, w.unseen",
                )
            };
            let (dim, lit) = (0x608060, 0x618061);
            // `Timer0` 0x3c (it counts up to it this tick): nothing yet.
            let (rgb, unseen) = colours("w.timers = { [0] = 0x3B, 1, 0x10, 5 }");
            assert_eq!((rgb, unseen), (vec![dim; 8], 0xE014));
            // 0x3d: parts 0xd to 0xf are drawn, and still grow.
            let (rgb, unseen) = colours("w.timers = { [0] = 0x3C, 1, 0x10, 5 }");
            assert_eq!((rgb, unseen), (vec![dim; 8], 0x14));
            // 0xa1: part 4 is drawn. Full size, 9 to 0xc and 0xd to 0xf
            // brighten; 0x10 and 0x11 wait for 200.
            let full = "w.vars[31] = 0x1000 w.vars[32] = 0x1000 w.vars[33] = 0x1000";
            let (rgb, unseen) = colours(&format!("{full} w.timers = {{ [0] = 0xA0, 1, 0x10, 5 }}"));
            assert_eq!(unseen, 0x4);
            assert_eq!(rgb, [dim, dim, lit, lit, lit, lit, dim, dim]);
            let (rgb, _) = colours(&format!("{full} w.timers = {{ [0] = 0xC8, 1, 0x10, 5 }}"));
            assert_eq!(rgb, [dim, dim, lit, lit, lit, lit, lit, lit]);
            // 0xe7: parts 2 and 4 brighten while part 4 grows, not after.
            let (rgb, _) = colours("w.timers = { [0] = 0xE6, 1, 0x10, 5 }");
            assert_eq!(rgb, [lit, lit, dim, dim, dim, dim, dim, dim]);
            let (rgb, _) = colours("w.vars[29] = 0x1000 w.timers = { [0] = 0xE6, 1, 0x10, 5 }");
            assert_eq!(rgb, vec![dim; 8]);
            // A group whose first part is at 0x80 is done, whatever the rest hold.
            let done = "w.rgb[9] = 0x808080 w.rgb[12] = 0x7F807F";
            let (rgb, _) = colours(&format!(
                "{full} {done} w.timers = {{ [0] = 0xA0, 1, 0x10, 5 }}"
            ));
            assert_eq!(rgb[2..4], [0x808080, 0x7F807F]);
        }

        /// Sub 1's wait ends with sound 8 and the eye's two draws; the sixth
        /// end of clip 0xc in sub 2 starts the growth (sub 3) with sound 9.
        #[test]
        fn the_body_throbs_six_times() {
            let setup = format!("{BORN} w.r[2] = 1 w.timers = {{ [0] = 0, 1, 3, 0 }}");
            let (lua, log) = run(&adult(), &setup, 1, &["sound"]);
            let (sub, drawn): (i64, i64) = eval(&lua, "return w.r[2], w.drawn");
            assert_eq!((sub, drawn, log), (2, 2, vec!["sound(8)".to_string()]));
            let setup =
                format!("{BORN} w.r[2] = 2 w.ended = true w.timers = {{ [0] = 0, 1, 3, 0 }}");
            let (lua, _) = run(&adult(), &setup, 1, &[]);
            let (sub, timer2): (i64, i64) = eval(&lua, "return w.r[2], w.timers[2]");
            assert_eq!((sub, timer2), (1, 2));
            let setup =
                format!("{BORN} w.r[2] = 2 w.ended = true w.timers = {{ [0] = 0, 1, 0, 0 }}");
            let (lua, log) = run(&adult(), &setup, 1, &["sound"]);
            let (sub, timer2, timer3): (i64, i64, i64) =
                eval(&lua, "return w.r[2], w.timers[2], w.timers[3]");
            assert_eq!((sub, timer2, timer3), (3, 0, 0x78));
            assert_eq!(log, ["sound(9)"]);
        }

        /// The growth's first tick (`Timer0` 2, `Timer2` 0): part 1's two
        /// sprays (8 draws), its weight down by `GROW[0] * 3`, no spray for
        /// an odd `Timer2`, part 0x10's spray (6) and three thrown-away
        /// triples: 23 draws.
        #[test]
        fn the_growths_first_tick_draws_23() {
            let setup = format!(
                "{BORN} w.r[2] = 3 w.timers = {{ [0] = 1, 1, 0, 5 }}
                 w.draws = {{ 1, 2, 3, 4 }}"
            );
            let (lua, log) = run(&adult(), &setup, 1, &["effect"]);
            let (drawn, weight, timer2): (i64, i64, i64) =
                eval(&lua, "return w.drawn, w.vars[10], w.timers[2]");
            assert_eq!((drawn, weight, timer2), (23, 0x1000 - 15, 1));
            assert_eq!(log.len(), 3, "{log:?}");
            assert_eq!(log[0], "effect(0,8,6128,48,1,1008,-200,504)");
            assert!(log[1].starts_with("effect(0,16,6096,0,1,"), "{log:?}");
            assert!(log[2].starts_with("effect(0,8,3096,0,16,"), "{log:?}");
            let (size10y, size12y): (i64, i64) = eval(&lua, "return w.vars[33], w.vars[35]");
            // Parts 0x10 and 0x12 grow by `GROW[1] * 3`, after part 1's step.
            assert_eq!((size10y, size12y), (0xC00 + 42, 0xC00 + 42));
        }

        /// Part 1's weight going below 0 holds it at 0 and sets `+0x21e`'s 8
        /// (the swell is done) and `+0x21f`'s 1 (the wobble).
        #[test]
        fn the_weight_ends_at_0_and_starts_the_wobble() {
            let setup =
                format!("{BORN} w.r[2] = 3 w.vars[10] = 3 w.timers = {{ [0] = 0x20, 1, 1, 5 }}");
            let (lua, _) = run(&adult(), &setup, 1, &[]);
            let (weight, b21e, b21f): (i64, i64, i64) =
                eval(&lua, "return w.vars[10], w.vars[4], w.vars[5]");
            assert_eq!((weight, b21e & 8, b21f & 1), (0, 8, 1));
            // The wobble shapes part 1 and places every part by one weight.
            let (_, log) = run(&adult(), &setup, 2, &["morph"]);
            let [.., shaped, placed] = &log[..] else {
                panic!("{log:?}");
            };
            let weights = shaped.strip_prefix("morph(1,").unwrap();
            assert_eq!(placed.strip_prefix("morph_all(1,"), Some(weights));
        }

        /// Full-size parts stop growing and draw less: part 0x10 and 0x12
        /// at 0x1000 set `+0x21e`'s 0x10 to 0x80, and their sprays stop.
        #[test]
        fn full_size_parts_stop_drawing() {
            let setup = format!(
                "{BORN} w.r[2] = 3 w.vars[4] = 8 w.vars[33] = 0x1000 w.vars[34] = 0x1000
                 w.vars[35] = 0x1000 w.vars[36] = 0x1000 w.timers = {{ [0] = 0x20, 1, 0x10, 5 }}"
            );
            let (lua, log) = run(&adult(), &setup, 1, &["effect"]);
            let (drawn, b21e): (i64, i64) = eval(&lua, "return w.drawn, w.vars[4]");
            // `Timer0` 0x21, `Timer2` 0x10: no triple is thrown away either.
            assert_eq!((drawn, b21e), (0, 0xF8));
            assert!(log.is_empty(), "{log:?}");
        }

        /// Sub 4's clip end goes to sub 5, which sets part 1's weight to 0,
        /// clears `Type`'s 0x4000 and walks (state 1).
        #[test]
        fn the_grown_adult_walks() {
            let setup = format!(
                "{BORN} w.r[2] = 5 w.kind = 0x4000 w.vars[4] = 0xF8
                 w.timers = {{ [0] = 0x200, 1, 0x10, 5 }}"
            );
            let (lua, _) = run(&adult(), &setup, 1, &[]);
            let (r1, r2, kind, weight): (i64, i64, i64, i64) =
                eval(&lua, "return w.r[1], w.r[2], w.kind, w.vars[10]");
            assert_eq!((r1, r2, kind, weight), (1, 0, 0, 0));
        }
    }

    /// The G adult's (`Em_28`) hit, `FUN_00479b00`, on the stub `e`.
    mod adult_hit {
        use super::smg_flame_tyrant_ivy::{eval, run};

        fn adult() -> String {
            format!(
                "function e:rot_apply() return 0, 0, 0 end
                 function e:part_rot() return 0, 0, 0 end
                 function e:drawn_part_point() return 10, 20, 30 end
                 function e:part_offset(p) return 100, 200, 300 end
                 {}",
                include_str!("../../games/re2/enemy/28/enemy.lua")
            )
        }

        /// `BYTE_00528d16` has rows up to 0x12: the rocket launcher's (0x14,
        /// 0) sprays twice and the gatling gun's (2, 0) once, and neither
        /// takes from the hurt marker. (A Beretta's hit lands as weapon 3 or
        /// 6, in `Weapon_at_ck`, so no body sees 0x13.)
        #[test]
        fn the_rocket_launcher_and_the_gatling_gun_hit_a_hurt_adult() {
            for (weapon, rows) in [(0x11, &[9, 8][..]), (0x12, &[9])] {
                // Every draw 1, so the sparks' `Rnd & 3` check fails.
                let setup = format!(
                    "w.r = {{ [0] = 2, {weapon}, 0, 0 }} w.vars[6] = 3
                     w.draws = {{ 1, 1, 1, 1, 1, 1, 1 }}"
                );
                let (lua, log) = run(&adult(), &setup, 1, &["call_effect"]);
                let called: Vec<i64> = log
                    .iter()
                    .map(|call| call.split(',').nth(1).unwrap().parse().unwrap())
                    .collect();
                assert_eq!(called, rows, "{weapon:#x}: {log:?}");
                let mark: i64 = eval(&lua, "return w.vars[6]");
                assert_eq!(mark, 3, "{weapon:#x}");
            }
        }

        /// `FUN_00479f50`: an acid round's hit (weapon 0xB) smokes on parts
        /// 2, 0, 5 and 16 (kind 4, row 0xF, no offset), sized `Rnd * 4` over
        /// 0x17D0, 0x1FA0, 0x1000 and 0x1000, after the blood's draws.
        #[test]
        fn an_acid_round_smokes_on_four_parts_of_the_adult() {
            let setup = "w.r = { [0] = 2, 11, 0, 0 } function e:angle() return 0x123 end
                         w.draws = { 1, 1, 1, 1, 1, 1, 1, 2, 3, 4, 5 }";
            let (_, log) = run(&adult(), setup, 1, &["effect"]);
            assert_eq!(
                log.iter()
                    .filter(|call| call.starts_with("effect(4,15,"))
                    .cloned()
                    .collect::<Vec<_>>(),
                [
                    "effect(4,15,6104,291,2,0,0,0)",
                    "effect(4,15,8108,291,0,0,0,0)",
                    "effect(4,15,4112,291,5,0,0,0)",
                    "effect(4,15,4116,291,16,0,0,0)",
                ]
            );
        }

        /// The effects of a first tick of `Routine_0` `state` under `weapon`,
        /// as kind, row, size and part, with every draw 1. The hit's marker
        /// (`+0x222`) is up and puts the walk back, so nothing but the hit's
        /// own effects is started.
        fn fires(state: u8, weapon: u8, setup: &str) -> Vec<[i64; 4]> {
            let setup = format!(
                "w.r = {{ [0] = {state}, {weapon}, 0, 0 }} w.vars[6] = 3 w.vars[7] = 0x82
                 function e:rnd() w.drawn = w.drawn + 1 return 1 end
                 function e:restore_routine() w.r = {{ [0] = 1, 0xFF, 0, 0 }} end
                 {setup}"
            );
            let (_, log) = run(&adult(), &setup, 1, &["effect"]);
            log.iter()
                .map(|call| {
                    let args: Vec<i64> = call["effect(".len()..call.len() - 1]
                        .split(',')
                        .map(|arg| arg.parse().unwrap())
                        .collect();
                    [args[0], args[1], args[2], args[4]]
                })
                .collect()
        }

        /// `0x477cf0`: a claw that lands trails blood (kind 0, row 1) from
        /// part 0xC on that tick and the three after, less each tick; one
        /// that misses trails none.
        #[test]
        fn a_claw_that_lands_trails_blood_for_four_ticks() {
            let setup = "w.r = { [0] = 1, 3, 1, 0 }
                         function e:joint() return false end
                         function e:player_pos() return 0, 0, 0 end
                         function e:move_cnt() return 0x40 end";
            let (_, log) = run(&adult(), setup, 6, &["effect"]);
            assert_eq!(
                log,
                [
                    "effect(0,1,2672,0,12,0,0,0)",
                    "effect(0,1,2472,0,12,0,0,0)",
                    "effect(0,1,2272,0,12,0,0,0)",
                    "effect(0,1,2072,0,12,0,0,0)",
                ]
            );
            let far = format!("{setup} function e:hypot() return 1000 end");
            let (_, log) = run(&adult(), &far, 6, &["effect"]);
            assert_eq!(log, [""; 0]);
        }

        /// What `FUN_00479b00` (a hit) and `FUN_0047b5b0` (the death) start
        /// for a grenade (`FUN_0047a030`), a flame round and the flamethrower
        /// (`FUN_00479e70`) and a rocket (`FUN_0047a170`): fire (kind 5, row
        /// 4) and smoke (kind 4, row 0xF) on the adult's parts, sized `Rnd *
        /// 4` over each one's base.
        #[test]
        fn a_weapons_fire_and_smoke_are_on_the_adults_parts() {
            let fire = |size: i64, part: i64| [5, 4, size + 4, part];
            let smoke = |size: i64, part: i64| [4, 0xF, size + 4, part];
            let flame = vec![
                fire(0x1FA0, 2),
                fire(0x1FA0, 0),
                fire(0x17D0, 5),
                fire(0x17D0, 16),
            ];
            let grenade = vec![
                fire(0x1FA0, 2),
                fire(0x13E8, 0),
                fire(0x1000, 16),
                smoke(0x1000, 2),
                smoke(0x1000, 0),
                smoke(0xC18, 13),
            ];
            let rocket = vec![
                fire(0x3328, 2),
                fire(0x3E58, 0),
                fire(0x3328, 16),
                fire(0x2770, 10),
                fire(0x17D0, 3),
                fire(0x2770, 9),
                fire(0x2770, 5),
                smoke(0x17D0, 2),
                smoke(0x17D0, 0),
                smoke(0x17D0, 13),
                smoke(0x17D0, 9),
            ];
            for (weapon, want) in [
                (9, &grenade),
                (0xA, &flame),
                (0x10, &flame),
                (0x11, &rocket),
            ] {
                assert_eq!(&fires(2, weapon, ""), want, "hit by {weapon:#x}");
                assert_eq!(&fires(3, weapon, ""), want, "killed by {weapon:#x}");
            }
            // A handgun's starts none.
            assert!(fires(2, 2, "").is_empty());
            assert!(fires(3, 2, "").is_empty());
        }

        /// The flamethrower hits on every tick, and `+0x228` (0x2D, counted
        /// down each tick) keeps a hit's fire from starting again; the death
        /// doesn't look at it.
        #[test]
        fn the_flamethrowers_fire_starts_every_45_ticks() {
            assert!(fires(2, 0x10, "w.vars[8] = 1").is_empty());
            assert_eq!(fires(3, 0x10, "w.vars[8] = 1").len(), 4);
            let setup = "w.r = { [0] = 2, 16, 0, 0 } w.vars[6] = 3";
            let (lua, _) = run(&adult(), setup, 1, &[]);
            let left: i64 = eval(&lua, "return w.vars[8]");
            assert_eq!(left, 0x2C);
        }

        /// `FUN_0047a3c0`, the spark shot's: seven sparks (kind 6, row
        /// 0) within 0x80 of parts 0, 1, 9, 5 and 3, the first on 0 and on 1
        /// from 0x368 above it, four draws each, then smoke on parts 2 and 0.
        #[test]
        fn a_spark_shot_strikes_sparks_on_five_parts() {
            let setup = "w.r = { [0] = 2, 14, 0, 0 } w.vars[6] = 3 w.vars[7] = 0x82
                         function e:restore_routine() w.r = { [0] = 1, 0xFF, 0, 0 } end
                         function e:angle() return 0x123 end
                         w.draws = { 1, 1, 1, 1, 1, 1, 1 }
                         for i = 1, 30 do w.draws[7 + i] = i end";
            let (_, log) = run(&adult(), setup, 1, &["effect"]);
            assert_eq!(
                log,
                [
                    "effect(6,0,6128,291,0,127,-874,125)",
                    "effect(6,0,6160,291,0,123,122,121)",
                    "effect(6,0,7192,291,1,119,-882,117)",
                    "effect(6,0,7224,291,1,115,114,113)",
                    "effect(6,0,5256,291,9,111,110,109)",
                    "effect(6,0,5288,291,5,107,106,105)",
                    "effect(6,0,5320,291,3,103,102,101)",
                    "effect(4,15,6212,291,2,0,0,0)",
                    "effect(4,15,8216,291,0,0,0,0)",
                ]
            );
        }

        /// The flinches (`0x47b240`, `0x47b360`) add part 0's `Cdir_y` to the
        /// body's and clear it, so their clip blends from no turn.
        #[test]
        fn a_flinch_moves_the_roots_turn_to_the_body() {
            for weapon in [2, 0xE] {
                let setup = format!(
                    "w.r = {{ [0] = 2, {weapon}, 0, 0 }} w.vars[6] = 3
                     function e:angle() return 0x400 end
                     function e:part_rot() return 5, -11, 7 end"
                );
                let script = adult().replace("function e:part_rot() return 0, 0, 0 end", "");
                let (_, log) = run(&script, &setup, 1, &["set_angle", "turn_part"]);
                // The two before are the hit's look at where the player is.
                assert_eq!(
                    log[2..],
                    ["set_angle(1013)", "turn_part(0,0,11,0)"],
                    "{weapon:#x}: {log:?}"
                );
            }
        }

        /// The spit's drool (`0x478100`), every sixteenth tick of `Timer0`
        /// under 0x3C: kind 0, row 0x15 on part 4, at a point two draws pick.
        #[test]
        fn a_spitting_adult_drools_from_part_4() {
            let drool = |t0: i64| {
                let setup = format!(
                    "w.r = {{ [0] = 1, 6, 1, 0 }} w.timers[0] = {t0} w.draws = {{ 1, 2, 3 }}
                     function e:joint() return false end
                     function e:enemies() return 5 end"
                );
                run(&adult(), &setup, 1, &["effect"]).1
            };
            assert_eq!(drool(0x30), ["effect(0,21,4096,0,4,127,0,126)"]);
            assert!(drool(0x31).is_empty());
            assert!(drool(0x40).is_empty());
        }

        /// In the heavy flinch the spark shot strikes its seven sparks, with
        /// no smoke, on every fourth frame of clip 6, and all nine after
        /// the flinch's own four smokes as clip 0xA starts. An acid round's
        /// has only the four.
        #[test]
        fn the_heavy_flinch_strikes_the_spark_shots_sparks() {
            let effects = |weapon: u8, frame: u8, ended: bool| -> Vec<(i64, i64)> {
                let setup = format!(
                    "w.r = {{ [0] = 2, {weapon}, 1, 0 }} w.vars[6] = 3
                     function e:move_cnt() return {frame} end
                     function e:joint() return {ended} end"
                );
                let (_, log) = run(&adult(), &setup, 1, &["effect"]);
                log.iter()
                    .map(|call| {
                        let mut args = call["effect(".len()..].split(',').map(|a| a.parse());
                        let kind = args.next().unwrap().unwrap();
                        (kind, args.nth(3).unwrap().unwrap())
                    })
                    .collect()
            };
            let sparks = [(6, 0), (6, 0), (6, 1), (6, 1), (6, 9), (6, 5), (6, 3)];
            let heavy = [(4, 9), (4, 13), (4, 3), (4, 1)];
            let smoke = [(4, 2), (4, 0)];
            assert_eq!(effects(0xE, 4, false), sparks);
            assert!(effects(0xE, 5, false).is_empty());
            assert_eq!(
                effects(0xE, 5, true),
                [&heavy[..], &sparks, &smoke].concat()
            );
            assert_eq!(effects(0xB, 4, true), heavy);
        }

        /// `funcs_479E5B` gives a hurt adult hit by an acid round the heavy
        /// flinch (`0x47b360`): clip 6, and when it ends clip 0xA with four
        /// smokes on parts 9, 13, 3 and 1, after the hit's own four.
        #[test]
        fn an_acid_round_gives_a_hurt_adult_the_heavy_flinch() {
            let setup = "w.r = { [0] = 2, 11, 0, 0 } w.vars[6] = 3 w.draws = {}
                         for i = 1, 17 do w.draws[i] = 1 end";
            let (lua, log) = run(&adult(), setup, 1, &["effect", "clip"]);
            let smokes: Vec<&str> = log
                .iter()
                .filter_map(|call| call.strip_prefix("effect(4,15,"))
                .collect();
            assert_eq!(
                smokes,
                [
                    "6100,0,2,0,0,0)",
                    "8100,0,0,0,0,0)",
                    "4100,0,5,0,0,0)",
                    "4100,0,16,0,0,0)",
                    "6100,0,9,0,0,0)",
                    "8100,0,13,0,0,0)",
                    "4100,0,3,0,0,0)",
                    "4100,0,1,0,0,0)",
                ]
            );
            let clips: Vec<&String> = log.iter().filter(|call| call.starts_with("clip")).collect();
            assert_eq!(clips, ["clip(6,0,7)", "clip(10,0,63)"]);
            let (sub, drawn): (i64, i64) = eval(&lua, "return w.r[2], w.drawn");
            assert_eq!((sub, drawn), (2, 17));
        }

        /// A hit during a flinch (`+0x222` set) puts back the flinch's
        /// routine (`+0x1fc`), and `funcs_479E5B` is indexed by that: a
        /// handgun hit in the heavy flinch's clip 0xA carries it on to the
        /// walk, and an acid round's in the light flinch carries the light
        /// one on, with no heavy smokes.
        #[test]
        fn a_hit_during_a_flinch_carries_that_flinch_on() {
            for (hit, kept, smokes) in [(2, "11, 2", 0), (11, "2, 1", 4)] {
                let setup = format!(
                    "w.r = {{ [0] = 2, {hit}, 0, 0 }} w.vars[6] = 3 w.vars[7] = 0x82
                     function e:restore_routine() w.r = {{ [0] = 2, {kept}, 0 }} end"
                );
                let (lua, log) = run(&adult(), &setup, 1, &["effect"]);
                let (r0, r1): (i64, i64) = eval(&lua, "return w.r[0], w.r[1]");
                assert_eq!((r0, r1), (1, 1), "hit {hit:#x}");
                let heavy = log
                    .iter()
                    .filter(|call| call.starts_with("effect(4,15,"))
                    .count();
                assert_eq!(heavy, smokes, "hit {hit:#x}: {log:?}");
            }
        }

        /// The heavy flinch's clip 0xA ends in the walk (`Routine` 1, 1),
        /// and it shakes every fourth frame where the light flinch shakes
        /// every sixteenth.
        #[test]
        fn the_heavy_flinch_walks_on_and_shakes_every_fourth_frame() {
            for (weapon, drawn) in [(11, 2), (2, 0)] {
                let setup = format!(
                    "w.r = {{ [0] = 2, {weapon}, 2, 0 }} w.vars[6] = 3
                     function e:move_cnt() return 4 end"
                );
                let (lua, _) = run(&adult(), &setup, 1, &[]);
                let (r0, r1, count): (i64, i64, i64) = eval(&lua, "return w.r[0], w.r[1], w.drawn");
                assert_eq!(count, drawn, "{weapon:#x}");
                if weapon == 11 {
                    assert_eq!((r0, r1), (1, 1));
                }
            }
        }

        /// The reel's blood every fourth `Timer0` (`FUN_0047a790` sub 2) is
        /// on part 1's `Workm`, at part 9's offset moved by the three draws.
        #[test]
        fn the_reels_blood_is_on_part_9() {
            let setup = "w.r = { [0] = 2, 2, 2, 0 } w.timers = { [0] = 5, 0, 0, 1 }
                         w.draws = { 1, 2, 3, 4 }";
            let (_, log) = run(&adult(), setup, 1, &["effect", "call_effect"]);
            assert_eq!(log, ["effect(0,9,4128,-1024,1,163,262,361)"]);
        }
    }

    /// The giant moth's hits and death (`enemy/3a/enemy.lua`).
    mod moth {
        use super::smg_flame_tyrant_ivy::{eval, run};

        /// The moth on the stub, with the fields its moves read.
        fn moth() -> String {
            format!(
                "w.spd = w.spd or {{ 0, 0, 0 }} w.angle = w.angle or 0 w.y = w.y or 0
                 function e:cdir() return 0, 0 end
                 function e:speed() return w.spd[1], w.spd[2], w.spd[3] end
                 function e:set_speed(x, y, z) w.spd = {{ x, y, z }} end
                 function e:pos() return 0, w.y, 0 end
                 function e:set_pos(x, y, z) w.y = y end
                 function e:player_pos() return 0, 0, 0 end
                 function e:angle() return w.angle end
                 function e:set_angle(v) w.angle = v end
                 function e:direction() return w.dir or 0 end
                 function e:joint() return w.ended end
                 function e:easy() return w.easy end
                 function e:hard_mode() return w.hard end
                 function e:status() return false end
                 function e:move_no() return w.move_no or 0 end
                 function e:distance() return w.distance or 99999 end
                 function e:rot_apply() return 0, 0, 0 end
                 function e:part_rot() return 1, 2, 3 end
                 {}",
                include_str!("../../games/re2/enemy/3a/enemy.lua")
            )
        }

        /// `FUN_004aea70`: a handgun's hit restores the move it was in (here
        /// the rest, `Routine_2` 1) and runs it on this tick, with the blood
        /// at point 12 (effect 0, row 25) and sound 3. `FUN_004aeba0` counts
        /// `B22D` down and wakes it below a third of 150 times `B22D`, also
        /// on HARD; EASY's is of 100.
        #[test]
        fn a_handgun_hit_carries_on_the_move_and_wakes_it_by_thirds() {
            let hit = |life: i64, difficulty: &str| {
                let setup = format!(
                    "w.r = {{ [0] = 2, 2, 0, 0 }} w.vars = {{ [3] = 1, [8] = 2, [15] = 1 }}
                     w.timers[0] = 5 w.life = {life} {difficulty}"
                );
                let (lua, log) = run(&moth(), &setup, 1, &["effect", "sound"]);
                let state: (Vec<i64>, i64, i64, i64) = eval(
                    &lua,
                    "return { w.r[0], w.r[1], w.r[2], w.r[3] }, w.timers[0],
                            w.vars[8], w.vars[4] or 0",
                );
                (state, log)
            };
            let ((routines, timer0, left, shot), log) = hit(99, "");
            assert_eq!((routines, timer0), (vec![1, 0, 1, 0], 4));
            assert_eq!((left, shot), (1, 1));
            assert_eq!(log, ["effect(0,25,8192,0,0,0,-300,0)", "sound(3)"]);
            assert_eq!(hit(100, "").0.2, 2);
            assert_eq!(hit(99, "w.hard = true").0.2, 1);
            assert_eq!(hit(99, "w.easy = true").0.2, 2);
        }

        /// `FUN_004aec90`: a magnum's hit on the floor stops it to rest
        /// (`B243`) with its wings beating (`+0x221`'s 0x80); in the air it's
        /// knocked down, turned 0x100 away, its flight's steering and lunge
        /// gone, with the hit's sound twice.
        #[test]
        fn a_heavy_hit_rests_it_on_the_floor_and_knocks_it_down_in_the_air() {
            let setup = "w.r = { [0] = 2, 6, 0, 0 } w.vars = { [3] = 1, [14] = 5 }";
            let (lua, log) = run(&moth(), setup, 1, &["clip", "sound"]);
            let (routines, rest, flags): (Vec<i64>, i64, i64) = eval(
                &lua,
                "return { w.r[0], w.r[1], w.r[2], w.r[3] }, w.vars[29], w.vars[3]",
            );
            assert_eq!((routines, rest, flags), (vec![1, 0, 0, 0], 1, 0x81));
            assert_eq!(log, ["sound(3)", "clip(3,0,0)"]);
            let setup = "w.r = { [0] = 2, 6, 0, 0 } w.vars = { [2] = 1, [23] = 1, [24] = 1 }";
            let (lua, log) = run(&moth(), setup, 1, &["clip", "sound", "goto_point"]);
            let (routines, lunge, steer): (Vec<i64>, i64, i64) = eval(
                &lua,
                "return { w.r[0], w.r[1], w.r[2], w.r[3] }, w.vars[23], w.vars[24]",
            );
            assert_eq!((routines, lunge, steer), (vec![2, 6, 1, 0], 0, 0));
            assert_eq!(
                log,
                [
                    "sound(3)",
                    "sound(3)",
                    "goto_point(0,0,-256)",
                    "clip(4,0,15)"
                ]
            );
        }

        /// A heavy hit's wings beat for twelve ticks (`FUN_004afc50`), from
        /// the beat's start whatever step the last hit's left (`+0x21f`):
        /// `FUN_004afde0`'s angles on parts 3 and 4, the other way on 5 and 6
        /// (`FUN_004afcb0`), with no yaw and the clip's roll.
        #[test]
        fn a_heavy_hit_beats_the_wings_twelve_times() {
            let setup = "w.r = { [0] = 2, 6, 0, 0 } w.vars = { [3] = 1, [34] = 2 }";
            let (lua, log) = run(&moth(), setup, 14, &["set_part_rot"]);
            assert_eq!(
                log[..4],
                [
                    "set_part_rot(3,-256,0,3)",
                    "set_part_rot(5,256,0,3)",
                    "set_part_rot(4,-256,0,3)",
                    "set_part_rot(6,256,0,3)"
                ]
            );
            let angles: Vec<i32> = log
                .iter()
                .skip(1)
                .step_by(4)
                .map(|call| call.split(',').nth(1).unwrap().parse().unwrap())
                .collect();
            let cycle = [0x100, 0x300, 0x100, -0x100];
            assert_eq!(angles, cycle.repeat(3));
            assert_eq!(eval::<i64>(&lua, "return w.vars[3]"), 1, "0x80 is down");
        }

        /// `FUN_004af540` on the floor: the blood and sound 6, then clip 7;
        /// at its end the body (`Routine_0` 7), which raises `Be_flg`'s 0x42
        /// on its first tick.
        #[test]
        fn a_moth_killed_on_the_floor_lies_down_to_a_body() {
            let setup = "w.r = { [0] = 3, 2, 0, 0 } w.ended = true";
            let (lua, log) = run(
                &moth(),
                setup,
                2,
                &["call_effect", "sound", "clip", "set_died"],
            );
            let (routines, be): (Vec<i64>, i64) =
                eval(&lua, "return { w.r[0], w.r[1], w.r[2], w.r[3] }, w.be");
            assert_eq!(routines, [7, 1, 0, 0]);
            assert_eq!(be & 0x42, 0x42);
            assert_eq!(
                log,
                [
                    "call_effect(0,25,8192,0,0,0,0)",
                    "sound(6)",
                    "clip(7,0,15)",
                    "set_died()"
                ]
            );
        }

        /// `FUN_004af640`: a magnum's kill bleeds from part 2 and from the
        /// head's points 14 to 17 (rows 1 and 12); 9's low hit (`Damage_no`
        /// 3) only bleeds from part 0 (row 4) and part 2.
        #[test]
        fn a_heavy_kill_bleeds_from_the_head() {
            let death = |weapon: u8, damage_no: u8| {
                let setup =
                    format!("w.r = {{ [0] = 3, {weapon}, 0, 0 }} w.damage_no = {damage_no}");
                run(&moth(), &setup, 1, &["effect", "call_effect"]).1
            };
            let magnum = death(6, 0);
            assert_eq!(magnum.len(), 10);
            assert_eq!(magnum[0], "call_effect(0,25,10240,0,2,0,0)");
            assert_eq!(magnum[1], "effect(0,25,10240,0,0,-500,-300,600)");
            assert_eq!(magnum[2], "effect(0,9,10240,0,0,-500,-300,600)");
            assert_eq!(magnum[8], "effect(0,9,10240,0,0,-1000,300,-700)");
            assert_eq!(magnum[9], "call_effect(0,25,10240,0,0,0,0)");
            assert_eq!(
                death(9, 3),
                [
                    "effect(5,1,4096,0,0,0,0,0)",
                    "call_effect(0,25,10240,0,2,0,0)",
                    "effect(5,4,4096,0,0,0,0,0)"
                ]
            );
        }

        /// `FUN_004af640`'s head: part 2 drops dark (0x101010) from where it
        /// was, after an explosive has darkened the body's 13 parts; 9's low
        /// hit leaves both.
        #[test]
        fn a_heavy_kill_knocks_the_head_off() {
            let death = |weapon: u8, damage_no: u8| {
                let setup = format!(
                    "w.r = {{ [0] = 3, {weapon}, 0, 0 }} w.damage_no = {damage_no} w.angle = 7"
                );
                run(&moth(), &setup, 1, &["blow_part", "set_part_rgb"]).1
            };
            let head = "blow_part(2,7,-30,-20,2,1052688,5)";
            assert_eq!(death(6, 0), [head]);
            let grenade = death(9, 0);
            assert_eq!(grenade.len(), 14);
            assert_eq!(grenade[0], "set_part_rgb(0,5251136)");
            assert_eq!(grenade[12], "set_part_rgb(12,5251136)");
            assert_eq!(grenade[13], head);
            assert!(death(9, 3).is_empty());
        }

        /// `FUN_004add20`: it turns its back on the target to the nearest
        /// quarter (from 0x100, facing away at 0x200, to 0x400) at 0x30 a
        /// tick, then hops (`Routine_1` 11, `HOP` 1) to climb (`B228`).
        #[test]
        fn a_shot_moth_turns_its_back_to_the_nearest_quarter() {
            let turn = |ticks: usize| {
                let setup = "w.r = { [0] = 1, 6, 0, 0 } w.angle = 0x100 w.dir = 0xA00";
                let (lua, _) = run(&moth(), setup, ticks, &[]);
                eval::<(i64, i64, i64, i64)>(
                    &lua,
                    "return w.r[1], w.angle, w.vars[21] or 0, w.vars[5] or 0",
                )
            };
            assert_eq!(turn(15), (6, 0x100 + 15 * 0x30, 0, 0));
            assert_eq!(turn(16), (11, 0x400, 1, 1));
        }

        /// `FUN_004b0e80` and `FUN_004b0fd0`: a shot larva (kind 0x2008's
        /// `B224`) bleeds row 0 (effect 0, row 9) and raises its dead flag,
        /// is a body after nine ticks, waits one (the handgun's) and goes
        /// once its shadow (500, and 0x10 a tick of the death) has shrunk 12
        /// a tick to nothing: 53 ticks.
        #[test]
        fn a_shot_larva_shrinks_away_with_its_shadow() {
            let larva = format!(
                "function e:pos() return 0, 0, 0 end
                 function e:player_pos() return 0, 0, 0 end
                 {}",
                include_str!("../../games/re2/enemy/3b/enemy.lua")
            );
            let setup = "w.r = { [0] = 3, 2, 0, 0 } w.vars = { [5] = 1, [6] = 0x1F4 }";
            let names = ["call_effect", "set_died", "kill"];
            let (lua, log) = run(&larva, setup, 9, &names);
            assert_eq!(log, ["call_effect(0,9,6144,0,0,0,0)", "set_died()"]);
            let routines: Vec<i64> = eval(&lua, "return { w.r[0], w.r[1], w.r[2], w.r[3] }");
            assert_eq!(routines, [7, 2, 0, 0]);
            assert_eq!(run(&larva, setup, 62, &names).1.len(), 2);
            assert_eq!(run(&larva, setup, 63, &names).1[2], "kill()");
        }

        /// `FUN_004ae2e0`: a moth that can't fly crawls (`Routine_1` 9) for
        /// the distance over 75 ticks, resting after 31 to 46, and grabs a
        /// player in reach, raising `0x989eec`'s 0x20, which holds `B22C` at
        /// 60 while it's up.
        #[test]
        fn a_moth_that_cannot_fly_crawls_and_grabs() {
            let crawl = |distance: i64| {
                let setup = format!(
                    "w.r = {{ [0] = 1, 9, 0, 0 }} w.draws = {{ 5 }} w.room_enemy = 0
                     w.distance = {distance}"
                );
                let (lua, _) = run(&moth(), &setup, 1, &[]);
                eval::<(Vec<i64>, i64, i64, i64, i64, i64)>(
                    &lua,
                    "return { w.r[1], w.r[2] }, w.timers[0], w.timers[1], w.vars[22],
                            w.room_enemy, w.vars[7] or 0",
                )
            };
            assert_eq!(crawl(3000), (vec![9, 1], 39, 35, 0x18, 0, 0));
            let (routines, .., room_enemy, b22c) = crawl(1000);
            assert_eq!((routines, room_enemy, b22c), (vec![3, 0], 0x20, 0x3C));
        }

        /// `FUN_004aff20`: the flight's blow, missing the player, lands on the
        /// partner in reach, taking nothing; with her out of the player's
        /// company (no `splayer_pos`), or dead, it misses.
        #[test]
        fn the_flights_blow_falls_on_the_partner() {
            let blow = |with: bool, life: i32| {
                let setup = format!(
                    "w.r = {{ [0] = 1, 2, 1, 0 }} w.vars = {{ [24] = 1 }} w.draws = {{ 0 }}
                     function e:l_spl() return 0x40000000 | 1000 end
                     function e:splayer_pos() if {with} then return 0, 0, 0 end end
                     function e:splayer_life() return {life} end
                     function e:splayer_damage_cnt() return 0 end"
                );
                let (lua, log) = run(&moth(), &setup, 1, &["bite_splayer", "sound"]);
                (log, eval::<i64>(&lua, "return w.timers[3]"))
            };
            let bit = vec!["sound(4)".to_string(), "bite_splayer(0)".to_string()];
            assert_eq!(blow(true, 0), (bit, 1));
            assert_eq!(blow(true, -1), (vec![], 0));
            assert_eq!(blow(false, 0), (vec![], 0));
        }

        /// `FUN_004aef60` and `FUN_004af080`: a flame round on the floor
        /// burns 15 of the wings' 30, and they fold (part 6's `Size_x` down
        /// 0x80 a tick to 0x400) before it moves on with 16 ticks of scales;
        /// the round that burns them through blackens them, sizes them from
        /// 0xFFF, and leaves it shedding no more.
        #[test]
        fn flame_rounds_fold_and_then_burn_the_wings_off() {
            let setup =
                "w.r = { [0] = 2, 0xA, 0, 0 } w.vars = { [3] = 1, [9] = 0x1E, [36] = 0x500 }";
            let (lua, log) = run(&moth(), setup, 3, &["sound"]);
            assert_eq!(log, ["sound(3)"]);
            let state: (Vec<i64>, i64, i64) = eval(
                &lua,
                "return { w.r[0], w.r[1], w.r[2], w.r[3] }, w.vars[9], w.vars[3]",
            );
            assert_eq!(state, (vec![2, 0xA, 2, 2], 0xF, 0x81));
            let (lua, _) = run(&moth(), setup, 4, &[]);
            let state: (Vec<i64>, i64, i64) = eval(
                &lua,
                "return { w.r[0], w.r[1], w.r[2], w.r[3] }, w.vars[10], w.vars[3]",
            );
            assert_eq!(state, (vec![1, 1, 0, 0], 0xF, 1));

            let setup = "w.r = { [0] = 2, 0xA, 0, 0 } w.vars = { [3] = 1, [9] = 0xF }";
            let (_, log) = run(&moth(), setup, 1, &["set_part_rgb"]);
            assert_eq!(log.len(), 4);
            assert_eq!(log[0], format!("set_part_rgb(3,{})", 0x1F1F1F));
            let folded = |ticks: usize| {
                let (lua, _) = run(&moth(), setup, ticks, &[]);
                eval::<(Vec<i64>, i64)>(&lua, "return { w.r[0], w.r[2], w.r[3] }, w.vars[3]")
            };
            assert_eq!(folded(24), (vec![2, 2, 1], 0x81));
            assert_eq!(folded(25), (vec![2, 2, 2], 0x81));
            assert_eq!(folded(26), (vec![1, 0, 0], 0));
        }

        /// The fold's beat (`FUN_004afd30`) goes on until the fold ends, not
        /// for a hit's twelve ticks, and leaves their count alone.
        #[test]
        fn folding_wings_beat_until_they_have_folded() {
            let setup = "w.r = { [0] = 2, 0xA, 0, 0 } w.vars = { [3] = 1, [9] = 0xF, [31] = 9 }";
            let (lua, log) = run(&moth(), setup, 25, &["set_part_rot"]);
            assert_eq!(log.len(), 4 * 24);
            assert_eq!(log[92], "set_part_rot(3,256,0,3)");
            assert_eq!(eval::<i64>(&lua, "return w.vars[31]"), 9);
        }

        /// `FUN_004af3b0`: a flamethrower's tick burns 6 of the wings, a light
        /// hit until the last of them, which blackens them and stops it to
        /// fold them.
        #[test]
        fn a_flamethrower_burns_the_wings_six_a_tick() {
            let setup = "w.r = { [0] = 2, 0x10, 0, 0 } w.vars = { [3] = 1, [9] = 0x1E }";
            let (lua, log) = run(&moth(), setup, 1, &["set_part_rgb"]);
            assert!(log.is_empty());
            let state: (i64, i64) = eval(&lua, "return w.r[0], w.vars[9]");
            assert_eq!(state, (1, 24));
            let setup = "w.r = { [0] = 2, 0x10, 0, 0 } w.vars = { [3] = 1, [9] = 6 }";
            let (lua, log) = run(&moth(), setup, 1, &["sound", "set_part_rgb"]);
            assert_eq!(log.len(), 5);
            assert_eq!(log[4], "sound(3)");
            let routines: Vec<i64> = eval(&lua, "return { w.r[0], w.r[1], w.r[2], w.r[3] }");
            assert_eq!(routines, [2, 0x10, 2, 0]);
        }

        /// `FUN_004af840` and `FUN_004af9b0`: an acid round's kill bursts four
        /// scales and greens the body's 13 parts; the spark shot's sparks at
        /// part 2, blues them and raises 45 ticks of dust.
        #[test]
        fn acid_and_spark_kills_colour_the_body() {
            let death = |weapon: u8| {
                let setup = format!("w.r = {{ [0] = 3, {weapon}, 0, 0 }}");
                let (lua, log) = run(&moth(), &setup, 1, &["effect", "set_part_rgb"]);
                (log, eval::<i64>(&lua, "return w.vars[12] or 0"))
            };
            let (acid, _) = death(0xB);
            assert_eq!(
                acid[..4]
                    .iter()
                    .filter(|c| c.starts_with("effect("))
                    .count(),
                4
            );
            assert_eq!(acid[4], format!("set_part_rgb(0,{})", 0x301040));
            assert_eq!(
                acid.iter()
                    .filter(|c| c.starts_with("set_part_rgb"))
                    .count(),
                13
            );
            let (spark, dust) = death(0xE);
            assert_eq!(spark[0], "effect(4,12,8192,0,2,0,0,0)");
            assert_eq!(spark[1], format!("set_part_rgb(0,{})", 0x3F3F4F));
            assert_eq!(dust, 0x2C);
        }

        /// The larvae on the stub, with the fields their moves read.
        fn larva() -> String {
            format!(
                "w.y = w.y or 0 w.spd = {{ 0, 0, 0 }}
                 function e:pos() return 0, w.y, 0 end
                 function e:set_pos_y(y) w.y = y end
                 function e:speed() return w.spd[1], w.spd[2], w.spd[3] end
                 function e:set_speed(x, y, z) w.spd = {{ x, y, z }} end
                 function e:player_pos() return 1000, 0, 2000 end
                 function e:distance() return w.distance or 99999 end
                 function e:spawn() return 1 end
                 {}",
                include_str!("../../games/re2/enemy/3b/enemy.lua")
            )
        }

        /// `FUN_004b0ad0` and `FUN_004b0bd0`: room 614's nest, its count run
        /// out, draws for a drop (8 in 16) of five (4 in 16, else two), and
        /// drops them from 112 short of to 128 past where the player stands,
        /// at its own height, a draw's ticks apart.
        #[test]
        fn the_nest_drops_larvae_where_the_player_stands() {
            let setup = "w.r = { [0] = 1, 2, 0, 1 } w.timers[0] = 1 w.vars = { [10] = 24 }
                         w.draws = { 0, 4, 7, 7, 1 } w.y = -5400
                         function e:sce_free() return 1 end";
            let (lua, log) = run(&larva(), setup, 2, &["spawn", "place_spawn"]);
            let calls: Vec<&str> = log.iter().map(|c| &c[..c.find("table").unwrap()]).collect();
            assert_eq!(calls, ["place_spawn(1000,-5400,2000,0,"]);
            let state: (Vec<i64>, i64, i64, i64) = eval(
                &lua,
                "return { w.r[2], w.r[3] }, w.timers[0], w.vars[7], w.vars[3]",
            );
            assert_eq!(state, (vec![1, 1], 2, 4, 1));

            // Two ticks on, the rest: one at the far corner, a draw of no
            // wait, and three more at the near one.
            let setup = setup.replace("1 } w.y", "1, 15, 0, 2 } w.y");
            let (lua, log) = run(&larva(), &setup, 5, &["place_spawn"]);
            let calls: Vec<&str> = log.iter().map(|c| &c[..c.find("table").unwrap()]).collect();
            let near = "place_spawn(888,-5400,1888,0,";
            assert_eq!(
                calls,
                [
                    "place_spawn(1000,-5400,2000,0,",
                    "place_spawn(1128,-5400,1888,0,",
                    near,
                    near,
                    near
                ]
            );
            let state: (Vec<i64>, i64) = eval(&lua, "return { w.r[2], w.r[3] }, w.vars[7]");
            assert_eq!(state, (vec![2, 0], 0xFF));

            // A drop of two, the second draw outside 0x990, with no waits.
            let setup = "w.r = { [0] = 1, 2, 0, 1 } w.timers[0] = 1 w.vars = { [10] = 24 }
                         w.draws = { 0, 0 } function e:sce_free() return 1 end";
            let (lua, log) = run(&larva(), setup, 2, &["place_spawn"]);
            assert_eq!(log.len(), 2);
            assert_eq!(eval::<i64>(&lua, "return w.vars[7]"), 0xFF);
        }

        /// `FUN_004b09c0`: a dropped larva falls, faster by 40 a tick to 600,
        /// to the floor, where it sounds and crawls.
        #[test]
        fn a_dropped_larva_falls_to_the_floor() {
            let fall = |ticks: usize| {
                let setup = "w.r = { [0] = 1, 1, 0, 0 } w.y = -5400";
                let (lua, log) = run(&larva(), setup, ticks, &["sound"]);
                (eval::<(i64, i64)>(&lua, "return w.r[1], w.y"), log)
            };
            assert_eq!(fall(15), ((1, -40), vec![]));
            assert_eq!(fall(16), ((0, 0), vec!["sound(1)".to_string()]));
        }

        /// `FUN_004b0710`: a larva within 1800 facing the player may bite (a
        /// draw's 8 in 16), when none has for 90 ticks; it rears 30 ticks and
        /// bites (effect kind 0x2B on part 2) and crawls on.
        #[test]
        fn a_larva_rears_and_bites() {
            let setup = "w.r = { [0] = 1, 0, 0, 1 } w.room_enemy = 0 w.distance = 1000
                         w.draws = { 2 }";
            let (lua, _) = run(&larva(), setup, 1, &[]);
            let state: (i64, i64, i64) = eval(&lua, "return w.r[2], w.room_enemy, w.vars[1]");
            assert_eq!(state, (1, 0x10, 0x5A));
            let setup = "w.r = { [0] = 1, 0, 1, 0 }";
            let (lua, log) = run(&larva(), setup, 31, &["effect", "sound"]);
            assert_eq!(log, ["effect(43,0,4096,0,2,0,0,0)", "sound(0)"]);
            let routines: Vec<i64> = eval(&lua, "return { w.r[0], w.r[1], w.r[2], w.r[3] }");
            assert_eq!(routines, [1, 0, 0, 0]);
        }
    }

    /// G1 in room 219 (`Type` 2): the init's start and routine 11, the landing.
    mod em2c {
        use super::smg_flame_tyrant_ivy::{eval, run};

        /// `Em_2C` on the stub, with `Joint_move` logged and ending when
        /// `w.ended` says.
        fn em2c() -> String {
            format!(
                "function e:joint(late)
                     LOG[#LOG + 1] = 'joint(' .. late .. ')'
                     return w.ended or false
                 end
                 function e:sce_free(index) return index == 0 and (w.free or 0) or 0 end
                 {}",
                include_str!("../../games/re2/enemy/2c/enemy.lua")
            )
        }

        /// `FUN_00483ce0`: the routine, a pose of clip 0 at the frame and
        /// blend the work's memory held (the setup's vars, as its `Life`),
        /// `Damage_cnt` 0x80, `Be_flg`'s 0x44A and the three flames of
        /// `FUN_00483da0` on parts 0 to 2.
        #[test]
        fn the_init_poses_it_as_its_memory_held_and_lights_three_flames() {
            let setup = "w.vars = { [0] = -7172, 3, 174 } w.be = 1";
            let names = ["clip", "joint", "set_damage_cnt", "set_shadow", "effect"];
            let (lua, log) = run(&em2c(), setup, 1, &names);
            assert_eq!(
                log,
                [
                    "clip(0,3,174)",
                    "joint(4096)",
                    "set_damage_cnt(128)",
                    "set_shadow(0)",
                    "effect(5,1,5632,0,0,0,0,0)",
                    "effect(5,1,5632,0,1,0,200,0)",
                    "effect(5,1,4608,0,2,0,0,-100)",
                ]
            );
            let state: (Vec<i64>, i64, i64) = eval(
                &lua,
                "return { w.r[0], w.r[1], w.r[2], w.r[3] }, w.life, w.be",
            );
            assert_eq!(state, (vec![1, 0, 0, 0], -7172, 0x44B));
            // With nothing handed over, each is 0.
            let (lua, log) = run(&em2c(), "", 1, &["clip"]);
            assert_eq!(log, ["clip(0,0,0)"]);
            assert_eq!(eval::<i64>(&lua, "return w.life"), 0);
        }

        /// `FUN_00483d40`: nothing until the room's script sets `Sce_free0`,
        /// then clip 0 from its start, once; `Routine_1` 2 plays nothing
        /// more, and neither does a `Routine_0` past 1.
        #[test]
        fn the_move_waits_for_sce_free0_and_plays_the_clip_once() {
            let waiting = "w.r = { [0] = 1, 0, 0, 0 }";
            let (lua, log) = run(&em2c(), waiting, 3, &["clip", "joint"]);
            assert!(log.is_empty(), "{log:?}");
            assert_eq!(eval::<i64>(&lua, "return w.r[1]"), 0);

            let (lua, log) = run(
                &em2c(),
                &format!("{waiting} w.free = 1"),
                3,
                &["clip", "joint"],
            );
            assert_eq!(
                log,
                ["clip(0,0,0)", "joint(4096)", "joint(4096)", "joint(4096)"]
            );
            assert_eq!(eval::<i64>(&lua, "return w.r[1]"), 1);

            let ending = "w.r = { [0] = 1, 1, 0, 0 } w.ended = true";
            let (lua, log) = run(&em2c(), ending, 3, &["clip", "joint"]);
            assert_eq!(log, ["joint(4096)"], "the clip's last frame, and no more");
            assert_eq!(eval::<i64>(&lua, "return w.r[1]"), 2);

            let other = "w.r = { [0] = 2, 0, 0, 0 } w.free = 1";
            let (lua, log) = run(&em2c(), other, 2, &["clip", "joint", "effect"]);
            assert!(log.is_empty(), "{log:?}");
            assert_eq!(eval::<i64>(&lua, "return w.r[0]"), 2);
        }
    }

    mod em3f {
        use super::smg_flame_tyrant_ivy::{eval, run};

        /// `Em_3F` on the stub: a clip of 60 frames, and the parts' places
        /// under their parents from the model's (-249 for part 1, 0 for part
        /// 2 and -38 for the clamps, which the shut pose's 94, -103 and 112
        /// are 343, -103 and 150 from).
        fn em3f() -> String {
            format!(
                "w.parts = {{ [1] = -249, [2] = 0, [4] = -38, [6] = -38, [8] = -38, [10] = -38 }}
                 w.kind = 0 w.free = w.free or 0 w.cnt = w.cnt or 0
                 function e:part_offset(part) return 7, w.parts[part], 9 end
                 function e:set_part_offset(part, x, y, z)
                     assert(x == 7 and z == 9)
                     w.parts[part] = y
                 end
                 function e:clip(clip, count, hokan) w.cnt = count end
                 function e:move_cnt() return w.cnt end
                 function e:joint(late)
                     LOG[#LOG + 1] = 'joint(' .. late .. ')'
                     w.cnt = w.cnt + 1
                     if w.cnt < 60 then return false end
                     w.cnt = 0
                     return true
                 end
                 function e:kind() return w.kind end
                 function e:set_kind(kind) w.kind = kind end
                 function e:sce_free(index) return index == 0 and w.free or 0 end
                 function e:set_sce_free(index, value) w.free = value end
                 {}",
                include_str!("../../games/re2/enemy/3f/enemy.lua")
            )
        }

        const PARTS: &str = "return { w.parts[1], w.parts[2], w.parts[4], w.parts[6], w.parts[8], \
                             w.parts[10] }";
        const ROUTINES: &str = "return { w.r[0], w.r[1], w.r[2], w.r[3] }";

        /// `FUN_004b1410`: `Routine_0` 2, a pose of clip 0's first frame,
        /// `Type`'s 0x4000, `Be_flg`'s 2 and 8, no box (`nOba` 0) and no
        /// shadow; `Life` is what the work's memory held (the setup's var).
        #[test]
        fn the_init_leaves_it_waiting_as_a_prop() {
            let names = ["joint", "set_oba_count", "set_shadow"];
            let (lua, log) = run(&em3f(), "w.vars = { [0] = 17677 } w.be = 1", 1, &names);
            assert_eq!(log, ["joint(0)", "set_oba_count(0)", "set_shadow(0)"]);
            assert_eq!(eval::<Vec<i64>>(&lua, ROUTINES), [2, 0, 0, 0]);
            let state: (i64, i64, i64, i64) = eval(&lua, "return w.life, w.kind, w.be, w.cnt");
            assert_eq!(state, (17677, 0x4000, 0xB, 1));
            // `Routine_0` 2 is `nullsub`: nothing more happens.
            let (lua, log) = run(
                &em3f(),
                "w.r = { [0] = 2, 0, 0, 0 } w.cnt = 1",
                5,
                &["joint"],
            );
            assert!(log.is_empty(), "{log:?}");
            assert_eq!(eval::<Vec<i64>>(&lua, PARTS), [-249, 0, -38, -38, -38, -38]);
        }

        /// `FUN_004b1480`: over the clip's 60 frames part 1 goes down by 11,
        /// 12 and 11 a frame (frames 0 to 29), part 2 up by 12 and then 13
        /// (40 to 47) and the clamps down by 12 and 11 (47 to 59), which ends
        /// where `FUN_004b15e0` puts them, back in `Routine_0` 2.
        #[test]
        fn the_shutting_moves_the_parts_frame_by_frame() {
            let after = |ticks: usize| {
                let (lua, _) = run(&em3f(), "w.r = { [0] = 1, 0, 0, 0 } w.cnt = 5", ticks, &[]);
                (
                    eval::<Vec<i64>>(&lua, PARTS),
                    eval::<Vec<i64>>(&lua, ROUTINES),
                )
            };
            assert_eq!(
                after(1),
                (vec![-238, 0, -38, -38, -38, -38], vec![1, 1, 0, 0])
            );
            assert_eq!(after(10).0[0], -249 + 110);
            assert_eq!(after(23).0[0], -249 + 110 + 156);
            assert_eq!(after(30).0, [94, 0, -38, -38, -38, -38]);
            assert_eq!(
                after(40).0,
                [94, 0, -38, -38, -38, -38],
                "frames 30 to 39 move nothing"
            );
            assert_eq!(after(41).0[1], -12);
            assert_eq!(after(47).0, [94, -90, -38, -38, -38, -38]);
            assert_eq!(
                after(48).0,
                [94, -103, -26, -26, -26, -26],
                "frame 47 moves both"
            );
            assert_eq!(after(54).0[2], -38 + 84);
            assert_eq!(
                after(59),
                (vec![94, -103, 101, 101, 101, 101], vec![1, 1, 0, 0])
            );
            assert_eq!(
                after(60),
                (vec![94, -103, 112, 112, 112, 112], vec![2, 0, 0, 0])
            );
            assert_eq!(after(70), after(60), "and holds");
        }

        /// `Em_3F`'s tail and `FUN_004b15e0`: a `Sce_free0` of 1 is taken as
        /// `Routine_0` 3 (after this tick's routine, and cleared), which puts
        /// the parts where the shutting leaves them on the clip's last frame
        /// and goes back to `Routine_0` 2. Another value does nothing.
        #[test]
        fn sce_free0_of_1_stands_it_shut_at_once() {
            let waiting = "w.r = { [0] = 2, 0, 0, 0 } w.cnt = 1";
            let (lua, log) = run(&em3f(), &format!("{waiting} w.free = 1"), 1, &["joint"]);
            assert!(log.is_empty(), "{log:?}");
            assert_eq!(eval::<Vec<i64>>(&lua, ROUTINES), [3, 0, 0, 0]);
            assert_eq!(eval::<i64>(&lua, "return w.free"), 0);
            assert_eq!(eval::<Vec<i64>>(&lua, PARTS), [-249, 0, -38, -38, -38, -38]);

            let (lua, log) = run(&em3f(), &format!("{waiting} w.free = 1"), 2, &["joint"]);
            assert_eq!(log, ["joint(0)"]);
            assert_eq!(eval::<Vec<i64>>(&lua, ROUTINES), [2, 0, 0, 0]);
            assert_eq!(
                eval::<Vec<i64>>(&lua, PARTS),
                [94, -103, 112, 112, 112, 112]
            );

            let (lua, _) = run(&em3f(), &format!("{waiting} w.free = 2"), 3, &[]);
            assert_eq!(eval::<Vec<i64>>(&lua, ROUTINES), [2, 0, 0, 0]);
            assert_eq!(eval::<i64>(&lua, "return w.free"), 2);

            // In the middle of the shutting it starts over from the last frame.
            let shutting = "w.r = { [0] = 1, 1, 0, 0 } w.cnt = 20 w.free = 1";
            let (lua, _) = run(&em3f(), shutting, 2, &[]);
            assert_eq!(eval::<Vec<i64>>(&lua, ROUTINES), [2, 0, 0, 0]);
            assert_eq!(
                eval::<Vec<i64>>(&lua, PARTS),
                [94, -103, 112, 112, 112, 112]
            );
        }
    }

    mod em3e {
        use super::smg_flame_tyrant_ivy::{eval, run};

        /// `Em_3E` on the stub: every clip is three frames long, played
        /// forward from frame 0 or backward from its end, and `w.plays`
        /// lists each tick's calls.
        fn em3e() -> String {
            format!(
                "w.kind = 0 w.cnt = w.cnt or 0 w.plays = {{}}
                 function e:clip(clip, count, hokan)
                     w.cnt = count
                     w.plays[#w.plays + 1] = 'clip ' .. clip .. ' ' .. count .. ' ' .. hokan
                 end
                 function e:joint(late, reverse)
                     w.plays[#w.plays + 1] = 'joint ' .. late .. (reverse and ' back' or '')
                     w.cnt = w.cnt + 1
                     if w.cnt < 3 then return false end
                     w.cnt = 0
                     return true
                 end
                 function e:kind() return w.kind end
                 function e:set_kind(kind) w.kind = kind end
                 {}",
                include_str!("../../games/re2/enemy/3e/enemy.lua")
            )
        }

        const ROUTINES: &str = "return { w.r[0], w.r[1], w.r[2], w.r[3] }";
        const PLAYS: &str = "return w.plays";

        /// The arm asked for `Routine_1` `one`, after `ticks` ticks: its
        /// routines and what it played.
        fn asked(one: u8, ticks: usize) -> (Vec<i64>, Vec<String>) {
            let setup = format!("w.r = {{ [0] = 1, {one}, 0, 0 }} w.cnt = 1");
            let (lua, _) = run(&em3e(), &setup, ticks, &[]);
            (eval(&lua, ROUTINES), eval(&lua, PLAYS))
        }

        /// `FUN_004b1240`: `Routine_0` 2, a pose of clip 0's first frame,
        /// `Type`'s 0x4000, `Be_flg`'s 2 and 8, no box and no shadow, and
        /// its ten words from `+0x218` cleared; `Life` is what the work's
        /// memory held (the setup's var 0).
        #[test]
        fn the_init_leaves_it_waiting_as_a_prop() {
            let setup = "w.vars = { [0] = 108, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15 } w.be = 1";
            let names = ["set_oba_count", "set_shadow"];
            let (lua, log) = run(&em3e(), setup, 1, &names);
            assert_eq!(log, ["set_oba_count(0)", "set_shadow(0)"]);
            assert_eq!(eval::<Vec<String>>(&lua, PLAYS), ["clip 0 0 0", "joint 0"]);
            assert_eq!(eval::<Vec<i64>>(&lua, ROUTINES), [2, 0, 0, 0]);
            let state: (i64, i64, i64) = eval(&lua, "return w.life, w.kind, w.be");
            assert_eq!(state, (108, 0x4000, 0xB));
            let vars: Vec<i64> = eval(
                &lua,
                "local t = {} for i = 0, 11 do t[#t + 1] = w.vars[i] end return t",
            );
            assert_eq!(vars, [108, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 15]);
            // `Routine_0` 2 and 3 are `nullsub`: nothing more happens.
            for zero in [2, 3] {
                let waiting = format!("w.r = {{ [0] = {zero}, 13, 0, 0 }}");
                let (lua, _) = run(&em3e(), &waiting, 5, &[]);
                assert!(eval::<Vec<String>>(&lua, PLAYS).is_empty());
                assert_eq!(eval::<Vec<i64>>(&lua, ROUTINES), [zero, 13, 0, 0]);
            }
        }

        /// `FUN_004b12e0`, `Routine_1` 10: clip 0 and then clip 1, each from
        /// its start with a blend of 7 frames. The tick clip 0 ends starts
        /// clip 1 and plays its first frame too, and clip 1's end gives
        /// `Routine_0` 2 with `Routine_1` left at 13.
        #[test]
        fn a_pair_plays_two_clips_with_no_tick_between() {
            let (routines, plays) = asked(10, 1);
            assert_eq!(routines, [1, 12, 0, 0]);
            assert_eq!(plays, ["clip 0 0 7", "joint 512"]);
            assert_eq!(asked(10, 2).0, [1, 12, 0, 0]);
            let (routines, plays) = asked(10, 3);
            assert_eq!(routines, [1, 13, 0, 0]);
            assert_eq!(
                plays[3..],
                ["joint 512", "clip 1 0 7", "joint 512"],
                "clip 0's last frame and clip 1's first, on one tick"
            );
            assert_eq!(asked(10, 4).0, [1, 13, 0, 0]);
            let (routines, plays) = asked(10, 5);
            assert_eq!(routines, [2, 13, 0, 0]);
            assert_eq!(plays.len(), 8);
            assert_eq!(asked(10, 9), (routines, plays), "and holds");
        }

        /// `Routine_1` 11: the pair backward, clip 1 and then clip 0, each
        /// from its end.
        #[test]
        fn the_pair_backward_plays_clip_1_first() {
            let (routines, plays) = asked(11, 5);
            assert_eq!(routines, [2, 13, 0, 0]);
            assert_eq!(
                plays,
                [
                    "clip 1 0 7",
                    "joint 512 back",
                    "joint 512 back",
                    "joint 512 back",
                    "clip 0 0 7",
                    "joint 512 back",
                    "joint 512 back",
                    "joint 512 back",
                ]
            );
        }

        /// Any other `Routine_1` is one clip, `Routine_1 >> 1`, backward for
        /// its bit 0: the room's 8 is clip 4 and its 5 clip 2 backward.
        #[test]
        fn another_number_plays_one_clip_forward_or_backward() {
            let (routines, plays) = asked(8, 1);
            assert_eq!(routines, [1, 13, 0, 0]);
            assert_eq!(plays, ["clip 4 0 7", "joint 512"]);
            let (routines, plays) = asked(8, 3);
            assert_eq!(routines, [2, 13, 0, 0]);
            assert_eq!(plays.len(), 4);

            let (routines, plays) = asked(5, 3);
            assert_eq!(routines, [2, 13, 0, 0]);
            assert_eq!(
                plays,
                [
                    "clip 2 0 7",
                    "joint 512 back",
                    "joint 512 back",
                    "joint 512 back"
                ]
            );
        }

        /// A clip asked for after a backward one plays forward again: each
        /// request sets the direction (`+0x218`) anew.
        #[test]
        fn each_request_sets_its_own_direction() {
            let setup = "w.r = { [0] = 1, 5, 0, 0 } w.cnt = 1";
            let (lua, _) = run(&em3e(), setup, 3, &[]);
            assert_eq!(eval::<Vec<i64>>(&lua, ROUTINES), [2, 13, 0, 0]);
            lua.load("w.r[0] = 1 w.r[1] = 8 w.plays = {} update(e)")
                .exec()
                .unwrap();
            assert_eq!(
                eval::<Vec<String>>(&lua, PLAYS),
                ["clip 4 0 7", "joint 512"]
            );
            lua.load("w.r[0] = 1 w.r[1] = 10 w.plays = {} update(e)")
                .exec()
                .unwrap();
            assert_eq!(
                eval::<Vec<String>>(&lua, PLAYS),
                ["clip 0 0 7", "joint 512"]
            );
        }
    }

    /// `part_offset` and `set_part_offset`: a part's place is the
    /// skeleton's until the work puts its own there, part by part.
    #[test]
    fn a_parts_place_is_the_skeletons_until_the_work_sets_its_own() {
        use crate::player2::{part_place, part_places};
        let skeleton = [[0, -100, 0], [5, -249, 6], [0, 0, 0]];
        let mut own = Vec::new();
        assert_eq!(part_place(&skeleton, &own, 1), Some([5, -249, 6]));
        assert_eq!(part_place(&skeleton, &own, 3), None);
        super::set_part_offset(&mut own, 3, 1, [5, -238, 6]).unwrap();
        super::set_part_offset(&mut own, 3, 2, [0, -12, 0]).unwrap();
        super::set_part_offset(&mut own, 3, 1, [5, -227, 6]).unwrap();
        // The root's place is the clip's, with a skeleton or without one.
        assert!(super::set_part_offset(&mut own, 3, 0, [1, 2, 3]).is_err());
        assert!(super::set_part_offset(&mut Vec::new(), 0, 0, [1, 2, 3]).is_err());
        // A part the skeleton doesn't have, and one the work can't hold
        // (which isn't part 0 or 1 of a longer skeleton).
        super::set_part_offset(&mut own, 3, 3, [1, 2, 3]).unwrap();
        super::set_part_offset(&mut own, 300, 256, [1, 2, 3]).unwrap();
        super::set_part_offset(&mut own, 300, 257, [1, 2, 3]).unwrap();
        assert_eq!(own, [(1, [5, -227, 6]), (2, [0, -12, 0])]);
        assert_eq!(part_place(&skeleton, &own, 0), Some([0, -100, 0]));
        assert_eq!(part_place(&skeleton, &own, 1), Some([5, -227, 6]));
        assert_eq!(
            part_places(&skeleton, &own),
            [[0, -100, 0], [5, -227, 6], [0, -12, 0]]
        );
    }

    /// G3's leap onto room 509's train and down by the player (routine 7,
    /// `FUN_00498900`).
    mod g3_leap {
        use super::smg_flame_tyrant_ivy::{eval, run};

        fn g3() -> String {
            super::with_spurt(include_str!("../../games/re2/enemy/33/enemy.lua"))
        }

        /// A G3 that moves by its speed, beside a player who can be hit from
        /// anywhere, on a clip that never ends unless `ENDS`.
        const BODY: &str = "
            AT, SPEED, TO, KIND = { 0, 0, -0x40D8 }, { 0, 0, 0 }, { 0, 0 }, 0
            function e:pos() return AT[1], AT[2], AT[3] end
            function e:set_pos(x, y, z) AT = { x, y, z } end
            function e:speed() return SPEED[1], SPEED[2], SPEED[3] end
            function e:set_speed(x, y, z) SPEED = { x, y, z } end
            function e:add_speed_xyz()
                AT = { AT[1] + SPEED[1], AT[2] + SPEED[2], AT[3] }
            end
            e.add_speed_xyz_at = e.add_speed_xyz
            function e:hypot(x, z) return (x * x + z * z) ^ 0.5 // 1 | 0 end
            function e:kind() return KIND end
            function e:set_kind(v) KIND = v end
            function e:guide_at() return 3 end
            function e:guide_middle(area) AREA = area return 1417, -23754 end
            function e:set_dest(x, z) TO = { x, z } end
            function e:dest() return TO[1], TO[2] end
            function e:player_pos() return 5000, 0, 8000 - 0x40D8 end
            function e:easy() return false end
            function e:joint() return ENDS or false end
            function e:now_seq() return SEQ or 0 end
            function e:player_life() return 200 end
            function e:cdir_player() return true end
            function e:player_part_point() return nil end
            function e:drawn_part_point() return nil end
            function e:part_point() return 0, 0, 0 end
            function e:rot_apply() return 0, 0, 0 end
            function e:rotate() return 0, 0 end
            function e:morph_weights() return 0, 0, 0, 0 end
            function e:sca_struck() return false end
            function e:sca_info() return 0 end";

        /// Every routine G3 starts (`FUN_00496c90`'s 1 to 9) moves it: one
        /// without a branch would leave it standing until it's killed.
        #[test]
        fn each_routine_g3_can_start_moves_it() {
            for one in 1..=10 {
                let setup = format!("{BODY} w.r = {{ [0] = 1, {one}, 0, 0 }}");
                let (_, log) = run(&g3(), &setup, 2, &["clip", "joint"]);
                // 10, which nothing starts, has none.
                assert_eq!(log.is_empty(), one == 10, "{one}");
            }
        }

        /// Kind 9 of `DAT_0052a828`'s blood (effect 0, row 5, `0x2000`), which
        /// drips: from part 6 in the kill, on the clip's frame `0x100000`
        /// (`0x498630`), and from parts 1 and 2 as a dying G3 climbs
        /// (`0x499e00`, `g3_acid_509` tick 1812), each by a `Rnd` whose low
        /// nibble's bit `0x17E4` has. The kill's tick ends on its look's `Rnd`.
        #[test]
        fn a_killing_g3_and_a_dying_one_drip_blood() {
            let blood = |setup: &str| {
                let setup = format!(
                    "{BODY} {setup}
                     function e:drawn_part_point(part) return part, 0, 0 end"
                );
                let (lua, log) = run(&g3(), &setup, 1, &["call_effect"]);
                (log, eval::<i64>(&lua, "return w.drawn"))
            };
            let row_5 = |part: i64| format!("call_effect(0,5,8192,0,{part},0,0)");
            let kill = "w.r = { [0] = 1, 6, 1, 1 } SEQ = 0x100000";
            let row_1 = "call_effect(0,1,8192,0,6,0,0)".to_string();
            assert_eq!(
                blood(&format!("{kill} w.draws = {{ 1, 1, 2 }}")),
                (vec![row_1, row_5(6)], 4)
            );
            assert_eq!(
                blood(&format!("{kill} w.draws = {{ 0, 0 }}")),
                (vec![], 3),
                "neither's bit"
            );
            let climb = "w.r = { [0] = 3, 0xB, 6, 0 } w.vars[23] = 1";
            assert_eq!(
                blood(&format!("{climb} w.draws = {{ 2, 5 }}")).0,
                [row_5(1), row_5(2)]
            );
            assert_eq!(
                blood(&format!("{climb} w.draws = {{ 2, 0 }}")).0,
                [row_5(1)]
            );
            assert_eq!(blood(&format!("{climb} w.draws = {{ 0, 2 }}")).0, [""; 0]);
        }

        /// It leaps up (`Routine_2` 0) to its place over the train, waits there
        /// out of play as long as the player's distance from it asks (1), and
        /// comes down (2) at the middle of the guide area for the player's,
        /// in play again. Landing on the player takes no life.
        #[test]
        fn g3_leaps_over_the_train_and_lands_by_the_player() {
            let setup = format!("{BODY} w.r = {{ [0] = 1, 7, 0, 0 }} SEQ = 0x10000");
            let (lua, _) = run(&g3(), &setup, 1, &[]);
            let ticks = |code: &str| -> i64 {
                eval(
                    &lua,
                    &format!(
                        "local n = 0
                         while not ({code}) and n < 200 do update(e) n = n + 1 end
                         return n"
                    ),
                )
            };
            // Off the floor from the clip's frame 0x10000, unhurt.
            assert_eq!(eval::<i64>(&lua, "return w.r[3]"), 2);
            assert!(ticks("w.r[2] == 1") < 200);
            assert_eq!(
                eval::<Vec<i64>>(&lua, "return { AT[1], AT[2], AT[3], w.vars[32] }"),
                [5000, -6000, -0x40D8, 6]
            );
            // The player is 8000 from there, and G3 walks 52 a tick.
            lua.load("function e:spd() SPEED = { 52, 0, 0 } end")
                .exec()
                .unwrap();
            assert_eq!(ticks("w.r[2] == 2"), 8000 / 16 / 52 + 1);
            assert_eq!(eval::<i64>(&lua, "return KIND"), 0x4400);
            assert!(ticks("w.r[3] == 3") < 200);
            assert_eq!(
                eval::<Vec<i64>>(&lua, "return { AT[1], AT[2], AT[3], KIND, AREA }"),
                [1417, 0, -23754, 0, 10]
            );
            // Clip 0xe: the shake, and its end.
            lua.load("LOG = {} SEQ = 0x8000000 update(e) ENDS = true SEQ = 0 update(e)")
                .exec()
                .unwrap();
            let log: Vec<String> = eval(&lua, "return LOG");
            assert!(log.iter().any(|call| call == "set_status(4)"), "{log:?}");
            assert!(!log.iter().any(|call| call.starts_with("pl_life_down")));
            // Back to the walk, with a rest from leaping of 60 or 120 ticks.
            let rest: (i64, i64) = eval(&lua, "return w.r[1], w.vars[4]");
            assert_eq!(rest.0, 2);
            assert!(matches!(rest.1, 0x3C | 0x78), "{rest:?}");
        }

        /// On a swipe's frame 0x1000000 the arm strikes a wall within 100 of
        /// it (`FUN_00497df0`): sound 5 and an effect at the part, the one
        /// before and the one after. Past the train's ends it doesn't ask.
        #[test]
        fn g3s_arm_strikes_a_wall_between_the_trains_ends() {
            let swing = |routine: &str, seq: i64, x: i64, wall: bool| {
                let setup = format!(
                    "{BODY} w.r = {{ [0] = 1, {routine} }} SEQ = {seq} PARTS = {{}}
                     function e:drawn_part_point(part) PARTS[#PARTS + 1] = part return {x}, -2000, -16000 end
                     function e:sca_touch(x, y, z, radius, mask)
                         ASKED = {{ x, z, radius, mask }}
                         return {wall}
                     end"
                );
                let (lua, log) = run(&g3(), &setup, 1, &["sound", "call_effect"]);
                (
                    log.iter().any(|call| call == "sound(5)"),
                    log.iter()
                        .filter(|call| call.starts_with("call_effect(1,6,"))
                        .count(),
                    eval::<Vec<i64>>(&lua, "return ASKED or {}"),
                    eval::<Vec<i64>>(&lua, "return PARTS"),
                )
            };
            for routine in ["4, 1, 0", "5, 1, 1"] {
                let (sound, effects, asked, parts) = swing(routine, 0x1000000, 0, true);
                assert!(sound, "{routine}");
                assert_eq!(effects, 3, "{routine}");
                assert_eq!(asked, [0, -16000, 100, 0x400], "{routine}");
                let [.., arm, before, at, after] = parts[..] else {
                    panic!("{routine}: {parts:?}")
                };
                assert_eq!([before, at, after], [arm - 1, arm, arm + 1], "{routine}");
                for (seq, x, wall) in [
                    (0, 0, true),
                    (0x1000000, 0, false),
                    (0x1000000, -0xE74, true),
                    (0x1000000, 0x3C28, true),
                ] {
                    let (sound, effects, ..) = swing(routine, seq, x, wall);
                    assert_eq!((sound, effects), (false, 0), "{routine} {seq:#x} {x}");
                }
            }
        }

        /// A swipe that hits bleeds from the player's part 8
        /// (`FUN_0049add0` on `pPl`).
        #[test]
        fn g3s_swipe_bleeds_the_player() {
            let setup = format!(
                "{BODY} w.r = {{ [0] = 1, 4, 1, 0 }} SEQ = 0x10000
                 function e:rot_apply() return 5000, 0, 8000 - 0x40D8 end
                 function e:part_point() return 5000, 0, 8000 - 0x40D8 end
                 function e:pos() return 5000, 0, 8000 - 0x40D8 end
                 function e:drawn_part_point() return 5000, 0, 8000 - 0x40D8 end
                 function e:player_part_point(part) return part, 21, 22 end"
            );
            let (_, log) = run(&g3(), &setup, 1, &["pl_life_down", "call_effect"]);
            assert!(
                log.iter().any(|call| call.starts_with("pl_life_down(")),
                "{log:?}"
            );
            assert!(
                log.iter()
                    .any(|call| call.starts_with("call_effect(") && call.ends_with(",8,21,22)")),
                "{log:?}"
            );
        }

        /// `FUN_0049b130` leaves the way from its part 3 to the player in the
        /// player's `Timer0` (0x49B192).
        #[test]
        fn g3s_swipe_leaves_its_way_in_the_players_timer0() {
            let setup = format!(
                "{BODY} w.r = {{ [0] = 1, 4, 1, 0 }} SEQ = 0x10000
                 function e:rot_apply() return 5000, 0, 8000 - 0x40D8 end
                 function e:part_point() return 5000, 0, 8000 - 0x40D8 end
                 function e:pos() return 5000, 0, 8000 - 0x40D8 end
                 function e:drawn_part_point(part) return 5000 + part, 0, 8000 - 0x40D8 end
                 function e:direction(x, z, px, pz) return x * 8 + z * 4 + px * 2 + pz end"
            );
            let way = 5003 * 8 + (8000 - 0x40D8) * 4;
            let swipe = |setup: &str| run(&g3(), setup, 1, &["pl_set_timer"]).1;
            let (lua, _) = run(&g3(), &setup, 1, &[]);
            let to: i64 = eval(&lua, "local x, _, z = e:player_pos() return x * 2 + z");
            assert_eq!(swipe(&setup), [format!("pl_set_timer(0,{})", way + to)]);
            // A kill leaves it as it was (0x49B163).
            let kill = format!("{setup} function e:pl_life_down() return 2 end");
            assert!(swipe(&kill).is_empty());
        }

        /// The room shakes on through a hit and the death as in the move
        /// (`FUN_0049b580`): a count a tick, and `fg_status`' bits off with
        /// the last.
        #[test]
        fn the_shake_runs_on_through_a_hit_and_the_death() {
            for routine in ["1, 2, 0, 0", "2, 2, 0, 0", "3, 0, 0, 0"] {
                let start = |count: i64| {
                    let setup = format!(
                        "{BODY} w.r = {{ [0] = {routine} }} w.last = {{ [0] = 1, 2, 0, 0 }}
                         w.vars[32], w.vars[33] = {count}, 4"
                    );
                    let calls = ["set_status", "clear_status"];
                    let (lua, log) = run(&g3(), &setup, 1, &calls);
                    (eval::<i64>(&lua, "return w.vars[32]"), log)
                };
                let (left, log) = start(7);
                assert!(left < 7, "{routine}");
                assert!(!log.is_empty(), "{routine}");
                assert!(log.iter().all(|call| call == "set_status(4)"), "{log:?}");
                let (left, log) = start(1);
                assert_eq!(left, 0, "{routine}");
                assert_eq!(log, ["set_status(4)", "clear_status(12)"], "{routine}");
            }
        }
    }

    /// The launchers' rounds on G2 and G3.
    mod g_rounds {
        use super::smg_flame_tyrant_ivy::run;

        /// The effects `script` makes on its own parts (kind, row, size and
        /// part) in a tick of `Routine_0` `zero` for `weapon`, shot in band
        /// `damage_no`, with every `Rnd` `draw`.
        fn effects(script: &str, zero: u8, weapon: u8, damage_no: u8, draw: u8) -> Vec<Vec<i32>> {
            let setup = format!(
                "w.r = {{ [0] = {zero}, {weapon}, 0, 0 }} w.damage_no = {damage_no}
                 function e:kind() return 0 end
                 function e:easy() return false end
                 function e:rnd() return {draw} end
                 function e:effect(kind, row, size, dir, part)
                     LOG[#LOG + 1] = table.concat({{ 'effect', kind, row, size, part }}, ' ')
                 end
                 function e:drawn_part_point() return 0, 0, 0 end
                 function e:part_point() return 0, 0, 0 end
                 function e:rot_apply() return 0, 0, 0 end
                 function e:rotate() return 0, 0 end
                 function e:pos() return 0, 0, 0 end
                 function e:player_pos() return 0, 0, 0 end
                 function e:speed() return 0, 0, 0 end
                 function e:speed_x() return 0 end
                 function e:dest() return 0, 0 end
                 function e:player_life() return 200 end
                 function e:joint() return false end
                 function e:morph_weights() return 0, 0, 0, 0 end
                 function e:sca_struck() return false end
                 function e:restore_routine() e:routines(1, 99, 0, 0) end"
            );
            let (_, log) = run(script, &setup, 1, &["effect "]);
            log.iter()
                .map(|call| {
                    let words = call.split(' ').skip(1);
                    words.map(|word| word.parse().unwrap()).collect()
                })
                .collect()
        }

        /// G2's in the first band only (`FUN_00494440`, `FUN_00495bc0`).
        #[test]
        fn the_rounds_set_off_their_effects_on_g2() {
            let g2 = include_str!("../../games/re2/enemy/31/enemy.lua");
            let fire = |part, size: i32| [5, 4, size, part];
            let smoke = |part, size: i32| [4, 0xF, size, part];
            let grenade = [
                fire(2, 0x17D0),
                fire(0, 0x1BB8),
                fire(15, 0x1000),
                fire(4, 0x1000),
                smoke(2, 0x1000),
                smoke(0, 0x830),
                smoke(15, 0x448),
                smoke(4, 0x448),
            ];
            let flame = [
                fire(2, 0x3AF8),
                fire(0, 0x2770),
                fire(5, 0x1000),
                fire(15, 0x1FA0),
                fire(13, 0x17D0),
                fire(10, 0x1000),
                smoke(3, 0x17D0),
            ];
            let acid = [
                smoke(2, 0x17D0),
                smoke(0, 0x1FA0),
                smoke(5, 0x1000),
                smoke(15, 0x1000),
                smoke(4, 0x1000),
                smoke(10, 0x1000),
            ];
            let rocket = [
                fire(2, 0x3AF8),
                fire(0, 0x2770),
                fire(1, 0x1FA0),
                fire(3, 0x1FA0),
                fire(5, 0x1FA0),
                fire(10, 0x1FA0),
                smoke(2, 0x17D0),
                smoke(0, 0x17D0),
            ];
            let rounds: [(u8, &[[i32; 4]]); 4] =
                [(9, &grenade), (0xA, &flame), (0xB, &acid), (0x11, &rocket)];
            for (weapon, parts) in rounds {
                // Each takes a `Rnd` times 4 over its size.
                let drawn: Vec<_> = parts
                    .iter()
                    .map(|&[kind, row, size, part]| [kind, row, size + 3 * 4, part])
                    .collect();
                for zero in [2, 3] {
                    assert_eq!(effects(g2, zero, weapon, 2, 3), drawn, "{weapon} {zero}");
                    assert!(
                        effects(g2, zero, weapon, 3, 3).is_empty(),
                        "{weapon} {zero}"
                    );
                }
            }
        }

        /// G3's acid (`FUN_00499640`) at the parts of `BYTE_0052a5dc` that a
        /// `Rnd`'s low three bits pick, from the fifth on when `Damage_no`
        /// isn't a multiple of 3: three as it hits and four, larger, as it
        /// kills.
        #[test]
        fn an_acid_round_bleeds_g3() {
            let g3 = super::with_spurt(include_str!("../../games/re2/enemy/33/enemy.lua"));
            let acid = |zero, damage_no, draw| {
                let mut made = effects(&g3, zero, 0xB, damage_no, draw);
                made.retain(|effect| effect[0] == 4);
                made
            };
            assert_eq!(acid(2, 0, 0), [[4, 0xF, 0x1000, 23]; 3]);
            assert_eq!(acid(2, 0, 7), [[4, 0xF, 0x1000, 11]; 3]);
            assert_eq!(acid(2, 1, 0), [[4, 0xF, 0x1000, 2]; 3]);
            assert_eq!(acid(2, 1, 7), [[4, 0xF, 0x1000, 3]; 3]);
            assert_eq!(acid(3, 1, 0x0F), [[4, 0xF, 0x1800, 3]; 4]);
        }
    }

    /// What HARD (`hard_mode`, `0x6805B1`) and ARRANGE MODE (`censorship_off`)
    /// change in G1, G2 and G3.
    mod g_hard {
        use super::smg_flame_tyrant_ivy::{eval, run};

        const G1: &str = include_str!("../../games/re2/enemy/30/enemy.lua");
        const G2: &str = include_str!("../../games/re2/enemy/31/enemy.lua");

        fn g3() -> String {
            super::with_spurt(include_str!("../../games/re2/enemy/33/enemy.lua"))
        }

        /// The inits' lives (`0x48a56a`, `0x490420`, `0x496ac4`): HARD's over
        /// EASY's, as they write them in turn.
        #[test]
        fn the_forms_lives_by_difficulty() {
            for (script, normal, easy, hard) in [
                (G1, 500, 400, 800),
                (G2, 700, 600, 1200),
                (&g3(), 900, 750, 1400),
            ] {
                for (mode, life) in [
                    ("", normal),
                    ("EASY = true", easy),
                    ("w.hard = true", hard),
                    ("EASY = true w.hard = true", hard),
                ] {
                    let setup = format!(
                        "{mode} w.last = {{}} function e:easy() return EASY or false end
                         function e:kind() return 0 end
                         function e:morph_weights() return 0, 0, 0, 0 end"
                    );
                    let (lua, _) = run(script, &setup, 1, &[]);
                    assert_eq!(eval::<i64>(&lua, "return w.life"), life, "{mode}");
                }
            }
        }

        /// A player in reach of every blow, on a clip's hit frame.
        const IN_REACH: &str = "
            function e:kind() return w.kind or 0 end
            function e:easy() return false end
            function e:joint() return false end
            function e:now_seq() return w.seq or 0x30000 end
            function e:pos() return 0, 0, 0 end
            function e:player_pos() return 0, 0, 0 end
            function e:part_point() return 0, 0, 0 end
            function e:drawn_part_point() return 0, 0, 0 end
            function e:rot_apply() return 0, 0, 0 end
            function e:rotate() return 0, 0 end
            function e:speed() return 0, 0, 0 end
            function e:dest() return 0, 0 end
            function e:player_life() return 200 end
            function e:cdir_player() return true end
            function e:sca_struck() return false end
            function e:morph_weights() return 0, 0, 0, 0 end
            function e:sca_info() return nil end";

        /// What each blow takes (`Pl_life_down`) on NORMAL, on HARD and in
        /// ARRANGE MODE.
        #[test]
        fn the_forms_blows_by_difficulty() {
            let g3 = g3();
            for (what, script, start, normal, hard, arrange) in [
                // G1: 0x48b465, 0x48b815 and 0x48f600.
                ("lunge", G1, "w.r = { [0] = 1, 2, 1, 0 }", 30, 45, 30),
                ("step in", G1, "w.r = { [0] = 1, 3, 1, 0 }", 15, 20, 20),
                ("rise", G1, "w.r = { [0] = 3, 2, 3, 0 }", 30, 45, 30),
                // G2: 0x49100a, 0x491b56, 0x493e00 and 0x492213.
                ("swipe", G2, "w.r = { [0] = 1, 2, 1, 0 }", 15, 20, 20),
                ("throw", G2, "w.r = { [0] = 1, 4, 6, 0 }", 15, 25, 15),
                ("run by", G2, "w.r = { [0] = 1, 8, 1, 0 }", 30, 45, 30),
                (
                    "weak strike",
                    G2,
                    "w.kind = 1 w.r = { [0] = 1, 2, 1, 0 }",
                    5,
                    10,
                    5,
                ),
                // G3: 0x49b14b, 0x49b24c (by the reach) and 0x498510.
                (
                    "swipe",
                    &g3,
                    "w.seq = 0x10000 w.r = { [0] = 1, 4, 1, 0 }",
                    20,
                    30,
                    20,
                ),
                (
                    "grip, near",
                    &g3,
                    "w.seq = 0x20000 w.r = { [0] = 1, 5, 1, 1 }",
                    15,
                    25,
                    15,
                ),
                (
                    "grip, far",
                    &g3,
                    "w.seq = 0x40000 w.r = { [0] = 1, 5, 1, 1 }",
                    5,
                    10,
                    5,
                ),
                (
                    "lunge",
                    &g3,
                    "w.seq = 0x10000 w.r = { [0] = 1, 6, 0, 3 }",
                    5,
                    10,
                    5,
                ),
            ] {
                for (mode, down) in [
                    ("", normal),
                    ("w.hard = true", hard),
                    ("w.censorship_off = true", arrange),
                ] {
                    let setup = format!("{IN_REACH} {start} {mode}");
                    let (_, log) = run(script, &setup, 1, &["pl_life_down"]);
                    let first = format!("pl_life_down({down},");
                    assert!(
                        log.first().is_some_and(|call| call.starts_with(&first)),
                        "{what} {mode}: {log:?}, not {down}"
                    );
                }
            }
        }

        /// The life under which G1 speeds up (`FLAGS`' 4): 200, or 350 under
        /// HARD (`0x48de9d`).
        #[test]
        fn g1_speeds_up_sooner_on_hard() {
            for (hard, life, fast) in [
                (false, 200, false),
                (false, 199, true),
                (true, 350, false),
                (true, 349, true),
            ] {
                let setup = format!(
                    "{IN_REACH} w.seq = 0 w.last = {{ [0] = 1, 1, 0, 0 }}
                     w.r = {{ [0] = 2, 2, 0, 0 }} w.hard = {hard} w.life = {life}"
                );
                let (lua, _) = run(G1, &setup, 1, &[]);
                let flags: i64 = eval(&lua, "return w.vars[3] & 4");
                assert_eq!(flags != 0, fast, "hard {hard} life {life}");
            }
        }

        /// The change (routine 7, `0x4930b0`) throbs the parts' places by
        /// `BYTE_0052a430` a tick, so its blood hangs where the original's
        /// does, until the script drops it to the floor (`Routine_2` 8).
        #[test]
        fn g2s_change_throbs_its_parts_places() {
            let start = |sub: i64, free: i64, ticks: usize| {
                let setup = format!(
                    "{IN_REACH} w.seq = 0 w.r = {{ [0] = 1, 7, {sub}, 0 }}
                     function e:sce_free() return {free} end"
                );
                run(G2, &setup, ticks, &["stretch_part"]).1
            };
            let throbs = |sizes: &[i64]| -> Vec<String> {
                let parts = [1, 2, 3, 4, 9];
                sizes
                    .iter()
                    .flat_map(|size| {
                        parts.map(|part| format!("stretch_part({part},{size},{size},{size})"))
                    })
                    .collect()
            };
            assert_eq!(start(0, 0, 3), throbs(&[0xFF4, 0xFE9, 0xFDD]));
            assert_eq!(start(7, 4, 1), throbs(&[0x1000]));
            // The last step has gone on to the fight's routines by its end.
            for sub in 8..=10 {
                assert!(start(sub, 4, 1).is_empty(), "{sub}");
            }
        }

        /// `Em_31` ends every tick's routine with `Rot_neck_em_n` on part 3
        /// (`Neck_no`, and its rate 0x20 and limit 0x264 from `FUN_004903f0`).
        #[test]
        fn g2_looks_at_the_player_after_any_routine() {
            for zero in 1..=3 {
                let setup = format!("{IN_REACH} w.r = {{ [0] = {zero}, 0, 0, 0 }}");
                let log = run(G2, &setup, 2, &["rot_neck_part"]).1;
                assert_eq!(log, ["rot_neck_part(3,32,612,true)"; 2], "{zero}");
            }
        }

        /// G2's routine 8 (`0x493c90`), the swing at a player who runs by:
        /// clip 9 from frame 1, clip 11 from its frame 10, 0x20 a tick to the
        /// player and 0x20 more on the hit frames, and back to the walk with
        /// `+0x21a` 10.
        #[test]
        fn g2_swings_at_a_runner() {
            let calls = ["clip", "goto_player", "sound"];
            let start = format!("{IN_REACH} w.seq = 0 w.r = {{ [0] = 1, 8, 0, 0 }}");
            let (lua, log) = run(G2, &start, 1, &calls);
            assert_eq!(
                log[..3],
                ["clip(9,1,7)", "goto_player(32)", "goto_player(32)"]
            );
            assert_eq!(eval::<i64>(&lua, "return w.r[2]"), 1);
            let swing = format!("{IN_REACH} w.r = {{ [0] = 1, 8, 1, 0 }}");
            let (lua, log) = run(G2, &swing, 1, &calls);
            assert_eq!(log[..3], ["goto_player(32)", "goto_player(32)", "sound(4)"]);
            // `Timer2` counts the blood down from 5 on the hit's own tick.
            let (blood, flags): (i64, i64) = eval(&lua, "return w.timers[2], w.vars[4]");
            assert_eq!((blood, flags & 0x80), (4, 0x80));
            // Unlike the throw, it neither marks the player (`FLAGS`' 0x40)
            // nor stops its turn to them (`Timer3`).
            assert_eq!(flags & 0x40, 0);
            assert_eq!(eval::<i64>(&lua, "return w.timers[3] or 0"), 0);
            let frame = format!("{swing} w.seq = 0 function e:move_cnt() return 10 end");
            let (lua, log) = run(G2, &frame, 1, &["clip"]);
            assert_eq!(log, ["clip(11,0,7)"]);
            assert_eq!(eval::<i64>(&lua, "return w.timers[3]"), 1);
            let end = format!("{swing} w.seq = 0 function e:joint() return true end");
            let (lua, log) = run(G2, &end, 1, &["set_damage_cnt"]);
            let back: (i64, i64, i64) = eval(&lua, "return w.r[1], w.r[2], w.vars[2]");
            assert_eq!(back, (1, 0, 10));
            assert!(log.is_empty(), "its own `Damage_cnt` stays: {log:?}");
        }
    }

    /// G1's end outside room 303, and the launchers' rounds on it.
    mod g1_ends {
        use super::g1_landing::g1;
        use super::smg_flame_tyrant_ivy::{eval, run};

        /// Room 309, G1 at (`AT_X`, `AT_Z`), its box at a wall if `WALL`.
        const ROOM_309: &str = "
            w.kind = 1 AT_X, AT_Z = -9000, -9000
            function e:room_code() return 0x309 end
            function e:pos() return AT_X, -5400, AT_Z end
            function e:hypot(x, z) return (x * x + z * z) ^ 0.5 // 1 | 0 end
            function e:angle() return w.angle or 0 end
            function e:dest() return 0, 0 end
            function e:sca_info() return WALL and 1 or 0 end
            function e:now_seq() return w.seq or 0 end
            function e:drawn_part_point() return 0, 0, 0 end
            function e:rot_apply() return 0, 0, 0 end
            w.r = { [0] = 1, 9, 0, 0 }";

        /// The lunge's, the slash's (`0x48b080`) and the charge's (`0x48b8c0`)
        /// arm at a wall: four sparks on its pose, the last three each moved
        /// on from the one before by a `Rnd` along one axis, and routine 6.
        #[test]
        fn g1s_arm_strikes_sparks_off_a_wall() {
            for (routine, sub) in [(2, 1), (7, 1), (4, 3)] {
                let setup = format!(
                    "{ROOM_309} w.r = {{ [0] = 1, {routine}, {sub}, 0 }} w.seq = 0x10000
                     w.draws = {{ 0xFF, 0x20, 0x80 }}
                     function e:sca_struck() return true end
                     function e:part_point() return 40, 0, 7 end
                     function e:player_pos() return 20000, 0, 20000 end
                     function e:effect_posed(...)
                         local call = {{ ... }}
                         call[10] = call[10] and table.concat(call[10], ' ')
                         LOG[#LOG + 1] = 'posed(' .. table.concat(call, ',') .. ')'
                     end"
                );
                let (lua, log) = run(&g1(), &setup, 1, &["posed"]);
                // The charge tests the arm itself, and leaves its pose there.
                let at = if routine == 4 { "" } else { ",40 150 7" };
                assert_eq!(
                    log,
                    [
                        format!("posed(1,6,8096,0,6,6,800,387,0{at})"),
                        format!("posed(1,6,8096,0,6,6,737,387,0{at})"),
                        format!("posed(1,6,8096,0,6,6,737,483,0{at})"),
                        format!("posed(1,6,8096,0,6,6,737,483,64{at})"),
                    ],
                    "routine {routine}"
                );
                assert_eq!(eval::<(i64, i64)>(&lua, "return w.r[1], w.drawn"), (6, 3));
            }
        }

        /// The first encounter's scene bleeds at part 2 on clip 15's frame 15
        /// (`0x48c75e`): five of kind 0, each at a height of its own.
        #[test]
        fn g1_bleeds_as_it_changes() {
            for (frame, count) in [(14, 0), (15, 5), (16, 0)] {
                let setup = format!(
                    "{ROOM_309} w.r = {{ [0] = 1, 10, 4, 0 }}
                     function e:move_cnt() return {frame} end"
                );
                let (_, log) = run(&g1(), &setup, 1, &["effect"]);
                assert_eq!(log.len(), count, "frame {frame}");
                if count != 0 {
                    assert_eq!(
                        log,
                        [
                            "effect(0,0,4096,0,2,100,0,-200)",
                            "effect(0,1,4096,0,2,100,-200,-200)",
                            "effect(0,0,3096,0,2,100,-400,-200)",
                            "effect(0,0,2096,0,2,100,-600,-200)",
                            "effect(0,1,2096,0,2,100,200,-200)",
                        ]
                    );
                }
            }
        }

        /// The charge's blow at a player it holds (routine 4's 7) draws blood
        /// at their parts 0 and 8, once.
        #[test]
        fn g1s_blow_draws_the_players_blood() {
            let setup = format!(
                "{ROOM_309} w.r = {{ [0] = 1, 4, 7, 0 }} w.seq = 0x20000
                 function e:joint() return false end"
            );
            let (_, log) = run(&g1(), &setup, 2, &["player_part_effect"]);
            assert_eq!(
                log,
                [
                    "player_part_effect(0,2,4096,0,0,0,0,0)",
                    "player_part_effect(0,2,4096,0,8,0,0,0)",
                ]
            );
        }

        /// Routine 9 (`0x48c1c0`) in a room other than 303 takes the nearer of
        /// two points (`0x52a268`), and in either of two areas (`0x52a284`)
        /// turns to heading 0, which it falls at once a wall stops it, from
        /// -0x2133 up on x (`0x48c3b6`).
        #[test]
        fn g1_falls_in_room_309() {
            let at = |x: i32, z: i32, more: &str, ticks: usize| {
                let setup = format!("{ROOM_309} AT_X, AT_Z = {x}, {z} {more}");
                let (lua, _) = run(&g1(), &setup, ticks, &[]);
                eval::<(i64, i64, i64, i64)>(&lua, "return w.vars[7], w.vars[8], w.r[2], w.life")
            };
            // On neither area it limps to its point.
            assert_eq!(at(-13000, -9000, "", 1), (-8800, -8000, 1, 0));
            assert_eq!(at(-9000, 6000, "", 1), (-8800, 1200, 1, 0));
            // On the first (-12000 to -5800, -17000 to 2400) and the second
            // (-18100 to -12900, -1400 to 4900).
            assert_eq!(at(-9000, -9000, "", 1).2, 2);
            assert_eq!(at(-13000, 0, "", 1).2, 2);
            // No fall without a wall, facing away or too far along x.
            assert_eq!(at(-8000, -9000, "", 3).2, 2);
            assert_eq!(at(-8000, -9000, "WALL = true w.angle = 0x400", 3).2, 2);
            assert_eq!(at(-0x2134, -9000, "WALL = true", 3).2, 2);
            let fallen = at(-0x2133, -9000, "WALL = true", 3);
            assert_eq!((fallen.2, fallen.3), (4, -1));
        }

        /// What each launcher's round adds in the first band (`Damage_no`
        /// below 3) as it hits (`FUN_0048dc70`), kills (`FUN_0048f2b0`) and
        /// strikes the body (`FUN_0048f050`): effects of kind 5, row 4, then
        /// kind 4, row 0xF, with a `Rnd` for the size of each.
        #[test]
        fn the_rounds_set_off_their_effects_on_g1() {
            let effects = |weapon: u8, damage_no: u8, state: &str| {
                let setup = format!(
                    "{ROOM_309} w.life = 100 w.damage_no = {damage_no} {state}
                     w.r[1] = {weapon}
                     function e:restore_routine() e:routines(1, 9, 5, 0) end"
                );
                let (_, log) = run(&g1(), &setup, 1, &["effect"]);
                [5, 4].map(|kind| {
                    let kind = format!("effect({kind},");
                    log.iter().filter(|call| call.starts_with(&kind)).count()
                })
            };
            for (weapon, count) in [(9, [3, 3]), (0xA, [4, 0]), (0xB, [0, 8]), (0x11, [6, 2])] {
                for state in [
                    "w.r = { [0] = 2, 0, 0, 0 }",
                    "w.r = { [0] = 3, 0, 0, 0 }",
                    "w.r = { [0] = 3, 0, 0, 0 } w.vars[3] = 0x10",
                ] {
                    assert_eq!(effects(weapon, 2, state), count, "{weapon} {state}");
                    assert_eq!(effects(weapon, 3, state), [0, 0], "{weapon} {state}");
                }
            }
            let setup = format!(
                "{ROOM_309} w.life = 100 w.r = {{ [0] = 2, 9, 0, 0 }}
                 w.draws = {{ 0, 0, 0, 0, 0, 1, 2, 3 }}
                 function e:restore_routine() e:routines(1, 9, 5, 0) end"
            );
            let (lua, log) = run(&g1(), &setup, 1, &["effect"]);
            // Five `Rnd`s go on the hit's own blood.
            assert_eq!(
                log[..3],
                [
                    "effect(5,4,4100,0,2,0,0,0)",
                    "effect(5,4,5104,0,0,0,0,0)",
                    "effect(5,4,2108,0,15,0,0,0)"
                ]
            );
            assert_eq!(eval::<i64>(&lua, "return w.drawn"), 11);
        }
    }

    mod g1_landing {
        use super::smg_flame_tyrant_ivy::{eval, run};

        /// G1 on the stub, with `Timer0` to `Timer3` kept to their widths,
        /// `Sce_free0` in `w.free`, the dropped part's last drawn height in
        /// `w.drop_y` (where part 6 takes it: `(0xc, 0x86, 0x1e)` on the
        /// arm) and slot 0's id in `w.slot0`.
        pub(super) fn g1() -> String {
            format!(
                "w.kind = w.kind or 2 w.hidden = w.hidden or 0 w.unseen = w.unseen or 0
                 function e:kind() return w.kind end
                 function e:set_kind(v) w.kind = v end
                 function e:sce_free(i) return w.free or 0 end
                 function e:set_timer(i, v)
                     if i < 2 then v = v & 0xFFFF
                     elseif i == 2 then v = v & 0xFF
                     else v = ((v + 0x80) & 0xFF) - 0x80 end
                     w.timers[i] = v
                 end
                 function e:clip(c, n, h)
                     w.clip = c
                     LOG[#LOG + 1] = 'clip(' .. c .. ',' .. n .. ',' .. h .. ')'
                 end
                 function e:joint(flags)
                     LOG[#LOG + 1] = 'joint(' .. flags .. ')'
                     return w.ended or false
                 end
                 function e:hidden_parts() return w.hidden end
                 function e:set_hidden_parts(v) w.hidden = v end
                 function e:drawn_part_point(part, x, y, z)
                     if part == 6 and x == 0xC and y == 0x86 and z == 0x1E then
                         return 0, w.drop_y, 0
                     end
                 end
                 function e:slot_id(slot) if slot == 0 then return w.slot0 end end
                 function e:slot_in_play(slot) return slot == 0 and w.slot0 ~= nil end
                 function e:set_speed_x(v) w.spd_x = v end
                 function e:neck_flags() return 0 end
                 {}",
                include_str!("../../games/re2/enemy/30/enemy.lua")
            )
        }

        /// Routine 13 (`0x48d890`), Ben's death in scenario B: each bit the
        /// script raises in `Sce_free0` takes it on a step, only parts 4 to 6
        /// and 10 to 15 of its first sixteen are drawn, and bits 3 and 8
        /// shrink and swell the eye by 10 more each tick.
        #[test]
        fn room_219s_scenario_b_scene_goes_by_sce_free0() {
            let setup = "w.kind = 0x4000 w.r = { [0] = 1, 13, 0, 0 } w.timers[2] = 9
                 function e:joint_bank(bank, flags)
                     LOG[#LOG + 1] = 'joint_bank(' .. bank .. ',' .. flags .. ')'
                     return w.ended or false
                 end";
            let (lua, _) = run(&g1(), setup, 1, &[]);
            let step = |free: i32, ended: bool| -> i64 {
                eval(
                    &lua,
                    &format!("w.free = {free} w.ended = {ended} update(e) return w.r[2]"),
                )
            };
            assert_eq!(eval::<i64>(&lua, "return w.unseen"), 0x038F);
            assert_eq!(step(0, true), 0);
            assert_eq!(step(1, false), 1);
            assert_eq!(step(1, true), 1);
            assert_eq!(step(2, false), 2);
            // The room's own clip, to its end.
            assert_eq!(step(2, false), 3);
            assert_eq!(step(2, true), 4);
            assert!(eval::<bool>(
                &lua,
                "return table.concat(LOG):find('joint_bank(2,128)', 1, true) ~= nil"
            ));
            assert_eq!(step(2, true), 4);
            assert_eq!(step(4, false), 5);
            assert_eq!(step(0x10, false), 6);
            assert_eq!(eval::<i64>(&lua, "return w.clip"), 0);
            // The eye (`EYE`), whole at 0x1000.
            for (free, eyes) in [(8, [0x1000, 0xFF6, 0xFE2]), (0x100, [0xFE2, 0xFEC, 0x1000])] {
                for eye in eyes {
                    step(free, false);
                    assert_eq!(eval::<i64>(&lua, "return w.vars[15]"), eye, "{free:#x}");
                }
            }
        }

        /// `FUN_0048ff00`, `Type` 5's move (room 410's G1): `Routine_1` 0
        /// starts the swell and goes on as 1 in the same pass, 1 turns to 2 on
        /// its seventh pass and 2 back to 1 ten passes later, as in the
        /// original's `claire_a_40a_409` (ticks 2935, 2941 and 2951).
        #[test]
        fn type_5_swells_part_0x12_in_turns() {
            let setup =
                "w.kind = 0x4005 w.r = { [0] = 1, 0, 0, 0 } w.vars[30] = 0x1000 w.vars[31] = 0";
            let r1 = |ticks| eval::<i64>(&run(&g1(), setup, ticks, &[]).0, "return w.r[1]");
            assert_eq!(r1(1), 1);
            assert_eq!(r1(6), 1);
            assert_eq!(r1(7), 2);
            assert_eq!(r1(16), 2);
            assert_eq!(r1(17), 1);
            let (lua, log) = run(&g1(), setup, 7, &["morph"]);
            let swell: (i64, i64) = eval(&lua, "return w.timers[0], w.vars[31]");
            assert_eq!(swell, (0xC0, 0x980));
            // `Sa_parts_allmv` on part 0x12 alone, by the two weights.
            assert_eq!(log.last().map(String::as_str), Some("morph(18,1664,2432)"));
        }

        /// `FUN_0048a540`'s `Type` 2: routine 11 on clip 20 from its start
        /// (`+0x14c`'s word write), played once more by `Joint_move` 0x100.
        #[test]
        fn the_init_starts_room_219s_landing_on_clip_20() {
            let (lua, log) = run(&g1(), "", 1, &["clip", "joint"]);
            assert_eq!(
                log,
                ["clip(0,0,0)", "joint(256)", "clip(20,0,0)", "joint(256)"]
            );
            let state: (i64, i64, i64, i64) = eval(&lua, "return w.r[0], w.r[1], w.r[2], w.kind");
            assert_eq!(state, (1, 11, 0, 0x4002));
        }

        /// Case 0 and 1 (`0x48ccb0`): clip 20 again, `Timer2` 0x3c and a drift
        /// of `Timer2 >> 2` until `Sce_free0`'s bit 0, with all but parts 4
        /// to 6 and 10 to 15 hidden, and part 0x12 hidden while `+0x218` is 0.
        /// The hides are the parts' `0x4000` (with part 0x10's from the
        /// init); every part is in play, as the original's `zp` has it
        /// (`sweep_308_claire_a_idle`).
        #[test]
        fn the_landing_holds_until_the_scene_s_bit_0() {
            let (lua, _) = run(&g1(), "", 2, &[]);
            let held: (i64, i64, i64) = eval(&lua, "return w.r[2], w.spd_x, w.unseen");
            assert_eq!(held, (1, 15, 0x038F | 1 << 0x10 | 1 << 0x12));
            assert_eq!(eval::<i64>(&lua, "return w.hidden"), 0);
            let (lua, _) = run(&g1(), "w.free = 1", 2, &[]);
            let freed: (i64, i64) = eval(&lua, "return w.r[2], w.timers[3]");
            assert_eq!(freed, (2, 1));
        }

        /// Case 6's end and case 7: the part drops from where it was last
        /// drawn, 30 down and 9 faster each tick, and its fourth bounce on the
        /// floor (0 with Ben, id 0x44, in slot 0) starts clip 1 (case 8). From
        /// -2400 that is 34 ticks, as in the original's `leon_a_112_219`.
        #[test]
        fn the_dropped_part_bounces_four_times_before_clip_1() {
            let setup = "w.r = { [0] = 1, 11, 6, 0 } w.drop_y = -2400 w.slot0 = 0x44";
            let (lua, _) = run(&g1(), setup, 1, &[]);
            let dropped: (i64, i64, i64, i64) =
                eval(&lua, "return w.r[2], w.clip, w.timers[0], w.timers[3]");
            assert_eq!(dropped, (7, 0, 0x1E, 0));
            let (lua, _) = run(&g1(), setup, 34, &[]);
            assert_eq!(eval::<i64>(&lua, "return w.r[2]"), 7);
            let (lua, _) = run(&g1(), setup, 35, &[]);
            let landed: (i64, i64, i64) = eval(&lua, "return w.r[2], w.clip, w.vars[23]");
            assert_eq!(landed, (8, 1, 0));
            // Without Ben it hangs 2000 higher and lands at 0x96, a tick later.
            let setup = "w.r = { [0] = 1, 11, 6, 0 } w.drop_y = -400";
            assert_eq!(
                eval::<i64>(&run(&g1(), setup, 35, &[]).0, "return w.r[2]"),
                7
            );
            let (lua, _) = run(&g1(), setup, 36, &[]);
            let landed: (i64, i64) = eval(&lua, "return w.r[2], w.vars[23]");
            assert_eq!(landed, (8, 0x96));
        }

        /// Cases 8 and 9 nod the dropped part every 9 ticks; `Sce_free0`'s
        /// bit 1 shrinks the eye (part 4's weight) by 10 more each tick down
        /// to 0, bit 8 swells it by 10 more each tick up to 0x1000, and bit 2
        /// plays clip 1.
        #[test]
        fn the_scene_s_bits_drive_the_eye_and_the_walk() {
            let setup =
                "w.r = { [0] = 1, 11, 8, 0 } w.timers[0] = 0 w.timers[3] = 5 w.vars[15] = 0x1000";
            let (lua, log) = run(&g1(), &format!("{setup} w.free = 2"), 1, &["joint"]);
            assert!(log.is_empty());
            let shrunk: (i64, i64, i64, i64) =
                eval(&lua, "return w.r[2], w.timers[0], w.vars[15], w.timers[3]");
            assert_eq!(shrunk, (9, 8, 0x1000 - 50, 6));
            let (lua, _) = run(
                &g1(),
                &format!("{setup} w.free = 2 w.vars[15] = 20"),
                1,
                &[],
            );
            assert_eq!(eval::<i64>(&lua, "return w.vars[15]"), 0);
            let (lua, _) = run(
                &g1(),
                &format!("{setup} w.free = 0x100 w.timers[2] = 3 w.vars[15] = 0xFF0"),
                1,
                &[],
            );
            let swollen: (i64, i64) = eval(&lua, "return w.vars[15], w.timers[2]");
            assert_eq!(swollen, (0x1000, 4));
            let (_, log) = run(&g1(), &format!("{setup} w.free = 4"), 1, &["joint"]);
            assert_eq!(log, ["joint(128)"]);
        }

        /// Case 5's end sets `+0x218` to 1, which starts part 0x12
        /// (`FUN_0048d4a0`) on the same tick: shown, `Timer3` from a `Rnd`,
        /// and its swell past 0x1000 turns it back with another `Rnd` and a
        /// drop of blood (kind 0, row 0x14, at (0x10, 0x70, 0), `Rnd + 0xddc`).
        #[test]
        fn part_0x12_starts_with_three_draws_and_a_drop() {
            let setup = "w.r = { [0] = 1, 11, 5, 0 } w.draws = { 2, 5, 7 } w.unseen = 1 << 0x12";
            let (lua, log) = run(&g1(), setup, 1, &["effect"]);
            assert_eq!(log, ["effect(0,20,3555,0,18,16,112,0)"]);
            let state: (i64, i64, i64, i64, i64, i64, i64, i64) = eval(
                &lua,
                "return w.r[2], w.drawn, w.vars[0], w.vars[1], w.vars[18], w.vars[20], w.vars[21], w.unseen",
            );
            assert_eq!(state, (6, 3, 1, 1, 0x1000, -1, 2, 0));
        }

        /// `FUN_0048a540` for every `Type` but 1 and 3: parts 1, 2, 4 (and
        /// every part by 4's, `FUN_004e0070`) and 5 on their first weights,
        /// 0x1000, 4's second 0; then, with `enemy_work[0]` in play, part 0x12
        /// hung on its part 8 at (0xf6, -0xfb, 0) on Ben, (0xeb, -0xb7, 0)
        /// on anyone else, in play for `Type` 2 only; `Type` 5 hangs it back
        /// on its own part 0 at (0, 0, 0), in play, on weights 0x1000 and 0.
        #[test]
        fn the_init_morphs_the_body_and_hangs_part_0x12() {
            let (_, log) = run(
                &g1(),
                "w.slot0 = 0x44",
                1,
                &["morph(", "morph_all", "hang_part"],
            );
            assert_eq!(
                log,
                [
                    "morph(1,4096)",
                    "morph(2,4096)",
                    "morph(4,4096,0)",
                    "morph_all(4,4096,0)",
                    "morph(5,4096)",
                    "hang_part(18,0,8,246,-251,0,true)",
                ]
            );
            let (_, log) = run(&g1(), "w.slot0 = 0x30 w.kind = 0", 1, &["hang_part"]);
            assert_eq!(log, ["hang_part(18,0,8,235,-183,0,false)"], "out of play");
            let (_, log) = run(&g1(), "w.slot0 = 0x30 w.kind = 4", 1, &["hang_part"]);
            assert_eq!(log, ["hang_part(18,0,8,235,-183,0,false)"], "Type 4");
            let (_, log) = run(
                &g1(),
                "w.slot0 = 0x30 w.kind = 5",
                1,
                &["hang_part", "morph(18"],
            );
            assert_eq!(
                log,
                [
                    "hang_part(18,0,8,235,-183,0,true)",
                    "hang_part(18,0,0,0,0,0,true)",
                    "morph(18,4096,0)",
                ],
                "Type 5 on its own part 0"
            );
            let (_, log) = run(&g1(), "", 1, &["hang_part"]);
            assert!(log.is_empty(), "no enemy_work[0]");
            for kind in [1, 3] {
                let (_, log) = run(
                    &g1(),
                    &format!("w.kind = {kind} w.slot0 = 0x44"),
                    1,
                    &["morph(", "morph_all", "hang_part"],
                );
                assert!(log.is_empty(), "Type {kind}");
            }
            let (lua, _) = run(&g1(), "w.timers[3] = 9", 1, &[]);
            assert_eq!(
                eval::<i64>(&lua, "return w.timers[3]"),
                0,
                "Type 2's Timer3"
            );
        }

        /// The first scene (routine 10) up to sub 4 swells parts 1 and 2 by
        /// `BYTE_0052a350` at the tick's `+0x21e` (it steps first: 4 to 5, 60).
        #[test]
        fn the_scene_swells_parts_1_and_2_until_sub_4() {
            let setup = "w.kind = 0x4000 w.r = { [0] = 1, 10, 0, 0 } w.vars[4] = 4";
            let (lua, log) = run(&g1(), setup, 1, &["morph(", "morph_all"]);
            assert_eq!(log, ["morph(1,3796)", "morph(2,3796)"]);
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.vars[26], w.vars[27]"),
                (3796, 3796)
            );
        }

        /// Sub 3 shakes part 2 from under 0x28 ticks left: `Timer2` (a
        /// signed byte) times `Timer1` on `W2`, `Timer1` 5 more, `Timer2`'s
        /// sign flipped.
        #[test]
        fn the_scene_s_sub_3_shakes_part_2_wider_each_tick() {
            let setup = "w.kind = 0x4000 w.r = { [0] = 1, 10, 3, 0 } w.vars[4] = 4
                         w.timers[0] = 0x20 w.timers[1] = 5 w.timers[2] = 1";
            let (lua, log) = run(&g1(), setup, 1, &["morph(", "morph_all"]);
            assert_eq!(log, ["morph(1,3796)", "morph(2,3796)", "morph(2,3801)"]);
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.timers[1], w.timers[2]"),
                (10, 0xFF)
            );
            let (_, log) = run(
                &g1(),
                &setup.replace("0x20", "0x30"),
                1,
                &["morph(", "morph_all"],
            );
            assert_eq!(log, ["morph(1,3796)", "morph(2,3796)"], "40 or more left");
        }

        /// Sub 4 past frame 0x14: `W1`, `W2` and `W4` down by 200 (`W1` and
        /// `W2` no lower than 0), the eye's second weight up by 200, and with
        /// `W4` below 0 it is 0 and the eye's 0x1000; then part 2's shake,
        /// and part 5 down by 100 to 0, every part by it.
        #[test]
        fn the_scene_s_sub_4_takes_the_weights_down_to_rest() {
            let setup = "w.kind = 0x4000 w.r = { [0] = 1, 10, 4, 0 }
                         function e:move_cnt() return 0x15 end
                         w.vars[26] = 100 w.vars[27] = 300 w.vars[28] = 150 w.vars[15] = 0xF00
                         w.vars[29] = 50 w.timers[1] = 3 w.timers[2] = 2";
            let (_, log) = run(&g1(), setup, 1, &["morph(", "morph_all"]);
            assert_eq!(
                log,
                [
                    "morph(1,0)",
                    "morph(2,100)",
                    "morph(4,0,4096)",
                    "morph(2,106)",
                    "morph(5,0)",
                    "morph_all(5,0)",
                ]
            );
            let (lua, log) = run(
                &g1(),
                &format!("{setup} w.vars[28] = 300 w.vars[15] = 0x800 w.vars[29] = 450"),
                1,
                &["morph(4", "morph(5", "morph_all"],
            );
            assert_eq!(
                log,
                ["morph(4,100,2248)", "morph(5,350)", "morph_all(5,350)"]
            );
            assert_eq!(eval::<i64>(&lua, "return w.vars[28]"), 100);
            let (_, log) = run(
                &g1(),
                &setup.replace("return 0x15", "return 0x14"),
                1,
                &["morph(", "morph_all"],
            );
            assert_eq!(
                log,
                ["morph(2,306)", "morph(5,0)", "morph_all(5,0)"],
                "frame 0x14"
            );
        }

        /// Sub 5: parts 1 and 2 swell about rest (`-BYTE_0052a350 * 5`),
        /// part 2 shakes while `Timer1` is above 0 (10 less each tick), and
        /// under 0x46 ticks left the eye's second weight falls by `Timer3 * 10`
        /// (`Timer3` one more each tick), no lower than 0.
        #[test]
        fn the_scene_s_sub_5_swells_about_rest_and_closes_the_eye() {
            let setup = "w.kind = 0x4000 w.r = { [0] = 1, 10, 5, 0 } w.vars[4] = 0
                         w.timers[0] = 0x40 w.timers[3] = 2 w.vars[15] = 100 w.vars[28] = 7";
            let (lua, log) = run(&g1(), setup, 1, &["morph(", "morph_all"]);
            assert_eq!(log, ["morph(1,-115)", "morph(2,-115)", "morph(4,7,80)"]);
            assert_eq!(eval::<i64>(&lua, "return w.timers[3]"), 3);
            let (lua, log) = run(
                &g1(),
                &format!("{setup} w.timers[1] = 20 w.timers[2] = 1 w.vars[15] = 10"),
                1,
                &["morph(", "morph_all"],
            );
            assert_eq!(
                log,
                [
                    "morph(1,-115)",
                    "morph(2,-115)",
                    "morph(2,-95)",
                    "morph(4,7,0)"
                ]
            );
            assert_eq!(eval::<i64>(&lua, "return w.timers[1]"), 10);
            let (_, log) = run(&g1(), &setup.replace("0x40", "0x50"), 1, &["morph(4"]);
            assert!(log.is_empty(), "0x46 or more left");
        }

        /// Subs 6 and 7 hold every part on part 5's weight.
        #[test]
        fn the_scene_s_last_subs_hold_every_part_on_part_5() {
            for sub in [6, 7] {
                let setup =
                    format!("w.kind = 0x4000 w.r = {{ [0] = 1, 10, {sub}, 0 }} w.vars[29] = 300");
                let (_, log) = run(&g1(), &setup, 1, &["morph(", "morph_all"]);
                assert_eq!(log, ["morph_all(5,300)"], "sub {sub}");
            }
        }

        /// Routine 11's sub 2 shakes the part to drop between its two
        /// weights, 0 and 0x1000, `Timer3` flipping; every tick that breaks
        /// out of the switch ends with parts 1's and 2's swell.
        #[test]
        fn the_landing_shakes_the_part_loose_and_swells_the_body() {
            let setup = "w.r = { [0] = 1, 11, 2, 0 } w.timers[3] = 1 w.vars[4] = 4";
            let (lua, log) = run(&g1(), setup, 2, &["morph(", "morph_all"]);
            assert_eq!(
                log,
                [
                    "morph(17,0,4096)",
                    "morph(1,3796)",
                    "morph(2,3796)",
                    "morph(17,4096,0)",
                    "morph(1,3766)",
                    "morph(2,3766)",
                ]
            );
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.r[2], w.timers[3]"),
                (2, 1)
            );
        }

        /// Sub 3 sets `Timer1` 0x80, `Timer2` 6 and `Timer0` 0 and falls into
        /// 4, which takes `Timer1` off the first weight, flips `Timer1` when
        /// `Timer2` runs out (every seventh tick), and with `Timer0` out goes
        /// to 5; 5 adds 0x100 under 0x10 ticks left, else takes 0x200 off.
        #[test]
        fn the_landing_s_subs_3_to_5_step_the_dropped_part() {
            let setup = "w.r = { [0] = 1, 11, 3, 0 } w.vars[24] = 0x1000";
            let (lua, log) = run(&g1(), setup, 1, &["morph(17"]);
            assert_eq!(log, ["morph(17,3968,0)"]);
            let state: (i64, i64, i64, i64) =
                eval(&lua, "return w.r[2], w.timers[0], w.timers[1], w.timers[2]");
            assert_eq!(state, (5, 0, 0x80, 5));
            let setup = "w.r = { [0] = 1, 11, 4, 0 } w.vars[24] = 0x1000 w.timers[0] = 9
                         w.timers[1] = 0x80 w.timers[2] = 0";
            let (lua, _) = run(&g1(), setup, 1, &[]);
            let state: (i64, i64, i64, i64) =
                eval(&lua, "return w.r[2], w.vars[24], w.timers[1], w.timers[2]");
            assert_eq!(state, (4, 0x1000 - 0x80, -0x80 & 0xFFFF, 6));
            for (left, weight) in [(0xF, 0x1100), (0x10, 0xE00)] {
                let setup = format!(
                    "w.r = {{ [0] = 1, 11, 5, 0 }} w.vars[24] = 0x1000 w.timers[0] = {left}"
                );
                let (lua, _) = run(&g1(), &setup, 1, &[]);
                assert_eq!(
                    eval::<(i64, i64)>(&lua, "return w.r[2], w.vars[24]"),
                    (5, weight)
                );
            }
        }

        /// Its width gone (`Size_x` below 0), part 0x12 hides and draws no
        /// more.
        #[test]
        fn part_0x12_hides_once_its_width_is_gone() {
            let setup = "w.r = { [0] = 1, 11, 8, 0 } w.timers[0] = 5
                         w.vars[0] = 1 w.vars[1] = 3 w.vars[22] = 0x100 w.vars[21] = 0";
            let (lua, log) = run(&g1(), setup, 1, &["effect"]);
            assert!(log.is_empty());
            let state: (i64, i64, i64) = eval(&lua, "return w.drawn, w.vars[1], w.unseen");
            assert_eq!(state, (0, 4, 1 << 0x12));
            assert_eq!(eval::<i64>(&lua, "return w.hidden"), 0);
        }

        /// `FUN_0048a540`'s parts, by `Type`: part 0x10 never drawn
        /// (`Be_flg`'s `0x4000`) and parts 0x11 and 0x12 out of play
        /// (`Be_flg` 0) for every type; `Type` 2 puts both in play, 0x12 not
        /// drawn; `Type` 5 puts 0x12 in play and stops drawing its first
        /// sixteen. Bit 0 clear is what the trace's `zp` lists: `60000` in
        /// rooms 40C and 309, `20000` in room 410, none in room 308.
        #[test]
        fn the_init_takes_parts_0x11_and_0x12_out_of_play_by_type() {
            for (low, hidden, unseen) in [
                (0, 0x60000, 0x10000),
                (1, 0x60000, 0x10000),
                (2, 0, 0x50000),
                (3, 0x60000, 0x10000),
                (4, 0x60000, 0x10000),
                (5, 0x20000, 0x1FFFF),
            ] {
                let setup = format!("w.kind = 0x4000 | {low}");
                let (lua, _) = run(&g1(), &setup, 1, &[]);
                let parts: (i64, i64) = eval(&lua, "return w.hidden, w.unseen");
                assert_eq!(parts, (hidden, unseen), "Type {low}");
            }
        }

        /// The init's `Type` 3 starts room 30A's lift (routine 12) with no
        /// morph and its `Type` cut to its high bits.
        #[test]
        fn the_init_starts_room_30a_s_lift() {
            let (lua, log) = run(&g1(), "w.kind = 0x4003", 1, &["clip", "morph("]);
            assert_eq!(log, ["clip(0,0,0)"]);
            let state: (i64, i64, i64, i64) = eval(&lua, "return w.r[0], w.r[1], w.r[2], w.kind");
            assert_eq!(state, (1, 12, 0, 0x4000));
        }

        /// Routine 12 (`0x48d710`): case 0 sets clip 1 from its start
        /// (`0x1f0001` at `+0x14c`) with `Timer0` 60 and plays nothing until
        /// `Sce_free0`'s bit 0; case 1 plays clip 1 until bit 1; case 2 and 3
        /// play the room's clip 0 until bit 2; case 4 and 5 play clip 1 for
        /// good. Parts 1 and 2 swell by `BYTE_0052a350` each tick.
        #[test]
        fn the_lift_follows_the_scene_s_bits() {
            let calls = &["clip", "joint", "spd", "add_speed", "morph("];
            let lift = |sub: i64, free: i64| {
                let setup = format!("w.kind = 0 w.r = {{ [0] = 1, 12, {sub}, 0 }} w.free = {free}");
                let (lua, log) = run(&g1(), &setup, 1, calls);
                (eval::<(i64, i64)>(&lua, "return w.r[2], w.timers[0]"), log)
            };
            let swell = ["morph(1,3981)", "morph(2,3981)"];
            let (held, log) = lift(0, 0);
            assert_eq!(held, (0, 0x3C));
            assert_eq!(log, [&["clip(1,0,31)"][..], &swell].concat());
            assert_eq!(lift(0, 1).0, (1, 0x3C));
            let (played, log) = lift(1, 1);
            assert_eq!(played.0, 1);
            assert_eq!(
                log,
                [&["spd()", "joint(128)", "add_speed_xz()"][..], &swell].concat()
            );
            assert_eq!(lift(1, 2).0.0, 2);
            let (room, log) = lift(2, 2);
            assert_eq!(room.0, 3);
            assert_eq!(
                log,
                [
                    &[
                        "clip(0,0,31)",
                        "spd_bank(2)",
                        "joint_bank(2,128)",
                        "add_speed_xz()"
                    ][..],
                    &swell
                ]
                .concat()
            );
            assert_eq!(lift(3, 4).0.0, 4);
            let (walk, log) = lift(4, 0);
            assert_eq!(walk, (5, 0x3C));
            assert_eq!(
                log,
                [
                    &["clip(1,0,31)", "spd()", "joint(128)", "add_speed_xz()"][..],
                    &swell
                ]
                .concat()
            );
            assert_eq!(lift(5, 0xFF).0.0, 5);
        }
    }

    /// The G embryo inside a host (`Type` 1, state 3, `FUN_00474b80`).
    mod embryo_ride {
        use super::smg_flame_tyrant_ivy::{eval, run};

        /// The embryo on the stub, `Sce_free0` in `w.free`, its host's part 0
        /// at `(1000, -500, 2000)` unturned and facing 0x300.
        fn embryo() -> String {
            format!(
                "w.unseen = w.unseen or 0x3FF
                 w.hidden = 0
                 function e:sce_free(i) return i == 0 and (w.free or 0) or 0 end
                 function e:joint() return w.ended or false end
                 function e:hidden_parts() return w.hidden end
                 function e:set_hidden_parts(v) w.hidden = v end
                 function e:unseen_parts() return w.unseen end
                 function e:set_unseen_parts(v) w.unseen = v end
                 function e:work0_point(part, x, y, z) return 1000 + x, -500 + y, 2000 + z end
                 function e:work0_angle() return 0x300 end
                 function e:angle() return w.angle or 0 end
                 function e:set_angle(v) w.angle = v end
                 function e:set_pos(x, y, z) w.pos = {{ x, y, z }} end
                 function e:speed() return w.sx or 0, w.sy or 0, w.sz or 0 end
                 function e:set_speed(x, y, z) w.sx, w.sy, w.sz = x, y, z end
                 function e:pos() local p = w.pos or {{ 0, 0, 0 }} return p[1], p[2], p[3] end
                 function e:set_pos_y(y) w.pos[2] = y end
                 {}",
                include_str!("../../games/re2/enemy/27/enemy.lua")
            )
        }

        /// Hidden on clip 4 until the scene's bit 0, which starts the host's
        /// death (its routines 8, 0, 0) and shows parts 5 to 9.
        #[test]
        fn the_embryo_waits_in_its_host_for_the_scene() {
            let setup = "w.r = { [0] = 1, 3, 0, 0 }";
            let (lua, log) = run(&embryo(), setup, 2, &["clip", "set_work0"]);
            assert_eq!(log, ["clip(4,0,7)"]);
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.r[2], w.timers[0]"),
                (1, 5)
            );
            let (lua, log) = run(&embryo(), &format!("{setup} w.free = 1"), 1, &["set_work0"]);
            assert_eq!(log, ["set_work0_routines(8,0,0)"]);
            assert_eq!(
                eval::<(i64, i64, i64)>(&lua, "return w.r[2], w.unseen, w.hidden"),
                (2, 0x1F, 0)
            );
        }

        /// It twitches on its host's part 0, 400 up and 200 back, facing as
        /// the host does; when `Timer0` runs out a clip from `Rnd & 7` (4 or
        /// 5), `Rnd & 7` + 8 ticks more, and a drop of blood (kind 0, row 1,
        /// 0x7d0) at its part 4.
        #[test]
        fn the_embryo_twitches_on_its_hosts_part_0() {
            let setup = "w.r = { [0] = 1, 3, 2, 0 } w.draws = { 5, 3 }";
            let (lua, log) = run(&embryo(), setup, 1, &["set_move_no", "effect"]);
            assert_eq!(log, ["set_move_no(5)", "effect(0,1,2000,0,4,0,0,0)"]);
            let state: (i64, i64, i64, i64, i64) = eval(
                &lua,
                "return w.timers[0], w.pos[1], w.pos[2], w.pos[3], w.angle",
            );
            assert_eq!(state, (11, 1000, -900, 1800, 0x300));
            let (lua, log) = run(
                &embryo(),
                "w.r = { [0] = 1, 3, 2, 0 } w.timers[0] = 4",
                1,
                &["effect"],
            );
            assert!(log.is_empty());
            assert_eq!(eval::<i64>(&lua, "return w.timers[0]"), 3);
        }

        /// Let out (`Routine_2` 5), it shows whole, bleeds (kind 0, row 2) and
        /// climbs out on clip 6.
        #[test]
        fn the_embryo_comes_out_on_clip_6() {
            let setup = "w.r = { [0] = 1, 3, 5, 0 }";
            let (lua, log) = run(&embryo(), setup, 1, &["clip", "effect"]);
            assert_eq!(log, ["clip(6,0,7)", "effect(0,2,4000,0,0,0,0,0)"]);
            assert_eq!(
                eval::<(i64, i64, i64)>(&lua, "return w.r[2], w.unseen, w.hidden"),
                (6, 0, 0)
            );
        }

        /// Coming out (case 6) its `Timer0` and `Timer1` add up its speeds
        /// (`Spd_get`), and it sits at (`Timer0` + 100, `Timer1`, -100) on its
        /// host's part 0; the clip's end goes on to clip 0xe and case 8.
        /// Case 7 sits there without adding.
        #[test]
        fn the_embryo_climbs_out_by_its_speeds() {
            let setup =
                "w.r = { [0] = 1, 3, 6, 0 } w.timers[0] = 10 w.timers[1] = 20 w.sx = 5 w.sy = -3";
            let (lua, log) = run(&embryo(), setup, 1, &["clip"]);
            assert!(log.is_empty());
            let state: (i64, i64, i64, i64, i64, i64) = eval(
                &lua,
                "return w.timers[0], w.timers[1], w.pos[1], w.pos[2], w.pos[3], w.angle",
            );
            assert_eq!(state, (15, 17, 1115, -483, 1900, 0x300));
            let (lua, log) = run(&embryo(), &format!("{setup} w.ended = true"), 1, &["clip"]);
            assert_eq!(log, ["clip(14,0,7)"]);
            assert_eq!(eval::<i64>(&lua, "return w.r[2]"), 8);
            let setup = "w.r = { [0] = 1, 3, 7, 0 } w.timers[0] = 10 w.timers[1] = 20 w.sx = 5";
            let (lua, _) = run(&embryo(), setup, 1, &[]);
            let state: (i64, i64, i64) = eval(&lua, "return w.timers[0], w.pos[1], w.pos[2]");
            assert_eq!(state, (10, 1110, -480));
        }

        /// The leap (case 8): speeds 300 and 100, clip 3, blood (kind 0, rows 1
        /// and 0) at its part 0, then the fall (case 9) at once: `Spd_y` grows
        /// by `Timer0 * 0xf` a tick, and below `Ground` it lands there (case 10).
        #[test]
        fn the_embryo_leaps_and_falls_to_its_ground() {
            let setup = "w.r = { [0] = 1, 3, 8, 0 } w.pos = { 0, -1000, 0 } w.vars[30] = 0";
            let (lua, log) = run(&embryo(), setup, 1, &["clip", "effect"]);
            assert_eq!(
                log,
                [
                    "clip(3,0,7)",
                    "effect(0,1,4000,0,0,0,0,0)",
                    "effect(0,0,5000,0,0,0,0,0)"
                ]
            );
            let state: (i64, i64, i64, i64) = eval(&lua, "return w.r[2], w.sx, w.sy, w.timers[0]");
            assert_eq!(state, (9, 300, 100, 1));
            let setup = "w.r = { [0] = 1, 3, 9, 0 } w.sx = 300 w.sy = 200 w.timers[0] = 4
                         w.pos = { 0, 0, 0 } w.vars[30] = -100";
            let (lua, _) = run(&embryo(), setup, 1, &[]);
            let state: (i64, i64, i64, i64) =
                eval(&lua, "return w.r[2], w.sy, w.timers[0], w.pos[2]");
            assert_eq!(state, (10, 260, 5, -100));
            let (lua, _) = run(&embryo(), &setup.replace("-100", "100"), 1, &[]);
            assert_eq!(eval::<i64>(&lua, "return w.r[2]"), 9);
        }

        /// The crawl to the scene's point (cases 10 and 11): clip 0, `Spd_x`
        /// 0x50 and `Timer0` `(Rnd & 0x1f) + 0x14`; each tick `Spd_x` is kept
        /// from 0x3c and over 0x96 drops by 0x1e, and every tenth tick
        /// (`Timer2` round to 10, `Timer3` 5) it surges by `Timer2 * 4` while
        /// `Timer3` is under `Timer2`, else slows by 0x28.
        #[test]
        fn the_embryo_crawls_to_the_scenes_point_in_surges() {
            let setup = "w.r = { [0] = 1, 3, 10, 0 } w.draws = { 5 }";
            let (lua, log) = run(&embryo(), setup, 1, &["clip", "goto_point"]);
            assert_eq!(log, ["clip(0,0,15)", "goto_point(0,0,16)"]);
            let state: (i64, i64, i64, i64, i64) = eval(
                &lua,
                "return w.r[2], w.timers[0], w.timers[2], w.timers[3], w.sx",
            );
            assert_eq!(state, (11, 25, 10, 5, 0x50 + 40));
            for (speed, timer3, after) in [(0x10, 5, 20), (0xA0, 0, 138)] {
                let setup = format!(
                    "w.r = {{ [0] = 1, 3, 11, 0 }} w.sx = {speed} w.timers[2] = 3 w.timers[3] = {timer3}"
                );
                let (lua, _) = run(&embryo(), &setup, 1, &[]);
                assert_eq!(eval::<i64>(&lua, "return w.sx"), after, "{speed:#x}");
            }
        }
    }

    /// The dogs, the young spiders, the ivies and the vines after the partner
    /// (`splayer_work`): each reads the partner wherever it would read the
    /// player it's after.
    mod after_the_partner {
        use super::smg_flame_tyrant_ivy::{STUB, ivy};

        /// On [`STUB`]: `A` is who the enemy is after, the player with `AFTER`
        /// 0 and the partner with 1, and `B` the other of the two, somewhere
        /// else and in another state. With `ALIKE` they differ only in place,
        /// life and `+0x1D3`, for the dog, which reads the player's distance,
        /// floor and routine whoever it is after.
        const TARGETS: &str = "
            local A, B
            local function player() return AFTER == 0 and A or B end
            local function partner() return AFTER == 0 and B or A end
            local function way(x, z) return (x // 8 * 3 + z // 8 * 5) & 0xFFF end
            function STATE(after, zero, one, two, three, kind, distance, life, moves, damage_cnt)
                AFTER = after
                A = { x = 500, y = -40, z = 700, distance = distance, life = life,
                    r = { [0] = 1, moves, 0, 0 }, damage_cnt = damage_cnt, floor = 0 }
                B = { x = -9000, y = -2000, z = -8000, distance = ALIKE and distance or 20000, life = 77,
                    r = ALIKE and A.r or { [0] = 6, 5, 4, 3 }, damage_cnt = 0, floor = ALIKE and 0 or 3 }
                LOG = {}
                w = { r = { [0] = zero, one, two, three }, vars = {}, timers = { [0] = 1, 0, 0, 0 },
                    draws = { 5, 1, 9, 77 }, drawn = 0, damage_no = 1, be = 0, room_enemy = 0, life = 100,
                    speed = { 0, 0, 0 }, damage_cnt = 0, angle = 0x345 }
                function e:kind() return kind end
                SETUP()
            end
            getmetatable(e).__index = function(_, name)
                return function(_, ...)
                    LOG[#LOG + 1] = name
                    for i = 1, select('#', ...) do LOG[#LOG + 1] = tostring((select(i, ...))) end
                    return 0, 0, 0
                end
            end
            function e:player_pos() local at = player() return at.x, at.y, at.z end
            function e:distance() return player().distance end
            function e:player_life() return player().life end
            function e:pl_routine(i) return player().r[i] end
            function e:pl_damage_cnt() return player().damage_cnt end
            function e:player_floor() return player().floor end
            function e:same_floor() return player().floor == 0 end
            function e:cdir_player() return player().life < 5 end
            function e:direction_to_player() return way(player().x, player().z) end
            function e:splayer_pos() if AFTER == 1 then return A.x, A.y, A.z end end
            function e:splayer_work_pos() return e:splayer_pos() end
            function e:splayer_life() return partner().life end
            function e:splayer_routine(i) return partner().r[i] end
            function e:splayer_damage_cnt() return partner().damage_cnt end
            function e:splayer_floor() return partner().floor end
            function e:cdir_splayer() return partner().life < 5 end
            function e:l_spl() return (LIST or 1) << 30 | partner().distance end
            function e:floor() return 0 end
            function e:pos() return 0, 0, 0 end
            function e:angle() return w.angle end
            function e:set_angle(v) w.angle = v end
            function e:speed() return w.speed[1], w.speed[2], w.speed[3] end
            function e:set_speed(x, y, z) w.speed = { x, y, z } end
            function e:speed_x() return w.speed[1] end
            function e:set_speed_x(v) w.speed[1] = v end
            function e:damage_cnt() return w.damage_cnt end
            function e:set_damage_cnt(v) w.damage_cnt = v end
            function e:joint() return JOINT or false end
            function e:own_part(part) return OWN_X or part * 300, 0, OWN_Z or part * 200 end
            function e:direction(x, z, to_x, to_z) return way(to_x - x, to_z - z) end
            function e:goto_ck(x) return x == A.x and 0 or 1 end
            function e:goto_ck_at(_, _, _, x) return x == A.x and 0 or 1 end
            -- Too far for the ivy's grab and squeeze, which only the player is in.
            function e:hypot() return 9999 end
            function e:point_within(x, z, to_x, to_z, within)
                return (to_x - x) ^ 2 + (to_z - z) ^ 2 < within ^ 2
            end
            function e:place_within(x, z, angle, within)
                return (way(x, z) + within - angle) & 0xFFF < within * 2
            end
            function e:player_within(angle, within)
                return e:place_within(player().x, player().z, angle, within)
            end
            local function sorted(t)
                local keys = {}
                for key, value in pairs(t) do
                    if value ~= 0 then keys[#keys + 1] = key end
                end
                table.sort(keys)
                for i, key in ipairs(keys) do keys[i] = key .. '=' .. tostring(t[key]) end
                return table.concat(keys, ' ')
            end
            -- A tick from a state: what it left and called.
            function TICK(...)
                STATE(...)
                update(e)
                if TARGET then w.vars[TARGET] = nil end
                return table.concat({ sorted(w.r), sorted(w.vars), sorted(w.timers), sorted(w.speed), w.angle,
                    w.be, w.damage_cnt, w.drawn, table.concat(LOG, ' ') }, ' | ')
            end";

        /// The states to run a script from: every mix of these, as `STATE`
        /// takes them.
        struct States<'a> {
            routines: &'a [(i32, i32)],
            twos: i32,
            threes: i32,
            kinds: &'a [i32],
            distances: &'a [i32],
            lives: &'a [i32],
            moves: &'a [i32],
            damage_cnts: &'a [i32],
        }

        /// Runs `script` a tick from each of `states` after the player, then
        /// after the partner in the same place and state, and holds the two
        /// to the same calls and the same state after. At least `kinds` of
        /// the ticks must differ from each other, so that it says something.
        fn same_after_both(script: &str, setup: &str, states: &States<'_>, kinds: usize) {
            let (lua, budget) = crate::lua::new_sandboxed_state().unwrap();
            lua.load(STUB).exec().unwrap();
            lua.load(TARGETS).exec().unwrap();
            lua.load("function SETUP() end").exec().unwrap();
            lua.load(setup).exec().unwrap();
            budget.begin();
            lua.load(script).exec().unwrap();
            let tick: mlua::Function = lua.globals().get("TICK").unwrap();
            let mut seen = std::collections::HashSet::new();
            for &(zero, one) in states.routines {
                for step in 0..states.twos * states.threes {
                    let (two, three) = (step / states.threes, step % states.threes);
                    for &kind in states.kinds {
                        for &distance in states.distances {
                            for &life in states.lives {
                                for &moves in states.moves {
                                    for &damage_cnt in states.damage_cnts {
                                        let state = (
                                            zero, one, two, three, kind, distance, life, moves,
                                            damage_cnt,
                                        );
                                        let after = |who: i32| -> String {
                                            budget.begin();
                                            tick.call((
                                                who, zero, one, two, three, kind, distance, life,
                                                moves, damage_cnt,
                                            ))
                                            .unwrap()
                                        };
                                        let player = after(0);
                                        assert_eq!(after(1), player, "{state:?}");
                                        seen.insert(player);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            assert!(seen.len() >= kinds, "only {} ticks differ", seen.len());
        }

        fn routines(zero: i32, ones: &[i32]) -> Vec<(i32, i32)> {
            ones.iter().map(|&one| (zero, one)).collect()
        }

        /// The ivy (`+0x218`, which `FUN_004881c0` sets each tick), but for
        /// states 6 and 10, in which it holds the player.
        #[test]
        fn an_ivy_reads_the_partner_as_it_would_the_player() {
            let states = States {
                routines: &routines(1, &[0, 1, 2, 3, 4, 5, 7, 8, 9, 11, 12]),
                twos: 4,
                threes: 4,
                kinds: &[0, 4],
                distances: &[400, 1400, 3000, 5000, 9000],
                lives: &[200, -1],
                moves: &[1, 2],
                damage_cnts: &[0],
            };
            same_after_both(&ivy(), "TARGET = 0", &states, 300);
        }

        /// A vine reads its ivy's `+0x218`, alive (`Routine_0` 1) or fallen
        /// with it (2); one alone (`Routine_1` 9) has no ivy. Its parts are
        /// away from both, as the lash has its own test.
        #[test]
        fn a_vine_reads_its_ivys_target() {
            let script = include_str!("../../games/re2/enemy/2f/enemy.lua");
            let ones = [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11];
            let states = States {
                routines: &[routines(1, &ones), routines(2, &ones)].concat(),
                twos: 4,
                threes: 4,
                kinds: &[1],
                distances: &[400, 900, 1500, 3000],
                lives: &[200],
                moves: &[1],
                damage_cnts: &[0, 0x80],
            };
            let setup = "OWN_X, OWN_Z, JOINT = -9000, 9000, true
                -- Its `+0x218`, and its command to the vines (`+0x220`).
                function e:parent_var(i) return i == 0 and AFTER or i == 8 and w.r[1] or 0 end";
            same_after_both(script, setup, &states, 200);
        }

        /// The young spider (`+0x218`, which its wait sets), second on the
        /// partner's list, but for the jump, which has its own test.
        #[test]
        fn a_young_spider_reads_the_partner_as_it_would_the_player() {
            let script = include_str!("../../games/re2/enemy/26/enemy.lua");
            let states = States {
                routines: &routines(1, &[0, 1, 2, 4, 5, 6]),
                twos: 3,
                threes: 4,
                kinds: &[0x2002, 0x2003],
                distances: &[600, 1400],
                lives: &[200, -1],
                moves: &[0],
                damage_cnts: &[0, 0x80],
            };
            let setup = "TARGET, LIST = 7, 2
                -- One that swims (4) is over the ground, in the water.
                function SETUP()
                    w.vars[7] = AFTER
                    if w.r[1] == 4 then w.vars[30] = 100 end
                end
                function e:water_ck() return w.r[1] == 4 and -20 or 0 end";
            same_after_both(script, setup, &states, 40);
        }

        /// The dog (`+0x227`), moving and hurt, but for the leap (3), which
        /// has its own tests, and states 0xB and 0xC, which look at the
        /// player.
        #[test]
        fn a_dog_reads_the_partner_as_it_would_the_player() {
            let script = include_str!("../../games/re2/enemy/20/enemy.lua");
            let ones = [0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 13, 14, 15];
            let states = States {
                routines: &[routines(1, &ones), routines(2, &ones)].concat(),
                twos: 4,
                threes: 3,
                kinds: &[0, 1],
                distances: &[400, 1400, 3000, 5000],
                lives: &[200, 10, -1],
                moves: &[1, 2],
                damage_cnts: &[0, 0x80],
            };
            let setup = "TARGET, ALIKE = 24, true
                function SETUP() w.vars[24] = AFTER end";
            same_after_both(script, setup, &states, 200);
        }
    }

    /// The lab's ivies and vines (#876): the vines alone, the weapons 9 to
    /// 0xB, the squeeze's spit, the dead ivy's vine's lash and states 8 and 9.
    mod ivy_lab {
        use super::smg_flame_tyrant_ivy::{eval, ivy, run};

        fn vine() -> &'static str {
            include_str!("../../games/re2/enemy/2f/enemy.lua")
        }

        /// A vine alone of `kind` in `Routine_1` 9, the player `distance`
        /// away, with `Rnd` drawing `draws`.
        fn alone(kind: u16, distance: i32, draws: &str) -> String {
            format!(
                "w.r = {{ [0] = 1, 9, 0, 0 }} w.vars[13] = 1 w.room_enemy = 0 w.draws = {{ {draws} }}
                 function e:kind() return {kind} end
                 function e:distance() return {distance} end
                 function e:joint() return false end"
            )
        }

        /// `FUN_00489380`: its first tick draws a frame and one of clips 1 and
        /// 2; within 2000 a vine of type 0x20 lashes (`Routine_2` 1), room
        /// 60E's 0x21 only sways.
        #[test]
        fn a_vine_alone_sways_and_lashes_at_the_near_player() {
            let (lua, log) = run(vine(), &alone(0x2020, 1500, "5, 1"), 1, &["clip"]);
            assert_eq!(log, ["clip(2,5,7)"]);
            let state: (i64, i64, i64) = eval(&lua, "return w.r[2], w.r[3], w.drawn");
            assert_eq!(state, (1, 0, 2));
            let (lua, _) = run(vine(), &alone(0x2021, 1500, "5, 1"), 1, &[]);
            assert_eq!(eval::<i64>(&lua, "return w.r[2]"), 0);
            let (lua, _) = run(vine(), &alone(0x2020, 2000, "5, 1"), 1, &[]);
            assert_eq!(eval::<i64>(&lua, "return w.r[2]"), 0);
        }

        /// The partner with the player at x 500, `life` left, for the ivy's
        /// and the vine's points, which are `own_part`'s.
        const PARTNER: &str = "
            function e:splayer_pos() return 500, 0, 0 end
            function e:splayer_work_pos() return 500, 0, 0 end
            function e:splayer_life() return SPL_LIFE or 200 end
            function e:splayer_life_down(down, mode)
                LOG[#LOG + 1] = 'splayer_life_down(' .. down .. ',' .. mode .. ')'
                return SPL_RESULT or 0
            end
            function e:cdir_splayer() return SPL_BEHIND or false end
            function e:splayer_damage_cnt() return SPL_DC or 0 end
            function e:splayer_floor() return SPL_FLOOR or 0 end
            function e:point_within(px) return px == 500 end
            function e:joint() return false end";

        /// `FUN_004882a0` with `splayer_work`: a lash that misses the player
        /// takes the whip's damage from the partner, who staggers by the side
        /// it walks on; one that takes their last life kills them.
        #[test]
        fn the_ivys_lash_hits_the_partner() {
            let lashed = |more: &str| {
                let setup = format!(
                    "{PARTNER} w.r = {{ [0] = 1, 4, 1, 0 }} w.vars[13] = 0xF
                     function e:now_seq() return 0x10000 end {more}"
                );
                run(&ivy(), &setup, 1, &["splayer_", "pl_", "sound"]).1
            };
            let hit = |routine: &str| {
                let routine = format!("splayer_set_routine({routine},0,0)");
                let calls = ["splayer_life_down(15,0)", &routine];
                let rest = ["splayer_set_damage_cnt(128)", "sound(1)"];
                [calls, rest]
                    .concat()
                    .iter()
                    .map(|s| s.to_string())
                    .collect::<Vec<_>>()
            };
            assert_eq!(lashed(""), hit("2,2"));
            assert_eq!(lashed("SPL_BEHIND = true"), hit("2,3"));
            assert_eq!(lashed("w.vars[29] = 1"), hit("2,3"));
            assert_eq!(
                lashed("SPL_RESULT = 2"),
                [
                    "splayer_life_down(15,0)",
                    "splayer_set_routine(3,0,0,0)",
                    "sound(1)"
                ]
            );
            for missed in [
                "SPL_DC = 0x80",
                "SPL_FLOOR = 1",
                "function e:splayer_pos() end",
            ] {
                assert_eq!(lashed(missed), [""; 0], "{missed}");
            }
        }

        /// `FUN_004881c0`: the partner only when it's first on their list,
        /// nearer them than the player, and either is over 6000 away.
        #[test]
        fn an_ivy_goes_after_the_partner_when_theyre_the_nearer_and_far() {
            let after = |distance: i32, l_spl: u32| -> i64 {
                let setup = format!(
                    "{PARTNER} w.r = {{ [0] = 1, 11, 0, 1 }}
                     function e:distance() return {distance} end
                     function e:l_spl() return {l_spl} end"
                );
                eval(&run(&ivy(), &setup, 1, &[]).0, "return w.vars[0]")
            };
            assert_eq!(after(6001, 1 << 30 | 500), 1);
            assert_eq!(after(6000, 1 << 30 | 500), 0);
            assert_eq!(after(9000, 1 << 30 | 8999), 1);
            assert_eq!(after(9000, 1 << 30 | 9000), 0);
            assert_eq!(after(9000, 2 << 30 | 500), 0);
        }

        /// `FUN_0048a010`: a vine's lash that misses the player takes 1 from
        /// the partner (`Spl_life_down` with 1), who staggers high; one on
        /// them while they're hurt ends the lash.
        #[test]
        fn a_vines_lash_hits_the_partner() {
            let lashed = |more: &str| {
                let setup = format!(
                    "{PARTNER} w.r = {{ [0] = 1, 9, 1, 1 }} w.vars[13] = 1 w.room_enemy = 0
                     function e:kind() return 0x2020 end
                     function e:now_seq() return 0x20000 end {more}"
                );
                let (lua, log) = run(vine(), &setup, 1, &["splayer_", "pl_", "sound"]);
                (log, eval::<i64>(&lua, "return w.vars[10] or 0"))
            };
            let (log, hit) = lashed("SPL_BEHIND = true");
            assert_eq!(
                log,
                [
                    "splayer_life_down(1,1)",
                    "splayer_set_routine(2,1,0,0)",
                    "splayer_set_damage_cnt(128)",
                    "sound(0)"
                ]
            );
            assert_eq!(hit, 1);
            assert_eq!(lashed("SPL_DC = 0x80"), (vec![], 0xFF));
            assert_eq!(lashed("SPL_LIFE = -1"), (vec![], 0));
        }

        /// `FUN_00489310`: another vine alone's burn (`fg_room_enemy`'s 0x10)
        /// burns it too: life -1 and `Routine_0` 3, `Routine_1` 0xA.
        #[test]
        fn a_vine_alone_burns_with_the_rooms_others() {
            let setup = format!("{} w.room_enemy = 0x10", alone(0x2021, 5000, "0, 0"));
            let (lua, _) = run(vine(), &setup, 1, &[]);
            let state: (i64, i64, i64) = eval(&lua, "return w.r[0], w.r[1], w.life");
            assert_eq!(state, (3, 0xA, -1));
        }

        /// The squeeze's spit (`Esp_call` 0x1d030c00) at part 11, 200 to the
        /// first side's right and 450 up, as `Timer3` runs out.
        #[test]
        fn the_squeeze_spits_at_the_held_players_head() {
            let (_, log) = run(
                &ivy(),
                "w.r = { [0] = 1, 10, 1, 3 } w.timers = { [0] = 5, 5, 2, 1 }",
                1,
                &["effect"],
            );
            assert_eq!(log, ["effect(29,3,3072,0,11,200,-450,0)"]);
        }

        /// The acid rounds' hit (`caseD_c`): the flinch, and command 0xC5 to
        /// the vine `Rnd & 3` picks; under `hard_mode` (`FUN_004874e0`) the
        /// same command after `caseD_2`.
        #[test]
        fn the_acid_melts_one_vine() {
            for hard in [false, true] {
                let (lua, _) = run(
                    &ivy(),
                    &format!("w.r = {{ [0] = 2, 0xB, 0, 0 }} w.hard = {hard} w.draws = {{ 6, 0 }}"),
                    1,
                    &[],
                );
                let state: (i64, i64) = eval(&lua, "return w.vars[8], w.vars[9]");
                assert_eq!(state, (0xC5, 2), "hard {hard}");
            }
        }

        /// The grenade rounds' death (`FUN_00487890`): command 0x46 to one
        /// side's vines or none (`Rnd % 3`, with 0x80).
        #[test]
        fn the_grenade_rounds_death_blows_one_sides_vines_off() {
            let (lua, _) = run(&ivy(), "w.r = { [0] = 3, 9, 0, 0 } w.draws = { 5 }", 1, &[]);
            let state: (i64, i64, i64) = eval(&lua, "return w.r[2], w.vars[8], w.vars[9]");
            assert_eq!(state, (1, 0x46, 0x82));
            // `0x82` is for the vines with command bit 2: they're blown off
            // (`Routine_0` 2, `Routine_1` 5), and those with bit 1 stay.
            for (bits, routines) in [(2, (2, 5, 0)), (1, (1, 0x7F, 0))] {
                let setup = format!(
                    "w.r = {{ [0] = 1, 0x7F, 0, 0 }} w.vars[1] = {bits}
                     function e:kind() return 0x6003 end
                     function e:has_parent() return true end
                     function e:parent_var(i) return ({{ [8] = 0x46, [9] = 0x82 }})[i] or 0 end"
                );
                let (lua, _) = run(vine(), &setup, 1, &[]);
                let state: (i64, i64, i64) = eval(&lua, "return w.r[0], w.r[1], w.r[2]");
                assert_eq!(state, routines, "command bits {bits}");
            }
        }

        /// State 8's drop (`FUN_00486750`) lands on the floor under the ivy,
        /// not on spare field 20, which holds its blood count.
        #[test]
        fn a_dropping_ivy_lands_on_the_floor_under_it() {
            let (lua, _) = run(
                &ivy(),
                "w.r = { [0] = 1, 8, 1, 1 } Y = -3700
                 w.vars[20] = 5 KIND = 0x4004
                 function e:kind() return KIND end
                 function e:set_kind(v) KIND = v end
                 function e:ground_under() return -3600 end
                 SPD = { 0, 0x200, 0 }
                 function e:speed() return SPD[1], SPD[2], SPD[3] end
                 function e:set_speed(x, y, z) SPD = { x, y, z } end
                 function e:pos() return 0, Y, 0 end
                 function e:set_pos_y(y) Y = y end
                 function e:add_speed_xyz() Y = Y + SPD[2] end",
                1,
                &[],
            );
            let state: (i64, i64, i64) = eval(&lua, "return w.r[2], Y, KIND");
            assert_eq!(state, (2, -3600, 4));
        }

        /// `Neck_flg`'s bit 1 from a blast's death waits for the next
        /// `Joint_move`, and `Rot_neck_em` doesn't turn the head meanwhile.
        #[test]
        fn a_blown_ivys_neck_holds_until_its_next_joint_move() {
            let (lua, log) = run(
                &ivy(),
                "w.r = { [0] = 3, 5, 0, 0 } function e:neck_flags() return NECK or 0 end
                 function e:set_neck_flags(v) NECK = v end",
                2,
                &["rot_neck_joint", "set_neck_turn"],
            );
            assert_eq!(log, ["set_neck_turn(0)", "rot_neck_joint(9,0,12,512)"]);
            assert_eq!(eval::<i64>(&lua, "return NECK & 1"), 1);
        }

        /// `0x489b70`: a melting vine's parts go 0x3F2F5F with row 2's burst
        /// at part 0, and it shrinks by 0x20 from 0x1000.
        #[test]
        fn a_melting_vine_darkens_and_shrinks() {
            let (lua, log) = run(
                vine(),
                "w.r = { [0] = 2, 4, 0, 0 } w.draws = { 3 } function e:kind() return 0x6003 end",
                1,
                &["set_part_rgb", "effect", "clip"],
            );
            assert_eq!(
                log,
                [
                    "set_part_rgb(0,4140895)",
                    "set_part_rgb(1,4140895)",
                    "set_part_rgb(2,4140895)",
                    "effect(4,15,3072,0,0,0,0,0)",
                    "clip(5,3,7)"
                ]
            );
            assert_eq!(eval::<i64>(&lua, "return w.vars[17]"), 0x1000 - 0x20);
        }

        /// State 9's breath (`FUN_004868d0`) reaches the draw: `Size` up by 4
        /// a tick to 0x1100, where it turns.
        #[test]
        fn a_rooted_ivys_breath_is_drawn() {
            let setup = "w.r = { [0] = 1, 9, 1, 0 } w.vars[36] = 0x10FA";
            let (lua, log) = run(&ivy(), setup, 2, &["set_size"]);
            assert_eq!(log, ["set_size(4350)", "set_size(4352)"]);
            assert_eq!(eval::<i64>(&lua, "return w.r[2]"), 2);
        }

        /// `FUN_00489da0`: a burning vine's `Size` reaches the draw each tick,
        /// from 0x1000 down by 0x20, with a burst at each of its three parts
        /// (row 4 of `0x52a124`) on the first; at nothing it is left in
        /// `Routine_0` 7 (`0x489ec0`), which raises `Type`'s `0x4400` every
        /// tick.
        #[test]
        fn a_burning_vine_is_drawn_shrinking_and_ends_marked() {
            let setup = "w.vars[13] = 1 w.room_enemy = 0 w.draws = { 3, 1 } KIND = 0x2020
                         function e:kind() return KIND end
                         function e:set_kind(v) KIND = v end";
            let start = format!("w.r = {{ [0] = 3, 0xA, 0, 0 }} {setup}");
            let (_, log) = run(vine(), &start, 2, &["set_size", "effect(5,6,4096,"]);
            let sizes: Vec<&String> = log
                .iter()
                .filter(|call| call.starts_with("set_size"))
                .collect();
            assert_eq!(
                sizes,
                ["set_size(4096)", "set_size(4064)", "set_size(4032)"]
            );
            assert_eq!(log.len() - sizes.len(), 3, "a burst at each part");
            let last =
                format!("w.r = {{ [0] = 3, 0xA, 1, 0 }} w.vars[17] = 0x10 w.timers[0] = 5 {setup}");
            let (lua, log) = run(vine(), &last, 3, &["set_size"]);
            assert_eq!(log, ["set_size(0)"]);
            let state: (i64, i64) = eval(&lua, "return w.r[0], KIND");
            assert_eq!(state, (7, 0x6420));
        }

        /// `FUN_004898f0`'s first tick: the swing's clip 4, its roll a step of
        /// 0x100 toward 0x800, counted in `Timer2`.
        #[test]
        fn a_dead_ivys_vine_swings_its_lash() {
            let (lua, log) = run(
                vine(),
                "w.r = { [0] = 2, 2, 1, 0 } function e:kind() return 0x6003 end",
                1,
                &["clip"],
            );
            assert_eq!(log, ["clip(4,0,7)"]);
            let state: (i64, i64, i64) = eval(&lua, "return w.r[3], w.vars[9], w.timers[2]");
            assert_eq!(state, (1, 0x100, 1));
        }

        /// State 9 (`FUN_004868d0`), kind 6: it stays with its head twisted
        /// (`+0x21c` 1, `+0x21e` 0x60), its vines on command 9, `+0x23d` up.
        /// `FUN_004883d0` turns parts 11 to 13 by it.
        #[test]
        fn a_rooted_ivy_twists_its_head_and_stays() {
            let names = ["clip", "set_part_rot"];
            let (lua, log) = run(&ivy(), "w.r = { [0] = 1, 9, 0, 0 }", 1, &names);
            assert_eq!(
                log,
                [
                    "clip(12,118,0)",
                    "set_part_rot(11,1,2,-96)",
                    "set_part_rot(12,1,96,192)",
                    "set_part_rot(13,1,-96,192)"
                ]
            );
            let state: (i64, i64, i64, i64, i64) = eval(
                &lua,
                "return w.r[2], w.vars[8], w.vars[2], w.vars[3], w.vars[21]",
            );
            assert_eq!(state, (1, 9, 1, 0x60, 1));
        }
    }

    /// The Super Tyrant (`enemy/2b/enemy.lua`).
    mod tyrant {
        use super::smg_flame_tyrant_ivy::{eval, run};

        /// The Super Tyrant on the stub, with the fields its moves read. A
        /// part's place is `w.parts[part]`'s x and z, a direction to a point
        /// `w.dirs["x,z"]`, and `w.before(tick)` runs before each tick.
        fn tyrant() -> String {
            format!(
                "w.kind = w.kind or 0 w.free = w.free or {{ [0] = 0, 0, 0, 0 }}
                 w.cnt = w.cnt or 0 w.no = w.no or 0xFF
                 w.pl = w.pl or {{ life = 200, r = {{}} }}
                 function e:kind() return w.kind end
                 function e:set_kind(v) w.kind = v end
                 function e:sce_free(i) return w.free[i] end
                 function e:set_sce_free(i, v) w.free[i] = v end
                 function e:move_no() return w.no end
                 function e:set_move_no(v) w.no = v end
                 function e:move_cnt() return w.cnt end
                 function e:set_move_cnt(v) w.cnt = v end
                 function e:clip(no, cnt) w.no = no w.cnt = cnt end
                 function e:joint(late, reverse)
                     w.cnt = w.cnt + 1
                     w.reversed = reverse or false
                     return w.ended or false
                 end
                 function e:easy() return w.easy or false end
                 function e:distance() return w.distance or 0 end
                 function e:angle() return w.angle or 0 end
                 function e:direction_to_player() return w.to_player or 0 end
                 function e:player_life() return w.pl.life end
                 function e:player_at_w() return 450 end
                 function e:pos() return 0, 0, 0 end
                 function e:player_pos() return 0, 0, 0 end
                 function e:cdir_player() return w.behind or false end
                 function e:pl_life_down(down)
                     w.pl.life = w.pl.life - down
                     return w.pl.life < 0 and 2 or 0
                 end
                 function e:pl_set_routine(a, b, c, d) w.pl.r = {{ a, b, c, d }} end
                 function e:pl_set_routine_at(i, v) w.pl.r[i + 1] = v end
                 function e:drawn_part_point(part)
                     local at = (w.parts or {{}})[part]
                     if at then return at[1], 0, at[2] end
                 end
                 function e:hypot(x, z) return (x < 0 and -x or x) + (z < 0 and -z or z) end
                 function e:direction(x0, z0, x1, z1) return (w.dirs or {{}})[x1 .. ',' .. z1] or 0 end
                 function e:goto_ck() return w.off_line or 0 end
                 function e:player_approach() return w.arrived or false end
                 function e:rotate(angle, x, z) return x, z end
                 function e:restore_routine() w.r = w.last or {{ [0] = 1, 1, 0, 0 }} end
                 function e:damage_flg() return w.dflg or 0 end
                 function e:damage_no() return w.dno or 0 end
                 function e:set_damage_no(v) w.dno = v end
                 function e:damage_cnt() return w.dc or 0 end
                 function e:set_damage_cnt(v) w.dc = v end
                 function e:weapon() return w.weapon or 2 end
                 function e:key() return w.key or 0 end
                 {}
                 local inner = update
                 TICK = 0
                 function update(e)
                     TICK = TICK + 1
                     if w.before then w.before(TICK) end
                     inner(e)
                 end",
                include_str!("../../games/re2/enemy/2b/enemy.lua")
            )
        }

        fn routines(lua: &mlua::Lua) -> Vec<i64> {
            eval(lua, "return { w.r[0], w.r[1], w.r[2], w.r[3] }")
        }

        /// `FUN_00480ad0`: the wait for the room's scene (`Routine_1` 8), a
        /// life of 20200 (`0x529b7e`), or 20250 with `fg_system`'s `0x20`
        /// (`0x529b7c`), and one more in hard mode; the box, and the 14 fires
        /// of `0x529aa8` on its parts.
        #[test]
        fn the_init_sets_its_life_and_lights_its_fires() {
            let init = |setup: &str| {
                let (lua, log) = run(&tyrant(), setup, 1, &["light_flame", "set_body_box"]);
                let life: i64 = eval(&lua, "return w.life");
                (routines(&lua), life, log)
            };
            let (state, life, log) = init("");
            assert_eq!((state, life), (vec![1, 8, 0, 0], 20200));
            assert_eq!(log.len(), 15);
            assert_eq!(log[0], "set_body_box(-1800,1000,1800,1000)");
            assert_eq!(log[1], "light_flame(12288,5,0,-100,0,144)");
            assert_eq!(log[14], "light_flame(6137,8,-400,-300,0,157)");
            assert_eq!(init("w.easy = true").1, 20250);
            assert_eq!(init("w.hard = true").1, 20201);
        }

        /// `FUN_00481fa0`: off the stage with `Type`'s `0x4000` until the
        /// room's scene sets `Sce_free0`. On 1 it loses the bit, lights its
        /// cut (`+0x236`) and plays clip 10 to frame 0x10; on 2 the rest of
        /// the clip, six ticks' wait and the clip backwards; on 3 the walk.
        #[test]
        fn the_rooms_scene_drops_it_in_and_lets_it_go() {
            let scene = |ticks: usize, before: &str| {
                let setup = format!(
                    "w.r = {{ [0] = 1, 8, 0, 0 }}
                     w.before = function(tick) {before} end"
                );
                let (lua, _) = run(&tyrant(), &setup, ticks, &[]);
                let state: (i64, i64, i64, i64, bool) = eval(
                    &lua,
                    "return w.kind, w.no, w.cnt, w.vars[12] or 0, w.reversed or false",
                );
                (routines(&lua), state)
            };
            // `Mot_play_init` restarts the clip of a state just entered.
            assert_eq!(
                scene(1, ""),
                (vec![1, 8, 1, 0], (0x4000, 0xFF, 1, 0, false))
            );
            assert_eq!(scene(9, "").0, [1, 8, 1, 0]);
            let dropped = "if tick == 3 then w.free[0] = 1 end";
            assert_eq!(
                scene(3, dropped),
                (vec![1, 8, 2, 0], (0, 0xFF, 1, 1, false))
            );
            // Fifteen frames, then it waits on frame 0x10.
            assert_eq!(scene(18, dropped).1, (0, 10, 0x10, 1, false));
            assert_eq!(scene(40, dropped).1, (0, 10, 0x10, 1, false));
            let landed = "if tick == 3 then w.free[0] = 1 end
                          if tick == 20 then w.free[0] = 2 end
                          if tick == 22 then w.ended = true end
                          if tick == 23 then w.ended = false end";
            assert_eq!(scene(20, landed).0, [1, 8, 3, 0]);
            assert_eq!(scene(22, landed).0, [1, 8, 4, 0]);
            assert_eq!(scene(27, landed).0, [1, 8, 4, 0]);
            assert_eq!(scene(28, landed).0, [1, 8, 5, 0]);
            let backwards = scene(29, landed);
            assert_eq!(backwards.0, [1, 8, 5, 0]);
            assert!(backwards.1.4, "clip 10 from its end");
            let freed = format!("{landed} if tick == 30 then w.free[0] = 3 end");
            assert_eq!(scene(30, &freed).0, [1, 1, 0, 0]);
        }

        /// One tick of the walk (`FUN_00480cc0`) after `setup`: the routines,
        /// `Rnd`'s draws, `+0x234` and `Sce_free3`, and the turns it made.
        fn walk(setup: &str) -> (Vec<i64>, i64, i64, i64, Vec<String>) {
            let setup = format!("w.r = {{ [0] = 1, 1, 0, 0 }} {setup}");
            let (lua, log) = run(&tyrant(), &setup, 1, &["goto_dest"]);
            let (drawn, ticks, free3) = eval(&lua, "return w.drawn, w.vars[11] or 0, w.free[3]");
            (routines(&lua), drawn, ticks, free3, log)
        }

        /// Far from the player it walks on, `Sce_free3` set past 2800; from
        /// 6500 (5500 on one draw in 64) to 7500 away and within 300 of
        /// facing them it charges.
        #[test]
        fn the_walk_charges_from_a_distance() {
            let (state, drawn, _, free3, log) = walk("w.distance = 0x1964");
            assert_eq!((state, drawn, free3), (vec![1, 1, 0, 0], 2, 1));
            // `Goto00` to `Dest` twice: the miss's and the walk's.
            assert_eq!(log, ["goto_dest(32)", "goto_dest(32)"]);
            let (state, _, _, _, log) = walk("w.distance = 0x1965");
            assert_eq!(state, [1, 4, 0, 0]);
            assert_eq!(log, ["goto_dest(32)"]);
            assert_eq!(walk("w.distance = 0x1D4C").0, [1, 1, 0, 0]);
            assert_eq!(
                walk("w.distance = 0x1965 w.to_player = 300").0,
                [1, 1, 0, 0]
            );
            assert_eq!(walk("w.distance = 0x157D").0, [1, 1, 0, 0]);
            assert_eq!(
                walk("w.distance = 0x157D w.draws = { 0, 0x17 }").0,
                [1, 4, 0, 0]
            );
            assert_eq!(walk("w.distance = 0xAF0").3, 0);
        }

        /// 221 ticks after its last blow landed (`+0x234`) it charges from
        /// past 3500, whatever its wait (`+0x22a`), and starts the count
        /// again; the wait alone keeps it walking, with no draw.
        #[test]
        fn the_walk_charges_when_no_blow_has_landed_for_a_while() {
            let late = "w.vars = { [7] = 9, [11] = 0xDD } w.distance = 0xDAD";
            let (state, drawn, ticks, _, _) = walk(late);
            assert_eq!((state, drawn, ticks), (vec![1, 4, 0, 0], 0, 1));
            let (state, drawn, ticks, _, _) =
                walk("w.vars = { [7] = 9, [11] = 0xDC } w.distance = 0xDAD");
            assert_eq!((state, drawn, ticks), (vec![1, 1, 0, 0], 0, 0xDD));
        }

        /// Within 2300 (2600 on one draw in 64, 1900 once the player is under
        /// 81 life): the slash with both claws under 41 life or more than
        /// 140 to its left, else the swing three times in four, which a
        /// player moving round to its left gets one time in four of those.
        #[test]
        fn the_walk_chooses_a_blow_up_close() {
            let near = |setup: &str| {
                let (state, drawn, _, _, _) = walk(&format!("w.distance = 0x76B {setup}"));
                (state[1], drawn)
            };
            assert_eq!(near("w.pl = { life = 0x28, r = {} }"), (3, 1));
            assert_eq!(near(""), (2, 2));
            assert_eq!(near("w.draws = { 0, 3 }"), (3, 2));
            // 140 to its left: the turn counts as grown (a draw), and is
            // too far round for the swing either way.
            assert_eq!(near("w.to_player = 0x8C"), (3, 2));
            assert_eq!(near("w.to_player = 0x8C w.draws = { 0, 3 }"), (3, 2));
            assert_eq!(near("w.to_player = 400"), (1, 2));
            // The turn grew since last tick.
            assert_eq!(near("w.vars = { [8] = -5 }"), (3, 2));
            assert_eq!(near("w.vars = { [8] = -5 } w.draws = { 0, 3, 0 }"), (2, 3));
            assert_eq!(near("w.vars = { [8] = -5 } w.draws = { 0, 3, 3 }"), (3, 3));
            let reach =
                |distance: i64, setup: &str| walk(&format!("w.distance = {distance} {setup}")).0[1];
            assert_eq!((reach(0x8FB, ""), reach(0x8FC, "")), (2, 1));
            assert_eq!(reach(0xA27, "w.draws = { 1 }"), 2);
            assert_eq!(reach(0x76C, "w.pl = { life = 0x50, r = {} }"), 1);
        }

        /// A dead player sends it off (`Routine_1` 6), a frame of the walk on
        /// every other draw buffer.
        #[test]
        fn it_walks_away_from_a_dead_player() {
            assert_eq!(walk("w.pl = { life = -1, r = {} }").0, [1, 6, 0, 0]);
            let off = |buffer: i64| {
                let setup = format!(
                    "w.r = {{ [0] = 1, 6, 0, 0 }} w.pl = {{ life = -1, r = {{}} }}
                     function e:draw_buffer() return {buffer} end"
                );
                run(&tyrant(), &setup, 1, &["goto_angle", "spd"]).1
            };
            assert_eq!(off(0), ["goto_angle(0,8)"]);
            assert_eq!(off(1), ["spd()", "goto_angle(0,8)"]);
        }

        /// The slash with both claws (`FUN_00481250`) on a frame of its
        /// blow, the right claw (part 10) having swept past the player.
        fn slash(setup: &str) -> (mlua::Lua, Vec<String>) {
            let setup = format!(
                "w.r = {{ [0] = 1, 3, 1, 0 }} w.cnt = 0x10 w.no = 4
                 w.parts = {{ [10] = {{ 100, 0 }}, [16] = {{ 0, 100 }} }}
                 w.dirs = {{ ['100,0'] = 0x100, ['0,100'] = 0x100 }} {setup}"
            );
            run(
                &tyrant(),
                &setup,
                1,
                &[
                    "call_effect",
                    "sound",
                    "pl_",
                    "player_goto_angle",
                    "set_flag",
                ],
            )
        }

        /// A claw's sweep that crosses the player lands once: blood at the
        /// player (effect 0, row 6), 15 off their life, sound 5, and they
        /// are thrown, back (`Routine_1` 1) or round when it comes from
        /// behind (2). `+0x234` starts again and `+0x22a` waits 0x30.
        #[test]
        fn the_slash_lands_once_and_throws_the_player() {
            let (lua, log) = slash("");
            assert_eq!(
                log,
                [
                    "call_effect(0,6,10240,0,0,0,0)",
                    "sound(5)",
                    // `FUN_00481c30` hands `Goto01` its `Cdir_y - 0x800`
                    // as it is (#1105).
                    "player_goto_angle(-2048,512)",
                    "pl_hold()"
                ]
            );
            let state: (Vec<i64>, i64, i64, i64, i64) = eval(
                &lua,
                "return w.pl.r, w.pl.life, w.vars[11], w.vars[7], w.timers[0]",
            );
            assert_eq!(state, (vec![5, 1, 0, 0], 185, 1, 0x2F, 1));
            assert_eq!(routines(&lua), [1, 3, 1, 0]);
            let (lua, log) = slash("w.behind = true");
            assert_eq!(log[2], "player_goto_angle(0,512)");
            assert_eq!(eval::<Vec<i64>>(&lua, "return w.pl.r"), [5, 2, 0, 0]);
            // Each claw's last place is kept apart (`DWORD_006895ec` and on).
            let places: Vec<i64> = eval(
                &lua,
                "return { w.vars[21], w.vars[22], w.vars[23], w.vars[24] }",
            );
            assert_eq!(places, [100, 0, 0, 100]);
        }

        /// A sweep away from the player, a frame outside the blow or a
        /// player out of reach misses, and the slash goes on.
        #[test]
        fn a_slash_that_misses_goes_on() {
            for setup in ["w.to_player = 0x800", "w.cnt = 0xE", "w.distance = 1000"] {
                let (lua, log) = slash(setup);
                assert!(log.is_empty(), "{setup}: {log:?}");
                assert_eq!(eval::<i64>(&lua, "return w.pl.life"), 200);
                assert_eq!(routines(&lua), [1, 3, 1, 0]);
            }
        }

        /// The slash that takes the last of the player's life starts the
        /// kill: `+0x21c`'s 8, a held death's `Die` (`fg_system`'s
        /// `0x4000100`: without the `0x100` its white-out would strobe the
        /// routines), `Routine_1` 7 and the player's stagger.
        #[test]
        fn the_slash_that_kills_starts_the_kill() {
            let (lua, log) = slash("w.pl = { life = 10, r = {} }");
            assert_eq!(
                log[1..],
                [
                    "sound(5)",
                    "pl_held_kill()",
                    "pl_start_die()",
                    "set_flag(2,7,true)",
                    "pl_hold()"
                ]
            );
            assert_eq!(routines(&lua), [1, 7, 0, 0]);
            let state: (Vec<i64>, i64) = eval(&lua, "return w.pl.r, w.vars[1]");
            assert_eq!(state, (vec![2, 0, 0, 0], 8));
        }

        /// The kill's swing (`FUN_00480e80` under `+0x21c`'s 8) raises
        /// `fg_stop`'s `0x1000000` on every tick, landed or not; a swing in
        /// the fight leaves the pad alone.
        #[test]
        fn the_kills_swing_keeps_the_pad_stopped() {
            let swing = |flags: i64| {
                let setup = format!(
                    "w.r = {{ [0] = 1, 2, 1, 0 }} w.cnt = 3 w.no = 2
                     w.vars = {{ [1] = {flags} }} w.pl = {{ life = -1, r = {{}} }}
                     w.parts = {{ [10] = {{ 5000, 5000 }} }}"
                );
                run(&tyrant(), &setup, 1, &["set_flag", "pl_"]).1
            };
            assert_eq!(swing(8), ["set_flag(2,7,true)"]);
            assert!(swing(0).is_empty());
        }

        /// `FUN_004814b0`: the heart's morph weight on part 5 rises as the
        /// square of the count over ten ticks, falls from `0x1000` less it,
        /// then rises to `0x1000` and falls again.
        #[test]
        fn its_heart_beats_over_forty_ticks() {
            let (_, log) = run(&tyrant(), "w.r = { [0] = 1, 0, 1, 0 }", 41, &["morph"]);
            let weights: Vec<i64> = log
                .iter()
                .map(|call| call["morph(5,".len()..call.len() - 1].parse().unwrap())
                .collect();
            assert_eq!(weights[..4], [0, 20, 81, 184]);
            assert_eq!(weights[9..12], [1658, 2438, 2786]);
            assert_eq!(weights[18..22], [4076, 4096, 4096, 4076]);
            assert_eq!(weights[29..32], [2438, 1658, 1310]);
            assert_eq!(weights[38..41], [20, 0, 0]);
        }

        /// A hit (`Routine_0` 2 with the weapon in `Routine_1`) on a tyrant
        /// that was standing: the effects it drew, the draws, and its
        /// reaction, flinch counts and routines after `ticks`.
        fn hit(weapon: i64, setup: &str, ticks: usize) -> (mlua::Lua, Vec<String>) {
            let setup = format!(
                "w.r = {{ [0] = 2, {weapon}, 0, 0 }} w.last = {{ [0] = 1, 0, 1, 0 }} {setup}"
            );
            run(&tyrant(), &setup, ticks, &["effect", "call_effect"])
        }

        /// `FUN_00482100`: a handgun's hit is one drop of blood where a part
        /// was (size `0x2000`, a row of the side's six for where the shot
        /// landed, `+0x1d2` as `Weapon_at_ck` left it) and never a flinch: it
        /// goes on with what it was doing, and `+0x234` starts again.
        #[test]
        fn a_handguns_hit_bleeds_and_is_shrugged_off() {
            let (lua, log) = hit(2, "w.vars = { [11] = 50 } w.draws = { 5 }", 1);
            // Row 5 of the table: 100 off its facing.
            assert_eq!(log, ["call_effect(0,6,8192,-100,0,0,0)"]);
            let state: (i64, i64, i64, i64) =
                eval(&lua, "return w.drawn, w.dno, w.vars[4], w.vars[11]");
            assert_eq!(state, (1, 0, 2, 1));
            assert_eq!(routines(&lua), [1, 0, 1, 0]);
            // From behind: the other half of the table.
            let (_, log) = hit(2, "w.behind = true w.draws = { 5 }", 1);
            assert_eq!(log, ["call_effect(0,6,8192,2301,0,0,0)"]);
            // A shot in the second band's middle (`Damage_no` 4): the second
            // six, whatever the hit before it left there. Row 6 is 200 the
            // other way.
            let (lua, log) = hit(2, "w.dno = 4 w.draws = { 0 }", 1);
            assert_eq!(log, ["call_effect(0,6,8192,-200,0,0,0)"]);
            assert_eq!(eval::<i64>(&lua, "return w.dno"), 0);
            // From behind and low (`Damage_no` 8): the last six, row 31.
            let (_, log) = hit(2, "w.dno = 8 w.behind = true w.draws = { 1 }", 1);
            assert_eq!(log, ["call_effect(0,6,8192,-1799,0,0,0)"]);
            // A hit that found it in a hit already walks.
            let (lua, _) = hit(2, "w.last = { [0] = 2, 0xFF, 0, 1 }", 1);
            assert_eq!(routines(&lua), [1, 1, 0, 0]);
        }

        /// The shotgun's hit is six drops, and one hit in three makes it
        /// flinch (`FUN_004822f0`), from in front or from behind
        /// (`Damage_flg`'s `0x20`); the first hit of a session only starts
        /// the count, and a hit during the charge's run isn't counted.
        #[test]
        fn one_shotgun_hit_in_three_makes_it_flinch() {
            let state = |lua: &mlua::Lua| -> (i64, i64, i64, i64) {
                eval(lua, "return w.drawn, w.dno, w.vars[30], w.vars[31]")
            };
            let (lua, log) = hit(7, "", 1);
            assert_eq!(log.len(), 6);
            assert!(
                log[..4]
                    .iter()
                    .all(|call| call.starts_with("call_effect(0,6,9216,"))
            );
            assert!(
                log[4..]
                    .iter()
                    .all(|call| call.starts_with("call_effect(0,6,8960,"))
            );
            assert_eq!(state(&lua), (6, 0, -1, 0));
            // The second: a new count of three, the draw's place in it.
            let second = "w.vars = { [30] = -1 } w.draws = { 0, 0, 0, 0, 0, 0, 3 }";
            let (lua, _) = hit(7, second, 1);
            assert_eq!(state(&lua), (8, 1, 3, 0));
            assert_eq!(routines(&lua), [2, 0xFF, 0, 1]);
            let (lua, _) = hit(7, &format!("{second} w.dflg = 0x20"), 1);
            assert_eq!(state(&lua).1, 2);
            let (lua, _) = hit(
                7,
                "w.vars = { [30] = -1 } w.draws = { 0, 0, 0, 0, 0, 0, 4 }",
                1,
            );
            assert_eq!(state(&lua), (7, 0, 3, i64::from(i32::MIN)));
            // The third of those three flinches without a draw.
            let (lua, _) = hit(7, "w.vars = { [30] = 2, [31] = -0x80000000 }", 1);
            assert_eq!(state(&lua), (7, 1, 1, 0));
            // The charge's run: no count.
            let (lua, _) = hit(7, "w.vars = { [1] = 1, [30] = 2, [31] = -0x80000000 }", 1);
            assert_eq!(state(&lua), (6, 0, 2, i64::from(i32::MIN)));
        }

        /// The magnum's is one hit in four, on its own count; the grenade
        /// rounds' blood stays on the part.
        #[test]
        fn the_magnum_and_the_grenades_have_their_own_blood_and_counts() {
            let (lua, log) = hit(5, "w.vars = { [28] = -1 } w.draws = { 0, 5 }", 1);
            assert_eq!(log, ["call_effect(0,6,8192,0,0,0,0)"]);
            let state: (i64, i64, i64) = eval(&lua, "return w.drawn, w.vars[28], w.vars[29]");
            assert_eq!(state, (2, 4, i64::from(i32::MIN)));
            let (_, log) = hit(9, "", 1);
            assert_eq!(log.len(), 3);
            assert!(log.iter().all(|call| call.starts_with("effect(4,6,4352,")));
            let (_, log) = hit(0xB, "", 1);
            assert_eq!(log.len(), 3);
            assert!(log.iter().all(|call| call.starts_with("effect(4,9,4352,")));
            let (_, log) = hit(0xA, "", 1);
            assert_eq!(log.len(), 5);
            assert!(log.iter().all(|call| call.starts_with("effect(4,6,4352,")));
        }

        /// `FUN_00482100`'s switch, weapon by weapon: what each draws on the
        /// hit's tick, and which count of hits it is one of (the fours',
        /// `+0x6895e4`, the threes', `+0x6895f4`, or neither). Each count
        /// here is one hit from a flinch.
        #[test]
        fn each_weapon_has_its_blood_and_its_count() {
            // (weapon, effects, the four's count is used, the three's is).
            let table: [(i64, usize, bool, bool); 18] = [
                (1, 0, true, false),
                (2, 1, false, false),
                (3, 1, false, false),
                (4, 1, false, false),
                (5, 1, true, false),
                (6, 1, true, false),
                (7, 6, false, true),
                (8, 8, false, true),
                (9, 3, false, true),
                (0xA, 5, false, false),
                (0xB, 3, false, true),
                (0xC, 0, false, false),
                (0xD, 1, true, false),
                (0xE, 0, false, true),
                (0xF, 1, false, false),
                (0x10, 0, true, false),
                (0x12, 1, true, false),
                (0x13, 0, true, false),
            ];
            let due = "w.vars = { [28] = 2, [29] = -0x80000000, [30] = 2, [31] = -0x80000000 }";
            for (weapon, effects, four, three) in table {
                let (lua, log) = hit(weapon, due, 1);
                assert_eq!(log.len(), effects, "weapon {weapon:#x}");
                let state: (i64, i64, i64) = eval(&lua, "return w.vars[28], w.vars[30], w.dno");
                let expected = (
                    if four { 1 } else { 2 },
                    if three { 1 } else { 2 },
                    i64::from(four || three),
                );
                assert_eq!(state, expected, "weapon {weapon:#x}");
            }
        }

        /// The flinch from in front (`0x482660`) draws which of clips 6 and
        /// 7, plays it turning to the player, and walks; the one from behind
        /// (`0x4826d0`) is clip 5.
        #[test]
        fn a_flinch_plays_its_clip_and_walks() {
            let flinch = |reaction: i64, setup: &str| {
                let setup = format!("w.r = {{ [0] = 2, 0xFF, 0, 0 }} w.dno = {reaction} {setup}");
                let (lua, log) = run(&tyrant(), &setup, 1, &["goto_point"]);
                let state: (i64, i64) = eval(&lua, "return w.no, w.drawn");
                (routines(&lua), state, log.len())
            };
            assert_eq!(flinch(1, ""), (vec![2, 0xFF, 0, 1], (6, 1), 1));
            assert_eq!(flinch(1, "w.draws = { 3 }").1, (7, 1));
            assert_eq!(flinch(1, "w.ended = true").0, [2, 0xFF, 0, 2]);
            let done = "w.r = { [0] = 2, 0xFF, 0, 2 } w.dno = 1";
            assert_eq!(routines(&run(&tyrant(), done, 1, &[]).0), [1, 1, 0, 0]);
            assert_eq!(flinch(2, ""), (vec![2, 0xFF, 0, 0], (5, 0), 0));
            assert_eq!(flinch(2, "w.ended = true").0, [2, 0xFF, 0, 1]);
            let done = "w.r = { [0] = 2, 0xFF, 0, 1 } w.dno = 2";
            assert_eq!(routines(&run(&tyrant(), done, 1, &[]).0), [1, 1, 0, 0]);
        }

        /// The spark shot's hit (`FUN_00482540`) goes on for 21 ticks, a
        /// record of `0x529988` a tick: eight of them are sparks on a part
        /// (kind 6, size `Rnd * 2 + 0x1400`), and then it stops.
        #[test]
        fn the_spark_shot_sparks_on_for_twenty_one_ticks() {
            let (lua, log) = hit(0xE, "w.draws = { 9 }", 30);
            let parts: Vec<&str> = log
                .iter()
                .map(|call| call.split(',').nth(4).unwrap())
                .collect();
            assert_eq!(parts, ["5", "13", "2", "5", "19", "6", "14", "4"]);
            assert_eq!(log[0], "effect(6,0,5138,0,5,600,-500,-400)");
            assert!(
                log[1..]
                    .iter()
                    .all(|call| call.starts_with("effect(6,0,5120,0,"))
            );
            let state: (i64, i64, i64) = eval(&lua, "return w.drawn, w.vars[5], w.vars[6]");
            assert_eq!(state, (8, 0, 0x16));
        }

        /// The sub-machine gun's hit (`FUN_00482450`) is a drop at once and,
        /// while fire is held, one more on the third, sixth and ninth tick
        /// after; a hit meanwhile starts it again.
        #[test]
        fn the_smgs_hit_bleeds_on_while_fire_is_held() {
            let sizes = |log: &[String]| -> Vec<String> {
                log.iter()
                    .map(|call| call.split(',').nth(2).unwrap().to_string())
                    .collect()
            };
            let (lua, log) = hit(0xF, "w.key = 0x40", 12);
            assert_eq!(sizes(&log), ["8192", "6144", "6144", "6144"]);
            let state: (i64, i64) = eval(&lua, "return w.vars[5], w.vars[6]");
            assert_eq!(state, (0, 11));
            let (_, log) = hit(0xF, "", 12);
            assert_eq!(sizes(&log), ["8192"]);
            let (lua, log) = hit(0xF, "w.key = 0x40", 5);
            assert_eq!(sizes(&log), ["8192", "6144"]);
            lua.load("w.r = { [0] = 2, 15, 0, 0 } update(e)")
                .exec()
                .unwrap();
            let count: i64 = eval(&lua, "return w.vars[6]");
            assert_eq!(count, 2);
        }

        /// `Em_2B`: with the rocket launcher in the player's hands
        /// `Damage_cnt` has `0x80`, and loses it with any other weapon.
        #[test]
        fn the_rocket_launcher_in_hand_keeps_shots_off_it() {
            let cnt = |setup: &str| -> i64 {
                let setup = format!("w.r = {{ [0] = 1, 0, 1, 0 }} {setup}");
                eval(&run(&tyrant(), &setup, 1, &[]).0, "return w.dc")
            };
            assert_eq!(cnt("w.weapon = 0x11 w.dc = 3"), 0x83);
            assert_eq!(cnt("w.weapon = 2 w.dc = 0x83"), 3);
        }

        /// The stub with the rocket launcher held up and loaded, the fire
        /// down and the tyrant dead ahead, and with the parts it loses: each
        /// `w.loose[part]`, 1000 up until it is set.
        const ROCKET: &str = "
            w.weapon = 0x11 w.vars = { [1] = 2 } w.key = 0x40
            w.status = true w.loaded = true w.loose = {}
            function e:status() return w.status end
            function e:clear_status(bits)
                if bits == 0x40000 then w.status = false end
                LOG[#LOG + 1] = 'clear_status(' .. bits .. ')'
            end
            function e:loaded() return w.loaded end
            function e:player_angle() return w.pl_angle or 0 end
            function e:cut() return 3 end
            function e:wall_at() return w.wall or false end
            function e:loose_part(part)
                local at = w.loose[part] or { 0, -1000, 0, 0, 0, 0 }
                return at[1], at[2], at[3], at[4], at[5], at[6]
            end
            function e:set_loose_part(part, ...) w.loose[part] = { ... } end
        ";

        /// `Em_2B`'s own check, before its routine: `fg_status`'s `0x40000`
        /// with a rocket in the launcher (`Tama_ck_i`) is taken, and with the
        /// fire down and the tyrant within 300 of the aim it is
        /// `Routine_0` 3, whose first step runs on the same tick: the fire
        /// is taken from `Key`, the player is stood on the stage of its end
        /// under the scene's bars, and the room's script is told
        /// (`Sce_free1`).
        #[test]
        fn a_rocket_aimed_at_it_ends_it() {
            let fired = |setup: &str| {
                let setup = format!("{ROCKET} w.r = {{ [0] = 1, 0, 1, 0 }} {setup}");
                let names = [
                    "clear_status",
                    "force_key",
                    "set_status",
                    "set_player_pos",
                    "cut_change",
                ];
                run(&tyrant(), &setup, 1, &names)
            };
            let (lua, log) = fired("w.dirs = { ['0,0'] = 299 }");
            assert_eq!(routines(&lua), [3, 0, 1, 0]);
            assert_eq!(
                log,
                [
                    "clear_status(262144)",
                    "force_key(0,64)",
                    "set_status(272)",
                    "set_player_pos(-19025,200,-20861)",
                    "cut_change(11)",
                    "force_key(320)",
                ]
            );
            // Its heart beats on every tick until then, and not after.
            let beats = |setup: &str| {
                let setup = format!("{ROCKET} w.r = {{ [0] = 1, 0, 1, 0 }} {setup}");
                run(&tyrant(), &setup, 3, &["morph"]).1.len()
            };
            assert_eq!((beats("w.key = 0"), beats("")), (3, 0));
            // No heartbeat, no shot finds it, and the scene's word.
            let state: (i64, i64, i64, i64, i64) =
                eval(&lua, "return w.vars[1], w.dc, w.be, w.free[1], w.vars[18]");
            assert_eq!(state, (6, 0x80, 10, 1, 3));
            // The aim's 300 is either way round, from where the player faces.
            let ends = |setup: &str| routines(&fired(setup).0)[0] == 3;
            assert!(ends("w.dirs = { ['0,0'] = 3797 }"));
            assert!(ends("w.pl_angle = 1000 w.dirs = { ['0,0'] = 1299 }"));
            for missed in [
                "w.dirs = { ['0,0'] = 300 }",
                "w.dirs = { ['0,0'] = 3796 }",
                "w.key = 0",
                "w.kind = 0x4000",
            ] {
                let (lua, log) = fired(missed);
                assert_eq!(routines(&lua)[0], 1, "{missed}");
                assert_eq!(log, ["clear_status(262144)"], "{missed}");
            }
            // Not held up, not loaded, or before its init: the bit stays.
            for unseen in ["w.status = false", "w.loaded = false", "w.vars = {}"] {
                let (lua, log) = fired(unseen);
                assert_eq!(routines(&lua)[0], 1, "{unseen}");
                assert!(log.is_empty(), "{unseen}");
            }
        }

        /// The rocket's scene from its trigger on tick 1, with the room's
        /// script setting `Sce_free1` to 2 on tick 4, 3 on tick 14 and 4 on
        /// tick 180: the step it is in after `ticks`, the state, and the
        /// calls whose names start with one of `names`.
        fn scene(ticks: usize, setup: &str, names: &[&str]) -> (i64, mlua::Lua, Vec<String>) {
            let setup = format!(
                "{ROCKET} w.r = {{ [0] = 1, 0, 1, 0 }} {setup}
                 w.before = function(tick)
                     if tick == 4 then w.free[1] = 2 end
                     if tick == 14 then w.free[1] = 3 end
                     if tick == 180 then w.free[1] = 4 end
                 end"
            );
            let (lua, log) = run(&tyrant(), &setup, ticks, names);
            (routines(&lua)[2], lua, log)
        }

        /// `FUN_00482720`'s first steps: the player is made to fire (the aim
        /// and the fire in `Key`) until the room's script lets `Player_move`
        /// run, keeps the aim after, and the rocket that shot made is gone
        /// seven ticks on.
        #[test]
        fn the_scene_fires_the_rocket_for_the_player() {
            let (step, _, log) = scene(13, "", &["force_key", "kill_effects"]);
            assert_eq!(step, 1);
            let mut expected = vec!["force_key(0,64)"];
            expected.extend(["force_key(320)"; 4]);
            expected.extend(["force_key(256)"; 7]);
            expected.push("kill_effects(2,13)");
            expected.extend(["force_key(256)"; 2]);
            assert_eq!(log, expected);
            // `fg_stop`'s `0x80000000`: up from the trigger, and down on
            // every tick of `Sce_free1`'s 2.
            let (_, _, log) = scene(13, "", &["set_flag(2,0"]);
            let mut expected = vec!["set_flag(2,0,true)"];
            expected.extend(["set_flag(2,0,false)"; 10]);
            assert_eq!(log, expected);
        }

        /// The three views of the rocket's flight: cuts 8, 9 and 10 for 40,
        /// 32 and 10 ticks, the player 10000, 5000 and 3000 in front of the
        /// tyrant and facing it but for 50, a rocket from the launcher on
        /// each view's second tick (the last one's is effect `0x27` row 10),
        /// and the view before's rocket and smoke gone.
        #[test]
        fn the_rockets_flight_is_three_views() {
            let views = [
                "cut_change",
                "set_player_xz",
                "set_player_angle",
                "pl_or_be_flg",
            ];
            let (step, _, log) = scene(14, "", &views);
            assert_eq!(step, 2);
            assert_eq!(
                log,
                [
                    "set_player_angle(4433)",
                    "cut_change(11)",
                    "cut_change(8)",
                    "pl_or_be_flg(525312)",
                    "set_player_xz(10000,0)",
                    "set_player_angle(-50)",
                ]
            );
            let rockets = ["player_part_effect", "se_on", "set_flag(2,3"];
            assert!(scene(14, "", &rockets).2.is_empty());
            assert_eq!(
                scene(52, "", &rockets).2,
                [
                    "player_part_effect(2,13,4096,0,11,600,0,400,128)",
                    "se_on(16777217,true)",
                    "set_flag(2,3,true)",
                ]
            );
            assert_eq!(scene(52, "", &[]).0, 2);
            assert_eq!(scene(53, "", &[]).0, 3);
            let (step, _, log) = scene(54, "", &["cut_change", "kill_effect", "set_player_xz"]);
            assert_eq!(step, 4);
            assert_eq!(
                log[4..],
                [
                    "kill_effects(3,10)",
                    "kill_effect_group(128)",
                    "cut_change(9)",
                    "set_player_xz(5000,0)",
                ]
            );
            assert_eq!(scene(84, "", &[]).0, 4);
            assert_eq!(scene(85, "", &[]).0, 5);
            let (step, _, log) = scene(87, "", &["cut_change", "set_player_xz", "player_part"]);
            assert_eq!(step, 6);
            assert_eq!(
                log[6..],
                [
                    "player_part_effect(2,13,4096,0,11,600,0,400,129)",
                    "cut_change(10)",
                    "set_player_xz(3000,0)",
                    "player_part_effect(39,10,4096,0,11,600,0,400,130)",
                ]
            );
            assert_eq!(scene(94, "", &[]).0, 6);
            assert_eq!(scene(95, "", &[]).0, 7);
        }

        /// The blast (step 7): the quake, the fire at its middle, its own
        /// fires out (groups `0x90` to `0x9E`), the voice, and the body in
        /// pieces: six parts burst (`FUN_00483310`) and fifteen leave the
        /// skeleton with four draws each from a `Rnd` set to `0x2de4`
        /// (`FUN_00482ea0`). It is a scene's character from here.
        #[test]
        fn the_blast_takes_it_apart() {
            let names = [
                "set_status",
                "xa_play",
                "blow_part",
                "set_rnd",
                "kill_effect_group",
            ];
            let draws = "w.draws = { 0x12, 0x84, 0xFF, 0x10 }";
            let (step, lua, log) = scene(96, draws, &names);
            assert_eq!(step, 8);
            let mut expected: Vec<String> = [
                "set_status(272)",
                "kill_effect_group(128)",
                "kill_effect_group(129)",
                "kill_effect_group(130)",
                "kill_effect_group(130)",
                "set_status(4)",
            ]
            .map(String::from)
            .to_vec();
            expected.extend((0x90..=0x9E).map(|group| format!("kill_effect_group({group})")));
            expected.extend(["xa_play(3)", "set_rnd(11748)"].map(String::from));
            expected.extend(
                [0, 3, 5, 7, 13, 20]
                    .map(|part| format!("blow_part({part},2048,0,-10,0,2105400,0)")),
            );
            assert_eq!(log, expected);
            assert_eq!(eval::<i64>(&lua, "return w.kind"), 0x4000);
            // 15 parts' draws, and three for the first tick's fire.
            assert_eq!(eval::<i64>(&lua, "return w.drawn"), 63);
            // The first part's record: its way, its speed (200 and half a
            // signed draw), its rise after a tick's fall (-200 and a signed
            // draw, then 4) and its spin (two signed draws' worth).
            let record: (i64, i64, i64, i64) = eval(
                &lua,
                "return w.vars[40], w.vars[41], w.vars[43], w.vars[45]",
            );
            assert_eq!(record, (0x120, 138, -197, 32));
            // And where a tick's fall has it (`FUN_00482fa0`).
            let at: (i64, i64, i64, i64) = eval(
                &lua,
                "return w.loose[1][1], w.loose[1][2], w.loose[1][3], w.loose[1][6]",
            );
            assert_eq!(at, (138, -1197, 0, 32));
        }

        /// `FUN_00482fa0`: a part that reaches the floor stays on it, keeps
        /// a twentieth of its speed, comes back up at a twenty-eighth of its
        /// fall and is spun toward lying flat.
        #[test]
        fn a_part_bounces_where_it_lands() {
            let landed = "w.loose[2] = { 0, 50, 0, 0, 0, 0x300 }";
            let (_, lua, _) = scene(96, landed, &[]);
            let record: (i64, i64, i64, i64, i64) = eval(
                &lua,
                "return w.vars[49], w.vars[51], w.vars[52], w.vars[53], w.vars[54]",
            );
            // Speed, rise, the ticks since it landed, the spin and its gain.
            assert_eq!(record, (10, 7, 0, 10, 10));
            let at: (i64, i64, i64) =
                eval(&lua, "return w.loose[2][1], w.loose[2][2], w.loose[2][6]");
            assert_eq!(at, (10, 7, 0x300));
        }

        /// Step 8: fourteen more fires round it, then on the sixteenth tick
        /// the quake ends, the burst parts are gone and six of the loose
        /// ones smoke (`FUN_004831c0`); eighty ticks in it is dead and the
        /// player is back where the rocket was fired from.
        #[test]
        fn the_pieces_fall_for_eighty_ticks() {
            let names = ["clear_status", "drop_part", "effect("];
            assert_eq!(scene(110, "", &names).2, ["clear_status(262144)"]);
            let (_, _, log) = scene(111, "", &names);
            let mut expected = vec!["clear_status(262144)".to_string(), "clear_status(4)".into()];
            expected.extend([0, 3, 5, 7, 13, 20].map(|part| format!("drop_part({part})")));
            expected.extend(
                [1, 2, 4, 6, 12, 14].map(|part| format!("effect(4,14,8192,0,{part},0,0,0)")),
            );
            assert_eq!(log, expected);
            let fires = scene(140, "", &["call_effect"]).2;
            assert_eq!(fires.len(), 15);
            assert_eq!(fires[0], "call_effect(3,31,20480,0,0,-1800,0)");
            assert_eq!(fires[1], "call_effect(3,31,20480,0,0,-2500,0)");
            assert_eq!(scene(174, "", &[]).0, 8);
            let (step, _, log) = scene(175, "", &["set_died", "set_player_pos"]);
            assert_eq!(step, 9);
            assert_eq!(
                log,
                [
                    "set_player_pos(-19025,200,-20861)",
                    "set_died()",
                    "set_player_pos(0,0,0)",
                ]
            );
        }

        /// The last step waits for the room's script (`Sce_free1` 4), then
        /// lays the pieces where it stood (`FUN_00483240`: off the stage of
        /// its end by `0x38d3` and `0x392c`, dark, and gone if in a wall),
        /// and gives the view and the pad back.
        #[test]
        fn the_pieces_are_laid_where_it_stood() {
            let names = [
                "cut_change",
                "pl_clear_be_flg",
                "set_part_rgb",
                "drop_part",
                "set_flag(2",
            ];
            let (step, before, log) = scene(179, "", &names);
            assert_eq!((step, log.len()), (9, 27));
            let (step, after, log) = scene(180, "", &names);
            assert_eq!(step, 10);
            let rgb = |part: i64| format!("set_part_rgb({part},4210752)");
            assert_eq!(log[27], rgb(1));
            assert_eq!(log[41], rgb(19));
            assert_eq!(
                log[42..],
                [
                    "cut_change(3)",
                    "set_flag(2,0,false)",
                    "set_flag(2,7,false)",
                    "pl_clear_be_flg(525312)",
                ]
            );
            let at = |lua: &mlua::Lua| -> (i64, i64) {
                eval(lua, "return w.loose[1][1], w.loose[1][3]")
            };
            let (from, to) = (at(&before), at(&after));
            assert_eq!((to.0 - from.0, to.1 - from.1), (0x38D3, 0x392C));
            // In a wall: each of the fifteen is gone too.
            let (_, _, log) = scene(180, "w.wall = true", &["drop_part"]);
            let gone = [1, 2, 4, 6, 8, 9, 10, 11, 12, 14, 15, 16, 17, 18, 19];
            assert_eq!(log[6..], gone.map(|part| format!("drop_part({part})")));
        }
    }

    /// G4 (`Em_34`, `enemy/34/enemy.lua`).
    mod g4 {
        use super::smg_flame_tyrant_ivy::{eval, run};

        const SCRIPT: &str = include_str!("../../games/re2/enemy/34/enemy.lua");

        /// What G4's tick reads of its work and the room, on the stub's
        /// fields: `KIND`, `FLAGS` (`+0x21a`), `FREE` (`Sce_free0`), where it
        /// and the player stand, `FAR` (`L_pl`), `OFF` (how far it faces
        /// from any point, for `Goto00_ck`), its speed, `GROUND`, `MOVE_CNT`
        /// and `INFO` (`Sca_info`). `JOINTS` lists `Joint_move`'s rates, and
        /// a clip ends when `ENDS`.
        const WORLD: &str = "
            KIND = 0 FLAGS = 0 FREE = 0 POS = { 0, 0, 0 } PLAYER = { 0, 0, 0 } FAR = 9000 OFF = 0
            SPEED = { 0, 0, 0 } GROUND = 0 MOVE_CNT = 1 INFO = 0 JOINTS = {} ENDS = false
            function e:kind() return KIND end
            function e:set_kind(v) KIND = v end
            function e:flags() return FLAGS end
            function e:set_flags(v) FLAGS = v end
            function e:easy() return EASY or false end
            function e:sce_free(i) return FREE end
            function e:pos() return POS[1], POS[2], POS[3] end
            function e:set_pos_y(y) POS[2] = y end
            function e:player_pos() return PLAYER[1], PLAYER[2], PLAYER[3] end
            function e:distance() return FAR end
            function e:goto_ck(x, z, rate) return OFF >= rate and rate or 0 end
            function e:hypot(dx, dz) return (dx * dx + dz * dz) ^ 0.5 // 1 end
            function e:dest() return 0, 0 end
            function e:speed() return SPEED[1], SPEED[2], SPEED[3] end
            function e:set_speed(x, y, z) SPEED = { x, y, z } end
            function e:speed_x() return SPEED[1] end
            function e:set_speed_x(x) SPEED[1] = x end
            function e:ground() return GROUND end
            function e:move_cnt() return MOVE_CNT end
            function e:sca_info() return INFO end
            function e:box_pos() return POS[1], POS[3] end
            function e:joint(late) JOINTS[#JOINTS + 1] = late return ENDS end
            function e:step(ended) if ended then w.r[2] = w.r[2] + 1 end end
            BOX = { 0, 0, 0, 0 } LAST_R = { 1, 1, 1, 0 }
            function e:body_box() return BOX[1], BOX[2], BOX[3], BOX[4] end
            function e:set_body_box(ofs_y, at_w, at_h, w)
                BOX = { ofs_y, at_w, at_h, w }
                LOG[#LOG + 1] = 'set_body_box(' .. table.concat(BOX, ',') .. ')'
            end
            function e:set_sce_free(i, v) FREE = v end
            function e:rot_apply(ax, ay, az, x, y, z) return x, y, z end
            function e:restore_routine() w.r = { [0] = LAST_R[1], LAST_R[2], LAST_R[3], LAST_R[4] } end
        ";

        fn g4(setup: &str, ticks: usize, names: &[&str]) -> (mlua::Lua, Vec<String>) {
            run(
                &super::with_spurt(SCRIPT),
                &format!("{WORLD} {setup}"),
                ticks,
                names,
            )
        }

        /// `FUN_0049b920`: a life of 1100, 1000 with `fg_system`'s `0x20` and
        /// 1300 in hard mode, its box, `Be_flg`'s `0x1c000004`, and for
        /// `Type` 0 every part's first morph weight at 0x1000, `+0x21b`'s
        /// `0x10`, `Type`'s `0x4000` and routine 13. `FUN_004a4400` draws
        /// its two `Rnd`s before it.
        #[test]
        fn the_init_gives_g4_its_life_its_box_and_the_wait() {
            let names = ["set_d_life", "set_body", "morph_all", "set_shadow"];
            let (lua, log) = g4("", 1, &names);
            let state: (i64, i64, i64, i64, i64, i64, i64) = eval(
                &lua,
                "return w.life, w.r[0], w.r[1], KIND, FLAGS, w.drawn, w.be",
            );
            assert_eq!(state, (1100, 1, 13, 0x4000, 0x1000, 2, 0x1C00_0004));
            assert_eq!(
                log,
                [
                    "set_d_life(130)",
                    "set_body_box(-2000,1100,2000,1100)",
                    "set_body_ofs_x(400)",
                    "morph_all(0,4096)",
                    "set_shadow(0)"
                ]
            );
            let life = |setup: &str| eval::<i64>(&g4(setup, 1, &[]).0, "return w.life");
            assert_eq!(life("EASY = true"), 1000);
            assert_eq!(life("EASY = true w.hard = true"), 1300);
        }

        /// Routine 13's wait (`FUN_0049f330`, `Routine_2` 0): clip 0x17's
        /// first frame, still, until `Sce_free0`'s bit 0, which clears
        /// `Type`'s `0x4000` and shows its shadow, 1500 by 1800.
        #[test]
        fn g4_waits_for_the_scenes_bit() {
            let wait = "w.r = { [0] = 1, 13, 0, 0 } KIND = 0x4000 SPEED = { 5, 6, 7 }";
            for free in [0, 2] {
                let (lua, log) = g4(&format!("{wait} FREE = {free}"), 3, &["clip", "set_shadow"]);
                assert_eq!(log, ["clip(23,0,0)"; 3]);
                let state: (i64, i64, i64, i64) =
                    eval(&lua, "return w.r[2], KIND, w.drawn, SPEED[2]");
                assert_eq!(state, (0, 0x4000, 6, 0));
            }
            let (lua, log) = g4(&format!("{wait} FREE = 1"), 1, &["set_shadow", "set_floor"]);
            assert_eq!(log, ["set_shadow(1500,1800)", "set_floor(0)"]);
            assert_eq!(eval::<(i64, i64)>(&lua, "return w.r[2], KIND"), (1, 0));
        }

        /// Routine 13's fall (`Routine_2` 1 and 2): `Spd_y` grows by
        /// `0x1e - Timer0` as `Timer0` counts down from 0, and the tick
        /// that passes `Ground` lands on clip 0x19 from its frame 5.
        #[test]
        fn g4_falls_faster_each_tick_and_lands_on_the_ground() {
            let fall = "w.r = { [0] = 1, 13, 2, 0 } POS = { 0, -10800, 0 }";
            let (lua, _) = g4(fall, 3, &[]);
            let state: (i64, i64, i64) = eval(&lua, "return SPEED[2], POS[2], w.r[2]");
            assert_eq!(state, (30 + 31 + 32, -10800 + 30 + 61 + 93, 2));
            let land = "w.r = { [0] = 1, 13, 2, 0 } POS = { 0, -40, 0 } SPEED = { 0, 20, 0 }";
            let (lua, log) = g4(land, 1, &["clip", "spd"]);
            assert_eq!(log, ["clip(25,5,3)", "spd()"]);
            assert_eq!(eval::<(i64, i64)>(&lua, "return POS[2], w.r[2]"), (0, 3));
            // On the ground exactly it falls a tick more.
            let on = "w.r = { [0] = 1, 13, 2, 0 } POS = { 0, -50, 0 } SPEED = { 0, 20, 0 }";
            assert_eq!(eval::<i64>(&g4(on, 1, &[]).0, "return w.r[2]"), 2);
            // `Routine_2` 1 plays the clip as it falls, and goes on to 2 at its end.
            let play = "w.r = { [0] = 1, 13, 1, 0 } POS = { 0, -10800, 0 } ENDS = true";
            let (lua, _) = g4(play, 1, &[]);
            let state: (i64, i64, i64) = eval(&lua, "return w.r[2], JOINTS[1], POS[2]");
            assert_eq!(state, (2, 0x100, -10770));
        }

        /// Routine 13's end: the landing's clip at 0x400, clip 9 at 0x200,
        /// then routine 1 with 30 ticks before the first attack.
        #[test]
        fn g4_stands_up_and_starts_the_fight() {
            let (lua, log) = g4("w.r = { [0] = 1, 13, 3, 0 } ENDS = true", 3, &["clip"]);
            assert_eq!(log, ["clip(9,0,7)"]);
            let state: (i64, i64, i64, i64, i64) = eval(
                &lua,
                "return w.r[1], w.r[2], w.vars[2], JOINTS[1], JOINTS[2]",
            );
            assert_eq!(state, (1, 0, 0x1E, 0x400, 0x200));
        }

        /// `FUN_0049c7e0`: the swipe for a player it faces within 0x200 and
        /// 4000 once `+0x21e` has run out, routine 8 for one within 0x400
        /// and 2000, and routine 0 below 700 life, each over the one before.
        #[test]
        fn the_walk_chooses_by_reach_facing_and_life() {
            let choose = |setup: &str| {
                let walk = "w.r = { [0] = 1, 1, 1, 0 } w.life = 1100";
                let (lua, log) = g4(&format!("{walk} {setup}"), 1, &["set_damage_cnt"]);
                (eval::<i64>(&lua, "return w.r[1]"), log.len())
            };
            assert_eq!(choose("FAR = 3999"), (2, 0));
            assert_eq!(choose("FAR = 4000"), (1, 0));
            assert_eq!(choose("FAR = 3999 OFF = 0x200"), (1, 0));
            // `+0x21e` counts down before the choice.
            assert_eq!(choose("FAR = 3999 w.vars[2] = 2"), (1, 0));
            assert_eq!(choose("FAR = 3999 w.vars[2] = 1"), (2, 0));
            assert_eq!(choose("FAR = 1999 OFF = 0x3FF"), (8, 0));
            assert_eq!(choose("FAR = 1999 w.vars[2] = 9"), (8, 0));
            assert_eq!(choose("FAR = 2000 OFF = 0x3FF"), (1, 0));
            // The change starts on the same tick, and sets `Damage_cnt` again.
            assert_eq!(choose("FAR = 1999 w.life = 699"), (0, 2));
            assert_eq!(choose("w.life = 700"), (1, 0));
        }

        /// Routine 1 (`FUN_0049c8a0`): a wall that has held it for more than
        /// 90 ticks gives it the middle of the first record round its box
        /// to turn away from for 8 ticks.
        #[test]
        fn the_walk_turns_away_from_a_wall_that_holds_it() {
            let walk = "w.r = { [0] = 1, 1, 1, 0 } w.life = 1100 INFO = 1
                        function e:sca_ck_info() return 1, { 7 } end
                        function e:sca_rect(record) return -1000, 2000, 501, 301, 0, 0 end";
            let names = ["goto_", "sca_"];
            let (lua, log) = g4(&format!("{walk} w.timers[0] = 0x59"), 1, &names);
            assert_eq!(log, ["goto_dest(16)"]);
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.timers[0], w.vars[25] or 0"),
                (0x5A, 0)
            );
            let (lua, log) = g4(&format!("{walk} w.timers[0] = 0x5A"), 2, &names);
            assert_eq!(log, ["goto_dest(16)", "goto_point(-750,2150,-16)"]);
            let wall: (i64, i64, i64) = eval(&lua, "return w.vars[23], w.vars[24], w.vars[25]");
            // The second tick found the wall again, and so starts the 8 again.
            assert_eq!(wall, (-750, 2150, 8));
            let (lua, _) = g4(&format!("{walk} w.timers[0] = 0x5A INFO = 0"), 1, &names);
            assert_eq!(eval::<i64>(&lua, "return w.timers[0]"), 0);
            // More than 0x338 off its way it turns by 0x20 more.
            let (_, log) = g4(&format!("{walk} OFF = 0x338"), 1, &names);
            assert_eq!(log, ["goto_dest(16)", "goto_dest(32)"]);
        }

        /// `Em_34`'s eyes: six `Rnd`s on every 32nd frame of the clip,
        /// unless `+0x21a`'s `0x800`, after `FUN_004a4400`'s two.
        #[test]
        fn the_eyes_look_somewhere_new_every_32_frames() {
            let drawn = |setup: &str| {
                let wait = "w.r = { [0] = 1, 13, 0, 0 }";
                eval::<i64>(&g4(&format!("{wait} {setup}"), 1, &[]).0, "return w.drawn")
            };
            assert_eq!(drawn("MOVE_CNT = 1"), 2);
            assert_eq!(drawn("MOVE_CNT = 32"), 8);
            assert_eq!(drawn("MOVE_CNT = 0"), 8);
            assert_eq!(drawn("MOVE_CNT = 32 FLAGS = 0x800"), 2);
        }

        /// `Em_34`'s stagger (`0x49b62d`): while `+0x21a`'s bit 0, `+0x21c`
        /// counts down, and each time it passes 0 it starts at 15 again and
        /// `+0x21d` loses one, which at 0 clears the bit.
        #[test]
        fn the_stagger_runs_down_a_step_every_16_ticks() {
            let stagger = |setup: &str, ticks: usize| {
                let wait = "w.r = { [0] = 1, 13, 0, 0 } FLAGS = 1";
                let (lua, _) = g4(&format!("{wait} {setup}"), ticks, &[]);
                eval::<(i64, i64, i64)>(&lua, "return w.vars[0] or 0, w.vars[1] or 0, FLAGS")
            };
            assert_eq!(stagger("w.vars[0] = 3 w.vars[1] = 2", 1), (2, 2, 1));
            assert_eq!(stagger("w.vars[0] = 0 w.vars[1] = 2", 1), (15, 1, 1));
            assert_eq!(stagger("w.vars[0] = 0 w.vars[1] = 2", 17), (15, 0, 0));
            assert_eq!(stagger("w.vars[0] = 0 w.vars[1] = 0", 1), (15, 0, 0));
            // Without the bit neither counts.
            assert_eq!(
                stagger("FLAGS = 0 w.vars[0] = 3 w.vars[1] = 2", 1),
                (3, 2, 0)
            );
        }

        /// What the swipe reads past [`WORLD`]: the clip's frame word
        /// (`NOW_SEQ`), where the arm's points are (`ARM`, x and z, whatever
        /// the part), what `Pl_life_down` answers (`DOWN`) and the player's
        /// `Damage_cnt` (`PL_CNT`), facing (`PL_ANGLE`) and life (`PL_LIFE`).
        const SWIPE: &str = "
            NOW_SEQ = 0 ARM = { 9000, 9000 } DOWN = 0 PL_CNT = 0 PL_ANGLE = 0 PL_LIFE = 100
            function e:now_seq() return NOW_SEQ end
            function e:part_point(part, x, y, z) return ARM[1], y, ARM[2] end
            function e:pl_life_down(n, flag) LOG[#LOG + 1] = 'pl_life_down(' .. n .. ')' return DOWN end
            function e:pl_damage_cnt() return PL_CNT end
            function e:pl_set_damage_cnt(v) PL_CNT = v end
            function e:player_angle() return PL_ANGLE end
            function e:player_life() return PL_LIFE end
            function e:sca_struck() return STRUCK or false end
        ";

        /// Routine 2's start (`FUN_0049ca30`): after `FUN_004a4400`'s two
        /// `Rnd`s, one gives a shift and the next's bit at it the arm, clip 3
        /// or 4; within 0x9c4 it is always arm 1.
        #[test]
        fn the_swipe_picks_its_arm_by_two_rnds_and_the_distance() {
            let arm = |setup: &str| {
                let swipe = "w.r = { [0] = 1, 2, 0, 0 } FLAGS = 2 w.vars[13] = 5";
                let names = ["clip", "goto_player"];
                let (lua, log) = g4(&format!("{SWIPE} {swipe} {setup}"), 1, &names);
                let state: (i64, i64, i64, i64) =
                    eval(&lua, "return w.r[2], w.timers[2], FLAGS, w.vars[13]");
                assert_eq!((state.0, state.2, state.3), (1, 0, 0), "{setup}");
                assert_eq!(log[1], "goto_player(32)");
                (state.1, log[0].clone())
            };
            assert_eq!(arm("w.draws = { 0, 0, 1, 2 }"), (1, "clip(4,0,15)".into()));
            assert_eq!(arm("w.draws = { 0, 0, 1, 1 }"), (0, "clip(3,0,15)".into()));
            assert_eq!(arm("w.draws = { 0, 0, 9, 2 }"), (1, "clip(4,0,15)".into()));
            assert_eq!(
                arm("w.draws = { 0, 0, 1, 1 } FAR = 0x9C3"),
                (1, "clip(4,0,15)".into())
            );
            assert_eq!(
                arm("w.draws = { 0, 0, 1, 1 } FAR = 0x9C4"),
                (0, "clip(3,0,15)".into())
            );
        }

        /// The swipe's hit frame: a player within 0x6a4 of the arm's end (or
        /// 0x5dc of the point 600 along it) who isn't already hit loses 15
        /// life, 25 in hard mode, and is knocked to a side by the arm and
        /// their facing (`Pl_damage`'s `Routine_1` 2 or 3), with six ticks of
        /// blood and sound 3; one it kills dies in that arm (routine 6).
        #[test]
        fn the_swipes_hit_frame_knocks_the_player_aside_or_kills_them() {
            let strike = |setup: &str| {
                let swipe = "w.r = { [0] = 1, 2, 1, 0 } NOW_SEQ = 0x10000 ARM = { 0x6A3, 0 }";
                let names = ["pl_", "sound", "set_damage_cnt"];
                let (lua, log) = g4(&format!("{SWIPE} {swipe} {setup}"), 1, &names);
                let state: (i64, i64, i64, i64) =
                    eval(&lua, "return FLAGS, w.timers[3], w.timers[0], PL_CNT");
                (log, state)
            };
            let knocked = |side: u8, life: u8| {
                [
                    format!("pl_life_down({life})"),
                    format!("pl_set_routine(2,{side},0,0)"),
                    "pl_hold()".into(),
                    "sound(3)".into(),
                ]
            };
            // The blood's first tick has already taken one of `Timer3`'s six.
            assert_eq!(strike(""), (knocked(2, 15).to_vec(), (2, 5, 0, 0x80)));
            assert_eq!(strike("w.timers[2] = 1").0, knocked(3, 15));
            assert_eq!(strike("PL_ANGLE = 0x800").0, knocked(3, 15));
            assert_eq!(strike("PL_ANGLE = 0x800 w.timers[2] = 1").0, knocked(2, 15));
            assert_eq!(strike("w.hard = true").0, knocked(2, 25));
            // Out of reach, or already hit, nothing happens.
            assert_eq!(strike("ARM = { 0x6A4, 0 }"), (vec![], (0, 0, 0, 0)));
            assert_eq!(strike("PL_CNT = 1").0, [] as [&str; 0]);
            // The kill: the player's routine 6 with the arm, and G4's `Damage_cnt` 0x80.
            let (log, state) = strike("DOWN = 2 w.timers[2] = 1");
            assert_eq!(
                log,
                [
                    "pl_life_down(15)",
                    "pl_set_routine(6,1,0,0)",
                    "set_damage_cnt(128)",
                    "pl_held_kill()",
                    "pl_hold()",
                    "sound(3)"
                ]
            );
            assert_eq!(state, (2, 5, 1, 0x80));
        }

        /// A struck wall (`Sca_ck_hit`, 600, `0x8000`) throws four sparks at
        /// the hand with three `Rnd`s between them, and sound 4, which
        /// `+0x232` holds back: it starts at 7 and runs down twice a tick
        /// (`Em_34`'s count and the swipe's own), so a wall struck on every
        /// tick sounds on every fourth.
        #[test]
        fn the_swipe_sparks_on_a_wall_it_strikes() {
            let swipe = "w.r = { [0] = 1, 2, 1, 0 } NOW_SEQ = 0x10000 STRUCK = true";
            let names = ["effect", "sound"];
            let draws = "w.draws = { 0, 0, 0x7F, 0x90, 1 }";
            let (lua, log) = g4(&format!("{SWIPE} {swipe} {draws}"), 2, &names);
            assert_eq!(
                log,
                [
                    "effect(1,6,8096,0,19,0,-500,0)",
                    "effect(1,6,8096,0,19,-63,-500,0)",
                    "effect(1,6,8096,0,19,-63,-516,0)",
                    "effect(1,6,8096,0,19,-63,-516,63)",
                    "sound(4)",
                    "effect(1,6,8096,0,19,0,-500,0)",
                    "effect(1,6,8096,0,19,64,-500,0)",
                    "effect(1,6,8096,0,19,64,-372,0)",
                    "effect(1,6,8096,0,19,64,-372,64)",
                ]
            );
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.drawn, w.vars[13]"),
                (10, 4)
            );
            let sounds = |ticks| {
                g4(&format!("{SWIPE} {swipe}"), ticks, &["sound(4)"])
                    .1
                    .len()
            };
            assert_eq!([1, 4, 5, 8, 9].map(sounds), [1, 1, 2, 2, 3]);
        }

        /// The swipe's blood (`Timer3`, six ticks from a hit): ten `Rnd`s a
        /// tick place a drop on the hand of the arm that struck, from the
        /// arm's own part as this tick poses it (parts 19 and 18, or 14 and
        /// 13 for arm 1), and one each at the player's parts 0 and 8.
        #[test]
        fn the_swipe_bleeds_at_the_hand_and_the_player_for_six_ticks() {
            let bleed = |arm: u8, ticks: usize| {
                let swipe =
                    format!("w.r = {{ [0] = 1, 2, 1, 0 }} w.timers[3] = 6 w.timers[0] = {arm}");
                let draws = "w.draws = { 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10 }";
                let names = ["effect_posed", "player_part_effect"];
                let (lua, log) = g4(&format!("{SWIPE} {swipe} {draws}"), ticks, &names);
                (log, eval::<(i64, i64)>(&lua, "return w.drawn, w.timers[3]"))
            };
            let (log, state) = bleed(0, 1);
            assert_eq!(
                log,
                [
                    "effect_posed(0,0,4112,0,19,18,254,1252,250)",
                    "player_part_effect(0,0,4124,0,0,246,-200,244)",
                    "player_part_effect(0,0,4136,0,8,240,0,238)",
                ]
            );
            assert_eq!(state, (12, 5));
            assert_eq!(
                bleed(1, 1).0[0],
                "effect_posed(0,0,4112,0,14,13,254,1252,250)"
            );
            let (log, state) = bleed(0, 8);
            assert_eq!((log.len(), state), (18, (6 * 10 + 8 * 2, 0)));
        }

        /// The swipe's clip ends in the walk with 10 ticks' rest, or, when it
        /// struck or the player is dead, in clip 9 (`Routine_2` 2 and 3),
        /// from which it walks again once it is 26 frames in and the player
        /// is out of its way, and stays over a dead player (4).
        #[test]
        fn the_swipe_ends_in_the_walk_or_stands_over_the_player() {
            let end = |setup: &str| {
                let (lua, log) = g4(
                    &format!("{SWIPE} w.r[0] = 1 w.r[1] = 2 {setup}"),
                    1,
                    &["clip"],
                );
                let state: (i64, i64, i64) = eval(&lua, "return w.r[1], w.r[2], w.vars[2] or 0");
                (state, log.len())
            };
            assert_eq!(end("w.r[2] = 1 ENDS = true"), ((1, 0, 10), 0));
            assert_eq!(end("w.r[2] = 1 ENDS = true FLAGS = 2"), ((2, 2, 0), 0));
            assert_eq!(end("w.r[2] = 1 ENDS = true PL_LIFE = -1"), ((2, 2, 0), 0));
            assert_eq!(end("w.r[2] = 1"), ((2, 1, 0), 0));
            assert_eq!(end("w.r[2] = 2"), ((2, 3, 0), 1));
            assert_eq!(
                end("w.r[2] = 3 MOVE_CNT = 0x1A OFF = 0x338"),
                ((1, 0, 5), 0)
            );
            assert_eq!(
                end("w.r[2] = 3 MOVE_CNT = 0x19 OFF = 0x338"),
                ((2, 3, 0), 0)
            );
            assert_eq!(end("w.r[2] = 3 MOVE_CNT = 0x1A FAR = 5001"), ((1, 0, 5), 0));
            assert_eq!(end("w.r[2] = 3 MOVE_CNT = 0x1A FAR = 5000"), ((2, 3, 0), 0));
            assert_eq!(end("w.r[2] = 3 ENDS = true"), ((1, 0, 10), 0));
            assert_eq!(end("w.r[2] = 3 ENDS = true PL_LIFE = -1"), ((2, 4, 0), 0));
            assert_eq!(
                end("w.r[2] = 3 MOVE_CNT = 0x1A FAR = 5001 PL_LIFE = -1"),
                ((2, 4, 0), 0)
            );
            assert_eq!(end("w.r[2] = 4 ENDS = true"), ((2, 4, 0), 0));
        }

        /// The swipe's second swing: at frame 0x1e of arm 0's clip (0x13 of
        /// arm 1's) a living player it faces within 0x200 and 4000 gets the
        /// other arm from its frame 7 (0x14), once, and may be hit again.
        #[test]
        fn the_swipe_swings_the_other_arm_once() {
            let swing = |setup: &str| {
                let swipe = "w.r = { [0] = 1, 2, 1, 0 } FAR = 3999 PL_CNT = 0x85";
                let (lua, log) = g4(&format!("{SWIPE} {swipe} {setup}"), 1, &["clip"]);
                let state: (i64, i64, i64) = eval(&lua, "return w.timers[2], w.timers[1], PL_CNT");
                (log, state)
            };
            assert_eq!(
                swing("MOVE_CNT = 0x1E"),
                (vec!["clip(4,7,15)".into()], (1, 1, 5))
            );
            assert_eq!(
                swing("MOVE_CNT = 0x13 w.timers[2] = 1"),
                (vec!["clip(3,20,15)".into()], (0, 1, 5))
            );
            let none = (vec![], (0, 0, 0x85));
            assert_eq!(swing("MOVE_CNT = 0x1D"), none);
            assert_eq!(swing("MOVE_CNT = 0x1E FAR = 4000"), none);
            assert_eq!(swing("MOVE_CNT = 0x1E OFF = 0x200"), none);
            assert_eq!(swing("MOVE_CNT = 0x1E PL_LIFE = -1"), none);
            assert_eq!(
                swing("MOVE_CNT = 0x1E w.timers[1] = 1"),
                (vec![], (0, 1, 0x85))
            );
        }

        /// `FUN_0049ea50` and routine 8 (`FUN_0049eb00`): it steps back on the
        /// walk's clip played from its end for 41 ticks, at half pace once
        /// the blend is past 0x14, and breaks off for the swipe when the
        /// player is between 0x9c4 and 4000 in front and `+0x21e` has run out.
        #[test]
        fn the_step_back_lasts_41_ticks_or_ends_in_the_swipe() {
            let back = "w.r = { [0] = 1, 8, 0, 0 } w.life = 1100 FAR = 2000 SPEED = { -40, 0, 0 }";
            let names = ["clip", "spd_reversed", "goto_dest"];
            let (lua, log) = g4(&format!("{SWIPE} {back}"), 1, &names);
            assert_eq!(log, ["clip(2,0,31)", "goto_dest(32)", "spd_reversed()"]);
            let state: (i64, i64, i64, i64) =
                eval(&lua, "return w.r[1], w.r[2], w.timers[0], JOINTS[1]");
            assert_eq!(state, (8, 1, 0x27, 0x10080));
            assert_eq!(eval::<i64>(&lua, "return SPEED[1]"), -40);
            let (lua, _) = g4(&format!("{SWIPE} {back}"), 40, &[]);
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.r[1], w.timers[0]"),
                (8, 0)
            );
            let (lua, _) = g4(&format!("{SWIPE} {back}"), 41, &[]);
            assert_eq!(eval::<(i64, i64)>(&lua, "return w.r[1], w.r[2]"), (1, 0));
            // Past a blend of 0x14 it moves at half the clip's pace.
            let slow = "function e:hokan() return 0x15 end";
            let (lua, _) = g4(&format!("{SWIPE} {back} {slow}"), 1, &[]);
            assert_eq!(eval::<i64>(&lua, "return SPEED[1]"), -20);
            let choose = |setup: &str| {
                let on = "w.r = { [0] = 1, 8, 1, 0 } w.life = 1100 w.timers[0] = 9";
                eval::<i64>(
                    &g4(&format!("{SWIPE} {on} {setup}"), 1, &[]).0,
                    "return w.r[1]",
                )
            };
            assert_eq!(choose("FAR = 3999"), 2);
            assert_eq!(choose("FAR = 0x9C5"), 2);
            assert_eq!(choose("FAR = 0x9C4"), 8);
            assert_eq!(choose("FAR = 4000"), 8);
            assert_eq!(choose("FAR = 3999 OFF = 0x200"), 8);
            assert_eq!(choose("FAR = 3999 w.vars[2] = 2"), 8);
            assert_eq!(choose("FAR = 3999 w.life = 699"), 0);
        }

        /// `Routine_0` 2 (`FUN_004a0640`) on the first form: four drops
        /// toward the player from part 9 (six `Rnd`s) and sound 2, the
        /// weapon's share on `+0x21d` with `+0x21a`'s bit 0 and `+0x21c`'s
        /// 15, and back to the routine the shot found it in; at 12 it
        /// flinches instead (`FUN_004a1630`: clip 8 from frame 5, `+0x21a`'s
        /// `0x400`). A magnum starts the spurt, which runs on the same tick.
        #[test]
        fn a_hit_bleeds_and_adds_to_the_stagger_which_flinches_at_12() {
            let hit = |setup: &str| {
                let hurt = "w.r = { [0] = 2, 5, 0, 0 } w.life = 1000";
                let names = ["call_effect", "sound", "clip"];
                let (lua, log) = g4(&format!("{hurt} {setup}"), 1, &names);
                let state: (Vec<i64>, i64, i64, i64, i64) = eval(
                    &lua,
                    "return { w.r[0], w.r[1], w.r[2] }, w.vars[1] or 0, w.vars[0] or 0, FLAGS, w.drawn",
                );
                (log, state)
            };
            let (log, state) = hit("");
            assert_eq!(
                log[..5],
                [
                    "call_effect(0,1,6096,0,200,-200,0)",
                    "call_effect(0,0,6096,0,200,-136,0)",
                    "call_effect(0,0,6096,0,300,0,0)",
                    "call_effect(0,0,6096,0,300,0,0)",
                    "sound(2)"
                ]
            );
            // The spurt's eight drops, and the two more with its second.
            assert_eq!(log.len(), 5 + 10);
            assert_eq!(state, (vec![1, 1, 1], 10, 0xF, 1, 2 + 6 + 20));
            // `Damage_no`'s third moves the drops: 0 high, 2 low.
            let (log, _) = hit("w.damage_no = 3 SPEED = { 10, 0, 0 }");
            assert_eq!(log[0], "call_effect(0,1,6096,0,150,800,0)");
            assert_eq!(log[2], "call_effect(0,0,6096,0,170,700,0)");
            let (log, _) = hit("w.damage_no = 5 SPEED = { 10, 0, 0 }");
            assert_eq!(log[0], "call_effect(0,1,6096,0,200,-700,0)");
            assert_eq!(log[2], "call_effect(0,0,6096,0,220,-700,0)");
            // At 12 the flinch, with the stagger's count cleared.
            let (log, state) = hit("w.vars[1] = 5 FLAGS = 1 w.vars[0] = 9");
            assert!(log.contains(&"clip(8,5,7)".to_string()));
            assert_eq!(
                (state.0, state.1, state.2, state.3),
                (vec![2, 5, 1], 0, 0, 0x400)
            );
            // The shotgun's 5, the knife's 1 (and no sound), weapon 0xc's 3 with no blood.
            let (log, state) = hit("w.r[1] = 7");
            assert_eq!((log.len(), state.1, state.4), (5, 5, 8));
            let (log, state) = hit("w.r[1] = 1");
            assert_eq!((log.len(), state.1), (4, 1));
            let (log, state) = hit("w.r[1] = 0xC");
            assert_eq!((log.len(), state.1, state.4), (0, 3, 2));
        }

        /// The flinch plays to its end at 0x200 and goes back to the walk; a
        /// hit meanwhile bleeds and leaves it playing, adding nothing.
        #[test]
        fn the_flinch_plays_out_through_further_hits() {
            let flinch = "w.r = { [0] = 2, 5, 1, 0 } FLAGS = 0x400";
            let (lua, _) = g4(flinch, 1, &[]);
            let state: (i64, i64, i64) = eval(&lua, "return w.r[0], w.r[2], JOINTS[1]");
            assert_eq!(state, (2, 1, 0x200));
            let (lua, log) = g4(&format!("{flinch} ENDS = true"), 1, &["set_damage_cnt"]);
            let state: (i64, i64, i64, i64) = eval(&lua, "return w.r[0], w.r[1], w.r[2], FLAGS");
            assert_eq!(state, (1, 1, 0, 0));
            assert_eq!(log, ["set_damage_cnt(0)"]);
            let again = "w.r = { [0] = 2, 7, 0, 0 } FLAGS = 0x401 LAST_R = { 2, 5, 1, 0 }
                         w.vars[0] = 9 w.vars[1] = 3";
            let (lua, log) = g4(again, 1, &["call_effect", "clip"]);
            assert_eq!(log.len(), 4);
            let state: (i64, i64, i64, i64, i64) =
                eval(&lua, "return w.r[0], w.r[1], w.r[2], w.vars[1], FLAGS");
            assert_eq!(state, (2, 5, 1, 3, 0x401));
        }

        /// The blood of the rounds (`FUN_004a0c90` and its like) comes from
        /// their parts' middles, a `Rnd` in each size, only for `Damage_no`
        /// below 3; weapon 0xe's nine take four `Rnd`s each, with three more
        /// effects after.
        #[test]
        fn the_rounds_bleed_from_their_parts() {
            let hit = |weapon: u8, damage_no: u8| {
                let hurt = format!("w.r = {{ [0] = 2, {weapon}, 0, 0 }} w.damage_no = {damage_no}");
                let (lua, log) = g4(&format!("{hurt} w.life = 1000"), 1, &["effect"]);
                (log, eval::<i64>(&lua, "return w.drawn"))
            };
            let (log, drawn) = hit(9, 1);
            assert_eq!(drawn, 2 + 6 + 8);
            assert_eq!(
                log,
                [
                    "effect(5,4,6096,0,10,0,0,0)",
                    "effect(5,4,7096,0,0,0,0,0)",
                    "effect(5,4,4096,0,15,0,0,0)",
                    "effect(5,4,4096,0,5,0,0,0)",
                    "effect(4,15,4096,0,2,0,0,0)",
                    "effect(4,15,2096,0,0,0,0,0)",
                    "effect(4,15,1096,0,15,0,0,0)",
                    "effect(4,15,1096,0,4,0,0,0)",
                ]
            );
            assert_eq!(hit(9, 3), (vec![], 2 + 6));
            assert_eq!(
                (hit(10, 0).0.len(), hit(11, 2).0.len(), hit(0x11, 1).0.len()),
                (6, 6, 14)
            );
            let (log, drawn) = hit(0xE, 4);
            assert_eq!((log.len(), drawn), (12, 2 + 6 + 9 * 4 + 3));
            assert_eq!(log[0], "effect(6,0,6096,0,26,128,-472,128)");
            assert_eq!(log[1], "effect(6,0,6096,0,26,128,128,128)");
            assert_eq!(log[11], "effect(4,15,4096,0,4,0,0,0)");
        }

        /// A hit on the second form: sound 13, 20 on `+0x238`, and the move
        /// under `+0x21a`'s `0x200`. On the floor, once `+0x233` has run out,
        /// a `Rnd` in four sends it into routine 11 (`+0x226` 1, or 4 on
        /// another), or on a third into routine 5, which starts at once.
        #[test]
        fn a_hit_on_the_second_form_may_send_it_leaping() {
            let hit = |setup: &str| {
                let hurt =
                    "w.r = { [0] = 2, 7, 0, 0 } LAST_R = { 1, 3, 2, 0 } w.life = 600 FAR = 5000";
                let (lua, log) = second(&format!("{hurt} {setup}"), 1, &["sound"]);
                assert_eq!(log, ["sound(13)"]);
                eval::<(Vec<i64>, i64, i64, i64, i64)>(
                    &lua,
                    "return { w.r[0], w.r[1], w.r[2] }, w.vars[6] or 0, w.vars[18], FLAGS, w.drawn",
                )
            };
            let draws = |tail: &str| format!("w.draws = {{ 0, 0, 1, 1, 1, 1, 1, 1, {tail} }}");
            assert_eq!(hit(&draws("1")), (vec![1, 3, 2], 0, 0x14, 0x41, 9));
            assert_eq!(hit(&draws("0, 1, 1")), (vec![1, 11, 1], 1, 0x14, 5, 11));
            assert_eq!(hit(&draws("4, 8, 1")), (vec![1, 11, 1], 4, 0x14, 5, 11));
            // The pounce starts `+0x238` again, with a `Rnd` of its own.
            assert_eq!(hit(&draws("0, 1, 0")), (vec![1, 5, 1], 1, 0, 1, 12));
            // Not off the floor, while `+0x233` runs, or under `+0x21a`'s 4.
            let stay = (vec![1, 3, 2], 0, 0x14, 0x41, 8);
            assert_eq!(
                hit(&format!("{} POS = {{ 0, -3600, 0 }}", draws("0, 0, 0"))),
                stay
            );
            assert_eq!(hit(&format!("{} w.vars[14] = 2", draws("0, 0, 0"))), stay);
            let held = hit(&format!("{} FLAGS = 4", draws("0, 0, 0")));
            assert_eq!(held, (vec![1, 3, 2], 0, 0x14, 0x45, 9));
        }

        /// Routine 0's start (`FUN_0049bf30`): below 700 life the walk hands
        /// over, and it takes the second form's life (700, 500 with
        /// `fg_system`'s `0x20`, 1100 in hard mode), `Damage_cnt`'s `0x80`,
        /// the neck's 2, clip 11 and `Sce_free0`'s bit 1.
        #[test]
        fn below_700_life_the_walk_starts_the_change() {
            let start = |setup: &str| {
                let walk = "w.r = { [0] = 1, 1, 1, 0 } w.life = 699";
                let names = ["clip", "set_damage_cnt", "set_neck_flags"];
                let (lua, log) = g4(&format!("{walk} {setup}"), 1, &names);
                assert_eq!(
                    log,
                    [
                        "set_damage_cnt(128)",
                        "clip(11,0,15)",
                        "set_neck_flags(2)",
                        "set_damage_cnt(128)"
                    ]
                );
                eval::<(i64, i64, i64, i64)>(&lua, "return w.r[1], w.r[2], w.life, FREE")
            };
            assert_eq!(start(""), (0, 1, 700, 2));
            assert_eq!(start("EASY = true FREE = 1"), (0, 1, 500, 3));
            assert_eq!(start("w.hard = true"), (0, 1, 1100, 2));
            // Clip 11 plays to its end.
            let (lua, _) = g4("w.r = { [0] = 1, 0, 1, 0 } ENDS = true", 1, &[]);
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.r[2], JOINTS[1]"),
                (2, 0x100)
            );
        }

        /// The change's swell (`Routine_2` 2 and 3): for 151 ticks part 10's
        /// first weight is `BYTE_0052aa70`'s swell times three on `Timer1`'s
        /// 0x1000. From 80 ticks left a `Rnd` jolts it and each even tick
        /// bursts blood from parts 11 and 15; from 30 left there is more
        /// blood, part 0x1a takes the swell, `Timer1` falls by 0x30, and
        /// the last jolt goes to part 15 on the ticks its blood ran.
        #[test]
        fn the_change_swells_parts_10_and_0x1a_and_bleeds() {
            let (lua, _) = g4("w.r = { [0] = 1, 0, 2, 0 }", 1, &[]);
            let state: (i64, i64, i64, i64, i64, i64) = eval(
                &lua,
                "return w.r[2], w.timers[0], w.timers[1], w.vars[27], w.vars[7], w.drawn",
            );
            assert_eq!(state, (3, 0x95, 0x1000, 12 * 3 + 0x1000, 1, 2));
            let (lua, _) = g4("w.r = { [0] = 1, 0, 2, 0 }", 151, &[]);
            assert_eq!(eval::<i64>(&lua, "return w.r[2]"), 4);
            let (lua, _) = g4("w.r = { [0] = 1, 0, 2, 0 }", 150, &[]);
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.r[2], w.timers[0]"),
                (3, 0)
            );
            let swell = |left: u8, draws: &str| {
                let at = format!(
                    "w.r = {{ [0] = 1, 0, 3, 0 }} w.timers[0] = {left} w.timers[1] = 0x1000"
                );
                let (lua, log) = g4(
                    &format!("{at} w.vars[33] = 0x1000 w.draws = {{ 0, 0, {draws} }}"),
                    1,
                    &["effect"],
                );
                let state: (i64, i64, i64, i64, i64, i64) = eval(
                    &lua,
                    "return w.vars[27], w.vars[33], w.vars[28] or 0, w.timers[1], w.vars[7], w.drawn",
                );
                (log, state)
            };
            // 80 or more left: the swell alone.
            assert_eq!(
                swell(0x50, "9"),
                (vec![], (0x1024, 0x1000, 0, 0x1000, 1, 2))
            );
            // An odd tick under 80: the jolt comes off.
            assert_eq!(
                swell(0x4F, "9"),
                (vec![], (0x1024 - 9, 0x1000, 0, 0x1000, 1, 3))
            );
            // An even one: it goes on, and parts 11 and 15 bleed.
            let (log, state) = swell(0x4E, "9, 1, 3, 5, 2, 4, 6");
            assert_eq!(
                log,
                [
                    "effect(0,1,2116,16,11,0,0,0)",
                    "effect(0,0,2120,32,15,0,0,0)"
                ]
            );
            assert_eq!(state, (0x1024 + 9, 0x1000, 0, 0x1000, 1, 9));
            // Under 30, odd: part 10 takes both jolts, and part 0x1a the swell's next step.
            let (log, state) = swell(0x1D, "9, 5");
            assert!(log.is_empty());
            assert_eq!(
                state,
                (0x1024 - 9 - 5, 0x1000, 23 * 3 + 0x1000, 0x1000 - 0x30, 2, 4)
            );
            // Under 30, even: four bursts, and the last jolt is part 15's.
            let (log, state) = swell(0x1C, "9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5");
            assert_eq!(log.len(), 4);
            assert_eq!(log[2], "effect(0,0,4096,0,11,0,0,0)");
            assert_eq!(
                state,
                (
                    0x1024 + 9,
                    0x1000 + 5,
                    23 * 3 + 0x1000,
                    0x1000 - 0x30,
                    2,
                    16
                )
            );
        }

        /// The change's fold (`Routine_2` 4 and 5): clip 12 with the boxes'
        /// `Ofs_y` -1500 and `At_h` 1500, every part's first weight down by
        /// 0x40 a tick, the shadow toward 2300 by 1300, and part 10's down by
        /// `Timer1` and a `Rnd` until it is spent: then `Type` takes bit 0
        /// and wave 4 starts. Frames 0x78 and 0x8c of the clip start waves 3
        /// and 4, the last with `Be_flg`'s `0x2000`.
        #[test]
        fn the_change_folds_down_into_the_second_form() {
            let fold = |setup: &str| {
                let at = "w.r = { [0] = 1, 0, 4, 0 } BOX = { -2000, 1400, 2000, 1400 } MOVE_CNT = 2
                          w.vars[26] = 0x1000 w.vars[33] = 0x1030 w.vars[27] = 10 w.vars[28] = 7
                          w.vars[35] = 0x8C0 w.vars[36] = 0x518";
                let names = ["clip", "set_body_box", "set_shadow", "effect"];
                let (lua, log) = g4(&format!("{at} {setup}"), 1, &names);
                let state: (Vec<i64>, i64, i64, i64, i64) = eval(
                    &lua,
                    "return { w.vars[26], w.vars[33], w.vars[27], w.vars[28] }, KIND, w.vars[8] or 0, w.be, w.drawn",
                );
                (log, state)
            };
            let (log, state) = fold("w.draws = { 0, 0, 20, 3 }");
            assert_eq!(
                log,
                [
                    "clip(12,0,15)",
                    "set_body_box(-1500,1400,1500,1400)",
                    "set_shadow(2300,1300)"
                ]
            );
            // `Timer1` is 0 on the first tick: the `Rnd`s alone move the two.
            assert_eq!(state, (vec![0xFC0, 0xFF0, 10 + 20 + 3, 7 + 3], 0, 0, 0, 4));
            // On an odd `Timer0` the `Rnd`s come off, and part 10's weight is spent.
            let odd =
                "w.r[2] = 5 w.timers[0] = 1 w.timers[1] = 4 w.draws = { 0, 0, 20, 3, 1, 2, 3 }";
            let (log, state) = fold(odd);
            assert_eq!(log, ["set_shadow(2300,1300)"]);
            assert_eq!((state.0[2], state.0[3], state.1, state.2), (-3, 0, 1, 4));
            // The frames with blood, and the waves' marks.
            assert_eq!(fold("w.r[2] = 5 MOVE_CNT = 0x2B").0.len(), 1 + 3);
            assert_eq!(fold("w.r[2] = 5 MOVE_CNT = 0x2D").0.len(), 1);
            let (_, state) = fold("w.r[2] = 5 MOVE_CNT = 0x78 KIND = 1");
            assert_eq!((state.2, state.3), (3, 0));
            let (_, state) = fold("w.r[2] = 5 MOVE_CNT = 0x8C KIND = 1");
            assert_eq!((state.2, state.3), (4, 0x2000));
        }

        /// The change's end (`Routine_2` 6 to 9): clip 10 at 0x200 with
        /// `Type` 1 raises `Sce_free0`'s bit 3; it roars on clip 5 (sound 0,
        /// a `Rnd` for `Timer2`) until the script's bit 4, which starts the
        /// run (routine 3) with 90 ticks before it attacks, the body box 50
        /// narrower and free to grow, and wave 5.
        #[test]
        fn the_change_ends_in_the_second_forms_run() {
            let (lua, log) = g4(
                "w.r = { [0] = 1, 0, 6, 0 } KIND = 0x4001 w.be = 0x1C000004 ENDS = true",
                1,
                &["clip"],
            );
            assert_eq!(log, ["clip(10,0,7)"]);
            let state: (i64, i64, i64, i64, i64) =
                eval(&lua, "return w.r[2], KIND, w.be, FREE, JOINTS[1]");
            assert_eq!(state, (8, 1, 0x0C00_0004, 8, 0x200));
            let roar = "w.r = { [0] = 1, 0, 8, 0 } KIND = 1 FLAGS = 0x1000 BOX = { -1500, 1400, 1500, 1400 }
                        w.draws = { 0, 0, 0x25 }";
            let (lua, log) = g4(roar, 2, &["clip", "sound"]);
            assert_eq!(log, ["clip(5,0,15)", "sound(0)"]);
            let state: (i64, i64, i64) = eval(&lua, "return w.r[1], w.r[2], w.timers[2]");
            assert_eq!(state, (0, 9, 6));
            // Wave 5 ebbs what a wave before it raised.
            let risen = "w.vars[16] = 6 w.vars[17] = 5 w.vars[31] = 100";
            let end = format!("{roar} {risen} w.r[2] = 9 FREE = 0x10 SPEED = {{ 5, 0, 0 }}");
            let (lua, _) = g4(&end, 1, &[]);
            let state: (Vec<i64>, Vec<i64>, i64, i64, i64) = eval(
                &lua,
                "return { w.r[0], w.r[1], w.r[2] }, BOX, FLAGS, w.vars[2], w.vars[21]",
            );
            assert_eq!(
                state,
                (vec![1, 3, 0], vec![-1500, 1350, 1500, 1350], 0, 0x5A, 0x5A)
            );
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.vars[8], SPEED[1]"),
                (5, 0)
            );
        }

        /// The second form's part 10 (`FUN_004a33b0`): wave 4 picks the
        /// weight that rises and its level by three `Rnd`s and raises it by 8
        /// more each tick, the other following at a third, and at the level
        /// goes on to wave 6, its breath; wave 5 runs both out to wave 0.
        /// The shadow follows `Pos_y` each tick.
        #[test]
        fn the_second_forms_part_10_heaves() {
            let wave = |setup: &str, ticks: usize| {
                let on = "w.r = { [0] = 1, 99, 0, 0 } KIND = 1";
                let (lua, log) = g4(&format!("{on} {setup}"), ticks, &["set_shadow", "morph(10"]);
                let state: (Vec<i64>, Vec<i64>) = eval(
                    &lua,
                    "local v = w.vars
                     return { v[8] or 0, v[9] or 0, v[10] or 0, v[11] or 0, v[16] or 0, v[17] or 0 },
                            { v[29] or 0, v[30] or 0, v[31] or 0 }",
                );
                (log, state)
            };
            let rise = "w.vars[8] = 4 w.vars[29] = 9 w.draws = { 0, 0, 1, 2, 3 }";
            let (log, state) = wave(rise, 1);
            assert_eq!(log, ["set_shadow(2300,1300)", "morph(10,0,4,2,0,0)"]);
            assert_eq!(state, (vec![4, 1, 8, 900 + 0x800, 6, 5], vec![4, 2, 0]));
            let (_, state) = wave(rise, 27);
            assert_eq!((state.0[0], state.1[2]), (4, 4 * 27 * 26));
            let (_, state) = wave(rise, 28);
            assert_eq!(
                (state.0[0], state.0[1], state.1[1], state.1[2]),
                (6, 0, 1073, 2948)
            );
            // Off the floor the shadow shrinks by its height.
            let (log, _) = wave("POS = { 0, -3600, 0 } w.vars[8] = 9", 1);
            assert_eq!(log[0], "set_shadow(1472,832)");
            // Wave 5: both run out, 2 faster each tick.
            let ebb = "w.vars[8] = 5 w.vars[16] = 6 w.vars[17] = 5 w.vars[30] = 3 w.vars[31] = 7";
            assert_eq!(wave(ebb, 3).1, (vec![5, 1, 6, 0, 6, 5], vec![0, 0, 1]));
            assert_eq!(wave(ebb, 4).1.0[..2], [0, 0]);
            // The first form has no wave.
            assert!(wave("KIND = 0 w.vars[8] = 4", 1).0.is_empty());
        }

        /// Wave 6 (`0x4a3cd0`), the breath: the risen weight gives to the
        /// other at a rate 4 greater each tick until the other passes the
        /// level a `Rnd` set, then 8 less each tick; when the rate is spent
        /// it turns, toward a level a second `Rnd` puts below the other.
        #[test]
        fn the_second_forms_breath_turns_at_its_level() {
            let breath = |ticks: usize| {
                let on = "w.r = { [0] = 1, 99, 0, 0 } KIND = 1 w.vars[8] = 6 w.vars[16] = 6 w.vars[17] = 5
                          w.vars[30] = 100 w.vars[31] = 2000 w.draws = { 0, 0, 100 } w.draws[24] = 40";
                let (lua, _) = g4(on, ticks, &[]);
                eval::<(Vec<i64>, i64, i64, i64)>(
                    &lua,
                    "local v = w.vars
                     return { v[9], v[10], v[11], v[15] }, v[30], v[31], w.drawn",
                )
            };
            // The level is half the `Rnd` and 0x80: 178.
            assert_eq!(breath(1), (vec![1, 4, 178, 0], 100, 2000, 3));
            assert_eq!(breath(6), (vec![1, 24, 178, 0], 160, 1940, 13));
            // 184 is past it: the rate turns.
            assert_eq!(breath(7), (vec![1, 28, 178, 1], 184, 1916, 15));
            assert_eq!(breath(10), (vec![1, 4, 178, 1], 244, 1856, 21));
            // Spent: the breath comes back, toward 248 - 20 - 0x138.
            assert_eq!(breath(11), (vec![2, 0, -84, 0], 248, 1852, 24));
            assert_eq!(breath(13), (vec![2, 4, -84, 0], 246, 1854, 28));
        }

        /// What the second form's routines read past [`WORLD`] and [`SWIPE`]:
        /// whether it is in sight (`SIGHT`), the player's routines (`PL_R`),
        /// part 10's point as the last draw left it (`PART`), its facing
        /// (`ANGLE`), `Direction_ck`'s answers (`DIR`, and `DIR_PL` to the
        /// player), the records round its box (`RECORDS`, struck on `SIDE`),
        /// what is under a leap (`UNDER`) and `nFloor` (`FLOOR`). It faces the
        /// player `OFF` away, as [`WORLD`] has it, to the side `SIGN` says, and
        /// the leap points whose z is `FACED_Z` or more.
        const SECOND: &str = "
            SIGHT = false PL_R = { [0] = 1, 0, 0, 0 } PART = { 30000, 0, 30000 } ANGLE = 0 DIR = 0
            DIR_PL = 0 RECORDS = {} SIDE = 0 UNDER = { 1, 0 } FLOOR = 0 FACED_Z = 1 KIND = 1 SIGN = 1
            function e:in_sight() return SIGHT end
            function e:pl_routine(i) return PL_R[i] end
            function e:pl_set_routine(a, b, c, d) PL_R = { [0] = a, b, c, d } end
            function e:drawn_part_point(part, x, y, z) return PART[1], PART[2], PART[3] end
            function e:goto_ck(x, z, rate)
                if x == PLAYER[1] and z == PLAYER[3] then return OFF >= rate and rate * SIGN or 0 end
                return z >= FACED_Z and 0 or rate
            end
            function e:hypot(dx, dz) return ((dx * dx + dz * dz) ^ 0.5 // 1) | 0 end
            function e:box_pos() return POS[1], POS[3], POS[2] end
            function e:add_pos(x, y, z) POS = { POS[1] + x, POS[2] + y, POS[3] + z } end
            function e:direction(x, z, tx, tz) return DIR end
            function e:direction_to_player() return DIR_PL end
            function e:angle() return ANGLE end
            function e:set_angle(v) ANGLE = v & 0xFFF end
            function e:sca_ck_info(x, z, floor, mask, radius) return #RECORDS, RECORDS end
            function e:sca_side(record, x, z) return SIDE end
            function e:sca_ck_hit(x, y, z, radius, mask) return UNDER[1], UNDER[2], UNDER[3] or false end
            function e:sca_struck(x, y, z, radius, mask) return false end
            function e:floor() return FLOOR end
            function e:set_floor(v) FLOOR = v end
        ";

        fn second(setup: &str, ticks: usize, names: &[&str]) -> (mlua::Lua, Vec<String>) {
            g4(&format!("{SWIPE} {SECOND} {setup}"), ticks, names)
        }

        /// `FUN_0049b920` sets neither `+0x236` nor `+0x23b`: the leaps it
        /// has left and the pounces it has counted stay as the memory under
        /// its work held them, which the engine hands the script.
        #[test]
        fn the_init_keeps_the_counts_its_memory_held() {
            let (lua, _) = g4("w.vars[37] = 35 w.vars[39] = 0x1005 w.vars[18] = 9", 1, &[]);
            let vars: (i64, i64, i64) = eval(&lua, "return w.vars[37], w.vars[39], w.vars[18]");
            assert_eq!(vars, (35, 0x1000, 0));
        }

        /// `FUN_0049d220` on the floor: the lunge (routine 14) at a player it
        /// faces within 0x338 and 0xce4 once `+0x21e` has run out, which
        /// takes one of the bites to come; the bite (routine 15) within 0x100
        /// and 0xed8 once `+0x23c` has, with no bite to come or the player
        /// below 30 life, and three to six before the next; the pounce
        /// (routine 5) at one in sight past 3000 that it faces within 0x2c8,
        /// or routine 12 over one it has down; the charge (routine 4) at one
        /// out of sight past 8000; routine 10 over a dead one.
        #[test]
        fn the_run_chooses_the_lunge_the_bite_the_pounce_and_the_charge() {
            let choose = |setup: &str| {
                let run = "w.r = { [0] = 1, 3, 1, 0 } PL_LIFE = 200 FAR = 5000";
                let (lua, _) = second(&format!("{run} {setup}"), 1, &[]);
                eval::<(i64, i64)>(&lua, "return w.r[1], w.vars[39] or 0")
            };
            assert_eq!(choose(""), (3, 0));
            assert_eq!(choose("FAR = 0xCE3 w.vars[39] = 2"), (14, 1));
            assert_eq!(choose("FAR = 0xCE4 w.vars[39] = 2"), (3, 2));
            assert_eq!(choose("FAR = 0xCE3 w.vars[39] = 2 OFF = 0x338"), (3, 2));
            // `+0x21e` counts down before the choice.
            assert_eq!(choose("FAR = 0xCE3 w.vars[39] = 2 w.vars[2] = 2"), (3, 2));
            assert_eq!(choose("FAR = 0xCE3 w.vars[39] = 2 w.vars[2] = 1"), (14, 1));
            assert_eq!(choose("FAR = 0xED7 w.draws = { 0, 0, 2 }"), (15, 5));
            assert_eq!(
                choose("FAR = 0xED7 w.draws = { 0, 0, 2, 1 } KIND = 3"),
                (15, 3)
            );
            assert_eq!(choose("FAR = 0xED8"), (3, 0));
            assert_eq!(choose("FAR = 0xED7 OFF = 0x100"), (3, 0));
            assert_eq!(choose("FAR = 0xED7 w.vars[21] = 2"), (3, 0));
            assert_eq!(choose("FAR = 0xED7 w.vars[39] = 1"), (3, 1));
            assert_eq!(choose("FAR = 0xED7 w.vars[39] = 1 PL_LIFE = 29"), (15, 3));
            // Neither while the player is being struck.
            assert_eq!(choose("FAR = 100 PL_CNT = 1"), (3, 0));
            assert_eq!(choose("SIGHT = true"), (5, 0x100));
            assert_eq!(choose("SIGHT = true FAR = 3000"), (15, 3));
            assert_eq!(choose("SIGHT = true OFF = 0x2C8"), (3, 0));
            assert_eq!(choose("SIGHT = true w.vars[13] = 2"), (3, 0));
            assert_eq!(choose("SIGHT = true PL_R[1] = 5"), (12, 0x100));
            assert_eq!(choose("FAR = 8001"), (4, 0));
            assert_eq!(choose("FAR = 8001 w.vars[13] = 2"), (3, 0));
            let dead = "PL_LIFE = -1 w.vars[2] = 9 w.vars[21] = 9";
            assert_eq!(choose(&format!("FAR = 0x9C3 {dead}")), (10, 0));
            assert_eq!(choose(&format!("FAR = 0x9C4 {dead}")), (3, 0));
        }

        /// `FUN_0049d220`'s leap to a ledge (routine 16, never for `Type` 3),
        /// with one or two leaps on from there (`+0x236`): with three leap
        /// points faced and the player more than 0x338 off; with one faced,
        /// the player more than 0x5f4 off and `+0x238` past 100; after more
        /// than four pounces (which is how room 617's starts, on the 16 its
        /// memory holds), with one to four leaps on; and three times in
        /// four once `+0x238` is past 200, which otherwise charges or
        /// pounces. `+0x238` counts the ticks the player is 0x338 off.
        #[test]
        fn the_run_leaps_to_a_ledge_it_faces() {
            let choose = |setup: &str| {
                let run = "w.r = { [0] = 1, 3, 1, 0 } PL_LIFE = 200 FAR = 5000";
                let (lua, _) = second(&format!("{run} {setup}"), 1, &[]);
                eval::<(i64, i64, i64)>(&lua, "return w.r[1], w.vars[37] or 0, w.timers[2]")
            };
            let three = "FACED_Z = -18000 OFF = 0x338";
            assert_eq!(
                choose(&format!("{three} w.draws = {{ 0, 0, 1, 0 }}")),
                (16, 2, 4)
            );
            assert_eq!(
                choose(&format!("{three} w.draws = {{ 0, 0, 0, 2 }}")),
                (16, 1, 6)
            );
            assert_eq!(choose(&format!("{three} KIND = 3")).0, 3);
            assert_eq!(choose(&format!("{three} w.vars[13] = 2")).0, 3);
            assert_eq!(choose("FACED_Z = -14500 OFF = 0x338").0, 3);
            assert_eq!(choose("FACED_Z = -18000 OFF = 0x337").0, 3);
            let one = "FACED_Z = -11000 OFF = 0x5F4";
            assert_eq!(
                choose(&format!("{one} w.vars[18] = 100 w.vars[13] = 0x2D")).0,
                16
            );
            assert_eq!(choose(&format!("{one} w.vars[18] = 99")).0, 3);
            assert_eq!(
                choose(&format!("{one} w.vars[18] = 100 w.vars[13] = 0x2E")).0,
                3
            );
            assert_eq!(choose("OFF = 0x5F4 w.vars[18] = 100").0, 3);
            let pounced = "FACED_Z = -11000 w.vars[39] = 0x1000";
            assert_eq!(
                choose(&format!("{pounced} w.draws = {{ 0, 0, 7 }}")),
                (16, 4, 4)
            );
            assert_eq!(choose("FACED_Z = -11000 w.vars[39] = 0x400").0, 3);
            assert_eq!(choose("w.vars[39] = 0x1000").0, 3);
            assert_eq!(choose(&format!("{pounced} KIND = 3")).0, 3);
            // The leap starts the count of pounces again, and `+0x238`.
            let (lua, _) = second(
                &format!("w.r = {{ [0] = 1, 3, 1, 0 }} FAR = 5000 {pounced} w.vars[18] = 7"),
                1,
                &[],
            );
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.vars[39], w.vars[18]"),
                (0, 0)
            );
            let long = "OFF = 0x338 w.vars[18] = 200";
            assert_eq!(choose(long).0, 4);
            assert_eq!(choose(&format!("{long} SIGHT = true")).0, 5);
            assert_eq!(choose("OFF = 0x338 w.vars[18] = 199").0, 3);
            let faced = format!("{long} FACED_Z = -11000");
            assert_eq!(
                choose(&format!("{faced} w.draws = {{ 0, 0, 1, 1 }}")),
                (16, 2, 4)
            );
            assert_eq!(choose(&format!("{faced} w.draws = {{ 0, 0, 4 }}")).0, 4);
            let count = |setup: &str| {
                let run = "w.r = { [0] = 1, 3, 1, 0 } FAR = 5000";
                eval::<i64>(
                    &second(&format!("{run} {setup}"), 3, &[]).0,
                    "return w.vars[18] or 0",
                )
            };
            assert_eq!(count("OFF = 0x338"), 3);
            assert_eq!(count("OFF = 0x337"), 0);
        }

        /// `FUN_0049d220` on a ledge (`+0x21a`'s `0x20`): `+0x238` counts
        /// every tick; with three leap points faced it leaps on (routine 17)
        /// and has one leap fewer left; with none left and the player faced
        /// within 0x2c8 it pounces, or hops down (routine 11, `+0x226` 5)
        /// past 8000 or on a `Rnd` in four; and past 150 ticks it pounces,
        /// hops down past 8000, or leaps on to any point it faces.
        #[test]
        fn on_a_ledge_it_leaps_on_pounces_or_hops_down() {
            let choose = |setup: &str| {
                let run = "w.r = { [0] = 1, 3, 1, 0 } FLAGS = 0x20 FAR = 5000";
                let (lua, _) = second(&format!("{run} {setup}"), 1, &[]);
                eval::<(i64, i64, i64, i64)>(
                    &lua,
                    "return w.r[1], w.vars[37] or 0, w.vars[18] or 0, w.vars[6] or 0",
                )
            };
            assert_eq!(choose("w.vars[37] = 2"), (3, 2, 1, 0));
            assert_eq!(choose("w.vars[37] = 2 FACED_Z = -18000"), (17, 1, 0, 0));
            assert_eq!(choose("w.vars[37] = 2 FACED_Z = -14500"), (3, 2, 1, 0));
            assert_eq!(choose("w.draws = { 0, 0, 1 }"), (5, 0, 0, 0));
            assert_eq!(choose("w.draws = { 0, 0, 4 }"), (11, 0, 0, 5));
            assert_eq!(choose("w.draws = { 0, 0, 1 } FAR = 8001"), (11, 0, 0, 5));
            assert_eq!(choose("OFF = 0x2C8"), (3, 0, 1, 0));
            // The last leap on, and the pounce at once from where it lands.
            assert_eq!(
                choose("w.vars[37] = 1 FACED_Z = -18000 w.draws = { 0, 0, 1 }"),
                (5, 0, 0, 0)
            );
            let long = "w.vars[37] = 1 w.vars[18] = 0x96";
            assert_eq!(choose(long), (5, 1, 0, 0));
            assert_eq!(choose(&format!("{long} FAR = 8001")), (11, 1, 0x97, 5));
            assert_eq!(
                choose(&format!("{long} OFF = 0x2C8 FACED_Z = -11000")),
                (17, 0, 0, 0)
            );
            assert_eq!(choose("w.vars[37] = 1 w.vars[18] = 0x95"), (3, 1, 0x96, 0));
        }

        /// Routine 3 (`FUN_0049d5f0`): clip 5 with sound 0 and a `Rnd` for
        /// `Timer2`, `+0x21a`'s `0x40` every tick, a turn toward `Dest` of 4
        /// past a speed of 0x14 and 8 more past 0x1e, and on a ledge of 8 and
        /// `Timer2`. After 150 ticks within 0xdac with more than one bite to
        /// come it hops back (routine 11, `+0x226` 4).
        #[test]
        fn the_run_turns_faster_the_faster_it_goes() {
            let run = |setup: &str, names: &[&str]| {
                let quiet = "w.r = { [0] = 1, 3, 1, 0 } FAR = 5000";
                second(&format!("{quiet} {setup}"), 1, names)
            };
            let (lua, log) = run("w.r[2] = 0 w.draws = { 0, 0, 0x25 }", &["clip", "sound"]);
            assert_eq!(log, ["clip(5,0,15)", "sound(0)"]);
            let state: (i64, i64, i64) = eval(&lua, "return w.r[2], w.timers[2], FLAGS");
            assert_eq!(state, (1, 6, 0x40));
            let turns = |setup: &str| run(setup, &["goto_dest"]).1;
            assert!(turns("SPEED = { 0x14, 0, 0 }").is_empty());
            assert_eq!(turns("SPEED = { 0x15, 0, 0 }"), ["goto_dest(4)"]);
            assert_eq!(
                turns("SPEED = { 0x1F, 0, 0 }"),
                ["goto_dest(4)", "goto_dest(8)"]
            );
            let ledge = "FLAGS = 0x20 w.vars[37] = 1";
            assert_eq!(turns(ledge), ["goto_dest(8)"]);
            assert_eq!(
                turns(&format!("{ledge} w.timers[2] = 0xF0")),
                ["goto_dest(8)", "goto_dest(-16)"]
            );
            assert_eq!(run("ENDS = true", &["sound"]).1, ["sound(11)"]);
            let near = |setup: &str| {
                let kept = "FAR = 0xDAB w.vars[21] = 9 w.vars[38] = 0x96";
                let (lua, _) = run(&format!("{kept} {setup}"), &[]);
                eval::<(i64, i64, i64)>(&lua, "return w.r[1], w.vars[6] or 0, w.vars[38]")
            };
            assert_eq!(near("w.vars[39] = 2"), (11, 4, 0));
            assert_eq!(near("w.vars[39] = 1"), (3, 0, 0x97));
            assert_eq!(near("w.vars[39] = 2 FAR = 0xDAC"), (3, 0, 0x96));
            assert_eq!(near("w.vars[39] = 2 w.vars[38] = 0x95"), (3, 0, 0x96));
        }

        /// Routine 4 (`FUN_0049d770`): clip 0 with two `Rnd`s for `Timer3`
        /// and one for sound 10, 10 more speed a tick, a third less while it
        /// is 0x200 off `Dest` and two thirds 0x400 off. Past a speed of 200
        /// part 10 knocks down a player within 0x5dc of the point 0x578
        /// along it for 20 life, 30 in hard mode, and bleeds for six ticks.
        #[test]
        fn the_charge_gains_speed_and_knocks_the_player_down() {
            let charge = |setup: &str, names: &[&str]| {
                second(&format!("w.r = {{ [0] = 1, 4, 1, 0 }} {setup}"), 1, names)
            };
            let start = "w.r[2] = 0 FLAGS = 2 w.vars[25] = 3 w.draws = { 0, 0, 1, 2, 1 }";
            let (lua, log) = charge(start, &["clip", "sound", "goto_dest"]);
            assert_eq!(
                log,
                ["clip(0,0,7)", "goto_dest(64)", "sound(10)", "goto_dest(64)"]
            );
            let state: (i64, i64, i64, i64, i64) = eval(
                &lua,
                "return w.r[2], w.timers[3], FLAGS, w.vars[25], SPEED[1]",
            );
            assert_eq!(state, (1, 0xCE, 0x40, 0, 10));
            let speed = |setup: &str| {
                let (lua, _) = charge(&format!("SPEED = {{ 300, 0, 30 }} {setup}"), &[]);
                eval::<(i64, i64)>(&lua, "return SPEED[1], SPEED[3]")
            };
            assert_eq!(speed(""), (310, 30));
            assert_eq!(speed("OFF = 0x200"), (210, 20));
            assert_eq!(speed("OFF = 0x400"), (110, 10));
            assert_eq!(speed("w.timers[2] = 0x40"), (110, 10));
            // The blow.
            let blow = "SPEED = { 191, 0, 0 } PART = { 0, 0, 0 }";
            let names = ["pl_life_down", "goto_player", "sound", "pl_hold"];
            let (lua, log) = charge(blow, &names);
            assert_eq!(
                log,
                [
                    "pl_life_down(20)",
                    "pl_hold()",
                    "goto_player(-128)",
                    "sound(7)",
                    "goto_player(-16)"
                ]
            );
            let state: (Vec<i64>, i64, i64, i64, i64) = eval(
                &lua,
                "return { PL_R[0], PL_R[1], PL_R[2] }, PL_CNT, FLAGS, w.timers[1], w.drawn",
            );
            assert_eq!(state, (vec![2, 3, 0], 0x80, 0x42, 5, 9));
            let (lua, log) = charge(&format!("{blow} w.hard = true PL_ANGLE = 0x800"), &names);
            assert_eq!(log[0], "pl_life_down(30)");
            assert_eq!(eval::<i64>(&lua, "return PL_R[1]"), 2);
            for miss in [
                "SPEED[1] = 190",
                "PL_CNT = 1",
                "w.timers[2] = 0x40",
                "PART[1] = 1500",
            ] {
                let (lua, _) = charge(&format!("{blow} {miss}"), &names);
                assert_eq!(eval::<i64>(&lua, "return PL_R[0]"), 1, "{miss}");
            }
        }

        /// The charge's end: within 0x1194 of the player `Timer2` takes
        /// 0x81, and the clip's end after the next starts the run with 90
        /// ticks before the next leap, or on a `Rnd` the hop back. A charge
        /// from a hit (`+0x21a`'s `0x200`) is slowed at once (`Timer2` 0xc0)
        /// and leaves 30 ticks before the lunge unless the player is below
        /// 30 life.
        #[test]
        fn the_charge_ends_near_the_player() {
            let charge = |setup: &str| {
                let (lua, _) = second(&format!("w.r = {{ [0] = 1, 4, 1, 0 }} {setup}"), 1, &[]);
                eval::<(Vec<i64>, i64, i64, i64, i64)>(
                    &lua,
                    "return { w.r[1], w.r[2] }, w.timers[2], w.vars[13] or 0, w.vars[6] or 0,
                            w.vars[2] or 0",
                )
            };
            assert_eq!(charge("FAR = 0x1194"), (vec![4, 1], 0, 0, 0, 0));
            assert_eq!(charge("FAR = 0x1193"), (vec![4, 1], 0x81, 0, 0, 0));
            let ends = "ENDS = true w.timers[2] =";
            assert_eq!(charge(&format!("{ends} 0x81")), (vec![4, 1], 0x80, 0, 0, 0));
            assert_eq!(
                charge(&format!("{ends} 0x80")),
                (vec![3, 0], 0x7F, 0x5A, 0, 0)
            );
            assert_eq!(
                charge(&format!("{ends} 0x80 w.draws = {{ 0, 0, 0, 0, 1 }}")),
                (vec![11, 0], 0x7F, 0x5A, 4, 0)
            );
            assert_eq!(charge("FLAGS = 0x200").1, 0xC0);
            assert_eq!(
                charge(&format!("{ends} 0xC0")),
                (vec![3, 0], 0xBF, 0x5A, 0, 0x1E)
            );
            assert_eq!(charge(&format!("{ends} 0xC0 PL_LIFE = 29")).4, 0);
        }

        /// Routine 5's start (`FUN_0049dd30`): clip 6 at 0x200 turning to the
        /// player, and at its frame 0x13 the leap: a sixteenth of the way to
        /// the place 0x5dc short of the player each tick, between 400 (on a
        /// `Rnd`) and 600, 300 more on a `Rnd` in four from the room's edge,
        /// and from a ledge a twenty-first of the way; `Spd_y` -900.
        #[test]
        fn the_pounce_leaps_at_a_place_short_of_the_player() {
            let (lua, log) = second(
                "w.r = { [0] = 1, 5, 0, 0 } FLAGS = 2 w.vars[18] = 7 w.draws = { 0, 0, 1 }",
                1,
                &["clip", "goto_player"],
            );
            assert_eq!(log, ["clip(6,0,7)", "goto_player(16)"]);
            let state: (i64, i64, i64, i64, i64) = eval(
                &lua,
                "return w.r[2], FLAGS, w.vars[18], JOINTS[1], w.timers[0]",
            );
            assert_eq!(state, (1, 4, 0, 0x200, 1), "`Timer0` counts its ticks");
            let leap = |setup: &str| {
                let off = "w.r = { [0] = 1, 5, 1, 0 } MOVE_CNT = 0x13";
                let (lua, log) = second(&format!("{off} {setup}"), 1, &["goto_point", "sound"]);
                let state: (Vec<i64>, i64, i64, i64) =
                    eval(&lua, "return SPEED, w.r[2], FLAGS, POS[1]");
                assert_eq!((state.1, state.2), (2, 0x84), "{setup}");
                assert_eq!(eval::<i64>(&lua, "return w.timers[0]"), 0, "from the leap");
                assert_eq!(state.0[0], state.3, "it moves the same tick");
                (state.0, log)
            };
            let far = "PLAYER = { 8000, 0, 0 }";
            let (speed, log) = leap(&format!("{far} w.draws = {{ 0, 0, 1 }}"));
            assert_eq!(speed, [593, -900, 0]);
            assert_eq!(log, ["goto_point(9500,0,32)", "sound(2)"]);
            let (speed, log) = leap(&format!("{far} w.draws = {{ 0, 0, 4 }}"));
            assert_eq!(speed, [893, -900, 0]);
            assert_eq!(log[0], "goto_point(9500,0,-64)");
            let near = "PLAYER = { 3000, 0, 0 }";
            assert_eq!(
                leap(&format!("{near} w.draws = {{ 0, 0, 1, 1 }}")).0[0],
                400
            );
            assert_eq!(
                leap(&format!("{near} w.draws = {{ 0, 0, 2, 1 }}")).0[0],
                281
            );
            assert_eq!(
                leap("PLAYER = { 20000, 0, 0 } w.draws = { 0, 0, 1 }").0[0],
                600
            );
            // Inside the room's middle there's no `Rnd` for the 300.
            let middle = "POS = { -10000, 0, -10000 } PLAYER = { -2000, 0, -10000 }";
            let (lua, _) = second(
                &format!("w.r = {{ [0] = 1, 5, 1, 0 }} MOVE_CNT = 0x13 {middle}"),
                1,
                &[],
            );
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return SPEED[1], w.drawn"),
                (593, 2)
            );
        }

        /// From a ledge the pounce goes a twenty-first of the way each tick,
        /// and a landing place in a wall gives way to the first free one of
        /// `WORD_0052a898` round the player.
        #[test]
        fn a_pounce_from_a_ledge_looks_for_a_free_place() {
            let leap = |setup: &str| {
                let off = "w.r = { [0] = 1, 5, 1, 0 } MOVE_CNT = 0x13 FLAGS = 0x20
                           POS = { 0, -3600, 0 } PLAYER = { 8000, 0, 0 } w.draws = { 0, 0, 1 }";
                let (lua, log) = second(&format!("{off} {setup}"), 1, &["goto_point"]);
                (eval::<i64>(&lua, "return SPEED[1]"), log)
            };
            assert_eq!(leap(""), (452, vec!["goto_point(9500,0,32)".to_string()]));
            let walled = "CALLS = 0
                function e:sca_ck_info(x, z, floor, mask, radius)
                    CALLS = CALLS + 1
                    return CALLS < 4 and 1 or 0, {}
                end";
            // The place itself, the player's own and the next are in a wall.
            assert_eq!(
                leap(walled),
                (415, vec!["goto_point(8700,-700,32)".to_string()])
            );
        }

        /// The pounce's blow: from the clip's frame 0x10, below 1500 up, a
        /// player within 0x5dc of the point 0x578 along part 10 loses 15
        /// life, 25 in hard mode, and is thrown (`Routine_1` 0 or 1); a
        /// falling pounce below 2000 up knocks down one within 2000 of the
        /// point 1000 along for 30, 45 in hard mode, or kills them.
        #[test]
        fn the_pounce_strikes_as_it_starts_and_as_it_falls() {
            let start = |setup: &str| {
                let on = "w.r = { [0] = 1, 5, 1, 0 } MOVE_CNT = 0x10 PART = { 0, 0, 0 }";
                let (lua, log) = second(&format!("{on} {setup}"), 1, &["pl_life_down", "sound"]);
                let state: (Vec<i64>, i64, i64, i64) = eval(
                    &lua,
                    "return { PL_R[0], PL_R[1] }, PL_CNT, w.timers[2], w.drawn",
                );
                (state, log)
            };
            let (state, log) = start("");
            assert_eq!(state, (vec![2, 1], 0x80, 5, 9));
            assert_eq!(log, ["pl_life_down(15)", "sound(7)"]);
            let (state, log) = start("w.hard = true PL_ANGLE = 0x800");
            assert_eq!((state.0, log[0].as_str()), (vec![2, 0], "pl_life_down(25)"));
            for miss in [
                "MOVE_CNT = 0xF",
                "POS = { 0, -1500, 0 }",
                "PL_CNT = 1",
                "PART[3] = 1500",
            ] {
                assert_eq!(start(miss).0.0, [1, 0], "{miss}");
            }
            let fall = |setup: &str| {
                let on = "w.r = { [0] = 1, 5, 4, 0 } FLAGS = 0x10 POS = { 0, -1500, 0 }
                          PART = { 0, 0, 0 }";
                let names = ["pl_life_down", "sound", "set_damage_cnt"];
                let (lua, log) = second(&format!("{on} {setup}"), 1, &names);
                let state: (Vec<i64>, i64, i64) =
                    eval(&lua, "return { PL_R[0], PL_R[1] }, FLAGS, w.timers[2]");
                (state, log)
            };
            let (state, log) = fall("");
            assert_eq!(state, (vec![2, 3], 0x12, 5));
            assert_eq!(log, ["pl_life_down(30)", "sound(7)"]);
            let (state, log) = fall("DOWN = 2 w.hard = true");
            assert_eq!(state.0, [3, 0]);
            assert_eq!(log, ["pl_life_down(45)", "set_damage_cnt(128)", "sound(7)"]);
            let rising = "FLAGS = 0 SPEED = { 0, -300, 0 } POS = { 0, -1000, 0 }";
            assert_eq!(fall(rising).0.0, [1, 0], "not before it falls");
            assert_eq!(fall("POS = { 0, -2200, 0 }").0.0, [1, 0]);
            assert_eq!(fall("PART[1] = 2000").0.0, [1, 0]);
        }

        /// The pounce's flight: `Spd_y` gains 0x78 less a fall that grows by
        /// 2 a tick; past the top it takes clip 14; the tick that passes
        /// `Ground` lands (routine 6); and a wall met above 3200 with the
        /// player not ahead is clung to (routine 7), along the way nearer
        /// its facing.
        #[test]
        fn the_pounce_falls_lands_or_clings_to_a_wall() {
            let flight = |setup: &str, ticks: usize| {
                let (lua, log) = second(
                    &format!("w.r = {{ [0] = 1, 5, 2, 0 }} {setup}"),
                    ticks,
                    &["clip", "sca_ck_em"],
                );
                let state: (Vec<i64>, Vec<i64>, Vec<i64>, i64) =
                    eval(&lua, "return { w.r[1], w.r[2] }, POS, SPEED, FLAGS");
                (state, log)
            };
            let up = "SPEED = { 500, -900, 0 }";
            let (state, log) = flight(up, 2);
            assert_eq!(
                state,
                (vec![5, 2], vec![1000, -1680, 0], vec![500, -662, 0], 0)
            );
            assert!(log.is_empty());
            let (state, log) = flight(&format!("{up} ENDS = true"), 2);
            assert_eq!(state.0, [5, 4]);
            assert_eq!(log, ["clip(13,0,15)", "sca_ck_em(1024)"]);
            let top = "w.r[2] = 4 POS = { 0, -2000, 0 } SPEED = { 500, -100, 0 }";
            let (state, log) = flight(top, 1);
            assert_eq!(
                state,
                (vec![5, 4], vec![500, -2100, 0], vec![500, 20, 0], 0x10)
            );
            assert_eq!(log, ["clip(14,0,15)", "sca_ck_em(1024)"]);
            let (state, _) = flight("w.r[2] = 4 POS = { 0, -5, 0 } SPEED = { 500, 10, 0 }", 1);
            assert_eq!(state.0, [6, 0]);
            assert_eq!((state.1[1], state.2[1]), (0, 0));
            let wall = "w.r[2] = 4 POS = { 0, -3300, 0 } RECORDS = { 7 } OFF = 0x40 SIDE = 2";
            let (lua, _) = second(&format!("w.r = {{ [0] = 1, 5, 2, 0 }} {wall}"), 1, &[]);
            let state: (Vec<i64>, i64, i64, i64) = eval(
                &lua,
                "return { w.r[1], w.r[2] }, FLAGS & 8, w.vars[19], w.vars[22]",
            );
            assert_eq!(state, (vec![7, 0], 8, 0xC00, 2));
            for free in ["OFF = 0", "POS[2] = -3200", "FLAGS = 8", "RECORDS = {}"] {
                assert_eq!(flight(&format!("{wall} {free}"), 1).0.0, [5, 4], "{free}");
            }
            // An odd side's wall runs along x, the way it faces.
            let (lua, _) = second(
                &format!("w.r = {{ [0] = 1, 5, 2, 0 }} {wall} SIDE = 1 ANGLE = 0x700"),
                1,
                &[],
            );
            assert_eq!(eval::<i64>(&lua, "return w.vars[19]"), 0x800);
        }

        /// Routine 6 (`FUN_0049e4f0`): clip 15 from its frame 2 at 0x400
        /// with `+0x21a` back to its bits 0, 1 and 6; on a ledge (`Ground`
        /// -3600) it takes `0x20`, a box 500 wide and sound 4. Then the run
        /// with 90 ticks before the next leap, or routine 10 on a `Rnd` in
        /// four after a blow that struck.
        #[test]
        fn the_landing_ends_in_the_run() {
            let land = "w.r = { [0] = 1, 6, 0, 0 } FLAGS = 0x9E BOX = { -1500, 1350, 1500, 1350 }";
            let (lua, log) = second(land, 1, &["clip", "sound", "set_body_box"]);
            assert_eq!(log, ["clip(15,2,3)", "sound(3)"]);
            let state: (i64, i64, i64) = eval(&lua, "return w.r[2], FLAGS, JOINTS[1]");
            assert_eq!(state, (1, 2, 0x400));
            let (lua, log) = second(
                &format!("{land} GROUND = -3600"),
                1,
                &["sound", "set_body_box"],
            );
            assert_eq!(log, ["set_body_box(-1500,500,1500,500)", "sound(4)"]);
            assert_eq!(eval::<i64>(&lua, "return FLAGS"), 0x22);
            let end = |setup: &str| {
                let (lua, _) = second(&format!("{land} ENDS = true FAR = 5000 {setup}"), 2, &[]);
                eval::<(Vec<i64>, i64)>(&lua, "return { w.r[1], w.r[2] }, w.vars[13]")
            };
            assert_eq!(end("w.draws = { 0, 0, 0, 0, 1 }"), (vec![3, 0], 0x5A));
            assert_eq!(end("w.draws = { 0, 0, 0, 0, 4 }"), (vec![10, 0], 0x5A));
            // A blow that didn't strike draws nothing.
            let (lua, _) = second(&format!("{land} FLAGS = 0x9C ENDS = true"), 2, &[]);
            assert_eq!(eval::<(i64, i64)>(&lua, "return w.r[1], w.drawn"), (3, 4));
        }

        /// Routine 7 (`FUN_0049e5d0`): clip 7, or clip 16 when the wall's
        /// side turns it the other way, sliding along the wall from a speed
        /// of 400 down by 0x28 a tick for 15 frames, down it by a `Rnd` from
        /// frame 14 to 21, then turning to the player on its side and
        /// gaining 100 a tick until the clip ends and it springs off.
        #[test]
        fn it_slides_along_a_wall_and_springs_off() {
            let wall = |setup: &str, names: &[&str]| {
                second(&format!("w.r = {{ [0] = 1, 7, 1, 0 }} {setup}"), 1, names)
            };
            let start = "w.r[2] = 0 w.vars[19] = 0xC00 SPEED = { 50, -300, 9 } FLOOR = 2";
            let (lua, log) = wall(start, &["clip", "goto_angle", "add_speed_xz"]);
            assert_eq!(
                log,
                [
                    "clip(7,0,15)",
                    "clip(16,0,15)",
                    "goto_angle(3072,128)",
                    "add_speed_xz()"
                ]
            );
            let state: (i64, i64, Vec<i64>, i64) =
                eval(&lua, "return w.r[2], w.timers[3], SPEED, FLOOR");
            assert_eq!(state, (1, 1, vec![360, -300, 0], 0));
            let (lua, log) = wall(&format!("{start} w.vars[22] = 1"), &["clip"]);
            assert_eq!(log, ["clip(7,0,15)"]);
            assert_eq!(eval::<i64>(&lua, "return w.timers[3]"), 0);
            let slide = "MOVE_CNT = 0xE SPEED = { 30, 0, 0 } w.draws = { 0, 0, 0x85 }";
            let (lua, log) = wall(slide, &["goto_angle"]);
            assert_eq!(log.len(), 1);
            assert_eq!(eval::<(i64, i64)>(&lua, "return SPEED[1], POS[2]"), (0, 25));
            let (lua, log) = wall("MOVE_CNT = 0xF w.draws = { 0, 0, 0x85 }", &["goto_angle"]);
            assert!(log.is_empty());
            assert_eq!(eval::<i64>(&lua, "return POS[2]"), 25);
            let turn = |setup: &str| {
                let (lua, _) = wall(&format!("MOVE_CNT = 0x16 OFF = 0x80 {setup}"), &[]);
                eval::<(i64, i64, i64)>(&lua, "return ANGLE, SPEED[1], POS[2]")
            };
            assert_eq!(turn(""), (0, 100, 0));
            assert_eq!(turn("w.timers[3] = 1"), (0x80, 100, 0));
            assert_eq!(turn("SIGN = -1"), (0xF80, 100, 0));
            assert_eq!(turn("SIGN = -1 w.timers[3] = 1"), (0, 100, 0));
            let (lua, log) = wall("ENDS = true FLAGS = 0x18 SPEED = { 47, -5, 9 }", &["clip"]);
            assert_eq!(log, ["clip(14,0,3)"]);
            let state: (i64, i64, Vec<i64>) = eval(&lua, "return w.r[2], FLAGS, SPEED");
            assert_eq!(state, (2, 8, vec![7, 100, 9]));
        }

        /// The fall from the wall (`Routine_2` 2): below 1500 up it knocks
        /// down a player within 2000 of the point 1000 along part 10 for 30
        /// life, 45 in hard mode, with sound 6, and it lands in routine 6.
        #[test]
        fn the_spring_off_the_wall_knocks_the_player_down() {
            let fall = |setup: &str| {
                let on = "w.r = { [0] = 1, 7, 2, 0 } SPEED = { 0, 100, 0 } PART = { 0, 0, 0 }";
                let names = ["pl_life_down", "sound", "sca_ck_em"];
                let (lua, log) = second(&format!("{on} {setup}"), 1, &names);
                let state: (Vec<i64>, Vec<i64>, i64, i64) = eval(
                    &lua,
                    "return { w.r[1], w.r[2] }, { PL_R[0], PL_R[1] }, FLAGS, w.timers[2]",
                );
                (state, log)
            };
            let (state, log) = fall("POS = { 0, -1599, 0 }");
            assert_eq!(state, (vec![7, 2], vec![2, 3], 2, 5));
            assert_eq!(log, ["sca_ck_em(1024)", "pl_life_down(30)", "sound(6)"]);
            assert_eq!(fall("POS = { 0, -1600, 0 }").0.1, [1, 0]);
            let (state, _) = fall("POS = { 0, -50, 0 }");
            assert_eq!((state.0, state.1), (vec![6, 0], vec![2, 3]));
        }

        /// Routines 9 and 10 (`FUN_0049ebf0`, `FUN_0049ec50`): clips 10 and
        /// 0x12, then the run; routine 10 again over a dead player.
        #[test]
        fn it_stands_a_clip_and_runs_on() {
            let stand = |setup: &str| {
                let (lua, log) = second(&format!("{setup} FAR = 5000"), 2, &["clip"]);
                (eval::<(i64, i64)>(&lua, "return w.r[1], w.r[2]"), log)
            };
            let (state, log) = stand("w.r = { [0] = 1, 9, 0, 0 }");
            assert_eq!((state, log), ((9, 1), vec!["clip(10,0,15)".to_string()]));
            let (state, log) = stand("w.r = { [0] = 1, 10, 0, 0 }");
            assert_eq!((state, log), ((10, 1), vec!["clip(18,0,15)".to_string()]));
            assert_eq!(
                stand("w.r = { [0] = 1, 9, 1, 0 } ENDS = true").1,
                ["clip(5,0,15)"]
            );
            let over = "w.r = { [0] = 1, 10, 1, 0 } ENDS = true PL_LIFE = -1";
            assert_eq!(stand(over), ((10, 0), vec!["clip(18,0,15)".to_string()]));
        }

        /// Routine 11's start (`FUN_0049ecd0`): clip 0x13, and at its frame
        /// 0x12 the hop at 0x226 a tick with `Spd_y` -400, by `+0x226`: 1 to
        /// one side of the player's line, 2 square to it, 3 away to one
        /// side, 4 straight away. `Timer0` and `Timer1` take a fifth of the
        /// speed, toward 0, to slow the landing by.
        #[test]
        fn the_hop_goes_by_the_leap_it_was_given() {
            let (lua, log) = second("w.r = { [0] = 1, 11, 0, 0 } w.vars[34] = 9", 1, &["clip"]);
            assert_eq!(log, ["clip(19,0,15)"]);
            let state: (i64, i64, i64) = eval(&lua, "return w.r[2], FLAGS, w.vars[34]");
            assert_eq!(state, (1, 4, 0));
            let hop = |leap: i64, draws: &str| {
                let off = "w.r = { [0] = 1, 11, 1, 0 } MOVE_CNT = 0x12 DIR_PL = 0x100
                           function e:rot_apply(ax, ay, az, x, y, z) TURN = ay return x, y, z end";
                let (lua, log) = second(
                    &format!("{off} w.vars[6] = {leap} w.draws = {{ 0, 0, {draws} }}"),
                    1,
                    &["sound", "goto_dest"],
                );
                assert_eq!(log, ["sound(2)", "goto_dest(128)"]);
                let state: (Vec<i64>, i64, i64, i64, i64) = eval(
                    &lua,
                    "return SPEED, w.r[2], FLAGS, w.timers[0], w.timers[1]",
                );
                assert_eq!(state, (vec![0x226, -400, 0], 2, 0x80, -110, 0));
                eval::<i64>(&lua, "return TURN")
            };
            assert_eq!(hop(1, "0, 0"), 0x300);
            assert_eq!(hop(1, "1, 2"), -0x100);
            assert_eq!(hop(2, "0, 0"), 0x500);
            assert_eq!(hop(2, "0, 1"), -0x300);
            assert_eq!(hop(3, "0, 0"), 0xB00);
            assert_eq!(hop(3, "0, 1"), 0x700);
            assert_eq!(hop(4, ""), 0x900);
            // The fifths are C's, toward 0: -229 and -501 give 45 and 100.
            let (lua, _) = second(
                "w.r = { [0] = 1, 11, 1, 0 } MOVE_CNT = 0x12 w.vars[6] = 4
                 function e:rot_apply(ax, ay, az, x, y, z) return -229, 0, -501 end",
                1,
                &[],
            );
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.timers[0], w.timers[1]"),
                (45, 100)
            );
        }

        /// The hop down from a ledge (`+0x226` 5): to one of the three
        /// points round the platform past the one nearest the player
        /// (`Timer3`, by a `Rnd`), a fifth of the way each tick with `Spd_y`
        /// -600.
        #[test]
        fn the_hop_from_a_ledge_goes_round_the_platform() {
            let hop = |draw: i64| {
                let off = "w.r = { [0] = 1, 11, 1, 0 } MOVE_CNT = 0x12 w.vars[6] = 5
                           PLAYER = { -5100, 0, -7200 }";
                let (lua, _) = second(&format!("{off} w.draws = {{ 0, 0, {draw} }}"), 1, &[]);
                eval::<(i64, Vec<i64>)>(&lua, "return w.timers[3], SPEED")
            };
            // Point 14 is the player's: three on is 9, at -13900, -16200.
            assert_eq!(hop(0), (9, vec![4269, -600, 0]));
            assert_eq!(hop(1), (10, vec![5790, -600, 0]));
            assert_eq!(hop(5), (11, vec![5402, -600, 0]));
        }

        /// The hop's flight and landing: `Spd_y` gains 0x8c less the fall;
        /// the tick that passes `Ground` lands on clip 0x14 from its frame
        /// 6, and the speed runs down by `Timer0` and `Timer1` a tick until
        /// it would turn. The clip's end starts the run with 60 ticks before
        /// a hit sends it leaping again, or the charge after the hop down.
        #[test]
        fn the_hop_lands_and_slows() {
            let fly = |setup: &str| {
                let on = "w.r = { [0] = 1, 11, 2, 0 }";
                let names = ["clip", "sound", "goto_player", "sca_ck_em"];
                let (lua, log) = second(&format!("{on} {setup}"), 1, &names);
                let state: (i64, Vec<i64>, Vec<i64>, i64, i64) =
                    eval(&lua, "return w.r[2], POS, SPEED, FLAGS, FLOOR");
                (state, log)
            };
            let (state, log) =
                fly("SPEED = { 100, -400, 0 } POS = { 0, -100, 0 } FLAGS = 0xA4 FLOOR = 2");
            assert_eq!(state, (2, vec![100, -500, 0], vec![100, -260, 0], 0x84, 0));
            assert_eq!(log, ["goto_player(256)", "sca_ck_em(1024)"]);
            let (state, log) = fly("SPEED = { 100, 50, 0 } POS = { 0, -10, 0 } FLAGS = 0xA4");
            assert_eq!(state, (4, vec![100, 0, 0], vec![100, 0, 0], 0, 0));
            assert_eq!(log[2..], ["clip(20,6,8)", "sound(3)"]);
            // Back on the ledge it keeps `0x20` and the ledge's floor.
            let ledge = "SPEED = { 0, 50, 0 } POS = { 0, -3610, 0 } FLAGS = 0xA4 GROUND = -3600
                         UNDER = { -3600, 0 } FLOOR = 2";
            let (state, log) = fly(ledge);
            assert_eq!((state.0, state.1[1], state.3, state.4), (4, -3600, 0x20, 2));
            assert_eq!(log[3], "sound(4)");
            // Struck by what is over it, a record's or an object's box, it
            // goes by the lowest top past it instead.
            let struck = |under: &str| fly(&format!("{ledge} UNDER = {under}")).0;
            assert_eq!(struck("{ -3600, 0, true }").4, 0);
            assert_eq!(struck("{ 0, -3600, true }").4, 2);
            let slow = |setup: &str| {
                let on = "w.r = { [0] = 1, 11, 4, 0 } FAR = 5000";
                let (lua, _) = second(&format!("{on} {setup}"), 1, &[]);
                eval::<(Vec<i64>, Vec<i64>, i64, i64)>(
                    &lua,
                    "return { w.r[1], w.r[2] }, SPEED, w.vars[14] or 0, POS[3]",
                )
            };
            let run_down = "SPEED = { -229, 0, -501 } w.timers[0] = 45 w.timers[1] = 100";
            assert_eq!(slow(run_down), (vec![11, 4], vec![-184, 0, -401], 0, -401));
            let spent = "SPEED = { -40, 0, 90 } w.timers[0] = 45 w.timers[1] = -100";
            assert_eq!(slow(spent).1, [0, 0, 0]);
            let ends = format!("{run_down} ENDS = true w.vars[2] = 9");
            assert_eq!(slow(&ends).0, [3, 0]);
            let (lua, _) = second(
                &format!("w.r = {{ [0] = 1, 11, 4, 0 }} FAR = 5000 {ends}"),
                1,
                &[],
            );
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.vars[14], w.vars[2]"),
                (0x3C, 0)
            );
            assert_eq!(slow(&format!("{ends} w.vars[6] = 5")).0, [4, 0]);
        }

        /// Routine 12 (`FUN_0049f1b0`): clips 0x15 and 0x16 over a player it
        /// has down, 31 ticks on the second, then the pounce from the
        /// clip's frame 8 (routine 5, `Routine_2` 1), or the hop back from
        /// one more than 0x400 off its way.
        #[test]
        fn it_rears_over_a_player_who_is_down() {
            let rear = |setup: &str, ticks: usize| {
                let names = ["clip", "sound", "goto_player"];
                let (lua, log) = second(
                    &format!("w.r = {{ [0] = 1, 12, 0, 0 }} {setup}"),
                    ticks,
                    &names,
                );
                let state: (Vec<i64>, i64, i64, i64) = eval(
                    &lua,
                    "return { w.r[1], w.r[2] }, w.timers[0], FLAGS, w.vars[6] or 0",
                );
                (state, log)
            };
            let (state, log) = rear("FLAGS = 2", 1);
            assert_eq!((state.0, state.2), (vec![12, 1], 0));
            assert_eq!(log, ["clip(21,0,15)"]);
            let (state, log) = rear("w.r[2] = 1 ENDS = true", 1);
            assert_eq!((state.0, state.1), (vec![12, 2], 0x1E));
            assert_eq!(log, ["clip(22,0,15)"]);
            assert_eq!(rear("w.r[2] = 2 w.timers[0] = 1", 1).0.0, [12, 2]);
            let (state, _) = rear("w.r[2] = 2 w.timers[0] = 0", 1);
            assert_eq!((state.0, state.1), (vec![12, 3], 0xFFFF));
            let (state, _) = rear("w.r[2] = 2 w.timers[0] = 0 OFF = 0x400", 1);
            assert_eq!((state.0, state.3), (vec![11, 0], 4));
            let (state, log) = rear("w.r[2] = 3 w.vars[34] = 9 w.timers[2] = 5", 1);
            assert_eq!((state.0, state.2), (vec![5, 1], 0x80));
            assert_eq!(log, ["clip(6,8,7)", "goto_player(16)", "sound(2)"]);
        }

        /// Routine 14 (`FUN_0049f4d0`): clip 0x1a, whose hit frames turn it
        /// to the player and knock down one within 0x5dc of the point 0x578
        /// along part 10 for 20 life, 30 in hard mode, to the side they face
        /// (the other with `Timer2` set), or kill them. Then the run, with
        /// 15 ticks before the next lunge; after a blow 15 to 30 by a `Rnd`,
        /// 90 before the next leap, and on a second `Rnd` within 0xe10 with
        /// more than one bite to come the hop away to a side.
        #[test]
        fn the_lunge_knocks_the_player_down() {
            let lunge = |setup: &str| {
                let on = "w.r = { [0] = 1, 14, 1, 0 } NOW_SEQ = 0x10000 PART = { 0, 0, 0 }";
                let names = ["pl_life_down", "sound", "goto_player", "clip"];
                let (lua, log) = second(&format!("{on} {setup}"), 1, &names);
                let state: (Vec<i64>, i64, i64, i64) = eval(
                    &lua,
                    "return { PL_R[0], PL_R[1] }, w.timers[3], w.timers[0], w.drawn",
                );
                (state, log)
            };
            let (state, log) = lunge("");
            assert_eq!(state, (vec![2, 2], 5, 0, 9));
            assert_eq!(log, ["goto_player(16)", "pl_life_down(20)", "sound(6)"]);
            assert_eq!(lunge("PL_ANGLE = 0x800").0.0, [2, 3]);
            assert_eq!(lunge("w.timers[2] = 0xFF").0, (vec![2, 3], 5, 0xFFFF, 9));
            let (state, log) = lunge("w.hard = true DOWN = 2");
            assert_eq!((state.0, log[1].as_str()), (vec![3, 0], "pl_life_down(30)"));
            assert_eq!(lunge("NOW_SEQ = 0").0.0, [1, 0]);
            assert_eq!(lunge("PART[1] = 1500").0.0, [1, 0]);
            assert_eq!(lunge("w.r[2] = 0 NOW_SEQ = 0").1, ["clip(26,0,15)"]);
            let end = |setup: &str| {
                let on = "w.r = { [0] = 1, 14, 1, 0 } ENDS = true FAR = 5000";
                let (lua, _) = second(&format!("{on} {setup}"), 1, &[]);
                eval::<(i64, i64, i64, i64)>(
                    &lua,
                    "return w.r[1], w.vars[2], w.vars[13] or 0, w.vars[6] or 0",
                )
            };
            assert_eq!(end(""), (3, 0xF, 0, 0));
            assert_eq!(
                end("FLAGS = 2 w.draws = { 0, 0, 0x17 }"),
                (3, 0x16, 0x5A, 0)
            );
            let away = "FLAGS = 2 FAR = 0xE0F w.vars[39] = 2 w.vars[21] = 9";
            assert_eq!(
                end(&format!("{away} w.draws = {{ 0, 0, 0, 1, 1 }}")),
                (11, 0xF, 0x5A, 4)
            );
            assert_eq!(end(&format!("{away} w.draws = {{ 0, 0, 0, 1, 0 }}")).3, 3);
            assert_eq!(end(&format!("{away} w.draws = {{ 0, 0, 0, 0 }}")).0, 3);
            assert_eq!(
                end(&format!("{away} w.vars[39] = 1 w.draws = {{ 0, 0, 0, 1 }}")).0,
                3
            );
        }

        /// Routine 15's start (`FUN_0049f830`): clip 0x1b, a half turn's
        /// worth toward the player, and the player held (their routine 5)
        /// from its base, facing it, for 70 life or all but 100 of a life
        /// above 170; one it kills dies in its jaws (their routine 6 with
        /// `Routine_1` 2). Neither takes a shot (`Be_flg`'s `0x1000`).
        #[test]
        fn the_bite_takes_the_player_in_its_jaws() {
            let bite = |setup: &str| {
                let on = "w.r = { [0] = 1, 15, 0, 0 } ANGLE = 0x300";
                let names = [
                    "clip",
                    "goto_player",
                    "pl_",
                    "null_pos_set",
                    "set_damage_cnt",
                ];
                let (lua, log) = second(&format!("{on} {setup}"), 1, &names);
                let state: (Vec<i64>, i64, i64, i64, i64) = eval(
                    &lua,
                    "return { PL_R[0], PL_R[1] }, PL_CNT, w.be, w.timers[3], JOINTS[1]",
                );
                (state, log)
            };
            let (state, log) = bite("PL_LIFE = 200");
            assert_eq!(state, (vec![5, 0], 0x80, 0x1000, 0, 0x200));
            assert_eq!(
                log,
                [
                    "clip(27,0,7)",
                    "goto_player(2048)",
                    "pl_hold()",
                    "pl_set_base()",
                    "pl_life_down(100)",
                    "pl_set_sub1()",
                    "set_damage_cnt(128)",
                    "pl_or_be_flg(4096)",
                    "pl_set_timer(1,2816)",
                    "pl_follow_base()",
                    "null_pos_set(0)"
                ]
            );
            // Each later tick takes G4's base again, where a wall has pushed it.
            let (_, log) = bite("w.r[2] = 1");
            assert_eq!(log, ["pl_follow_base()", "null_pos_set(0)"]);
            assert_eq!(bite("PL_LIFE = 171").1[4], "pl_life_down(71)");
            assert_eq!(bite("PL_LIFE = 170").1[4], "pl_life_down(70)");
            assert_eq!(bite("PL_LIFE = 20").1[4], "pl_life_down(70)");
            let (state, log) = bite("PL_LIFE = 20 DOWN = 2");
            assert_eq!((state.0, state.3), (vec![6, 2], 1));
            assert_eq!(log[5], "set_damage_cnt(128)");
        }

        /// The bite's blood and its end: two splashes at the clip's frame 8
        /// and two with six `Rnd`s every tick after it, four `Rnd`s more at
        /// frame 0x1e of a kill. The clip's end starts the run with 150
        /// ticks before the next lunge, leap or bite, or 250 after a kill.
        #[test]
        fn the_bite_bleeds_and_ends_in_the_run() {
            let bleed = |setup: &str| {
                let on = "w.r = { [0] = 1, 15, 1, 0 }";
                let (lua, log) = second(&format!("{on} {setup}"), 1, &["effect"]);
                (log, eval::<i64>(&lua, "return w.drawn"))
            };
            assert_eq!(bleed("MOVE_CNT = 7"), (vec![], 2));
            let (log, drawn) = bleed("MOVE_CNT = 8");
            assert_eq!(
                (log, drawn),
                (
                    vec![
                        "effect(0,0,7096,0,10,1900,256,0)".to_string(),
                        "effect(0,1,8096,0,10,2000,0,0)".to_string()
                    ],
                    2
                )
            );
            let (log, drawn) = bleed("MOVE_CNT = 9 w.draws = { 0, 0, 1, 2, 3, 4, 5, 6 }");
            assert_eq!(
                (log, drawn),
                (
                    vec![
                        "effect(0,0,2104,0,10,2154,252,250)".to_string(),
                        "effect(0,1,2108,0,10,2246,252,250)".to_string()
                    ],
                    8
                )
            );
            assert_eq!(bleed("MOVE_CNT = 0x1E").1, 8);
            let (log, drawn) = bleed("MOVE_CNT = 0x1E w.timers[3] = 1");
            assert_eq!((log.len(), drawn), (3, 12));
            assert_eq!(log[0], "effect(0,0,8096,0,10,2156,256,256)");
            let end = |setup: &str| {
                let on = "w.r = { [0] = 1, 15, 1, 0 } ENDS = true w.be = 0x1004 FAR = 5000";
                let (lua, log) = second(&format!("{on} {setup}"), 1, &["set_damage_cnt"]);
                assert_eq!(log, ["set_damage_cnt(0)"]);
                eval::<(Vec<i64>, Vec<i64>, i64)>(
                    &lua,
                    "return { w.r[1], w.r[2] }, { w.vars[2], w.vars[13], w.vars[21] }, w.be",
                )
            };
            assert_eq!(end(""), (vec![3, 0], vec![0x96, 0x96, 0x96], 4));
            assert_eq!(end("w.timers[3] = 1").1, [0xFA, 0xFA, 0x96]);
        }

        /// Routines 16 and 17's start (`FUN_0049fbd0`): a `Rnd` picks one of
        /// the leap points it faces for `Timer2`; clip 6 at 0x200 turning to
        /// it, and at the clip's frame 0x13 the leap, `Spd_y` -1100 with 18
        /// ticks to arrive from the floor, -800 with 16 from a ledge, its
        /// speed set each tick from what is left of the way.
        #[test]
        fn the_leap_to_a_ledge_arrives_on_time() {
            let start = "w.r = { [0] = 1, 16, 0, 0 } FACED_Z = -18000 FLAGS = 2 w.vars[39] = 0x305
                         w.vars[18] = 7 w.draws = { 0, 0, 1 }";
            let (lua, log) = second(start, 1, &["clip", "goto_point"]);
            assert_eq!(log, ["clip(6,0,7)", "goto_point(-9000,-14500,16)"]);
            let state: (i64, i64, i64, i64, i64, i64) = eval(
                &lua,
                "return w.r[2], w.timers[2], FLAGS, w.vars[39], w.vars[18], w.timers[0]",
            );
            assert_eq!(state, (1, 5, 0, 5, 0, 1));
            let off = |routine: i64, z: i64| {
                let on = format!(
                    "w.r = {{ [0] = 1, {routine}, 1, 0 }} MOVE_CNT = 0x13 w.timers[2] = 5
                     w.timers[0] = 9 SPEED = {{ 7, 0, 3 }} POS = {{ -9000, 0, {z} }}"
                );
                let (lua, log) = second(&on, 1, &["goto_point", "sound"]);
                assert_eq!(
                    log,
                    [
                        "goto_point(-9000,-14500,16)",
                        "goto_point(-9000,-14500,32)",
                        "sound(2)"
                    ]
                );
                eval::<(Vec<i64>, i64, i64, i64, i64, i64)>(
                    &lua,
                    "return SPEED, w.r[2], FLAGS, w.timers[3], w.timers[0], POS[1]",
                )
            };
            assert_eq!(
                off(16, -12700),
                (vec![100, -1100, 0], 2, 0x84, 0x11, 0, -8900)
            );
            assert_eq!(
                off(17, -12900),
                (vec![100, -800, 0], 2, 0x84, 0xF, 0, -8900)
            );
        }

        /// The leap's flight: the fall as the pounce's, turning to its point
        /// and then to the player; over 3800 up it is on the ledges' floor
        /// (`nFloor` 2), under 3600 the ground's; and the tick that passes
        /// `Ground` lands (routine 6), on a ledge with `+0x21a`'s `0x20`.
        #[test]
        fn the_leap_lands_on_the_ledge() {
            let fly = |setup: &str| {
                let on = "w.r = { [0] = 1, 16, 4, 0 } w.timers[2] = 5 FLOOR = 1";
                let names = ["clip", "goto_p", "sca_ck_em"];
                let (lua, log) = second(&format!("{on} {setup}"), 1, &names);
                let state: (Vec<i64>, i64, i64, i64, i64) = eval(
                    &lua,
                    "return { w.r[1], w.r[2] }, POS[2], SPEED[2], FLAGS, FLOOR",
                );
                (state, log)
            };
            let (state, log) = fly("w.r[2] = 2 SPEED = { 0, -1100, 0 } ENDS = true");
            assert_eq!(state, (vec![16, 3], -1100, -980, 0, 1));
            assert_eq!(log, ["goto_point(-9000,-14500,64)"]);
            let (state, log) = fly("w.r[2] = 3 POS = { 0, -3900, 0 } SPEED = { 0, -100, 0 }");
            assert_eq!(state, (vec![16, 4], -4000, 20, 0x10, 2));
            assert_eq!(
                log,
                [
                    "clip(13,0,15)",
                    "goto_player(32)",
                    "clip(14,0,15)",
                    "sca_ck_em(1024)"
                ]
            );
            let (_, log) = fly("FLAGS = 0x10 POS = { 0, -3700, 0 }");
            assert_eq!(
                log,
                ["goto_player(32)", "goto_player(32)", "sca_ck_em(1024)"]
            );
            let land = "FLAGS = 0x94 POS = { 0, -3590, 0 } SPEED = { 0, 20, 0 }";
            let (state, _) = fly(&format!("{land} GROUND = -3600"));
            assert_eq!(state, (vec![6, 0], -3600, 0, 0xB4, 1));
            let (state, _) = fly("FLAGS = 0x94 POS = { 0, -10, 0 } SPEED = { 0, 20, 0 }");
            assert_eq!(state, (vec![6, 0], 0, 0, 0x94, 0));
        }

        /// `Routine_0` 3's start (`FUN_004a1a20`, `Routine_2` 0): the dead
        /// flag, the hit's blood for its weapon (six `Rnd`s and sound 13),
        /// `Sce_free0`'s bit 2, clip 0x11, `Damage_cnt`'s `0x80`, the neck's
        /// 2, `Be_flg`'s 2 and `+0x21a`'s `0x40` and `0x1000`; the clip's
        /// first frame plays on the same tick.
        #[test]
        fn the_last_hit_starts_the_death() {
            let names = [
                "set_died",
                "sound",
                "clip",
                "set_damage_cnt",
                "set_neck_flags",
            ];
            let (lua, log) = second("w.r = { [0] = 3, 7, 0, 0 } w.life = -20", 1, &names);
            assert_eq!(
                log,
                [
                    "set_died()",
                    "sound(13)",
                    "clip(17,0,7)",
                    "set_damage_cnt(128)",
                    "set_neck_flags(2)"
                ]
            );
            let state: (Vec<i64>, i64, i64, i64, i64, i64, i64) = eval(
                &lua,
                "return { w.r[0], w.r[1], w.r[2] }, FREE, FLAGS, w.be, w.vars[40], w.drawn, JOINTS[1]",
            );
            assert_eq!(state, (vec![3, 7, 1], 4, 0x1040, 2, 0x1000, 8, 0x200));
            // The magnums start the spurt, as on any hit.
            let (lua, _) = second("w.r = { [0] = 3, 6, 0, 0 } w.life = -20", 1, &[]);
            assert_ne!(eval::<i64>(&lua, "return w.vars[3] or 0"), 0);
            // The knife's is silent, and the scene's bits that are up stay up.
            let (lua, log) = second("w.r = { [0] = 3, 1, 0, 0 } FREE = 0x18", 1, &["sound"]);
            assert!(log.is_empty(), "{log:?}");
            assert_eq!(eval::<i64>(&lua, "return FREE"), 0x1C);
        }

        /// A leap under way (`+0x21a`'s `0x80`) is played out first: the
        /// death hands back to the routine the hit broke into with `0x100`
        /// up, and the move starts the death again once the leap is over.
        #[test]
        fn the_death_waits_for_a_leap_to_land() {
            let leaping = "w.r = { [0] = 3, 7, 0, 0 } FLAGS = 0x80 LAST_R = { 1, 9, 1, 0 }";
            let (lua, log) = second(leaping, 1, &["set_died", "clip", "sound"]);
            assert_eq!(log, ["set_died()", "sound(13)"]);
            let state: (Vec<i64>, i64, i64) =
                eval(&lua, "return { w.r[0], w.r[1], w.r[2] }, FREE, FLAGS");
            assert_eq!(state, (vec![1, 9, 1], 0, 0x1C0));
            // Still in the air, the move goes on.
            let (lua, _) = second("w.r = { [0] = 1, 9, 1, 0 } FLAGS = 0x180", 1, &[]);
            assert_eq!(eval::<i64>(&lua, "return w.r[0]"), 1);
            // Landed, it dies: the death's start runs on the next tick, as weapon 0's.
            let landed = "w.r = { [0] = 1, 9, 1, 0 } FLAGS = 0x100";
            let (lua, _) = second(landed, 1, &[]);
            let state: Vec<i64> = eval(&lua, "return { w.r[0], w.r[1], w.r[2], FREE }");
            assert_eq!(state, [3, 0, 0, 0]);
            let (lua, log) = second(landed, 2, &["set_died", "clip(17"]);
            assert_eq!(log, ["set_died()", "clip(17,0,7)"]);
            let state: Vec<i64> = eval(&lua, "return { w.r[0], w.r[1], w.r[2], FREE }");
            assert_eq!(state, [3, 0, 1, 4]);
        }

        /// The fall (`Routine_2` 1) on clip 0x11 at 0x200: by the clip's
        /// frame, two gushes at part 10 (six `Rnd`s each) and one or two at
        /// part 0x1a (five each); past frame 0x3c part 10's last weight
        /// grows by 4 to 0x800 and `Parts0_pos_y` sinks by 4 to 0x800; the
        /// clip's end starts clip 0x1c with a `Rnd` for the first throb's wait.
        #[test]
        fn the_dying_form_bleeds_and_sinks_as_it_falls() {
            let fall = |setup: &str| {
                let falling = "w.r = { [0] = 3, 6, 1, 0 } w.vars[40] = 0x1000";
                let names = ["effect", "set_parts0_y", "clip"];
                let (lua, log) = second(&format!("{falling} {setup}"), 1, &names);
                let state: (i64, i64, i64, i64) =
                    eval(&lua, "return w.r[2], w.drawn, w.vars[32] or 0, w.vars[40]");
                (state, log)
            };
            let (state, log) = fall("MOVE_CNT = 5");
            assert_eq!(state, (1, 2, 0, 0x1000));
            assert!(log.is_empty(), "{log:?}");
            let (state, log) = fall("MOVE_CNT = 8");
            assert_eq!(state, (1, 12, 0, 0x1000));
            assert_eq!(
                log,
                [
                    "effect(0,16,6096,0,26,300,414,64)",
                    "effect(0,16,4096,0,26,200,414,64)"
                ]
            );
            let (state, log) = fall("MOVE_CNT = 11");
            assert_eq!(state, (1, 19, 0, 0x1000));
            assert_eq!(
                log,
                [
                    "effect(0,0,5096,0,10,925,125,125)",
                    "effect(0,0,3096,0,10,925,125,125)",
                    "effect(0,16,6096,0,26,300,414,64)"
                ]
            );
            // Between the neck's two spells only the gushes of part 10.
            assert_eq!(fall("MOVE_CNT = 0x25").0, (1, 14, 0, 0x1000));
            let (state, log) = fall("MOVE_CNT = 0x3D");
            assert_eq!(state, (1, 19, 4, 0xFFC));
            assert_eq!(log.last().map(String::as_str), Some("set_parts0_y(4092)"));
            let (state, log) = fall("MOVE_CNT = 0x5C");
            assert_eq!(state, (1, 19, 4, 0xFFC));
            assert_eq!(
                log,
                [
                    "effect(0,0,4096,0,10,925,125,125)",
                    "effect(0,0,2096,0,10,925,125,125)",
                    "effect(0,16,4096,0,26,200,414,64)",
                    "set_parts0_y(4092)"
                ]
            );
            assert_eq!(fall("MOVE_CNT = 0x5B").0, (1, 2, 4, 0xFFC));
            // Both stop at 0x800.
            let (state, _) = fall("MOVE_CNT = 0x5B w.vars[32] = 0x7FE w.vars[40] = 0x802");
            assert_eq!(state, (1, 2, 0x800, 0x800));
            let (state, log) = fall("MOVE_CNT = 3 ENDS = true w.draws = { 0, 0, 0x25 }");
            assert_eq!(state, (2, 3, 0, 0x1000));
            assert_eq!(log, ["set_parts0_y(4096)", "clip(28,0,7)"]);
            let (lua, _) = second(
                "w.r = { [0] = 3, 6, 1, 0 } MOVE_CNT = 3 ENDS = true w.draws = { 0, 0, 0x25 }
                 w.timers = { [0] = 0, 9, 9, 9 }",
                1,
                &[],
            );
            let timers: Vec<i64> = eval(&lua, "return { w.timers[1], w.timers[2], w.timers[3] }");
            assert_eq!(timers, [0, 0, 15]);
        }

        /// Lying dead (`Routine_2` 2) on clip 0x1c: two gushes every eighth
        /// tick and the neck's every fourth for 30 ticks, a root below
        /// 0x1000 up by 0x10 a tick (the fall's end leaves it at 0x1000, so
        /// the test puts it lower), the last weight up by 2 a tick and by `THROB`'s
        /// eight steps each time `Timer3` runs out, and past 0x13e8 it lies
        /// still (`+0x21a`'s `0x800`), where each tick holds the clip's frame.
        #[test]
        fn the_dead_form_throbs_until_it_is_spent() {
            let lie = |setup: &str| {
                let lying = "w.r = { [0] = 3, 6, 2, 0 } w.vars[40] = 0x800 w.vars[32] = 0x800
                             w.timers = { [0] = 0, 5, 0, 5 }";
                let names = ["effect", "set_parts0_y", "set_move_cnt"];
                let (lua, log) = second(&format!("{lying} {setup}"), 1, &names);
                let state: Vec<i64> = eval(
                    &lua,
                    "return { w.r[2], w.drawn, w.vars[32], w.vars[40], w.timers[1], w.timers[2],
                              w.timers[3], FLAGS, JOINTS[1] or 0 }",
                );
                (state, log)
            };
            let (state, log) = lie("");
            assert_eq!(state, [2, 2, 0x802, 0x810, 6, 0, 4, 0x40, 0x200]);
            assert_eq!(log, ["set_parts0_y(2064)"]);
            let (state, log) = lie("w.timers[1] = 0");
            assert_eq!(state[..5], [2, 19, 0x802, 0x810, 1]);
            assert_eq!(
                log,
                [
                    "effect(0,0,4096,0,10,925,125,125)",
                    "effect(0,0,4096,0,10,325,125,125)",
                    "effect(0,16,4096,0,26,200,364,64)",
                    "set_parts0_y(2064)"
                ]
            );
            assert_eq!(lie("w.timers[1] = 4").0[1], 7, "the neck's alone");
            assert_eq!(lie("w.timers[1] = 0x20").0[1], 14, "the neck's are over");
            // The root is back at 0x1000.
            let (state, log) = lie("w.vars[40] = 0x1000");
            assert_eq!((state[3], log.len()), (0x1000, 0));
            // A throb's steps, and after the eighth a `Rnd` for the next wait.
            let (state, _) = lie("w.timers[3] = 0 w.timers[2] = 1");
            assert_eq!(state[..7], [2, 2, 0x802 + 0x50, 0x810, 6, 2, 0]);
            let (state, _) = lie("w.timers[3] = 0 w.timers[2] = 3");
            assert_eq!(state[2], 0x802 - 0x28);
            let (state, _) = lie("w.timers[3] = 0 w.timers[2] = 7 w.draws = { 0, 0, 0x3F }");
            assert_eq!(state[..7], [2, 3, 0x802, 0x810, 6, 0, 0x29]);
            // Spent.
            let (state, _) = lie("w.vars[32] = 0x13E6");
            assert_eq!((state[0], state[7]), (2, 0x40));
            let (state, _) = lie("w.vars[32] = 0x13E7");
            assert_eq!((state[0], state[2], state[7]), (3, 0x13E9, 0x840));
            let still = "w.r = { [0] = 3, 6, 3, 0 } FLAGS = 0x800 MOVE_CNT = 0x20";
            let (lua, log) = second(still, 1, &["set_move_cnt", "effect"]);
            assert_eq!(log, ["set_move_cnt(1)"]);
            assert_eq!(eval::<(i64, i64)>(&lua, "return w.r[2], w.drawn"), (3, 2));
        }
    }

    mod g5 {
        use super::smg_flame_tyrant_ivy::{eval, run};

        const BODY: &str = include_str!("../../games/re2/enemy/36/enemy.lua");
        const ARM: &str = include_str!("../../games/re2/enemy/37/enemy.lua");

        /// What the two scripts read of their works and the room, on the
        /// stub's fields (`BODY_LIFE` is the first work's life, `FACED`
        /// `Cdir_ck` on the player and `DOWN` what `Pl_life_down` answers): `KIND`, `FLAGS` (the body's `+0x226`), `FREE`
        /// (`Sce_free0`), `POS`, `ANGLE` and `CDIR` (`Cdir_x` and `Cdir_z`),
        /// `MOVE_CNT`, `SPEED_X`, `ROOT_Y`, `SLOT`, the parts' `HIDDEN` and
        /// `UNSEEN` masks, `NECK`, `PART_Z` (the parts' `Cdir_z`, to which
        /// `turn_part` adds in `BENT`), `TIP` (where a point on a part is)
        /// and `PARTS` (where the parts themselves are, as the draw or
        /// `compose_parts` left them). `enemy_work[0]` stands at 100, 200,
        /// 300, unturned, and a point on its part is 1000, 2000, 3000 on.
        /// A clip ends when `ENDS`, and `joint` is logged. The player is
        /// `DIST` off at `PL`, faced unless `TURN`, with `PL_DC` for
        /// `Damage_cnt`, `PL_R` for routines and `PL_LIFE`; `NEAR` is what
        /// `point_within` finds.
        const WORLD: &str = "
            KIND = 0 FLAGS = 0 FREE = 0 POS = { 0, 0, 0 } ANGLE = 0 CDIR = { 0, 0 } MOVE_CNT = 1
            SPEED_X = 0 ROOT_Y = 0 SLOT = 2 HIDDEN = 1 UNSEEN = 0 NECK = 3 ENDS = false
            PART_Z = { [0] = 0, 0, 0, 0 } TIP = { 0, -100, -23000 }
            BENT = { [0] = 0, 0, 0, 0 }
            PARTS = { [0] = { 0, 0, 0 }, { 0, 0, 0 }, { 0, 0, 0 }, { 0, 0, 0 } }
            function e:kind() return KIND end
            function e:flags() return FLAGS end
            function e:set_flags(v) FLAGS = v end
            function e:easy() return EASY or false end
            function e:sce_free(i) return FREE end
            function e:pos() return POS[1], POS[2], POS[3] end
            function e:set_pos(x, y, z) POS = { x, y, z } end
            function e:add_pos(x, y, z) POS = { POS[1] + x, POS[2] + y, POS[3] + z } end
            function e:angle() return ANGLE end
            function e:set_angle(v) ANGLE = v end
            function e:cdir() return CDIR[1], CDIR[2] end
            function e:set_cdir(x, z) CDIR = { x, z } end
            function e:move_cnt() return MOVE_CNT end
            function e:joint(late) LOG[#LOG + 1] = 'joint(' .. late .. ')' return ENDS end
            function e:speed_x() return SPEED_X end
            function e:root_y() return ROOT_Y end
            function e:slot() return SLOT end
            function e:hidden_parts() return HIDDEN end
            function e:set_hidden_parts(v) HIDDEN = v end
            function e:unseen_parts() return UNSEEN end
            function e:set_unseen_parts(v) UNSEEN = v end
            function e:neck_flags() return NECK end
            function e:set_neck_flags(v) NECK = v end
            function e:work0_pos() return 100, 200, 300 end
            function e:work0_angle() return 0 end
            function e:rot_apply(ax, ay, az, x, y, z) return x, y, z end
            function e:work0_point(part, x, y, z)
                if part == 2 then x, y = x + 0x708, y + 0x1194 end
                return 1000 + x, 2000 + y, 3000 + z
            end
            function e:part_rot(part) return 0, 0, PART_Z[part] + BENT[part] end
            function e:turn_part(part, x, y, z) BENT[part] = BENT[part] + z end
            function e:part_point(part, x, y, z) return TIP[1], TIP[2], TIP[3] end
            function e:drawn_part_point(part, x, y, z)
                if x ~= 0 or y ~= 0 or z ~= 0 then return TIP[1], TIP[2], TIP[3] end
                return PARTS[part][1], PARTS[part][2], PARTS[part][3]
            end
            function e:spawn(id, kind, vars, be)
                LOG[#LOG + 1] = 'spawn(' .. id .. ',' .. kind .. ',' .. vars[0] .. ',' .. be .. ')'
                return SPAWNED
            end
            function e:restore_routine() w.r = LAST end
            DIST = 20000 TURN = 0 PL = { 0, 0, 0 } PL_DC = 0 PL_R = { [0] = 1, 0 } PL_LIFE = 200
            NEAR = false
            function e:distance() return DIST end
            function e:goto_ck(x, z, rate) return TURN end
            function e:player_pos() return PL[1], PL[2], PL[3] end
            function e:pl_damage_cnt() return PL_DC end
            function e:pl_set_damage_cnt(v) PL_DC = v end
            function e:pl_routine(i) return PL_R[i] end
            function e:player_life() return PL_LIFE end
            function e:set_speed_x(v) SPEED_X = v end
            function e:point_within(x0, z0, x1, z1, within)
                LOG[#LOG + 1] = 'point_within(' .. x0 .. ',' .. z0 .. ',' .. within .. ')'
                return NEAR
            end
            BODY_LIFE = 600 FACED = true DOWN = 0
            function e:work0_life() return BODY_LIFE end
            function e:cdir_player() return FACED end
            function e:pl_life_down(n, low)
                LOG[#LOG + 1] = 'pl_life_down(' .. n .. ',' .. tostring(low) .. ')'
                return DOWN
            end
        ";

        fn g5(script: &str, setup: &str, ticks: usize, names: &[&str]) -> (mlua::Lua, Vec<String>) {
            run(script, &[WORLD, setup].concat(), ticks, names)
        }

        fn body(setup: &str, ticks: usize, names: &[&str]) -> (mlua::Lua, Vec<String>) {
            g5(BODY, setup, ticks, names)
        }

        fn arm(setup: &str, ticks: usize, names: &[&str]) -> (mlua::Lua, Vec<String>) {
            g5(ARM, setup, ticks, names)
        }

        fn all_arms(call: &str) -> Vec<String> {
            (1..=4)
                .map(|slot| call.replace('N', &slot.to_string()))
                .collect()
        }

        /// `Em36_Init`: a life of 600, 400 with `fg_system`'s `0x20` and
        /// 1000 in hard mode, its box, `Be_flg`'s `0xc00000e`, part 0
        /// unseen and routine 2. The core's sway starts on the same tick,
        /// with its one `Rnd`.
        #[test]
        fn the_init_gives_g5_its_life_its_box_and_the_scene() {
            let names = ["set_body", "set_oba_count", "clip", "joint", "set_shadow"];
            let (lua, log) = body("", 1, &names);
            assert_eq!(
                log,
                [
                    "set_body_box(-1500,6000,1500,6000)",
                    "set_body_ofs_x(-2000)",
                    "set_oba_count(2)",
                    "clip(0,0,0)",
                    "joint(256)",
                    "set_shadow(4000,4000)"
                ]
            );
            let state: Vec<i64> = eval(
                &lua,
                "return { w.life, w.r[0], w.r[1], w.r[2], w.be, UNSEEN, w.drawn, ANGLE, NECK }",
            );
            assert_eq!(state, [600, 1, 2, 0, 0xC00_000E, 1, 1, 0, 1]);
            let core: Vec<i64> = eval(
                &lua,
                "return { w.vars[1], w.vars[3], w.vars[4], w.vars[12] }",
            );
            assert_eq!(core, [1, 0xB4, 12, 6]);
            let life = |setup: &str| eval::<i64>(&body(setup, 1, &[]).0, "return w.life");
            assert_eq!(life("EASY = true"), 400);
            assert_eq!(life("w.hard = true"), 1000);
            assert_eq!(life("EASY = true w.hard = true"), 1000);
        }

        /// `Em36_mv02_br`'s step 0: clip 1's first frame, held, until
        /// `Sce_free0`'s bit 0. Then the body stands at -9000, -23400 in
        /// the pushes again, keeps the root's height, and the core starts
        /// its scene's mode with a `Rnd`.
        #[test]
        fn g5_waits_for_the_scenes_bit_and_comes_in() {
            let wait = "w.r = { [0] = 1, 2, 0, 0 } w.be = 0xC00000E w.vars[1] = 1 ROOT_Y = -4534
                        POS = { -32000, 0, -32000 } ";
            let names = ["clip", "sound", "set_slot"];
            let (lua, log) = body(&[wait, "FREE = 2"].concat(), 3, &names);
            assert_eq!(log, ["clip(1,0,31)"; 3]);
            let state: Vec<i64> = eval(&lua, "return { w.r[2], w.be, w.drawn, NECK, POS[1] }");
            assert_eq!(state, [0, 0xC00_000E, 0, 1, -32000]);
            let (lua, log) = body(&[wait, "FREE = 1"].concat(), 1, &names);
            assert_eq!(log, ["clip(1,0,31)", "sound(10)"]);
            let state: Vec<i64> = eval(
                &lua,
                "return { w.r[2], w.be, w.drawn, POS[1], POS[2], POS[3], w.timers[0], w.vars[17],
                          w.vars[0], w.vars[1], w.vars[3] }",
            );
            assert_eq!(
                state,
                [1, 0xC00_000C, 1, -9000, 0, -23400, 0, -4534, 3, 1, 0x1E]
            );
        }

        /// Step 1 counts: the first, third and fourth tentacles' entrances
        /// start on its ticks 10, 30 and 40 (the second's never does), from
        /// nothing out, and on 90 every tentacle goes to its step 6.
        #[test]
        fn the_scene_starts_three_tentacles_entrances() {
            let step = |ticks: u32| {
                let setup = format!("w.r = {{ [0] = 1, 2, 1, 0 }} w.timers[0] = {ticks}");
                let (lua, log) = body(&setup, 1, &["set_slot", "sound", "joint"]);
                (log, eval::<(i64, i64)>(&lua, "return w.r[2], w.timers[0]"))
            };
            assert_eq!(step(8), (vec![], (1, 9)));
            let rise = |slot: u8| {
                vec![
                    format!("set_slot_routine({slot},2,1)"),
                    format!("set_slot_var({slot},4,0)"),
                ]
            };
            assert_eq!(step(9).0, rise(1));
            assert_eq!(step(0x1D).0, rise(3));
            assert_eq!(step(0x27).0, [rise(4), vec!["sound(9)".into()]].concat());
            for ticks in [0x13, 0x22, 0x31] {
                assert_eq!(step(ticks).0, [""; 0], "tick {ticks:#x}");
            }
            let (log, state) = step(0x59);
            let mut calls = all_arms("set_slot_routine(N,2,6)");
            calls.extend(["sound(11)".into(), "sound(10)".into()]);
            assert_eq!((log, state), (calls, (2, 0x5A)));
        }

        /// Steps 2 and 6: the clip's own speed carries the body forward
        /// (`Spd_get`, `Joint_move` at 0x80, `Add_speedXZ`), and the core's
        /// `+0x10` word is the root's rise since the scene began by 0x227e.
        #[test]
        fn the_scenes_walks_follow_the_clip_and_the_root() {
            for step in [2, 6] {
                let walk =
                    format!("w.r = {{ [0] = 1, 2, {step}, 0 }} w.vars[17] = -4534 ROOT_Y = -4000 ");
                let names = ["spd", "joint", "add_speed"];
                let (lua, log) = body(&walk, 1, &names);
                assert_eq!(log, ["spd()", "joint(128)", "add_speed_xz()"]);
                let state: (i64, i64) = eval(&lua, "return w.r[2], w.vars[13]");
                assert_eq!(state, (step, (534 * 0x227E) >> 12));
                let (lua, _) = body(&[&walk, "ENDS = true ROOT_Y = -4600"].concat(), 1, &[]);
                let state: (i64, i64) = eval(&lua, "return w.r[2], w.vars[13]");
                assert_eq!(state, (step + 1, (-66 * 0x227E) >> 12));
            }
        }

        /// Steps 3 to 5: clip 3 sends every tentacle to its step 8 on tick
        /// 30 and lasts 90; then the four whips start on ticks 20, 40, 45
        /// and 56 of 110, after which clip 4 starts and every tentacle
        /// goes to its step 7.
        #[test]
        fn the_scene_starts_the_whips() {
            let names = ["clip", "sound", "set_slot", "joint"];
            let step = |two: u8, ticks: u32| {
                let setup = format!("w.r = {{ [0] = 1, 2, {two}, 0 }} w.timers[0] = {ticks}");
                let (lua, log) = body(&setup, 1, &names);
                (log, eval::<(i64, i64)>(&lua, "return w.r[2], w.timers[0]"))
            };
            let (log, state) = step(3, 77);
            assert_eq!(log, ["clip(3,0,31)", "sound(9)", "joint(128)"]);
            assert_eq!(state, (4, 1));
            assert_eq!(step(4, 0x1D), (vec!["joint(128)".into()], (4, 0x1E)));
            let mut calls = vec!["joint(128)".to_string()];
            calls.extend(all_arms("set_slot_routine(N,2,8)"));
            calls.push("sound(0)".into());
            assert_eq!(step(4, 0x1E), (calls, (4, 0x1F)));
            let (log, state) = step(4, 0x59);
            assert_eq!(
                (log, state),
                (vec!["joint(128)".into(), "sound(10)".into()], (5, 0))
            );
            for (ticks, slot) in [(0x14, 1), (0x28, 2), (0x2D, 3), (0x38, 4)] {
                let whip = format!("set_slot_routines({slot},1,9,0,0)");
                let (log, state) = step(5, ticks);
                assert_eq!(log, ["joint(128)", whip.as_str(), "sound(0)"]);
                assert_eq!(state, (5, i64::from(ticks) + 1));
            }
            assert_eq!(step(5, 0x15).0, ["joint(128)"]);
            let (log, state) = step(5, 0x6D);
            let mut calls = vec!["joint(128)".to_string(), "clip(4,0,31)".into()];
            calls.extend(all_arms("set_slot_routine(N,2,7)"));
            calls.push("sound(11)".into());
            assert_eq!((log, state), (calls, (6, 0)));
        }

        /// Steps 7 to 12: clip 2 sends every tentacle to its step 9; clip 0
        /// starts the four hangs on ticks 20, 35, 40 and 50 of 110; clip 2
        /// again sends the first and third into the hang's step 4.
        #[test]
        fn the_scene_starts_the_hangs() {
            let names = ["clip", "sound", "set_slot", "joint"];
            let step = |two: u8, setup: &str| {
                let setup = format!("w.r = {{ [0] = 1, 2, {two}, 0 }} w.vars[13] = 5 {setup}");
                let (lua, log) = body(&setup, 1, &names);
                let state: (i64, i64, i64) = eval(&lua, "return w.r[2], w.timers[0], w.vars[13]");
                (log, state)
            };
            let (log, state) = step(7, "");
            let mut calls = vec!["clip(2,0,31)".to_string()];
            calls.extend(all_arms("set_slot_routine(N,2,9)"));
            calls.extend(["sound(10)".into(), "joint(128)".into()]);
            assert_eq!((log, state), (calls, (8, 0, 0)));
            assert_eq!(step(7, "ENDS = true").1.0, 9);
            assert_eq!(
                step(8, "ENDS = true"),
                (vec!["joint(128)".into()], (9, 0, 5))
            );
            let (log, state) = step(9, "w.timers[0] = 50");
            assert_eq!(log, ["clip(0,0,31)", "sound(9)", "joint(128)"]);
            assert_eq!(state, (10, 1, 5));
            for (ticks, slot) in [(0x14, 1), (0x23, 3), (0x28, 2), (0x32, 4)] {
                let hang = format!("set_slot_routines({slot},1,10,0,0)");
                let (log, state) = step(10, &format!("w.timers[0] = {ticks}"));
                assert_eq!(log, ["joint(128)", hang.as_str(), "sound(0)"]);
                assert_eq!(state, (10, ticks + 1, 5));
            }
            assert_eq!(step(10, "w.timers[0] = 0x6D").1, (11, 0x6E, 5));
            let (log, state) = step(11, "");
            assert_eq!(
                log,
                [
                    "clip(2,0,31)",
                    "set_slot_routines(1,1,10,4,0)",
                    "set_slot_routines(3,1,10,4,0)",
                    "sound(10)",
                    "joint(128)"
                ]
            );
            assert_eq!(state.0, 12);
            assert_eq!(step(12, "ENDS = true").1.0, 13);
        }

        /// Steps 13 and 14: clip 0 calls every tentacle back in (routine
        /// 6) and puts the core back in its sway, and 61 ticks on the body
        /// starts routine 1 with the neck's flags clear.
        #[test]
        fn the_scene_ends_in_routine_1() {
            let end = "w.r = { [0] = 1, 2, 13, 0 } w.vars[0] = 3 w.vars[1] = 7";
            let (lua, log) = body(end, 1, &["clip", "sound", "set_slot"]);
            let mut calls = vec!["clip(0,0,31)".to_string(), "sound(9)".into()];
            calls.extend(all_arms("set_slot_routines(N,1,6,0,0)"));
            assert_eq!(log, calls);
            let state: Vec<i64> = eval(&lua, "return { w.r[2], w.timers[0], w.vars[0], w.drawn }");
            assert_eq!(state, [14, 0x3B, 0, 1]);
            let (lua, log) = body(end, 60, &["sound"]);
            assert_eq!(log, ["sound(9)"]);
            assert_eq!(eval::<(i64, i64)>(&lua, "return w.r[1], w.r[2]"), (2, 14));
            let (lua, log) = body(end, 61, &["sound"]);
            assert_eq!(log, ["sound(9)", "sound(10)", "sound(9)"]);
            let state: Vec<i64> = eval(&lua, "return { w.r[0], w.r[1], w.r[2], w.r[3], NECK }");
            assert_eq!(state, [1, 1, 0, 0, 0]);
        }

        /// `Em37_K_mv00`: the core swings out by a speed that grows by 6 a
        /// tick to 0xa2, and `Em37_K_mv03`, the scene's, follows
        /// `0x52b1d0` once its first swing is back between 0 and 0x800.
        #[test]
        fn the_core_sways() {
            let still = "w.r = { [0] = 1, 0, 5, 0 } ";
            let (lua, _) = body(still, 26, &[]);
            let state: Vec<i64> = eval(
                &lua,
                "return { w.vars[1], w.vars[2], w.vars[4], w.vars[12], w.drawn }",
            );
            assert_eq!(state, [1, 1, 0xA2, 6 * (26 * 27 / 2), 1]);
            // Out past 8000 it slows and turns; back past -0x224 likewise.
            let (lua, _) = body(
                &[
                    still,
                    "w.vars[1] = 1 w.vars[2] = 1 w.vars[12] = 8000 w.vars[4] = 5",
                ]
                .concat(),
                1,
                &[],
            );
            let state: Vec<i64> = eval(&lua, "return { w.vars[1], w.vars[4], w.vars[12] }");
            assert_eq!(state, [2, 8, 8005]);
            let (lua, _) = body(
                &[
                    still,
                    "w.vars[1] = 2 w.vars[12] = -0x220 w.vars[4] = 5 w.vars[2] = 1",
                ]
                .concat(),
                1,
                &[],
            );
            let state: Vec<i64> = eval(
                &lua,
                "return { w.vars[1], w.vars[2], w.vars[4], w.vars[12] }",
            );
            assert_eq!(state, [1, 0, 6, -0x225]);
            // The scene's mode.
            let scene = [still, "w.vars[0] = 3 "].concat();
            let (lua, _) = body(&scene, 1, &[]);
            let state: Vec<i64> =
                eval(&lua, "return { w.vars[1], w.vars[3], w.vars[12], w.drawn }");
            assert_eq!(state, [1, 0x1E, 6, 1]);
            let back =
                "w.vars[1] = 2 w.vars[2] = 1 w.vars[4] = 0xC0 w.vars[3] = 4 w.vars[12] = 0x900";
            let (lua, _) = body(&[&scene, back].concat(), 1, &[]);
            let state: Vec<i64> = eval(&lua, "return { w.vars[1], w.vars[3], w.vars[12] }");
            assert_eq!(state, [2, 3, 0x840]);
            let (lua, _) = body(&[&scene, back].concat(), 2, &[]);
            let state: Vec<i64> = eval(&lua, "return { w.vars[1], w.vars[3], w.vars[12] }");
            assert_eq!(state, [6, 2, 0x780]);
            let (lua, _) = body(&[&scene, back].concat(), 4, &[]);
            let state: Vec<i64> = eval(&lua, "return { w.vars[1], w.vars[16], w.vars[12] }");
            assert_eq!(state, [7, 2, 8000 + 30 * 0x18]);
            let (lua, _) = body(&[&scene, "w.vars[1] = 7 w.vars[16] = 109"].concat(), 1, &[]);
            let state: Vec<i64> = eval(&lua, "return { w.vars[1], w.vars[16], w.vars[12] }");
            assert_eq!(state, [6, 110, 8000]);
        }

        /// `Em_36`'s eyes draw two `Rnd`s each on frames 0 and 7 of every
        /// 16 of the clip, unless `+0x226`'s 8.
        #[test]
        fn the_eyes_look_somewhere_new_on_frames_0_and_7_of_16() {
            let draws = |setup: &str| {
                let still = "w.r = { [0] = 1, 0, 5, 0 } w.vars[1] = 1 ";
                eval::<i64>(&body(&[still, setup].concat(), 1, &[]).0, "return w.drawn")
            };
            for (frame, drawn) in [(0, 2), (7, 2), (16, 2), (23, 2), (1, 0), (8, 0), (15, 0)] {
                assert_eq!(
                    draws(&format!("MOVE_CNT = {frame}")),
                    drawn,
                    "frame {frame}"
                );
            }
            assert_eq!(draws("MOVE_CNT = 0 FLAGS = 8"), 0);
        }

        /// `Em36_mv_quake`: `fg_status`'s 8 while a hit's count runs, while
        /// a tentacle's bit is up and above a speed of 20, and its 4 above
        /// 120. The stagger runs down a step every 16 ticks.
        #[test]
        fn the_body_shakes_the_room() {
            let shake = |setup: &str| {
                let still = "w.r = { [0] = 1, 0, 5, 0 } w.vars[1] = 1 ";
                let names = ["set_status", "clear_status"];
                let (lua, log) = body(&[still, setup].concat(), 1, &names);
                (
                    log,
                    eval::<(i64, i64)>(&lua, "return w.vars[7], w.vars[9] or 0"),
                )
            };
            let calls = |small: bool, big: bool| {
                let call = |on: bool, bit: u8| {
                    format!("{}_status({bit})", if on { "set" } else { "clear" })
                };
                vec![call(small, 8), call(big, 4)]
            };
            assert_eq!(shake(""), (calls(false, false), (0, 0)));
            assert_eq!(shake("w.vars[9] = 2"), (calls(true, false), (1, 1)));
            assert_eq!(shake("w.vars[7] = 5"), (calls(true, false), (4, 0)));
            assert_eq!(shake("SPEED_X = 0x14").0, calls(false, false));
            assert_eq!(shake("SPEED_X = 0x15").0, calls(true, false));
            assert_eq!(shake("SPEED_X = 0x78").0, calls(true, false));
            assert_eq!(shake("SPEED_X = 0x79").0, calls(true, true));
            let stagger = "w.r = { [0] = 1, 0, 5, 0 } FLAGS = 1 w.vars[6] = 2 ";
            let (lua, _) = body(&[stagger, "w.vars[5] = 0"].concat(), 1, &[]);
            let state: (i64, i64, i64) = eval(&lua, "return w.vars[5], w.vars[6], FLAGS");
            assert_eq!(state, (0xF, 1, 1));
            let (lua, _) = body(&[stagger, "w.vars[5] = 0 w.vars[6] = 1"].concat(), 1, &[]);
            let state: (i64, i64, i64) = eval(&lua, "return w.vars[5], w.vars[6], FLAGS");
            assert_eq!(state, (0xF, 0, 0));
        }

        /// `Em37_Init` makes the work for the outer boxes (`Em37_Set_enemy_work`):
        /// a second `Em_37` of `Type` 8 with `Be_flg`'s 8, the tentacle's
        /// number, and the place the init has just stood the tentacle at.
        /// The tentacle keeps its slot; with no work free it keeps none.
        #[test]
        fn a_tentacles_init_makes_the_work_for_its_outer_boxes() {
            let place = "function e:place_spawn(x, y, z, angle, vars, run)
                LOG[#LOG + 1] = 'place_spawn(' .. x .. ',' .. y .. ',' .. z .. ',' .. angle .. ','
                    .. tostring(run) .. ')'
            end ";
            let names = ["spawn", "place_spawn"];
            let (lua, log) = arm(&[place, "SPAWNED = 6"].concat(), 1, &names);
            assert_eq!(
                log,
                [
                    "spawn(55,8,1,8)".to_string(),
                    format!(
                        "place_spawn({},{},{},0,false)",
                        100 + 1615,
                        200 - 706,
                        300 - 2440
                    )
                ]
            );
            assert_eq!(eval::<i64>(&lua, "return w.vars[6]"), 6);
            // A held one (`Type` 1) makes its work where the room placed it.
            let held = "KIND = 1 SLOT = 1 POS = { 7, 8, 9 } SPAWNED = 5";
            let (lua, log) = arm(&[place, held].concat(), 1, &names);
            assert_eq!(log, ["spawn(55,8,0,8)", "place_spawn(7,8,9,0,false)"]);
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.vars[6], w.r[1]"),
                (5, 15)
            );
            let (lua, log) = arm(place, 1, &names);
            assert_eq!(log, ["spawn(55,8,1,8)"]);
            assert_eq!(eval::<i64>(&lua, "return w.vars[6]"), 0);
        }

        /// `Em37_ob_at`, at the end of a tentacle's tick: its four boxes on
        /// part 1 (500 wide), part 0 (1200) and a quarter (600) and half
        /// (700) of the way from part 1 to part 0, the differences taken as
        /// shorts and halved downwards, all 500 high. It drops `+0x220`'s 2
        /// and 4, tells the work with the outer boxes where parts 3, 2 and
        /// 1 are, puts it in play and hands it its own `Be_flg`'s 0x100000.
        #[test]
        fn a_tentacles_boxes_are_on_its_parts() {
            let names = ["set_box", "set_slot_var", "slot_be_bits"];
            let out = "w.r = { [0] = 1, 0, 1, 0 } w.vars[0] = 2 w.vars[2] = 7 w.vars[6] = 7
                PARTS = { [0] = { 1000, -2000, 3001 }, { 1101, -1990, 2000 },
                          { 40000, 5, 6 }, { 7, 8, -9 } } ";
            let (lua, log) = arm(out, 1, &names);
            assert_eq!(
                log,
                [
                    "set_box(0,1101,-1990,2000,500,500)",
                    "set_box(1,1000,-2000,3001,1200,500)",
                    // -101, -10 and 1001 by 4 and by 2, rounded down.
                    "set_box(2,1075,-1993,2250,600,500)",
                    "set_box(3,1050,-1995,2500,700,500)",
                    "set_slot_var(7,1,7)",
                    "set_slot_var(7,2,8)",
                    "set_slot_var(7,3,-9)",
                    "set_slot_var(7,4,40000)",
                    "set_slot_var(7,5,5)",
                    "set_slot_var(7,6,6)",
                    "set_slot_var(7,7,1101)",
                    "set_slot_var(7,8,-1990)",
                    "set_slot_var(7,9,2000)",
                    "slot_be_bits(7,1048576,1)"
                ]
            );
            assert_eq!(eval::<i64>(&lua, "return w.vars[2]"), 1);
            // A stab's `Be_flg` 0x100000 goes with it.
            let (_, log) = arm(&[out, "w.be = 0x10000C"].concat(), 1, &["slot_be_bits"]);
            assert_eq!(log, ["slot_be_bits(7,1048576,1048577)"]);
            // The way between two parts is a short's: 40000 less 1101 wraps.
            let far = "w.r = { [0] = 1, 0, 1, 0 } w.vars[0] = 2
                PARTS = { [0] = { 40000, 0, 0 }, { 1101, 0, 0 }, { 0, 0, 0 }, { 0, 0, 0 } } ";
            let (_, log) = arm(far, 1, &names);
            assert_eq!(log[2], "set_box(2,-5559,0,0,600,500)");
            assert_eq!(log[3], "set_box(3,-12218,0,0,700,500)");
            // With no work for them, the tentacle has its own four alone.
            assert_eq!(log.len(), 4);
        }

        /// `Em_37` for `Type` 8 runs `Em37_ob_at1` and nothing else: its
        /// boxes on its tentacle's part 3 (800 wide), part 2, part 1 and
        /// halfway from part 1 to part 2 (600), the player's push out of
        /// them, `+0x220`'s 2 and 4 of the tentacle for whether any
        /// touched, and out of play. Its first run leaves it as its init
        /// does: no life, routine 1.
        #[test]
        fn the_outer_boxes_push_the_player_and_tell_the_tentacle() {
            let names = [
                "set_box",
                "push_player",
                "slot_var_bits",
                "clip",
                "joint",
                "spawn",
            ];
            let work = "KIND = 8 w.be = 0x100009 w.vars[0] = 2
                for i, v in ipairs({ 7, 8, -9, 4001, 5, 6, 1101, -1990, 2000 }) do w.vars[i] = v end
                function e:push_player() LOG[#LOG + 1] = 'push_player()' return PUSHED end ";
            let (lua, log) = arm(&[work, "PUSHED = true"].concat(), 1, &names);
            assert_eq!(
                log,
                [
                    "set_box(0,7,8,-9,800,500)",
                    "set_box(1,4001,5,6,600,500)",
                    "set_box(2,1101,-1990,2000,600,500)",
                    "set_box(3,2551,-993,1003,600,500)",
                    "push_player()",
                    "slot_var_bits(3,2,6,6)"
                ]
            );
            let state: Vec<i64> = eval(&lua, "return { w.be, w.life, w.r[0], w.r[1] }");
            assert_eq!(state, [0x100008, -1, 1, 0]);
            let (lua, log) = arm(&[work, "PUSHED = false"].concat(), 2, &["slot_var_bits"]);
            assert_eq!(log, ["slot_var_bits(3,2,6,0)", "slot_var_bits(3,2,6,0)"]);
            assert_eq!(eval::<i64>(&lua, "return w.r[0]"), 1);
        }

        /// `Em37_Init`: no life, `Be_flg`'s 0xc, every part unseen, nothing
        /// out and routine 8 from its place on the body (`0x52b2c8`) by the
        /// body's facing; a `Type` 1 one stays where it is, in routine 15
        /// with its root off the body.
        #[test]
        fn the_init_puts_a_tentacle_on_the_body() {
            let names = [
                "set_oba_count",
                "set_shadow",
                "clip",
                "joint",
                "slot_var_bits",
            ];
            let (lua, log) = arm("POS = { 7, 8, 9 }", 1, &names);
            assert_eq!(
                log,
                [
                    "set_oba_count(0)",
                    "set_shadow(0)",
                    "clip(0,0,0)",
                    "joint(256)",
                    "slot_var_bits(0,7,4,0)"
                ]
            );
            let state: Vec<i64> = eval(
                &lua,
                "return { w.life, w.r[0], w.r[1], w.be, UNSEEN, w.vars[0], w.vars[1], w.vars[4],
                          POS[1], POS[2], POS[3], NECK }",
            );
            assert_eq!(
                state,
                [
                    -1,
                    1,
                    8,
                    0xC,
                    0xF,
                    1,
                    0,
                    0,
                    100 + 1615,
                    200 - 706,
                    300 - 2440,
                    0
                ]
            );
            let (lua, _) = arm("KIND = 1 SLOT = 1 POS = { 7, 8, 9 }", 1, &[]);
            let state: Vec<i64> = eval(
                &lua,
                "return { w.r[1], w.vars[0], w.vars[1], POS[1], POS[2], POS[3] }",
            );
            assert_eq!(state, [15, 0, 1, 7, 8, 9]);
        }

        /// `Em_37` holds the root on the body's part 2, which stands at
        /// 0x708, 0x1194, 0 on its part 0: at `0x52b2e0`'s place while
        /// `+0x219` is 0, and at half its height and depth less 1300 (1500
        /// for the second and third) while it is 2. Any other value lets go.
        #[test]
        fn a_tentacles_root_goes_with_the_bodys_part_2() {
            let root = |k: u8, mode: u8| {
                let setup = format!(
                    "w.r = {{ [0] = 1, 7, 0, 0 }} w.vars[0] = {k} w.vars[1] = {mode} POS = {{ 7, 8, 9 }}"
                );
                eval::<Vec<i64>>(&arm(&setup, 1, &[]).0, "return POS")
            };
            let core = [1000 + 0x708, 2000 + 0x1194, 3000];
            assert_eq!(root(0, 0), [core[0] + 965, core[1] - 2243, core[2] - 1933]);
            assert_eq!(root(2, 0), [core[0] + 1409, core[1] - 683, core[2] + 2495]);
            assert_eq!(
                root(0, 2),
                [core[0] + 965, core[1] - 1121 - 0x514, core[2] - 966]
            );
            assert_eq!(
                root(1, 2),
                [core[0] + 1615, core[1] - 353 - 0x5DC, core[2] - 1220]
            );
            assert_eq!(
                root(2, 2),
                [core[0] + 1409, core[1] - 341 - 0x5DC, core[2] + 1247]
            );
            assert_eq!(
                root(3, 2),
                [core[0] + 957, core[1] - 1213 - 0x514, core[2] + 979]
            );
            assert_eq!(root(1, 1), [7, 8, 9]);
        }

        /// `Em37_mv0f_br`: held on clip 13's first frame at full length,
        /// out of the pushes, until `Sce_free0`'s bit 0; then the clip
        /// plays at 0x40 and it goes on to the entrance, on the body again.
        #[test]
        fn the_first_tentacle_is_held_until_the_scene() {
            let held =
                "w.r = { [0] = 1, 15, 0, 0 } w.vars[1] = 1 w.be = 0xC CDIR = { 5, 6 } ANGLE = 7 ";
            let (lua, log) = arm(held, 2, &["clip", "joint"]);
            assert_eq!(log, ["clip(13,0,0)"; 2]);
            let state: Vec<i64> = eval(
                &lua,
                "return { w.r[2], w.be, w.vars[4], ANGLE, CDIR[1], CDIR[2] }",
            );
            assert_eq!(state, [0, 0xE, 0x1000, 0, 0, 0]);
            // The work with its outer boxes takes `Be_flg`'s 2 with it,
            // before the tick's end puts that work in play.
            let (_, log) = arm(&[held, "w.vars[6] = 5"].concat(), 1, &["slot_be_bits"]);
            assert_eq!(log, ["slot_be_bits(5,0,2)", "slot_be_bits(5,1048576,1)"]);
            let (lua, _) = arm(&[held, "FREE = 1"].concat(), 1, &[]);
            assert_eq!(eval::<i64>(&lua, "return w.r[2]"), 1);
            let playing =
                "w.r = { [0] = 1, 15, 1, 0 } w.vars[1] = 1 w.be = 0xE w.vars[4] = 0x1000 ";
            let (lua, log) = arm(playing, 1, &["clip", "joint"]);
            assert_eq!(log, ["joint(64)"]);
            assert_eq!(eval::<i64>(&lua, "return w.r[2]"), 1);
            let ended = [playing, "ENDS = true w.vars[6] = 5"].concat();
            let (lua, log) = arm(&ended, 2, &["slot_be_bits"]);
            let state: Vec<i64> = eval(
                &lua,
                "return { w.r[0], w.r[1], w.r[2], w.r[3], w.be, w.vars[1], w.vars[4] }",
            );
            assert_eq!(state, [1, 8, 0, 0, 0xC, 0, 0]);
            assert_eq!(
                log,
                [
                    "slot_be_bits(5,1048576,1)",
                    "slot_be_bits(5,2,0)",
                    "slot_be_bits(5,1048576,1)"
                ]
            );
        }

        /// `Em37_mv08_br`: step 0 holds its clip's first frame with part 0
        /// in play and nothing out, the second tentacle's root nearer the
        /// core; from step 1 its root lets go and it grows by 0x100 a tick
        /// through the clip; from 8 it draws back by 0x40 a tick, turning
        /// one way or the other, until under half out.
        #[test]
        fn the_entrance_grows_out_and_draws_back() {
            for (k, clip, mode, unseen) in
                [(0, 14, 0, 0), (1, 14, 2, 1), (2, 16, 0, 0), (3, 15, 0, 0)]
            {
                let setup = format!(
                    "w.r = {{ [0] = 1, 8, 0, 0 }} w.vars[0] = {k} w.vars[4] = 9 ANGLE = 3 CDIR = {{ 1, 2 }}"
                );
                let (lua, log) = arm(&setup, 2, &["clip", "joint"]);
                assert_eq!(log, vec![format!("clip({clip},0,0)"); 2]);
                let state: Vec<i64> = eval(
                    &lua,
                    "return { w.r[2], w.vars[1] or 0, w.vars[4], HIDDEN, UNSEEN, ANGLE, CDIR[1], CDIR[2] }",
                );
                assert_eq!(state, [0, mode, 0, 0, unseen, 0, 0, 0], "tentacle {k}");
            }
            let grow = "w.r = { [0] = 1, 8, 1, 0 } w.vars[0] = 2 ";
            let (lua, log) = arm(grow, 1, &["sound", "joint"]);
            assert_eq!(log, ["sound(0)", "joint(256)"]);
            let state: Vec<i64> = eval(&lua, "return { w.r[2], w.vars[1], w.vars[4] }");
            assert_eq!(state, [2, 1, 0x100]);
            let (lua, _) = arm(&[grow, "w.vars[4] = 0xF80 ENDS = true"].concat(), 1, &[]);
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.r[2], w.vars[4]"),
                (3, 0x1000)
            );
            for (k, angle) in [(0, 0xF0), (1, 0xF0), (2, 0x110), (3, 0x110)] {
                let back = format!(
                    "w.r = {{ [0] = 1, 8, 8, 0 }} w.vars[0] = {k} w.vars[1] = 1 w.vars[4] = 0x900 ANGLE = 0x100"
                );
                let (lua, log) = arm(&back, 1, &["sound", "joint"]);
                assert_eq!(log, ["joint(512)"]);
                let state: Vec<i64> = eval(&lua, "return { w.r[2], w.vars[4], ANGLE }");
                assert_eq!(state, [8, 0x8C0, angle], "tentacle {k}");
            }
            let last = "w.r = { [0] = 1, 8, 8, 0 } w.vars[1] = 1 w.vars[4] = 0x83F";
            let (lua, log) = arm(last, 1, &["sound"]);
            assert_eq!(log, ["sound(0)"]);
            assert_eq!(eval::<(i64, i64)>(&lua, "return w.r[2], w.vars[4]"), (9, 0));
        }

        /// The entrance's steps 3 to 6: it drives in along x (by ten times
        /// the tick for five ticks, then back by 10 a tick to the 35th),
        /// shaking the room for 7 ticks, waits, and from the body's step 6
        /// works in for 20 ticks and shakes by three `Rnd`s a tick from its
        /// tick 16 to its 179th, one way on even ticks and the other on odd.
        #[test]
        fn the_entrance_drives_in_and_shakes() {
            let at = |two: u8, setup: &str| {
                let setup = format!(
                    "w.r = {{ [0] = 1, 8, {two}, 0 }} w.vars[0] = 2 w.vars[1] = 1 w.draws = {{ 1, 2, 19 }} {setup}"
                );
                let (lua, log) = arm(&setup, 1, &["clip", "sound", "slot_var_bits"]);
                let state: Vec<i64> = eval(
                    &lua,
                    "return { w.r[2], w.timers[0], POS[1], POS[2], POS[3], w.drawn, w.vars[3] or 0 }",
                );
                (log, state)
            };
            let (log, state) = at(3, "w.timers[0] = 9");
            assert_eq!(log, ["clip(0,0,7)", "sound(2)", "slot_var_bits(0,7,8,8)"]);
            assert_eq!(state, [4, 1, 0, 0, 0, 0, 6]);
            for (ticks, x) in [(3, -30), (4, -40), (5, 0), (6, 10), (0x22, 10), (0x23, 0)] {
                let (_, state) = at(4, &format!("w.timers[0] = {ticks}"));
                assert_eq!(state[..3], [4, ticks + 1, x], "tick {ticks}");
            }
            assert_eq!(at(4, "w.timers[0] = 0x24").1[..3], [5, 0x25, 0]);
            assert_eq!(at(5, "w.timers[0] = 0x25").1[..2], [5, 0]);
            assert_eq!(at(6, "w.timers[0] = 3").1, [6, 4, -3, 0, 0, 0, 0]);
            assert_eq!(at(6, "w.timers[0] = 0xF").1, [6, 0x10, -15, 0, 0, 0, 0]);
            assert_eq!(
                at(6, "w.timers[0] = 0x10").1,
                [6, 0x11, -16 + 1, 2, 3, 3, 0]
            );
            assert_eq!(
                at(6, "w.timers[0] = 0x11").1,
                [6, 0x12, -17 - 1, -2, -3, 3, 0]
            );
            assert_eq!(at(6, "w.timers[0] = 0x14").1, [6, 0x15, 1, 2, 3, 3, 0]);
            assert_eq!(
                at(6, "w.timers[0] = 0xA1").1,
                [6, 0xA2, -1 + 5, -2, -3, 3, 0]
            );
            assert_eq!(
                at(6, "w.timers[0] = 0xB3").1,
                [6, 0xB4, -1 + 5, -2, -3, 3, 0]
            );
            assert_eq!(at(6, "w.timers[0] = 0xB4").1, [7, 0xB5, 5, 0, 0, 0, 0]);
            assert_eq!(at(7, "w.timers[0] = 7").1[..2], [7, 7]);
        }

        /// `Em37_hari_quake`: a tentacle's bit of the body's quake is up
        /// while its count runs down.
        #[test]
        fn a_tentacle_asks_the_body_to_shake_the_room() {
            for (k, bit) in [(0, 2), (3, 16)] {
                let setup = format!("w.r = {{ [0] = 1, 7, 0, 0 }} w.vars[0] = {k} w.vars[1] = 1 ");
                let (lua, log) = arm(&[&setup, "w.vars[3] = 2"].concat(), 3, &["slot_var_bits"]);
                assert_eq!(
                    log,
                    [
                        format!("slot_var_bits(0,7,{bit},{bit})"),
                        format!("slot_var_bits(0,7,{bit},{bit})"),
                        format!("slot_var_bits(0,7,{bit},0)")
                    ]
                );
                assert_eq!(eval::<i64>(&lua, "return w.vars[3]"), 0);
            }
        }

        /// `Em37_mv09_br`'s way out: it points its own way from nearer the
        /// core, grows by a speed that rises by 8 a tick on clip 0 and,
        /// past 0xc00, by 16 on clip 2, and swings by `Timer1`, which
        /// falls by 4 a tick on clip 0 and again once it is full out.
        #[test]
        fn the_whip_grows_out_swinging() {
            let names = ["clip", "sound", "joint", "set_oba_count"];
            let (lua, log) = arm(
                "w.r = { [0] = 1, 9, 0, 0 } w.vars[0] = 2 w.vars[4] = 9",
                1,
                &names,
            );
            // Its boxes count from here on (`nOba` 4).
            assert_eq!(
                log,
                ["clip(0,0,0)", "set_oba_count(4)", "sound(0)", "joint(64)"]
            );
            let state: Vec<i64> = eval(
                &lua,
                "return { w.r[2], w.vars[1], w.vars[4], HIDDEN, ANGLE, CDIR[1], CDIR[2],
                          w.timers[0], w.timers[1], w.timers[2] }",
            );
            assert_eq!(state, [1, 2, 0, 0, 0, 64, -64 - 0x40, 8, 0x3C, 0]);
            let out =
                "w.r = { [0] = 1, 9, 1, 0 } w.vars[1] = 1 w.timers[0] = 0x18 w.timers[1] = 0xFFFC ";
            let (lua, log) = arm(&[out, "w.vars[4] = 0xBE8"].concat(), 1, &names);
            assert_eq!(log, ["joint(64)"]);
            let state: Vec<i64> = eval(
                &lua,
                "return { w.r[2], w.vars[4], w.timers[0], w.timers[1], CDIR[2] }",
            );
            assert_eq!(state, [1, 0xC00, 0x20, 0xFFF8, 4]);
            let (lua, log) = arm(&[out, "w.vars[4] = 0xBE9"].concat(), 1, &names);
            assert_eq!(log, ["joint(64)", "clip(2,0,31)"]);
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.r[2], w.vars[4]"),
                (2, 0xC01)
            );
            let full =
                "w.r = { [0] = 1, 9, 2, 0 } w.vars[1] = 1 w.timers[0] = 0x100 w.timers[1] = 0x10 ";
            let (lua, log) = arm(&[full, "w.vars[4] = 0xE00"].concat(), 1, &names);
            assert_eq!(log, ["joint(128)"]);
            let state: Vec<i64> = eval(
                &lua,
                "return { w.r[2], w.vars[4], w.timers[0], w.timers[1], CDIR[2] }",
            );
            assert_eq!(state, [2, 0xF00, 0x110, 0x10, -0x10]);
            let (lua, log) = arm(&[full, "w.vars[4] = 0xF01"].concat(), 1, &names);
            assert_eq!(log, ["joint(128)", "sound(15)"]);
            let state: Vec<i64> = eval(
                &lua,
                "return { w.r[2], w.vars[4], w.timers[0], w.timers[1], CDIR[2] }",
            );
            assert_eq!(state, [3, 0x1000, 0x110, 0xC, -0x10]);
        }

        /// The whip strikes (step 4) once its tip, 1500 along part 3 with
        /// the parts composed whole on this tick (`Em37_trans`), is under
        /// the floor, more than 5000 up, or past -27000 or -19800 in z,
        /// whether it is full out yet or not.
        #[test]
        fn the_whip_strikes_where_its_tip_leaves_the_car() {
            let swing = |two: u8, tip: &str| {
                let setup = format!(
                    "w.r = {{ [0] = 1, 9, {two}, 0 }} w.vars[1] = 1 w.vars[4] = 0x1000 w.timers[1] = 8 TIP = {tip}"
                );
                let (lua, log) = arm(&setup, 1, &["compose_parts", "part_point"]);
                assert_eq!(log, ["compose_parts()"]);
                eval::<(i64, i64)>(&lua, "return w.r[2], w.timers[1]")
            };
            assert_eq!(swing(3, "{ 0, -100, -23000 }"), (3, 4));
            assert_eq!(swing(3, "{ 9, 0, -27000 }"), (3, 4));
            assert_eq!(swing(3, "{ 9, -5000, -19801 }"), (3, 4));
            for tip in [
                "{ 0, 1, -23000 }",
                "{ 0, -5001, -23000 }",
                "{ 0, -100, -27001 }",
                "{ 0, -100, -19799 }",
            ] {
                assert_eq!(swing(3, tip), (4, 4), "{tip}");
            }
            let early = "w.r = { [0] = 1, 9, 2, 0 } w.vars[1] = 1 w.vars[4] = 0x800 w.timers[1] = 8 TIP = { 0, 1, 0 }";
            let (lua, _) = arm(early, 1, &[]);
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.r[2], w.timers[1]"),
                (4, 8)
            );
            // Once it has struck, the tip decides nothing; the parts are
            // composed all the same.
            let struck =
                "w.r = { [0] = 1, 9, 3, 0 } w.vars[1] = 1 w.timers[2] = 1 TIP = { 0, 1, 0 }";
            let (lua, log) = arm(struck, 1, &["compose_parts"]);
            assert_eq!(log, ["compose_parts()"]);
            assert_eq!(eval::<i64>(&lua, "return w.r[2]"), 3);
        }

        /// The strike lets the root go and shakes the room for 7 ticks; for
        /// 61 ticks the parts curl by `Timer1`, which falls by 2 a tick,
        /// until the tentacle would bend back past straight (its `Cdir_z`
        /// and its parts' over 0x800 together), which undoes that tick's
        /// curl and stops it. The count's end starts clip 0.
        #[test]
        fn the_struck_whip_curls() {
            let names = ["clip", "sound", "slot_var_bits"];
            let strike = "w.r = { [0] = 1, 9, 4, 0 } w.vars[0] = 1 w.vars[1] = 2 ";
            let state = "return { w.r[2], w.vars[1], w.timers[0], w.timers[1], w.timers[2],
                                  BENT[0], BENT[1], BENT[2], BENT[3] }";
            let (lua, log) = arm(&[strike, "CDIR = { 0, 0x400 }"].concat(), 1, &names);
            assert_eq!(log, ["sound(2)", "slot_var_bits(0,7,4,4)"]);
            assert_eq!(
                eval::<Vec<i64>>(&lua, state),
                [5, 1, 0x3B, 0x3E, 1, 0x40, -0x40, -0x40, -0x20]
            );
            // Straight already, the curl is undone: 0 - 0x60 is past 0x800.
            let (lua, _) = arm(strike, 1, &names);
            assert_eq!(
                eval::<Vec<i64>>(&lua, state),
                [5, 1, 0x3B, 0, 0, 2, -2, -2, -1]
            );
            // The parts' own angles count.
            let bent = "CDIR = { 0, 0x400 } PART_Z = { [0] = 0x200, 0x100, 0x100, 0x61 }";
            let (lua, _) = arm(&[strike, bent].concat(), 1, &names);
            assert_eq!(eval::<Vec<i64>>(&lua, state)[3..5], [0, 0]);
            let curling =
                "w.r = { [0] = 1, 9, 5, 0 } w.vars[1] = 1 w.timers[2] = 1 CDIR = { 0, 0x400 } ";
            let (lua, log) = arm(
                &[curling, "w.timers[0] = 0 w.timers[1] = 0x10"].concat(),
                1,
                &names,
            );
            assert_eq!(log, ["clip(0,0,63)", "slot_var_bits(0,7,2,0)"]);
            assert_eq!(eval::<Vec<i64>>(&lua, state)[..5], [6, 1, 8, 0xE, 1]);
            let (lua, _) = arm(
                &[curling, "w.timers[0] = 5 w.timers[1] = 2"].concat(),
                1,
                &names,
            );
            assert_eq!(eval::<Vec<i64>>(&lua, state)[..5], [5, 1, 0, 0, 1]);
            assert_eq!(
                eval::<i64>(
                    &arm(
                        "w.r = { [0] = 1, 9, 6, 0 } w.vars[1] = 1 w.timers[0] = 8",
                        1,
                        &[]
                    )
                    .0,
                    "return w.timers[0]"
                ),
                0
            );
        }

        /// From the body's step 7 the whip's parts uncurl for ten ticks, it
        /// shakes from its tick 8 to its 174th, and curls again past its
        /// 166th; from 9 it draws back in by a speed that rises by 4.
        #[test]
        fn the_whip_uncurls_shakes_and_draws_back() {
            let at = |setup: &str| {
                let setup = format!(
                    "w.r = {{ [0] = 1, 9, 7, 0 }} w.vars[1] = 1 w.draws = {{ 1, 2, 3 }} {setup}"
                );
                let (lua, _) = arm(&setup, 1, &[]);
                eval::<Vec<i64>>(
                    &lua,
                    "return { w.r[2], w.timers[0], BENT[0], BENT[1], BENT[2], BENT[3], POS[1],
                              POS[2], POS[3], w.drawn }",
                )
            };
            assert_eq!(at("w.timers[0] = 3"), [7, 4, -6, 6, 6, 3, 0, 0, 0, 0]);
            assert_eq!(at("w.timers[0] = 8"), [7, 9, -16, 16, 16, 8, 1, 2, 3, 3]);
            assert_eq!(
                at("w.timers[0] = 9"),
                [7, 10, -18, 18, 18, 9, -1, -2, -3, 3]
            );
            assert_eq!(at("w.timers[0] = 10"), [7, 11, 0, 0, 0, 0, 1, 2, 3, 3]);
            assert_eq!(
                at("w.timers[0] = 0xA5"),
                [7, 0xA6, 0, 0, 0, 0, -1, -2, -3, 3]
            );
            assert_eq!(
                at("w.timers[0] = 0xA6"),
                [7, 0xA7, 4, -4, -4, -2, 1, 2, 3, 3]
            );
            assert_eq!(
                at("w.timers[0] = 0xAF"),
                [7, 0xB0, 4, -4, -4, -2, 0, 0, 0, 0]
            );
            assert_eq!(
                at("w.timers[0] = 0xB4"),
                [8, 0xB5, 4, -4, -4, -2, 0, 0, 0, 0]
            );
            let back =
                "w.r = { [0] = 1, 9, 9, 0 } w.vars[1] = 1 w.timers[0] = 0x10 CDIR = { 3, 4 } ";
            let (lua, log) = arm(&[back, "w.vars[4] = 0x20"].concat(), 1, &["joint", "sound"]);
            assert_eq!(log, ["joint(64)"]);
            let state: Vec<i64> = eval(
                &lua,
                "return { w.r[2], w.vars[4], w.timers[0], CDIR[1], CDIR[2] }",
            );
            assert_eq!(state, [9, 0x10, 0x14, 3, 12]);
            let (lua, log) = arm(&[back, "w.vars[4] = 0xF"].concat(), 1, &["joint", "sound"]);
            assert_eq!(log, ["joint(64)", "sound(0)"]);
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.r[2], w.vars[4]"),
                (10, 0)
            );
        }

        /// `Em37_mv0a_br`: on the body again, pointing its own way, it
        /// grows by 0x40 a tick on clip 0 and, past half out, on a clip of
        /// 9 to 11 by its number; full out it writhes on a clip and from a
        /// frame `Rnd`s choose, each for a `Rnd`'s wait; the body's step 4
        /// has it lash on clip 7 or 8 and then writhe again.
        #[test]
        fn the_hang_grows_out_and_writhes() {
            let names = ["clip", "sound", "joint"];
            let state =
                "return { w.r[2], w.vars[1], w.vars[4] or 0, w.timers[0], w.drawn, HIDDEN, ANGLE,
                         CDIR[1], CDIR[2] }";
            let (lua, log) = arm(
                "w.r = { [0] = 1, 10, 0, 0 } w.vars[0] = 2 w.vars[1] = 1",
                1,
                &names,
            );
            assert_eq!(log, ["clip(0,0,0)", "sound(0)", "joint(64)"]);
            assert_eq!(
                eval::<Vec<i64>>(&lua, state),
                [1, 0, 0x40, 0, 0, 0, 0, 2560, 32]
            );
            for (k, clip) in [(0, 9), (1, 10), (2, 11), (3, 9)] {
                let half = format!("w.r = {{ [0] = 1, 10, 1, 0 }} w.vars[0] = {k} w.vars[1] = 1 ");
                let (lua, log) = arm(&[&half, "w.vars[4] = 0x7C0"].concat(), 1, &names);
                assert_eq!(log, ["joint(64)"]);
                assert_eq!(eval::<Vec<i64>>(&lua, state)[..3], [1, 1, 0x800]);
                let (lua, log) = arm(&[&half, "w.vars[4] = 0x7C1"].concat(), 1, &names);
                assert_eq!(log, ["joint(64)".to_string(), format!("clip({clip},0,31)")]);
                assert_eq!(eval::<Vec<i64>>(&lua, state)[..3], [2, 1, 0x801]);
            }
            let full = "w.r = { [0] = 1, 10, 2, 0 } w.vars[1] = 1 w.draws = { 0x25 } ";
            let (lua, log) = arm(&[full, "w.vars[4] = 0xFC0"].concat(), 1, &names);
            assert_eq!(log, ["joint(128)"]);
            assert_eq!(eval::<Vec<i64>>(&lua, state)[..5], [2, 1, 0x1000, 0, 0]);
            let (lua, _) = arm(&[full, "w.vars[4] = 0xFC1"].concat(), 1, &names);
            assert_eq!(
                eval::<Vec<i64>>(&lua, state)[..5],
                [3, 1, 0x1000, 5 + 0x1E, 1]
            );
            let writhe = "w.r = { [0] = 1, 10, 3, 0 } w.vars[1] = 1 w.draws = { 95, 7, 0x29 } ";
            let (lua, log) = arm(&[writhe, "w.timers[0] = 3"].concat(), 1, &names);
            assert_eq!(log, ["joint(64)"]);
            assert_eq!(eval::<Vec<i64>>(&lua, state)[3..5], [2, 0]);
            let (lua, log) = arm(&[writhe, "w.timers[0] = 0"].concat(), 1, &names);
            assert_eq!(log, ["joint(64)", "clip(10,5,63)"]);
            assert_eq!(eval::<Vec<i64>>(&lua, state)[..5], [3, 1, 0, 9 + 0x3C, 3]);
            let lash = "w.r = { [0] = 1, 10, 4, 0 } w.vars[1] = 1 w.draws = { 1, 4, 0x16 } ";
            let (lua, log) = arm(lash, 1, &names);
            assert_eq!(log, ["clip(8,0,31)", "joint(128)"]);
            assert_eq!(eval::<Vec<i64>>(&lua, state)[..5], [5, 1, 0, 0, 1]);
            let (lua, log) = arm(&[lash, "ENDS = true"].concat(), 1, &names);
            assert_eq!(log, ["clip(8,0,31)", "joint(128)", "clip(10,0,63)"]);
            assert_eq!(eval::<Vec<i64>>(&lua, state)[..5], [3, 1, 0, 6 + 0x1E, 3]);
        }

        /// `Em37_mv06_br` draws it back in by 0x40 a tick on clip 0 and
        /// ends in routine 0 (`Em37_mv00_br`), out of sight on clip 0 with
        /// a `Rnd` for a wait.
        #[test]
        fn a_tentacle_draws_back_in_and_hides() {
            let names = ["clip", "joint"];
            let (lua, log) = arm(
                "w.r = { [0] = 1, 6, 0, 0 } w.vars[1] = 1 w.vars[4] = 0x100",
                2,
                &names,
            );
            assert_eq!(log, ["clip(0,0,31)", "joint(128)", "joint(128)"]);
            assert_eq!(
                eval::<(i64, i64)>(&lua, "return w.r[2], w.vars[4]"),
                (1, 0x80)
            );
            let (lua, _) = arm(
                "w.r = { [0] = 1, 6, 1, 0 } w.vars[1] = 1 w.vars[4] = 0x3F",
                1,
                &names,
            );
            let state: Vec<i64> =
                eval(&lua, "return { w.r[0], w.r[1], w.r[2], w.r[3], w.vars[4] }");
            assert_eq!(state, [1, 0, 0, 0, 0]);
            assert_eq!(
                arm("w.r = { [0] = 1, 6, 2, 0 } w.vars[1] = 1", 1, &names).1,
                [""; 0]
            );
            let hide = "w.r = { [0] = 1, 0, 0, 0 } w.vars[1] = 1 w.draws = { 0x7F } HIDDEN = 0";
            let (lua, log) = arm(hide, 2, &names);
            assert_eq!(log, ["clip(0,0,63)"]);
            let state: Vec<i64> = eval(
                &lua,
                "return { w.r[2], w.timers[0], w.drawn, HIDDEN, NECK }",
            );
            assert_eq!(state, [1, 0x3F + 0x3C, 1, 1, 1]);
        }

        /// A tentacle has no hit and no death of its own (`Em37_Damage` and
        /// `Em37_Die` jump through tables nothing fills): a shot's
        /// `Routine_0` 2 or 3 is put back to the routines it found
        /// (`+0x1fc`) and the move runs on the same tick.
        #[test]
        fn a_shot_at_a_tentacle_is_shrugged_off() {
            for shot in [2, 3] {
                let setup = format!(
                    "w.r = {{ [0] = {shot}, 5, 0, 0 }} LAST = {{ [0] = 1, 6, 1, 0 }}
                     w.vars[1] = 1 w.vars[4] = 0x100"
                );
                let (lua, log) = arm(&setup, 1, &["joint", "clip"]);
                assert_eq!(log, ["joint(128)"], "{shot}");
                let state: Vec<i64> = eval(&lua, "return { w.r[0], w.r[1], w.r[2], w.vars[4] }");
                assert_eq!(state, [1, 6, 1, 0xC0]);
            }
        }

        /// The scene's swing (`Em37_K_mv03`) turns past 0x2134 on the way
        /// out and past -0x418 on the way back, where the sway's turns are
        /// 8000 and -0x224, and both halve the core's `+0x18` word each tick
        /// of the way out, toward minus infinity as the original's shift.
        #[test]
        fn the_scenes_swing_turns_further_out_and_the_core_settles() {
            let scene = "w.r = { [0] = 1, 0, 5, 0 } w.vars[0] = 3 w.vars[2] = 1 w.vars[4] = 5 ";
            let swing = |setup: &str| {
                let (lua, _) = body(&[scene, setup].concat(), 1, &[]);
                eval::<Vec<i64>>(
                    &lua,
                    "return { w.vars[1], w.vars[2], w.vars[4], w.vars[12] }",
                )
            };
            assert_eq!(
                swing("w.vars[1] = 1 w.vars[12] = 0x212F"),
                [1, 1, 5, 0x2134]
            );
            assert_eq!(
                swing("w.vars[1] = 1 w.vars[12] = 0x2130"),
                [2, 0, 8, 0x2135]
            );
            assert_eq!(
                swing("w.vars[1] = 2 w.vars[12] = -0x413"),
                [2, 1, 5, -0x418]
            );
            assert_eq!(
                swing("w.vars[1] = 2 w.vars[12] = -0x414"),
                [1, 0, 6, -0x419]
            );
            for mode in [0, 3] {
                for (rest, halved) in [(0x101, 0x80), (-3, -2), (1, 0), (0, 0)] {
                    let setup = format!(
                        "w.r = {{ [0] = 1, 0, 5, 0 }} w.vars[0] = {mode} w.vars[1] = 1
                         w.vars[15] = {rest}"
                    );
                    let (lua, _) = body(&setup, 1, &[]);
                    assert_eq!(
                        eval::<i64>(&lua, "return w.vars[15]"),
                        halved,
                        "mode {mode}, {rest}"
                    );
                }
            }
        }

        /// `Em_36`'s counters: under `+0x226`'s bit 0, `+0x221` counts down
        /// and each time it passes 0 it starts at 15 again and `+0x222`
        /// loses one, which at 0 clears the bit; `+0x229`, the core's wait
        /// before its next lunge, counts down to 0 after the routine.
        #[test]
        fn the_stagger_and_the_cores_wait_run_down() {
            let still = "w.r = { [0] = 1, 0, 5, 0 } w.vars[1] = 1 ";
            let stagger = |setup: &str, ticks: usize| {
                let (lua, _) = body(&[still, setup].concat(), ticks, &[]);
                eval::<(i64, i64, i64)>(&lua, "return w.vars[5] or 0, w.vars[6] or 0, FLAGS")
            };
            assert_eq!(
                stagger("FLAGS = 1 w.vars[5] = 3 w.vars[6] = 2", 1),
                (2, 2, 1)
            );
            assert_eq!(
                stagger("FLAGS = 1 w.vars[5] = 0 w.vars[6] = 2", 1),
                (15, 1, 1)
            );
            assert_eq!(
                stagger("FLAGS = 1 w.vars[5] = 0 w.vars[6] = 2", 17),
                (15, 0, 0)
            );
            assert_eq!(
                stagger("FLAGS = 9 w.vars[5] = 0 w.vars[6] = 1", 1),
                (15, 0, 8)
            );
            assert_eq!(
                stagger("FLAGS = 0 w.vars[5] = 3 w.vars[6] = 2", 1),
                (3, 2, 0)
            );
            let wait = |from: i64, ticks: usize| {
                let setup = format!("{still} w.vars[11] = {from}");
                eval::<i64>(&body(&setup, ticks, &[]).0, "return w.vars[11]")
            };
            assert_eq!(
                (wait(3, 1), wait(3, 3), wait(3, 5), wait(0, 1)),
                (2, 0, 0, 0)
            );
        }

        /// `Em37_Init` reads `Type`'s low twelve bits: a tentacle placed
        /// with bits above them is still put at its root on the body, or
        /// held off it with 1.
        #[test]
        fn a_tentacles_type_is_its_low_twelve_bits() {
            let init = |kind: u32| {
                let (lua, _) = arm(&format!("KIND = {kind} POS = {{ 7, 8, 9 }}"), 1, &[]);
                eval::<Vec<i64>>(&lua, "return { w.r[1], w.vars[1], POS[1], POS[2], POS[3] }")
            };
            assert_eq!(init(0x8000), [8, 0, 100 + 1615, 200 - 706, 300 - 2440]);
            assert_eq!(init(0x8001), [15, 1, 7, 8, 9]);
            assert_eq!(init(2), [8, 0, 7, 8, 9]);
        }

        /// `Em36_mv01_br`, the volley: its first tick starts every
        /// tentacle's lash and picks one of four orders by two `Rnd`s; clip
        /// 5's frames 0, 7, 10 and 15 start each one's lash again in that
        /// order, and frames 55 and 61 send them, two by two, into the
        /// lash's step 7. It walks at half as fast again as the clip, to
        /// no further than 12000, under `+0x226`'s 2.
        #[test]
        fn the_volley_walks_and_sends_the_tentacles_out_in_an_order() {
            let names = ["clip", "set_slot", "sound", "spd", "joint", "add_speed"];
            let lash = |slot: u8, step: u8| format!("set_slot_routines({slot},1,11,{step},0)");
            let start = "w.r = { [0] = 1, 1, 0, 0 } w.vars[1] = 1 w.draws = { 1, 0x14 }
                         MOVE_CNT = 0 SPEED_X = 10 ";
            let (lua, log) = body(start, 1, &names);
            let mut expected = vec!["clip(5,0,31)".to_string()];
            expected.extend(all_arms("set_slot_routines(N,1,11,0,0)"));
            expected.extend(["sound(10)".into(), lash(4, 0), "spd()".into()]);
            expected.extend(["joint(128)".into(), "add_speed_xz()".into()]);
            assert_eq!(log, expected);
            let state: Vec<i64> = eval(&lua, "return { w.r[2], w.timers[3], FLAGS, SPEED_X }");
            assert_eq!(state, [1, 2, 2, 15]);
            let walk = |setup: &str| {
                let going = "w.r = { [0] = 1, 1, 1, 0 } w.vars[1] = 1 w.timers[3] = 2 ";
                let (lua, log) = body(&[going, setup].concat(), 1, &names);
                (log, eval::<(i64, i64)>(&lua, "return w.r[2], SPEED_X"))
            };
            let step = ["spd()", "joint(128)", "add_speed_xz()"].map(String::from);
            let with = |calls: &[String]| [calls, &step[..]].concat();
            assert_eq!(walk("MOVE_CNT = 1 SPEED_X = -5"), (step.to_vec(), (1, -8)));
            assert_eq!(walk("MOVE_CNT = 7").0, with(&[lash(1, 0)]));
            assert_eq!(walk("MOVE_CNT = 10").0, with(&[lash(3, 0)]));
            assert_eq!(walk("MOVE_CNT = 15").0, with(&[lash(2, 0)]));
            let two = [lash(4, 7), lash(3, 7), "sound(9)".into()];
            assert_eq!(walk("MOVE_CNT = 0x37").0, with(&two));
            assert_eq!(walk("MOVE_CNT = 0x3D").0, with(&[lash(1, 7), lash(2, 7)]));
            assert_eq!(walk("MOVE_CNT = 0x5A").0, with(&["sound(11)".into()]));
            assert_eq!(walk("POS = { 11999, 0, 0 }").0, step);
            assert_eq!(walk("POS = { 12000, 0, 0 }").0, step[..2]);
            assert_eq!(walk("ENDS = true").1.0, 2);
            // Another order.
            let other = "w.r = { [0] = 1, 1, 1, 0 } w.vars[1] = 1 w.timers[3] = 1 MOVE_CNT = 0x3D";
            assert_eq!(body(other, 1, &["set_slot"]).1, [lash(3, 7), lash(1, 7)]);
        }

        /// The volley's end on clip 2: its frames 15 and 25 send the
        /// tentacles into the lash's step 9, and frame 85 ends it in the
        /// idle, `+0x226`'s 2 down again.
        #[test]
        fn the_volley_ends_by_letting_the_tentacles_go() {
            let names = ["clip", "set_slot", "sound", "joint"];
            let lash = |slot: u8| format!("set_slot_routines({slot},1,11,9,0)");
            let end = |setup: &str| {
                let ending = "w.vars[1] = 1 w.timers[3] = 2 ";
                let (lua, log) = body(&[ending, setup].concat(), 1, &names);
                let state: Vec<i64> = eval(&lua, "return { w.r[1], w.r[2], FLAGS }");
                (log, state)
            };
            let (log, state) = end("w.r = { [0] = 1, 1, 2, 0 }");
            assert_eq!(log, ["clip(2,0,31)", "sound(10)", "joint(128)"]);
            assert_eq!(state, [1, 3, 2]);
            let going = "w.r = { [0] = 1, 1, 3, 0 } ";
            let at = |frame: u8| end(&format!("{going} MOVE_CNT = {frame}"));
            assert_eq!(at(15).0, ["joint(128)".to_string(), lash(1), lash(2)]);
            let late = [
                "joint(128)".to_string(),
                lash(4),
                lash(3),
                "sound(9)".into(),
            ];
            assert_eq!(at(25).0, late);
            assert_eq!(at(84), (vec!["joint(128)".to_string()], vec![1, 3, 2]));
            assert_eq!(at(85), (vec!["joint(128)".to_string()], vec![0, 0, 0]));
        }

        /// `Em36_mv00_br`'s first tick: 120 to 151 ticks on clip 0 by a
        /// `Rnd`, and a mood by two more, which is 0 within 7000. Back of
        /// 8000, or with the player more than 11000 off, it starts the
        /// volley at once with all four tentacles free, and with one out
        /// sends none for 10 ticks.
        #[test]
        fn the_idle_starts_the_volley_from_the_back_of_the_car() {
            let names = ["clip", "joint", "set_slot"];
            let idle = |setup: &str| {
                let start = "w.r = { [0] = 1, 0, 0, 0 } w.vars[1] = 1 ";
                let (lua, log) = body(&[start, setup].concat(), 1, &names);
                let state: Vec<i64> = eval(
                    &lua,
                    "return { w.r[1], w.r[2], w.timers[0], w.timers[2], w.timers[3], w.drawn }",
                );
                (log, state)
            };
            let back = "POS = { 5166, 0, 0 } DIST = 9000 w.draws = { 0x2F, 1, 0x0E } ";
            let (log, state) = idle(back);
            assert_eq!(log, ["clip(0,0,31)"]);
            assert_eq!(state, [1, 0, 0x0F + 0x78, 0, 0, 1]);
            let (log, state) = idle(&[back, "w.vars[10] = 0x20"].concat());
            assert_eq!(log, ["clip(0,0,31)", "joint(128)"]);
            assert_eq!(state, [0, 1, 9, 7, 1, 3]);
            let (_, state) = idle(&[back, "w.vars[10] = 2"].concat());
            assert_eq!(state[..2], [0, 1], "one that is cut isn't free either");
            let near = "POS = { 10012, 0, 0 } DIST = 5522 w.draws = { 0x2F, 1, 0x0E }";
            assert_eq!(idle(near).1, [0, 1, 0x0F + 0x78 - 1, 0, 0, 3]);
            let far = "POS = { 10012, 0, 0 } DIST = 11001 w.draws = { 0x2F, 1, 0x0E }";
            assert_eq!(idle(far).1, [1, 0, 0x0F + 0x78, 0, 0, 1]);
            let mid = "POS = { 8000, 0, 0 } DIST = 11000 w.draws = { 0x2F, 1, 0x0E }";
            assert_eq!(idle(mid).1, [0, 1, 0x0F + 0x78 - 1, 7, 0, 3]);
        }

        /// Each 16th tick of the idle sends a free tentacle, chosen by a
        /// `Rnd`, to strike (routine 3) or stab (13) by two more and its
        /// mood (`0x52ad68`), until its time is up. Then, once no tentacle
        /// is still out, it starts the charge or the volley by where it
        /// stands, how far the player is and its `Rnd`s.
        #[test]
        fn the_idle_sends_a_free_tentacle_every_16th_tick() {
            let going = "w.r = { [0] = 1, 0, 1, 0 } w.vars[1] = 1 ";
            let sent = |setup: &str| {
                let (lua, log) = body(&[going, setup].concat(), 1, &["set_slot", "sound"]);
                let state: Vec<i64> = eval(
                    &lua,
                    "return { w.r[1], w.timers[0], w.timers[2], w.timers[3], w.drawn }",
                );
                (log, state)
            };
            let sends = "w.timers[0] = 0x80 w.timers[2] = 3 w.vars[10] = 0x42 DIST = 8000 ";
            let (log, state) = sent(&[sends, "w.draws = { 1, 2, 5 }"].concat());
            assert_eq!(log, ["set_slot_routines(4,1,3,0,0)"]);
            assert_eq!(state, [0, 0x7F, 3, 0, 3]);
            let (log, _) = sent(&[sends, "w.draws = { 1, 0, 4 }"].concat());
            assert_eq!(log, ["set_slot_routines(1,1,13,0,0)"]);
            let (log, state) = sent(&[sends, "w.draws = { 1, 0, 4 } DIST = 6999"].concat());
            assert_eq!(log, ["set_slot_routines(1,1,3,0,0)"]);
            assert_eq!(state[2], 0, "the mood within 7000");
            for none in ["w.timers[0] = 0x81", "w.timers[3] = 1", "w.vars[10] = 0x5A"] {
                let (log, state) = sent(&[sends, none].concat());
                assert_eq!((log.len(), state[4]), (0, 0), "{none}");
            }
            let (log, state) =
                sent(&[sends, "ENDS = true w.timers[0] = 5 w.draws = { 1 }"].concat());
            assert_eq!((log, state[4]), (vec!["sound(9)".to_string()], 1));
            let (log, _) = sent(&[sends, "ENDS = true w.timers[0] = 5 w.draws = { 4 }"].concat());
            assert_eq!(log, [""; 0]);
            // Its time is up.
            let up = |setup: &str| sent(&["w.timers[0] = 1 ", setup].concat()).1;
            assert_eq!(
                up("w.vars[10] = 0x10 POS = { 5000, 0, 0 }"),
                [0, 0, 0, 1, 0]
            );
            assert_eq!(
                up("w.vars[10] = 0x11 POS = { 5000, 0, 0 } w.draws = { 1, 1 }")[0],
                1
            );
            let at = |x: i32, dist: i32, draws: &str| {
                let state = up(&format!(
                    "POS = {{ {x}, 0, 0 }} DIST = {dist} w.draws = {draws}"
                ));
                (state[0], state[4])
            };
            assert_eq!(at(5000, 8000, "{ 1, 1 }"), (1, 2));
            assert_eq!(at(5000, 8000, "{ 4, 1 }"), (3, 2));
            assert_eq!(at(5000, 8000, "{ 4, 2 }"), (1, 2));
            assert_eq!(at(8000, 8000, "{ 4 }"), (3, 1));
            assert_eq!(at(8000, 8000, "{ 1 }"), (1, 1));
            assert_eq!(at(9500, 8000, "{ 1, 2 }"), (3, 2));
            assert_eq!(at(9500, 8000, "{ 1, 1 }"), (1, 2));
            assert_eq!(at(10000, 8000, "{ 1, 1 }"), (3, 2));
            assert_eq!(at(10000, 10001, "{ 1, 1 }"), (1, 2));
            assert_eq!(at(10000, 10001, "{ 1, 2 }"), (3, 2));
        }

        /// `Em37_K_mv00`'s end: within 6000 of a player it faces, who isn't
        /// being struck, with its wait over and `+0x226`'s 4 down, the
        /// core starts its lunge (mode 1).
        #[test]
        fn the_core_lunges_at_a_player_it_faces_within_6000() {
            let sway = "w.r = { [0] = 1, 0, 5, 0 } w.vars[1] = 1 ";
            let mode = |setup: &str| {
                let (lua, _) = body(&[sway, setup].concat(), 1, &[]);
                eval::<(i64, i64)>(&lua, "return w.vars[0] or 0, w.vars[1]")
            };
            assert_eq!(mode("DIST = 5999"), (1, 0));
            assert_eq!(mode("DIST = 5999 w.vars[1] = 2"), (1, 0));
            assert_eq!(mode("DIST = 6000"), (0, 1));
            assert_eq!(mode("DIST = 5999 TURN = 0x80"), (0, 1));
            assert_eq!(mode("DIST = 5999 PL_DC = 1"), (0, 1));
            assert_eq!(mode("DIST = 5999 FLAGS = 4"), (0, 1));
            assert_eq!(mode("DIST = 5999 w.vars[11] = 2"), (0, 1));
            assert_eq!(mode("DIST = 5999 w.vars[11] = 1"), (1, 0));
        }

        /// `Em37_K_mv01`: the core draws back faster by 0x20 a tick to
        /// -0xfd0, then shoots out faster by 0x100 a tick with its box (500
        /// a tick to 0xe74) and the body an eighth as fast, to no further
        /// than 12000, shaking the room past a speed of 0x50. A player
        /// within 1500 of the point 900 ahead of its box is struck for 40
        /// (60 in hard mode), staggers and bleeds for ten ticks with twelve
        /// `Rnd`s each, whatever step of the lunge they fall in.
        #[test]
        fn the_cores_lunge_draws_back_shoots_out_and_bites() {
            let state = "return { w.vars[1], w.vars[3], w.vars[12], w.vars[15], w.vars[21] or 0,
                         POS[1], w.vars[9] or 0, w.vars[2] or 0, w.drawn }";
            let names = ["pl_", "sound", "point_within", "effect", "player_part"];
            let lunge = |setup: &str, ticks: usize| {
                let start = "w.r = { [0] = 1, 0, 5, 0 } w.vars[0] = 1 ";
                let (lua, log) = body(&[start, setup].concat(), ticks, &names);
                (log, eval::<Vec<i64>>(&lua, state))
            };
            let back = "w.vars[2] = 7 w.vars[4] = 9 w.vars[12] = 100 w.vars[15] = 9";
            assert_eq!(lunge(back, 1).1, [1, 0x20, 100, 4, 0, 0, 0, 0, 0]);
            assert_eq!(
                lunge(back, 2).1,
                [1, 0x40, 100 - 0x20, 2 + 0x10, 0, 0, 0, 0, 0]
            );
            let turn = "w.vars[1] = 1 w.vars[3] = 0x200 ";
            let (_, at) = lunge(&[turn, "w.vars[12] = -0xDD0"].concat(), 1);
            assert_eq!(at[..4], [1, 0x220, -0xFD0, 0x100]);
            let (_, at) = lunge(&[turn, "w.vars[12] = -0xDD1"].concat(), 1);
            assert_eq!(at[..4], [2, 0x220, -0xFD1, 0x100]);
            // Out.
            let out = "w.vars[1] = 2 w.vars[3] = 0x300 w.vars[12] = -0x400 w.vars[15] = 0x100
                       w.vars[21] = 0x898 w.vars[22] = 11648 w.vars[23] = -23400
                       POS = { 9448, 0, -23400 } ";
            let (log, at) = lunge(out, 1);
            assert_eq!(log, ["point_within(12548,-23400,1500)"]);
            assert_eq!(
                at,
                [2, 0x400, -0x100, 0x400, 0x898 + 500, 9448 + 0x60, 4, 0, 0]
            );
            let (_, at) = lunge(&[out, "w.vars[3] = 0x50 POS = { 11990, 0, 0 }"].concat(), 1);
            assert_eq!(at[5..7], [11990 + 10, 0]);
            let (_, at) = lunge(&[out, "w.vars[3] = 0x58 POS = { 11990, 0, 0 }"].concat(), 1);
            assert_eq!(at[5..7], [11990, 4]);
            let (log, at) = lunge(
                &[
                    out,
                    "w.vars[12] = -0x2FF w.vars[15] = 0x12C5 w.vars[21] = 0xE00",
                ]
                .concat(),
                1,
            );
            assert_eq!(log, ["sound(6)", "point_within(12548,-23400,1500)"]);
            assert_eq!(at[..5], [3, 0x400, 0, 0x15C5, 0xE74]);
            // The bite.
            let bite = [
                out,
                "NEAR = true w.draws = { 1, 2, 3, 4, 5, 6, 7, 9, 10, 11, 12, 13 } ",
            ]
            .concat();
            let (log, at) = lunge(&bite, 1);
            assert_eq!(
                log,
                [
                    "point_within(12548,-23400,1500)",
                    "pl_life_down(40,true)",
                    "pl_set_routine(2,2,0,0)",
                    "pl_hold()",
                    "sound(14)",
                    "effect(0,0,10108,0,4,1200,58,130)",
                    "effect(0,1,10124,0,4,1400,66,134)",
                    "player_part_effect(0,1,6144,0,0,236,0,234)",
                ]
            );
            assert_eq!(at[7..], [9, 12]);
            assert_eq!(
                eval::<i64>(
                    &body(
                        &["w.r = { [0] = 1, 0, 5, 0 } w.vars[0] = 1 ", &bite].concat(),
                        1,
                        &[]
                    )
                    .0,
                    "return PL_DC"
                ),
                0x80
            );
            let hard = lunge(&[&bite, "w.hard = true"].concat(), 1).0;
            assert_eq!(hard[1], "pl_life_down(60,true)");
            // A player being struck is bitten only in a tentacle's first two
            // throws, alive, with no bite still bleeding.
            let bitten =
                |setup: &str| lunge(&[&bite, "PL_DC = 0x85 ", setup].concat(), 1).0.len() > 1;
            assert!(!bitten(""));
            assert!(bitten("PL_R = { [0] = 5, 1 } PL_LIFE = 0"));
            assert!(!bitten("PL_R = { [0] = 5, 2 }"));
            assert!(!bitten("PL_R = { [0] = 2, 1 }"));
            assert!(!bitten("PL_R = { [0] = 5, 1 } PL_LIFE = -1"));
            // One still bleeding (which bleeds on, so more than the test's call).
            let (log, at) = lunge(
                &[&bite, "PL_DC = 0x85 PL_R = { [0] = 5, 1 } w.vars[2] = 3"].concat(),
                1,
            );
            assert_eq!((log.len(), at[7]), (4, 2));
        }

        /// The lunge's end: out past 0x15c4 the core shakes for 16 ticks,
        /// then draws in by 0x40 a tick, 0x60 while the player is within
        /// 3000, its box back by 15 a tick to 0x898; in, it sways again
        /// with 5 ticks before its next lunge.
        #[test]
        fn the_cores_lunge_shakes_and_draws_in() {
            let state = "return { w.vars[0], w.vars[1], w.vars[4] or 0, w.vars[15] or 0,
                         w.vars[21] or 0, w.vars[11] or 0 }";
            let lunge = |setup: &str| {
                let start = "w.r = { [0] = 1, 0, 5, 0 } w.vars[0] = 1 w.vars[12] = 0 ";
                let (lua, log) = body(&[start, setup].concat(), 1, &["point_within"]);
                (log, eval::<Vec<i64>>(&lua, state))
            };
            let shake = "w.vars[1] = 3 w.vars[15] = 0x1600 ";
            assert_eq!(
                lunge(&[shake, "w.vars[4] = 15"].concat()).1[..4],
                [1, 3, 14, 0x1640]
            );
            assert_eq!(
                lunge(&[shake, "w.vars[4] = 14"].concat()).1[..4],
                [1, 3, 13, 0x1540]
            );
            assert_eq!(
                lunge(&[shake, "w.vars[4] = 0"].concat()).1[..4],
                [1, 4, -1, 0x1540]
            );
            let draw = "w.vars[1] = 4 w.vars[22] = 100 w.vars[23] = 7 ";
            let (log, at) = lunge(&[draw, "w.vars[15] = 0x100 w.vars[21] = 0xE74"].concat());
            assert_eq!(log, ["point_within(1000,7,3000)"]);
            assert_eq!(at, [1, 4, 0, 0xC0, 0xE74 - 15, 0]);
            let (_, at) =
                lunge(&[draw, "w.vars[15] = 0x100 w.vars[21] = 0x8A0 NEAR = true"].concat());
            assert_eq!(at, [1, 4, 0, 0xA0, 0x898, 0]);
            let (_, at) = lunge(&[draw, "w.vars[15] = 0x3F w.vars[21] = 0x898"].concat());
            assert_eq!(at, [0, 0, 0, 0, 0x898, 5]);
            let (_, at) = lunge(&[draw, "w.vars[15] = 0x40 w.vars[21] = 0x898"].concat());
            assert_eq!(at, [1, 4, 0, 0, 0x898, 0]);
        }

        /// `Em37_mv0b_br`, the volley's lash: one of four ways by a `Rnd`
        /// (`0x52b3e8`), from the body, its bit of the body's `+0x228`
        /// down; then the whip's growth, swing and strike.
        #[test]
        fn the_lash_points_one_of_four_ways_and_grows_out() {
            let names = ["clip", "joint", "sound", "slot_var_bits"];
            let state =
                "return { w.r[2], w.vars[1], w.vars[4], w.timers[0], w.timers[1], w.timers[2],
                         HIDDEN, ANGLE, CDIR[1], CDIR[2], w.drawn }";
            let start = "w.r = { [0] = 1, 11, 0, 0 } w.vars[0] = 1 w.vars[1] = 2 w.vars[4] = 0x300
                         w.timers[2] = 5 ";
            let (lua, log) = arm(&[start, "w.draws = { 6 }"].concat(), 1, &names);
            assert_eq!(
                log,
                [
                    "clip(0,0,0)",
                    "sound(0)",
                    "slot_var_bits(0,10,32,0)",
                    "joint(64)",
                    "slot_var_bits(0,7,4,0)"
                ]
            );
            assert_eq!(
                eval::<Vec<i64>>(&lua, state),
                [1, 0, 0, 8, 0x3C, 0, 0, 0, 3072, 128 - 0x40, 1]
            );
            let dir = |k: u8, draw: u8| {
                let setup =
                    format!("w.r = {{ [0] = 1, 11, 0, 0 }} w.vars[0] = {k} w.draws = {{ {draw} }}");
                eval::<(i64, i64)>(&arm(&setup, 1, &[]).0, "return CDIR[1], CDIR[2] + 0x40")
            };
            assert_eq!(
                (dir(0, 0), dir(1, 4), dir(3, 3)),
                ((1920, 128), (64, -64), (1920, 128))
            );
            assert_eq!((dir(2, 1), dir(3, 2)), ((896, 128), (1280, 128)));
            // Full out with its tip out of the car, it strikes: the room
            // shakes, and it stays on the body.
            let full = "w.r = { [0] = 1, 11, 3, 0 } w.vars[0] = 1 w.vars[4] = 0x1000
                        w.timers[1] = 8 PART_Z = { [0] = 0x200, 0x100, 0x100, 0x61 } ";
            let (lua, log) = arm(&[full, "TIP = { 0, 1, -23000 }"].concat(), 2, &names);
            assert_eq!(
                log,
                [
                    "slot_var_bits(0,7,4,0)",
                    "sound(2)",
                    "slot_var_bits(0,7,4,4)"
                ]
            );
            let struck: Vec<i64> = eval(
                &lua,
                "return { w.r[2], w.vars[1] or 0, w.vars[3], w.vars[11], w.timers[0], w.timers[2] }",
            );
            assert_eq!(struck, [5, 0, 6, 1, 0x3B, 1]);
        }

        /// A lash that has struck stays where it struck while the body
        /// carries its root on: its length is what it was by what is left
        /// of the 0x2000 to where it reaches. The body's step 7 lasts 91
        /// ticks, 74 of which shake it, and its step 9 lets it out to that
        /// length again and draws it in.
        #[test]
        fn the_struck_lash_stretches_as_the_body_walks_on() {
            let names = ["clip", "joint", "sound"];
            let state =
                "return { w.r[0], w.r[1], w.r[2], w.vars[4], w.vars[9] or 0, w.vars[10] or 0,
                         w.vars[2] or 0, w.timers[0], w.timers[2], w.drawn }";
            let lash = |setup: &str| {
                let start =
                    "w.vars[0] = 1 w.vars[1] = 1 PART_Z = { [0] = 0x200, 0x100, 0x100, 0x61 } ";
                let (lua, log) = arm(&[start, setup].concat(), 1, &names);
                (log, eval::<Vec<i64>>(&lua, state))
            };
            let wait =
                "w.r = { [0] = 1, 11, 5, 0 } w.vars[4] = 0xF00 POS = { 4000, 0, 0 } w.timers[2] = 1
                        w.timers[1] = 0x20 ";
            assert_eq!(
                lash(&[wait, "w.timers[0] = 4"].concat()).1[2..8],
                [5, 0xF00, 0, 0, 0, 3]
            );
            let (log, at) = lash(&[wait, "w.timers[0] = 0"].concat());
            assert_eq!(log, ["clip(0,0,63)"]);
            assert_eq!(at[2..8], [6, 0xF00, 4000 + 0x2000, 0xF00, 0, 8]);
            let stuck = "w.vars[9] = 12192 w.vars[10] = 0x1000 w.timers[0] = 8 w.timers[2] = 1 ";
            let held = [stuck, "w.r = { [0] = 1, 11, 6, 0 } "].concat();
            assert_eq!(
                lash(&[&held, "POS = { 4000, 0, 0 }"].concat()).1[2..9],
                [6, 0x1000, 12192, 0x1000, 1, 0, 1]
            );
            assert_eq!(lash(&[&held, "POS = { 5024, 0, 0 }"].concat()).1[3], 0xE00);
            assert_eq!(lash(&[&held, "POS = { 5025, 0, 0 }"].concat()).1[3], 0xDF0);
            // The body's step 7.
            let shaken = [stuck, "w.r = { [0] = 1, 11, 7, 0 } POS = { 5024, 0, 0 } "].concat();
            let (log, at) = lash(&[&shaken, "w.timers[0] = 3"].concat());
            assert_eq!(log, ["clip(0,0,63)"]);
            assert_eq!(at[2..], [7, 0xE00, 12192, 0x1000, 0, 4, 0, 0]);
            let (_, at) = lash(&[&shaken, "w.timers[0] = 6 w.draws = { 1, 2, 3 }"].concat());
            assert_eq!(at[7..], [7, 0, 3]);
            assert_eq!(lash(&[&shaken, "w.timers[0] = 0x50"].concat()).1[9], 0);
            assert_eq!(lash(&[&shaken, "w.timers[0] = 0x5A"].concat()).1[2], 8);
            let (log, at) =
                lash(&[stuck, "w.r = { [0] = 1, 11, 8, 0 } POS = { 5024, 0, 0 }"].concat());
            assert_eq!(
                (log, at[3], at[8]),
                (vec!["clip(0,0,63)".to_string()], 0xE00, 0)
            );
            // The body's step 9.
            let out = [
                stuck,
                "w.r = { [0] = 1, 11, 9, 0 } w.vars[2] = 1 CDIR = { 5, 9 } ",
            ]
            .concat();
            let (log, at) = lash(&[&out, "w.vars[4] = 0xE00"].concat());
            assert_eq!(log, ["joint(64)"]);
            assert_eq!(at[2..7], [9, 0xE80, 12192, 0x1000, 1]);
            let (log, at) = lash(&[&out, "w.vars[4] = 0xF81"].concat());
            assert_eq!(log, ["sound(0)", "joint(64)"]);
            assert_eq!(at[2..7], [10, 0x1000, 12192, 0x1000, 0]);
            let back = "w.r = { [0] = 1, 11, 10, 0 } w.timers[0] = 0x5B CDIR = { 5, 9 } ";
            let (log, at) = lash(&[back, "w.vars[4] = 0x5B"].concat());
            assert_eq!(log, ["joint(64)"]);
            assert_eq!((at[..4].to_vec(), at[7]), (vec![1, 11, 10, 0], 0x5C));
            let (_, at) = lash(&[back, "w.vars[4] = 0x5A"].concat());
            assert_eq!(at[..4], [1, 0, 0, 0]);
        }

        /// A lash stuck in the car: its step 6 takes `Be_flg`'s `0x800`
        /// from part 1, so the draw puts it its whole way from part 0
        /// whatever the length, and step 9 gives it back once the lash is
        /// let out to its length again.
        #[test]
        fn a_stuck_lashs_second_part_is_its_whole_way_out() {
            let whole = |setup: &str| {
                let start = "w.vars[0] = 1 w.vars[1] = 1 w.vars[9] = 12192 w.vars[10] = 0x1000
                             PART_Z = { [0] = 0x200, 0x100, 0x100, 0x61 } w.timers[0] = 8
                             w.timers[2] = 1 CDIR = { 5, 9 } ";
                let (lua, log) = arm(&[start, setup].concat(), 1, &["stretch_part(1"]);
                (eval::<i64>(&lua, "return w.vars[14] or 0"), log[0].clone())
            };
            let all = "stretch_part(1,4096,4096,4096)".to_string();
            let struck = "w.r = { [0] = 1, 11, 6, 0 } POS = { 5024, 0, 0 }";
            assert_eq!(whole(struck), (1, all.clone()));
            let out = "w.r = { [0] = 1, 11, 9, 0 } w.vars[2] = 1 w.vars[14] = 1 ";
            assert_eq!(whole(&[out, "w.vars[4] = 0xE00"].concat()), (1, all));
            assert_eq!(
                whole(&[out, "w.vars[4] = 0xE00 w.vars[10] = 0xE40"].concat()),
                (0, "stretch_part(1,3648,4096,4096)".to_string())
            );
        }

        /// The lash grows out as the whip does: on clip 0 faster by 8 a
        /// tick and, past 0xc00, on clip 2 faster by 0x10, swinging down
        /// by `Timer1`, which falls by 4 a tick but on clip 2; at 0x1000 it
        /// is full out, with sound 15.
        #[test]
        fn the_lash_grows_out_on_two_clips() {
            let state = "return { w.r[2], w.vars[4], w.timers[0], w.timers[1], CDIR[2] }";
            let grow = |setup: &str| {
                let start = "w.vars[0] = 1 w.timers[1] = 0x10 ";
                let (lua, log) = arm(&[start, setup].concat(), 1, &["clip", "joint", "sound"]);
                (log, eval::<Vec<i64>>(&lua, state))
            };
            let one = "w.r = { [0] = 1, 11, 1, 0 } w.timers[0] = 8 ";
            let (log, at) = grow(&[one, "w.vars[4] = 0xBF8"].concat());
            assert_eq!(log, ["joint(64)"]);
            assert_eq!(at, [1, 0xC00, 0x10, 0xC, -0x10]);
            let (log, at) = grow(&[one, "w.vars[4] = 0xBF9"].concat());
            assert_eq!(log, ["joint(64)", "clip(2,0,31)"]);
            assert_eq!(at, [2, 0xC01, 0x10, 0xC, -0x10]);
            let two = "w.r = { [0] = 1, 11, 2, 0 } w.timers[0] = 0x20 ";
            let (log, at) = grow(&[two, "w.vars[4] = 0xFE0"].concat());
            assert_eq!(log, ["joint(128)"]);
            assert_eq!(at, [2, 0x1000, 0x30, 0x10, -0x10]);
            let (log, at) = grow(&[two, "w.vars[4] = 0xFE1"].concat());
            assert_eq!(log, ["joint(128)", "sound(15)"]);
            assert_eq!(at, [3, 0x1000, 0x30, 0xC, -0x10]);
        }

        /// The lash's bends, what it adds to its four parts' `Cdir_z`
        /// (`e:turn_part`): none as it starts (its clip's frame puts them
        /// back, which the engine does); the curl where it struck, taken
        /// back once the parts would bend past straight; and the uncurling
        /// and the shake of the body's step 7, one way on even ticks and
        /// the other on odd. Let out and drawn in, it swings by 1 a tick.
        #[test]
        fn the_lash_curls_shakes_and_swings_back() {
            let state = "return { BENT[0], BENT[1], BENT[2], BENT[3], w.timers[0], w.timers[1],
                         w.timers[2], POS[1], POS[2], POS[3], CDIR[2], w.drawn }";
            let lash = |setup: &str| {
                let start = "w.vars[0] = 1 w.vars[1] = 1 POS = { 100, 200, 300 } CDIR = { 5, 9 } ";
                eval::<Vec<i64>>(&arm(&[start, setup].concat(), 1, &[]).0, state)
            };
            assert_eq!(lash("w.r = { [0] = 1, 11, 0, 0 }")[..4], [0, 0, 0, 0]);
            let struck =
                "w.r = { [0] = 1, 11, 5, 0 } w.timers[0] = 9 w.timers[1] = 0x20 w.timers[2] = 1 ";
            let straight = "PART_Z = { [0] = 0x200, 0x100, 0x100, 0x61 }";
            assert_eq!(
                lash(&[struck, straight].concat())[..7],
                [0x20, -0x20, -0x20, -0x10, 8, 0x1E, 1]
            );
            assert_eq!(lash(struck)[..7], [2, -2, -2, -1, 8, 0, 0]);
            let shaken = "w.r = { [0] = 1, 11, 7, 0 } w.vars[9] = 12192 w.vars[10] = 0x1000
                          w.draws = { 1, 2, 3 } ";
            let at = lash(&[shaken, "w.timers[0] = 3"].concat());
            assert_eq!(
                (&at[..4], &at[7..10], at[11]),
                (&[-6, 6, 6, 3][..], &[100, 200, 300][..], 0)
            );
            let at = lash(&[shaken, "w.timers[0] = 6"].concat());
            assert_eq!(
                (&at[..4], &at[7..10], at[11]),
                (&[-12, 12, 12, 6][..], &[101, 202, 303][..], 3)
            );
            let at = lash(&[shaken, "w.timers[0] = 9"].concat());
            assert_eq!(
                (&at[..4], &at[7..10], at[11]),
                (&[-18, 18, 18, 9][..], &[99, 198, 297][..], 3)
            );
            let at = lash(&[shaken, "w.timers[0] = 0x4F"].concat());
            assert_eq!(
                (&at[..4], &at[7..10], at[11]),
                (&[0, 0, 0, 0][..], &[99, 198, 297][..], 3)
            );
            let at = lash(&[shaken, "w.timers[0] = 0x50"].concat());
            assert_eq!(
                (&at[..4], &at[7..10], at[11]),
                (&[0, 0, 0, 0][..], &[100, 200, 300][..], 0)
            );
            let at = lash(&[shaken, "w.timers[0] = 0x51"].concat());
            assert_eq!((&at[..4], at[11]), (&[4, -4, -4, -2][..], 0));
            let out = "w.r = { [0] = 1, 11, 9, 0 } w.vars[10] = 0x1000 w.vars[4] = 0x100";
            assert_eq!(lash(out)[10], 8);
            let back = "w.r = { [0] = 1, 11, 10, 0 } w.vars[4] = 0x100 w.timers[0] = 4";
            assert_eq!(lash(back)[10], 8);
        }

        /// A lash that touches the player on a tick it swings full out
        /// (`+0x220`'s 2, step 3) takes 15 off their life, to no less than
        /// 0, and staggers them, forward if they face its way and back if
        /// not; not while it grows out, nor a player a blow already holds.
        #[test]
        fn a_swinging_lash_strikes_a_player_it_touches() {
            let names = ["pl_life_down", "pl_set_routine", "pl_hold", "sound"];
            let swing = "w.r = { [0] = 1, 11, 3, 0 } w.vars[1] = 1 w.vars[4] = 0x1000
                         w.timers[2] = 1 w.vars[2] = 6 ";
            let (lua, log) = arm(swing, 1, &names);
            assert_eq!(
                log,
                [
                    "pl_life_down(15,true)",
                    "pl_set_routine(5,0,0,0)",
                    "pl_hold()"
                ]
            );
            assert_eq!(eval::<i64>(&lua, "return PL_DC"), 0x80);
            let (_, log) = arm(&[swing, "FACED = false"].concat(), 1, &names);
            assert_eq!(log[1], "pl_set_routine(5,1,0,0)");
            // The outer boxes' 4 alone isn't the lash's bit.
            assert!(
                arm(&[swing, "w.vars[2] = 4"].concat(), 1, &names)
                    .1
                    .is_empty()
            );
            assert!(arm(&[swing, "PL_DC = 1"].concat(), 1, &names).1.is_empty());
            // On clip 2, still growing, it strikes as well (`Routine_2` 2 runs on into 3).
            let growing =
                "w.r = { [0] = 1, 11, 2, 0 } w.vars[1] = 1 w.vars[4] = 0x800 w.vars[2] = 6";
            assert_eq!(arm(growing, 1, &names).1[0], "pl_life_down(15,true)");
            // On clip 0, coming out, it doesn't.
            let out = "w.r = { [0] = 1, 11, 1, 0 } w.vars[1] = 1 w.vars[4] = 0x800 w.vars[2] = 6";
            assert!(arm(out, 1, &names).1.is_empty());
        }

        /// `Em37_mv03_br`'s way out: it shows, pointing its own way
        /// (`0x52b3b0`) tilted up by 0x240, marked in the body's field, and
        /// grows by 0x40 a tick on clip 0, levelling by 0x20 a tick past
        /// 0x7e8 to no more than 0x20; past 0xc00 a `Rnd` chooses clip 7 or
        /// 8, and on that clip it swings down by 8 on the frames inside its
        /// first window (`0x52b3a8`: 30 to 55, or 38 to 50), full out at
        /// 0x1000 with a `Rnd` for `Timer0`.
        #[test]
        fn the_strike_comes_out_pointing_its_own_way() {
            let names = ["clip", "joint", "sound", "slot_var_bits(0,10"];
            for (k, dir) in [(0, 896), (1, 1088), (2, 2976), (3, 3200)] {
                let start = format!(
                    "w.r = {{ [0] = 1, 3, 0, 0 }} w.vars[0] = {k} w.vars[4] = 9 NECK = 3 ANGLE = 5"
                );
                let (lua, log) = arm(&start, 1, &names);
                assert_eq!(
                    log,
                    [
                        "clip(0,0,0)".to_string(),
                        format!("slot_var_bits(0,10,0,{})", 0x10 << k),
                        "sound(0)".to_string(),
                        "joint(64)".to_string()
                    ]
                );
                let state: Vec<i64> = eval(
                    &lua,
                    "return { w.r[2], NECK, HIDDEN, CDIR[1], CDIR[2], ANGLE, w.vars[4] }",
                );
                assert_eq!(state, [1, 1, 0, dir, -0x240, 0, 0x49]);
            }
            let out = |setup: &str| {
                let grow = "w.r = { [0] = 1, 3, 1, 0 } w.vars[1] = 1 CDIR = { 7, -0x30 } ";
                let (lua, log) = arm(&[grow, setup].concat(), 1, &names);
                let state: Vec<i64> = eval(
                    &lua,
                    "return { w.r[2], w.vars[4], CDIR[2], w.timers[3], w.drawn }",
                );
                (log, state)
            };
            assert_eq!(out("w.vars[4] = 0x7A8").1, [1, 0x7E8, -0x30, 0, 0]);
            assert_eq!(out("w.vars[4] = 0x7A9").1, [1, 0x7E9, -0x10, 0, 0]);
            assert_eq!(out("w.vars[4] = 0x900 CDIR = { 7, 0x10 }").1[2], 0x20);
            let (log, state) = out("w.vars[4] = 0xBC1 w.draws = { 3 }");
            assert_eq!(log, ["joint(64)", "clip(8,0,31)"]);
            assert_eq!(state, [2, 0xC01, -0x10, 1, 1]);
            assert_eq!(
                out("w.vars[4] = 0xBC1 w.draws = { 2 }").0[1],
                "clip(7,0,31)"
            );
            assert_eq!(out("w.vars[4] = 0xBC0").1[0], 1);
            let swing = |setup: &str| {
                let two = "w.r = { [0] = 1, 3, 2, 0 } w.vars[1] = 1 CDIR = { 7, 0x20 } ";
                let (lua, log) = arm(&[two, setup].concat(), 1, &names);
                assert_eq!(log, ["joint(128)"]);
                eval::<Vec<i64>>(
                    &lua,
                    "return { w.r[2], w.vars[4], CDIR[2], w.timers[0], w.drawn }",
                )
            };
            assert_eq!(
                swing("w.vars[4] = 0xF00 MOVE_CNT = 30"),
                [2, 0xF40, 0x20, 0, 0]
            );
            assert_eq!(
                swing("w.vars[4] = 0xF00 MOVE_CNT = 31"),
                [2, 0xF40, 0x28, 0, 0]
            );
            assert_eq!(swing("w.vars[4] = 0xF00 MOVE_CNT = 54")[2], 0x28);
            assert_eq!(swing("w.vars[4] = 0xF00 MOVE_CNT = 55")[2], 0x20);
            // Clip 8's window is 38 to 50.
            assert_eq!(
                swing("w.timers[3] = 1 w.vars[4] = 0xF00 MOVE_CNT = 38")[2],
                0x20
            );
            assert_eq!(
                swing("w.timers[3] = 1 w.vars[4] = 0xF00 MOVE_CNT = 39")[2],
                0x28
            );
            assert_eq!(
                swing("w.timers[3] = 1 w.vars[4] = 0xF00 MOVE_CNT = 49")[2],
                0x28
            );
            assert_eq!(
                swing("w.timers[3] = 1 w.vars[4] = 0xF00 MOVE_CNT = 50")[2],
                0x20
            );
            assert_eq!(
                swing("w.vars[4] = 0xFC1 MOVE_CNT = 1 w.draws = { 0x35 }"),
                [3, 0x1000, 0x20, 15, 1]
            );
            assert_eq!(swing("w.vars[4] = 0xFC0 MOVE_CNT = 1")[..2], [2, 0x1000]);
        }

        /// The strike lands on the frames inside its clip's second window
        /// (60 to 70, or 52 to 60), swinging by 4 more: a player its outer
        /// boxes touched (`+0x220`'s 4), whom no blow holds, while the body
        /// lives, loses 15 and staggers by which way they face, or is
        /// thrown from more than 6000 off, turned to 0x280 by tentacles 0
        /// and 1 and to 0xd80 by 2 and 3; one it kills dies their own
        /// death. The clip's end starts clip 0, which draws it back in.
        #[test]
        fn the_strike_lands_on_a_player_its_outer_boxes_touched() {
            let names = [
                "pl_life_down",
                "pl_set_routine",
                "pl_hold",
                "set_player_angle",
                "sound",
                "clip",
                "joint",
            ];
            let at = |setup: &str| {
                let three = "w.r = { [0] = 1, 3, 3, 0 } w.vars[1] = 1 w.vars[4] = 0x1000
                             w.vars[2] = 6 MOVE_CNT = 61 CDIR = { 7, 0x20 } DIST = 3000 ";
                let (lua, log) = arm(&[three, setup].concat(), 1, &names);
                let state: Vec<i64> = eval(&lua, "return { w.r[2], CDIR[2], PL_DC }");
                (log, state)
            };
            let (log, state) = at("");
            assert_eq!(
                log,
                [
                    "joint(128)",
                    "pl_life_down(15,false)",
                    "pl_set_routine(5,0,0,0)",
                    "pl_hold()",
                    "sound(3)"
                ]
            );
            assert_eq!(state, [3, 0x24, 0x80]);
            assert_eq!(at("FACED = false").0[2], "pl_set_routine(5,1,0,0)");
            let (log, _) = at("DIST = 6001");
            assert_eq!(
                log[2..5],
                [
                    "pl_set_routine(5,2,0,0)",
                    "pl_hold()",
                    "set_player_angle(640)"
                ]
            );
            assert_eq!(
                at("DIST = 6001 w.vars[0] = 1").0[4],
                "set_player_angle(640)"
            );
            assert_eq!(
                at("DIST = 6001 w.vars[0] = 2").0[4],
                "set_player_angle(3456)"
            );
            assert_eq!(at("DIST = 6000").0[2], "pl_set_routine(5,0,0,0)");
            let (log, state) = at("DOWN = 2 DIST = 6001");
            assert_eq!(
                log[1..],
                [
                    "pl_life_down(15,false)",
                    "pl_set_routine(3,0,0,0)",
                    "pl_hold()",
                    "sound(3)"
                ]
            );
            assert_eq!(state[2], 0x80);
            // What keeps it from landing: no touch of the outer boxes, a
            // blow that still holds the player, a dead body, and the frames
            // at and outside the window's ends.
            for (miss, roll) in [
                ("w.vars[2] = 2", 0x24),
                ("PL_DC = 0x80", 0x24),
                ("PL_DC = 1", 0x24),
                ("BODY_LIFE = -1", 0x24),
                ("MOVE_CNT = 60", 0x20),
                ("MOVE_CNT = 70", 0x20),
                ("MOVE_CNT = 40", 0x28),
                ("w.timers[3] = 1 MOVE_CNT = 61", 0x20),
                ("w.timers[3] = 1 MOVE_CNT = 60", 0x20),
                ("w.timers[3] = 1 MOVE_CNT = 52", 0x20),
            ] {
                let (log, state) = at(miss);
                assert_eq!(log, ["joint(128)"], "{miss}");
                assert_eq!(state[1], roll, "{miss}");
            }
            assert_eq!(at("BODY_LIFE = 0").0.len(), 5);
            // The last frame inside each clip's window.
            assert_eq!(at("MOVE_CNT = 69").0.len(), 5);
            assert_eq!(at("w.timers[3] = 1 MOVE_CNT = 53").0.len(), 5);
            assert_eq!(at("w.timers[3] = 1 MOVE_CNT = 59").0.len(), 5);
            let (log, state) = at("ENDS = true MOVE_CNT = 0");
            assert_eq!(log, ["joint(128)", "clip(0,0,31)"]);
            assert_eq!(state[0], 4);
            let back = |len: u16| {
                let four = format!(
                    "w.r = {{ [0] = 1, 3, 4, 0 }} w.vars[0] = 2 w.vars[1] = 1 w.vars[4] = {len}"
                );
                let (lua, log) = arm(&four, 1, &["joint", "slot_var_bits(0,10"]);
                (
                    log,
                    eval::<Vec<i64>>(&lua, "return { w.r[1], w.r[2], w.vars[4] }"),
                )
            };
            assert_eq!(back(0x40), (vec!["joint(128)".to_string()], vec![3, 4, 0]));
            let (log, state) = back(0x3F);
            assert_eq!(log, ["joint(128)", "slot_var_bits(0,10,64,0)"]);
            assert_eq!(state, [0, 0, 0]);
        }

        /// `Em37_mv0d_br`'s way out: it shows, tilted its own way
        /// (`0x52b46a`), marked in the body's field with `Be_flg`'s
        /// 0x100000, and turns to the player by 16 twice on its first tick
        /// and once a tick after, growing by 0x40 and tilting up by 8 a
        /// tick; past 0xdf4 its own clip (23 or 21) starts.
        #[test]
        fn the_stab_comes_out_turning_to_the_player() {
            let names = [
                "clip",
                "joint",
                "sound",
                "goto_player",
                "slot_var_bits(0,10",
            ];
            for (k, clip, tilt) in [(0, 23, -128), (1, 21, -256), (2, 21, -256), (3, 23, -128)] {
                let start = format!(
                    "w.r = {{ [0] = 1, 13, 0, 0 }} w.vars[0] = {k} w.be = 0xC CDIR = {{ 9, 9 }}"
                );
                let (lua, log) = arm(&start, 1, &names);
                assert_eq!(
                    log,
                    [
                        "clip(0,0,0)".to_string(),
                        "goto_player(16)".to_string(),
                        format!("slot_var_bits(0,10,0,{})", 0x10 << k),
                        "sound(0)".to_string(),
                        "goto_player(16)".to_string(),
                        "joint(64)".to_string()
                    ]
                );
                let state: Vec<i64> = eval(
                    &lua,
                    "return { w.r[2], w.be, HIDDEN, CDIR[1], CDIR[2], w.vars[4] }",
                );
                assert_eq!(state, [1, 0x10000C, 0, 0, tilt - 8, 0x40]);
                let full = format!(
                    "w.r = {{ [0] = 1, 13, 1, 0 }} w.vars[0] = {k} w.vars[1] = 1 w.vars[4] = 0xDB5
                     w.timers[1] = 7"
                );
                let (lua, log) = arm(&full, 1, &names);
                assert_eq!(
                    log,
                    [
                        "goto_player(16)".to_string(),
                        "joint(64)".to_string(),
                        format!("clip({clip},0,31)")
                    ]
                );
                let state: Vec<i64> = eval(&lua, "return { w.r[2], w.vars[4], w.timers[1] }");
                assert_eq!(state, [2, 0xDF5, 0]);
            }
            let short = "w.r = { [0] = 1, 13, 1, 0 } w.vars[1] = 1 w.vars[4] = 0xDB4";
            assert_eq!(eval::<i64>(&arm(short, 1, &[]).0, "return w.r[2]"), 1);
        }

        /// The stab on its own clip: full out at 0x1000, past the clip's
        /// frame 20 it swings down faster by 8 a tick, to level, and on
        /// frames 26 to 32 a player its outer boxes touched is stabbed,
        /// once: 15 off their life, to no less than 0, for one no blow
        /// holds, or 10 for one a blow still holds who has life left. The
        /// clip's end starts clip 0, which draws it back in by 0x80 a tick
        /// and drops `Be_flg`'s 0x100000.
        #[test]
        fn the_stab_lands_once_on_a_player_its_outer_boxes_touched() {
            let names = [
                "pl_life_down",
                "pl_set_routine",
                "pl_hold",
                "sound",
                "clip",
                "joint",
            ];
            let at = |setup: &str| {
                let three = "w.r = { [0] = 1, 13, 3, 0 } w.vars[1] = 1 w.vars[4] = 0x1000
                             w.vars[2] = 6 MOVE_CNT = 26 CDIR = { 0, -0x100 } w.timers[1] = 0x18 ";
                let (lua, log) = arm(&[three, setup].concat(), 1, &names);
                let state: Vec<i64> = eval(
                    &lua,
                    "return { w.r[2], CDIR[2], w.timers[1], w.timers[3], PL_DC, w.vars[4] }",
                );
                (log, state)
            };
            let (log, state) = at("");
            assert_eq!(
                log,
                [
                    "pl_life_down(15,true)",
                    "pl_set_routine(5,3,0,0)",
                    "pl_hold()",
                    "sound(3)",
                    "joint(128)"
                ]
            );
            assert_eq!(state, [3, -0xE8, 0x20, 1, 0x80, 0x1000]);
            // A player a blow holds, with life left, is stabbed where they
            // lie, for 10.
            let (log, state) = at("PL_DC = 0x80");
            assert_eq!(
                log[..2],
                ["pl_life_down(10,true)", "pl_set_routine(5,4,0,0)"]
            );
            assert_eq!(state[3], 1);
            assert_eq!(at("PL_DC = 0x80 PL_LIFE = 0").0.len(), 5);
            // Not twice in a stab, not one with no life left, not without
            // the outer boxes' touch, and only on frames 26 to 32.
            for miss in [
                "PL_DC = 0x80 w.timers[3] = 1",
                "PL_DC = 0x80 PL_LIFE = -1",
                "w.vars[2] = 2",
                "MOVE_CNT = 25",
                "MOVE_CNT = 33",
            ] {
                assert_eq!(at(miss).0, ["joint(128)"], "{miss}");
            }
            assert_eq!(at("MOVE_CNT = 32").0.len(), 5);
            // The swing: none up to frame 20, and never past level.
            assert_eq!(at("MOVE_CNT = 20 w.vars[2] = 0").1[1..3], [-0x100, 0x18]);
            assert_eq!(at("MOVE_CNT = 21 w.vars[2] = 0").1[1..3], [-0xE8, 0x20]);
            assert_eq!(
                at("MOVE_CNT = 21 w.vars[2] = 0 CDIR = { 0, -8 }").1[1..3],
                [0, 0x20]
            );
            assert_eq!(at("ENDS = true w.vars[2] = 0").1[0], 4);
            // Still growing (step 2), it does all of step 3 too, and starts
            // each stab with its count clear.
            let growing = |len: u16| {
                let two = format!(
                    "w.r = {{ [0] = 1, 13, 2, 0 }} w.vars[1] = 1 w.vars[4] = {len} w.vars[2] = 6
                     MOVE_CNT = 26 w.timers[3] = 1"
                );
                let (lua, log) = arm(&two, 1, &names);
                (
                    log.len(),
                    eval::<Vec<i64>>(&lua, "return { w.r[2], w.vars[4], w.timers[3] }"),
                )
            };
            assert_eq!(growing(0xF00), (5, vec![2, 0xF40, 1]));
            assert_eq!(growing(0xFC1), (5, vec![3, 0x1000, 1]));
            let back = |setup: &str| {
                let four =
                    "w.r = { [0] = 1, 13, 4, 0 } w.vars[0] = 1 w.vars[1] = 1 w.be = 0x10000C ";
                let names = ["clip", "joint", "slot_var_bits(0,10"];
                let (lua, log) = arm(&[four, setup].concat(), 1, &names);
                let state: Vec<i64> = eval(&lua, "return { w.r[1], w.r[2], w.vars[4], w.be }");
                (log, state)
            };
            let (log, state) = back("w.vars[4] = 0x1000");
            assert_eq!(log, ["clip(0,0,63)", "joint(64)"]);
            assert_eq!(state, [13, 5, 0xF80, 0x10000C]);
            let (log, state) = back("w.r[2] = 5 w.vars[4] = 0x7F");
            assert_eq!(log, ["joint(64)", "slot_var_bits(0,10,32,0)"]);
            assert_eq!(state, [0, 0, 0, 0xC]);
        }

        /// Every row of the lash's directions (`0x52b3e8`), and each of
        /// the volley's four orders with the draws that choose it.
        #[test]
        fn the_lashes_directions_and_the_volleys_orders_are_the_originals() {
            let dirs = [
                (1920, 128),
                (64, -64),
                (64, -64),
                (1536, 128),
                (2048, 128),
                (2560, 128),
                (896, 128),
                (2048, 128),
                (2944, 128),
                (3072, 128),
                (896, 128),
                (1280, 128),
                (2304, 128),
                (2816, 128),
                (64, -64),
                (1920, 128),
            ];
            for (row, dir) in dirs.into_iter().enumerate() {
                let (k, draw) = (row % 4, row / 4 + 4);
                let setup =
                    format!("w.r = {{ [0] = 1, 11, 0, 0 }} w.vars[0] = {k} w.draws = {{ {draw} }}");
                let lua = arm(&setup, 1, &[]).0;
                let at: (i64, i64, i64) = eval(&lua, "return CDIR[1], ANGLE, CDIR[2] + 0x40");
                assert_eq!(at, (dir.0, 0, dir.1), "row {row}");
            }
            let orders = [[1, 3, 2, 4], [2, 3, 4, 1], [4, 1, 3, 2], [4, 2, 3, 1]];
            for (order, slots) in orders.into_iter().enumerate() {
                for (frame, slot) in [0, 7, 10, 15].into_iter().zip(slots) {
                    let setup = format!(
                        "w.r = {{ [0] = 1, 1, 1, 0 }} w.vars[1] = 1 w.timers[3] = {order}
                         MOVE_CNT = {frame}"
                    );
                    let sent = body(&setup, 1, &["set_slot"]).1;
                    assert_eq!(
                        sent,
                        [format!("set_slot_routines({slot},1,11,0,0)")],
                        "{order}"
                    );
                }
            }
            for (draws, order) in [("0, 0", 0), ("2, 4", 1), ("1, 0x14", 2), ("3, 0xFF", 3)] {
                let setup = format!(
                    "w.r = {{ [0] = 1, 1, 0, 0 }} w.vars[1] = 1 w.draws = {{ {draws} }} MOVE_CNT = 1"
                );
                let picked: i64 = eval(&body(&setup, 1, &[]).0, "return w.timers[3]");
                assert_eq!(picked, order, "{draws}");
            }
        }

        /// A bite bleeds on in whatever step the lunge is in: `+0x21b`
        /// counts down after the step, with the blood's twelve `Rnd`s.
        #[test]
        fn a_bite_bleeds_on_through_the_lunges_other_steps() {
            for step in [1, 2, 3, 4] {
                let setup = format!(
                    "w.r = {{ [0] = 1, 0, 5, 0 }} w.vars[0] = 1 w.vars[1] = {step} w.vars[2] = 3
                     w.vars[4] = 5 w.vars[15] = 0x200 PL_DC = 0x80"
                );
                let (lua, log) = body(&setup, 1, &["effect", "player_part_effect"]);
                assert_eq!(log.len(), 3, "step {step}");
                let left: (i64, i64) = eval(&lua, "return w.vars[2], w.drawn");
                assert_eq!(left, (2, 12), "step {step}");
            }
        }

        /// The player faces the body: `RotMatrix` of their facing turns
        /// 0x1000 ahead to -4096 along x.
        const FACING: &str = "function e:rot_apply() return -4096, 0, 0 end ";
        /// A hit that finds the body in the scene's step 12 (a `Joint_move`
        /// and nothing else), the core's sway under way.
        const HIT: &str = "LAST = { [0] = 1, 2, 12, 0 } w.vars[1] = 1 ";

        /// `Em36_Damage` in a move a hit doesn't break (`+0x226`'s 2): the
        /// routines the shot found are put back and the move runs. A
        /// weapon worth more than 10 shakes the room for 7 ticks. From a
        /// player who faces it the shot bleeds where its line meets the
        /// body's front (`HITBLOOD`, five `Rnd`s), and a shot at the core
        /// twice more ahead of the core's box, with sound 8.
        #[test]
        fn a_hit_in_a_move_it_cant_break_bleeds_and_goes_on() {
            let hit = [HIT, "w.r = { [0] = 2, 6, 0, 0 } FLAGS = 2 "].concat();
            let (lua, log) = body(&hit, 1, &["joint", "call_effect", "clip", "sound"]);
            assert_eq!(log, ["joint(128)"]);
            let state: Vec<i64> = eval(
                &lua,
                "return { w.r[0], w.r[1], w.r[2], FLAGS, w.vars[6] or 0, w.vars[9], w.drawn }",
            );
            assert_eq!(state, [1, 2, 12, 2, 0, 6, 0]);
            let handgun = hit.replace("2, 6, 0, 0", "2, 2, 0, 0");
            let (lua, _) = body(&handgun, 1, &[]);
            assert_eq!(eval::<i64>(&lua, "return w.vars[9] or 0"), 0);
            let places = "POS = { 5000, 0, -23400 } PL = { 15000, 0, -23570 } w.damage_no = 4
                          w.vars[22] = 7200 w.vars[23] = -23400 w.draws = { 1, 2, 3, 4, 5, 6, 7 } ";
            let (lua, log) = body(
                &[&hit, FACING, places].concat(),
                1,
                &["call_effect", "sound"],
            );
            assert_eq!(
                log,
                [
                    "call_effect(0,1,8112,0,8183,-1400,-23570)",
                    "call_effect(0,0,8116,0,8683,-1400,-23445)",
                    "call_effect(0,0,8144,0,7700,-1500,-23400)",
                    "call_effect(0,1,8152,0,7700,-1500,-23400)",
                    "sound(8)",
                ]
            );
            assert_eq!(eval::<i64>(&lua, "return w.drawn"), 7);
            // The knife's, by the hand that holds it, has no sound.
            let knife = "function e:player_part_point() return 1, 2, -23000 end ";
            let slash = [
                &hit.replace("2, 6, 0, 0", "2, 1, 0, 0"),
                FACING,
                places,
                knife,
            ]
            .concat();
            let (_, log) = body(&slash, 1, &["call_effect", "sound"]);
            assert_eq!(
                log,
                [
                    "call_effect(0,1,8112,0,8183,-1400,-23000)",
                    "call_effect(0,0,8116,0,8683,-1400,-22875)",
                    "call_effect(0,0,8144,0,7700,-1500,-23400)",
                    "call_effect(0,1,8152,0,7700,-1500,-23400)",
                ]
            );
        }

        /// `HITBLOOD`'s place: 0xc6f ahead of the body and 1400 up
        /// whatever `Damage_no` is (`Em36_Damage` writes the heights by
        /// its third to a vector it doesn't pass on), where the player's
        /// line of fire crosses, kept between the car's sides (-26000 and
        /// -20500); the knife's is at the player's part 11. A shot off
        /// the car's middle isn't at the core. The flamethrower, the
        /// rounds and a player who doesn't face it draw no blood.
        #[test]
        fn a_shots_blood_is_where_its_line_meets_the_bodys_front() {
            let shot = |weapon: u8, more: &str| {
                let setup = format!(
                    "{HIT} {FACING} w.r = {{ [0] = 2, {weapon}, 0, 0 }} FLAGS = 2
                     POS = {{ 5000, 0, -23400 }} PL = {{ 15000, 0, -23570 }} w.damage_no = 4 {more}"
                );
                let (lua, log) = body(&setup, 1, &["call_effect"]);
                (log, eval::<i64>(&lua, "return w.drawn"))
            };
            let first = |weapon: u8, more: &str| shot(weapon, more).0[0].clone();
            assert_eq!(first(6, ""), "call_effect(0,0,8096,0,8183,-1400,-23570)");
            assert_eq!(first(6, "w.damage_no = 3"), first(6, ""));
            assert_eq!(first(6, "w.damage_no = 5"), first(6, ""));
            // Off to a side, the line is kept inside the car, and the core
            // isn't bled: two drops and five `Rnd`s.
            let (log, drawn) = shot(6, "PL = { 15000, 0, -10000 }");
            assert_eq!(log[0], "call_effect(0,0,8096,0,8183,-1400,-20500)");
            assert_eq!((log.len(), drawn), (2, 5));
            let (log, _) = shot(6, "PL = { 15000, 0, -30000 }");
            assert_eq!(log[0], "call_effect(0,0,8096,0,8183,-1400,-26000)");
            // A line that isn't straight down the car: 0xc6f short of the
            // body, 400 across for every 4096 ahead.
            let slanted = "function e:rot_apply() return -4096, 0, 400 end";
            assert_eq!(
                first(6, slanted),
                "call_effect(0,0,8096,0,8183,-1400,-22905)"
            );
            let knife = "function e:player_part_point() return 1, 2, -23000 end";
            assert_eq!(first(1, knife), "call_effect(0,0,8096,0,8183,-1400,-23000)");
            assert_eq!(shot(0x10, ""), (vec![], 0));
            assert_eq!(shot(0xC, ""), (vec![], 0));
            let away = "function e:rot_apply() return -64, 0, 0 end";
            assert_eq!(shot(6, away), (vec![], 0));
        }

        /// The rounds' and the spark shot's bursts: an explosive round's or
        /// a rocket's two (`Em36_bomdm`, one `Rnd`), a flame round's eight
        /// (`Em36_firedm`, ten), an acid round's six (`Em36_ryudm`, eleven)
        /// and the spark shot's eight on parts 0 and 1 (`Em36_spdm`, 23).
        #[test]
        fn the_rounds_and_the_spark_shot_burst_on_it() {
            let burst = |weapon: u8| {
                let setup = format!("{HIT} w.r = {{ [0] = 2, {weapon}, 0, 0 }} FLAGS = 2");
                let (lua, log) = body(&setup, 1, &["effect"]);
                (log, eval::<i64>(&lua, "return w.drawn"))
            };
            let blast = ["effect(5,4,10000,0,2,0,0,0)", "effect(4,15,4096,0,2,0,0,0)"];
            assert_eq!(burst(9), (blast.map(String::from).to_vec(), 1));
            assert_eq!(burst(0x11), burst(9));
            let (log, drawn) = burst(10);
            assert_eq!(
                log,
                [
                    "effect(5,4,10000,0,2,0,0,0)",
                    "effect(4,15,4096,0,2,0,0,0)",
                    "effect(5,4,10000,0,2,800,0,0)",
                    "effect(5,4,8000,0,2,0,0,0)",
                    "effect(5,4,8000,0,2,0,256,-812)",
                    "effect(5,4,4000,0,2,0,512,-1224)",
                    "effect(5,4,8000,0,2,0,768,812)",
                    "effect(5,4,4000,0,2,0,1024,1224)",
                ]
            );
            assert_eq!(drawn, 10);
            let (log, drawn) = burst(11);
            assert_eq!(
                log,
                [
                    "effect(4,15,10096,0,2,0,0,0)",
                    "effect(4,15,10000,0,2,800,0,0)",
                    "effect(4,15,8000,0,2,0,0,-612)",
                    "effect(4,15,8000,0,2,0,256,612)",
                    "effect(4,15,6000,0,2,0,512,-256)",
                    "effect(4,15,6000,0,2,0,768,0)",
                ]
            );
            assert_eq!(drawn, 11);
            let (log, drawn) = burst(14);
            assert_eq!(
                log,
                [
                    "effect(6,0,10296,0,0,4241,2356,256)",
                    "effect(4,15,6000,0,0,4241,2356,256)",
                    "effect(6,0,10296,0,0,4241,3756,1296)",
                    "effect(6,0,10296,0,0,3441,2856,-1104)",
                    "effect(4,15,6000,0,0,3441,2856,-1104)",
                    "effect(6,0,10296,0,0,1741,756,196)",
                    "effect(6,0,6696,0,1,1720,756,196)",
                    "effect(4,15,4000,0,1,1720,756,196)",
                ]
            );
            assert_eq!(drawn, 23);
            assert_eq!(burst(6), (vec![], 0));
        }

        /// Out of such a move, a hit's weapon adds its share (`0x52ada7`)
        /// to `+0x222`, which starts running down: under 15 the body goes
        /// on with its move, and at 15 it flinches (`Em36_dm00`: clip 8,
        /// sound 12, moving by the clip's speed) with the count cleared.
        #[test]
        fn hits_add_up_to_a_flinch() {
            let hit = |weapon: u8, more: &str| {
                let setup = format!("{HIT} w.r = {{ [0] = 2, {weapon}, 0, 0 }} {more}");
                let names = ["clip", "sound", "joint", "spd", "add_speed_xz"];
                let (lua, log) = body(&setup, 1, &names);
                let state: Vec<i64> = eval(
                    &lua,
                    "return { w.r[0], w.r[1], w.r[2], FLAGS, w.vars[5] or 0, w.vars[6] or 0 }",
                );
                (log, state)
            };
            assert_eq!(
                hit(2, ""),
                (vec!["joint(128)".to_string()], vec![1, 2, 12, 1, 0xF, 5])
            );
            let more = "FLAGS = 1 w.vars[5] = 3 w.vars[6] = 5";
            assert_eq!(hit(2, more).1, [1, 2, 12, 1, 2, 10]);
            let (log, state) = hit(2, "FLAGS = 1 w.vars[5] = 3 w.vars[6] = 10");
            assert_eq!(
                log,
                [
                    "clip(8,0,31)",
                    "sound(12)",
                    "spd()",
                    "joint(128)",
                    "add_speed_xz()"
                ]
            );
            assert_eq!(state, [2, 2, 1, 2, 0, 0]);
            // A custom magnum's 20 is a flinch at once; the sub-machine
            // gun's is 1.
            assert_eq!(hit(6, "").1, [2, 6, 1, 2, 0, 0]);
            assert_eq!(hit(0xF, "").1, [1, 2, 12, 1, 0xF, 1]);
        }

        /// The flinch has sound 9 on its clip's frame 15 and ends in the
        /// idle, a hit breaking it again from then. A hit during it bleeds
        /// and the flinch plays on from the step it was in.
        #[test]
        fn the_flinch_plays_out_through_further_hits() {
            let flinch = "w.r = { [0] = 2, 6, 1, 0 } FLAGS = 2 w.vars[1] = 1 ";
            let (lua, log) = body(&[flinch, "MOVE_CNT = 15"].concat(), 1, &["sound", "clip"]);
            assert_eq!(log, ["sound(9)"]);
            assert_eq!(eval::<(i64, i64)>(&lua, "return w.r[0], FLAGS"), (2, 2));
            let (lua, _) = body(&[flinch, "ENDS = true"].concat(), 1, &[]);
            let state: Vec<i64> = eval(&lua, "return { w.r[0], w.r[1], w.r[2], FLAGS }");
            assert_eq!(state, [1, 0, 0, 0]);
            let again = "w.r = { [0] = 2, 2, 0, 0 } LAST = { [0] = 2, 6, 1, 0 } FLAGS = 2
                         w.vars[1] = 1";
            let (lua, log) = body(again, 1, &["clip", "joint"]);
            assert_eq!(log, ["joint(128)"]);
            let state: Vec<i64> = eval(
                &lua,
                "return { w.r[0], w.r[1], w.r[2], FLAGS, w.vars[6] or 0 }",
            );
            assert_eq!(state, [2, 6, 1, 2, 0]);
        }

        /// `Em36_die00` in a move a hit doesn't break: the body is marked
        /// (`+0x226`'s 4), its life 0, the room shakes for 240 ticks and
        /// the move goes on, bleeding (`Em36_die_wait`: three `Rnd`s a
        /// tick, and drops on frames 0 and 4 of every 8). `Em36_Move`
        /// starts the death once the move is over.
        #[test]
        fn a_kill_in_a_move_waits_for_the_moves_end() {
            let kill = [HIT, "w.r = { [0] = 3, 6, 0, 0 } FLAGS = 2 w.life = -100 "].concat();
            let (lua, log) = body(&kill, 1, &["joint", "clip", "set_sce_free", "effect"]);
            assert_eq!(log, ["joint(128)"]);
            let state: Vec<i64> = eval(
                &lua,
                "return { w.r[0], w.r[1], w.r[2], FLAGS, w.life, w.vars[9], w.drawn }",
            );
            assert_eq!(state, [1, 2, 12, 6, 0, 0xEF, 3]);
            let wait = "w.r = { [0] = 1, 2, 12, 0 } FLAGS = 6 w.vars[1] = 1
                        w.draws = { 1, 2, 3, 1, 1, 2, 2, 3, 3 } ";
            let (_, log) = body(&[wait, "MOVE_CNT = 8"].concat(), 1, &["effect"]);
            assert_eq!(
                log,
                [
                    "effect(0,1,8100,0,0,127,126,125)",
                    "effect(0,0,8104,0,4,127,126,125)",
                    "effect(0,1,8108,0,5,127,126,125)",
                ]
            );
            let (_, log) = body(&[wait, "MOVE_CNT = 12"].concat(), 1, &["effect"]);
            assert_eq!(
                log,
                [
                    "effect(0,1,8100,0,6,127,126,125)",
                    "effect(0,0,8104,0,1,1327,526,125)",
                ]
            );
            let over = "w.r = { [0] = 1, 2, 12, 0 } FLAGS = 4 w.vars[1] = 1";
            let (lua, log) = body(over, 1, &["joint", "effect"]);
            assert!(log.is_empty());
            let state: Vec<i64> = eval(&lua, "return { w.r[0], w.r[1], w.r[2], w.drawn }");
            assert_eq!(state, [3, 0, 0, 0]);
            // The shot that kills shows what a hit does: its blood, the
            // core's and sound 8.
            let places = "POS = { 5000, 0, -23400 } PL = { 15000, 0, -23570 } w.damage_no = 4
                          w.vars[22] = 7200 w.vars[23] = -23400
                          w.draws = { 1, 2, 3, 4, 5, 6, 7, 1, 2, 3 } ";
            let (lua, log) = body(
                &[&kill, FACING, places].concat(),
                1,
                &["call_effect", "sound"],
            );
            assert_eq!(
                log,
                [
                    "call_effect(0,1,8112,0,8183,-1400,-23570)",
                    "call_effect(0,0,8116,0,8683,-1400,-23445)",
                    "call_effect(0,0,8144,0,7700,-1500,-23400)",
                    "call_effect(0,1,8152,0,7700,-1500,-23400)",
                    "sound(8)",
                ]
            );
            assert_eq!(eval::<i64>(&lua, "return w.drawn"), 10);
            // A kill in the flinch: the flinch plays on from its step.
            let flinching = "w.r = { [0] = 3, 6, 0, 0 } LAST = { [0] = 2, 6, 1, 0 } FLAGS = 2
                             w.life = -100 w.vars[1] = 1";
            let names = ["clip", "joint", "spd", "add_speed_xz", "set_sce_free"];
            let (lua, log) = body(flinching, 1, &names);
            assert_eq!(log, ["spd()", "joint(128)", "add_speed_xz()"]);
            let state: Vec<i64> = eval(&lua, "return { w.r[0], w.r[1], w.r[2], FLAGS, w.life }");
            assert_eq!(state, [2, 6, 1, 6, 0]);
        }

        /// The death proper: `Sce_free0`'s bit 1, a life of -1, clip 6,
        /// sound 10, `Damage_cnt`'s 0x80, blood on parts 0 to 6 (two
        /// `Rnd`s each) and the core's mode 5; then, on the same tick,
        /// step 1's `Joint_move` and the first blood of part 2's gash.
        #[test]
        fn the_death_marks_the_rooms_bit_bleeds_and_starts_the_cores_thrash() {
            let dying = "w.r = { [0] = 3, 0, 0, 0 } FLAGS = 4 w.life = 0 w.vars[1] = 1 ";
            let names = [
                "set_sce_free",
                "clip",
                "sound",
                "set_damage_cnt",
                "effect",
                "joint",
                "set_slot",
            ];
            let (lua, log) = body(dying, 1, &names);
            let mut wanted: Vec<String> = [
                "set_sce_free(0,2)",
                "clip(6,0,31)",
                "sound(10)",
                "set_damage_cnt(128)",
            ]
            .map(String::from)
            .to_vec();
            wanted.extend((0..7).map(|part| format!("effect(0,0,8096,0,{part},0,0,0)")));
            wanted.push("joint(128)".into());
            wanted.push("effect(0,0,8096,0,2,1903,-1046,-2310)".into());
            assert_eq!(log, wanted);
            let state: Vec<i64> = eval(
                &lua,
                "return { w.life, w.r[0], w.r[2], FLAGS, w.vars[0], w.vars[1], w.vars[3],
                          w.timers[3], w.vars[9], w.drawn }",
            );
            assert_eq!(state, [-1, 3, 1, 4, 5, 1, 0x20, 1, 0xEF, 16]);
        }

        /// Step 1's blood runs along part 2's gash (`0x52adbc`), a
        /// sixteenth of each of its three legs a tick, and again from the
        /// clip's frame 60; the clip's end starts clip 7 and 500 ticks of
        /// step 2, whose clip's end starts clip 6 or, one time in four, 8.
        /// Every fourth frame of both steps' clips sends a free tentacle
        /// to die (routine 14), by a `Rnd`. Step 2's end stops the eyes
        /// and starts clip 10.
        #[test]
        fn the_dying_body_bleeds_along_its_gash_and_sends_its_tentacles_to_die() {
            let dead = "FLAGS = 4 w.life = -1 w.vars[0] = 5 w.vars[1] = 5 ";
            let step = |setup: &str| {
                let names = ["effect", "clip", "set_slot"];
                let (lua, log) = body(&[dead, setup].concat(), 1, &names);
                let state: Vec<i64> = eval(
                    &lua,
                    "return { w.r[2], w.timers[0], w.timers[3], FLAGS, w.drawn }",
                );
                (log, state)
            };
            let one = "w.r = { [0] = 3, 0, 1, 0 } ";
            let (log, state) = step(&[one, "w.timers[3] = 0x18"].concat());
            assert_eq!(log, ["effect(0,0,8096,0,2,2047,-1598,330)"]);
            assert_eq!(state, [1, 0, 0x19, 4, 2]);
            let (log, _) = step(&[one, "w.timers[3] = 1"].concat());
            assert_eq!(log, ["effect(0,0,8096,0,2,1891,-1146,-2213)"]);
            assert_eq!(
                step(&[one, "w.timers[3] = 0x30"].concat()),
                (vec![], vec![1, 0, 0x30, 4, 0])
            );
            let again =
                step(&[one, "w.timers[3] = 0x30 MOVE_CNT = 0x3C w.vars[10] = 0xF0"].concat());
            assert_eq!(again.1, [1, 0, 0, 4, 0]);
            let (log, state) = step(&[one, "w.timers[3] = 0x30 ENDS = true"].concat());
            assert_eq!(log, ["clip(7,0,31)"]);
            assert_eq!(state, [2, 500, 0x30, 4, 0]);
            // Tentacles 2 and 3 are free (the first is cut, the second
            // out): the `Rnd` picks the second of them.
            let free = "w.timers[3] = 0x30 MOVE_CNT = 4 w.vars[10] = 0x21 w.draws = { 1 }";
            let (log, state) = step(&[one, free].concat());
            assert_eq!(log, ["set_slot_routines(4,1,14,0,0)"]);
            assert_eq!(state[4], 1);
            let none = "w.timers[3] = 0x30 MOVE_CNT = 4 w.vars[10] = 0xF0";
            assert_eq!(
                step(&[one, none].concat()),
                (vec![], vec![1, 0, 0x30, 4, 0])
            );
            let two = "w.r = { [0] = 3, 0, 2, 0 } w.timers[0] = 9 ";
            assert_eq!(step(two), (vec![], vec![2, 8, 0, 4, 0]));
            let (log, _) = step(&[two, "ENDS = true w.draws = { 1 }"].concat());
            assert_eq!(log, ["clip(6,0,31)"]);
            let (log, _) = step(&[two, "ENDS = true w.draws = { 4 }"].concat());
            assert_eq!(log, ["clip(6,0,31)", "clip(8,0,31)"]);
            let (log, _) = step(&[two, "MOVE_CNT = 8 w.draws = { 2 }"].concat());
            assert_eq!(log, ["set_slot_routines(3,1,14,0,0)"]);
            let (log, state) = step("w.r = { [0] = 3, 0, 2, 0 } w.timers[0] = 0");
            assert_eq!(log, ["clip(10,0,31)"]);
            assert_eq!(state, [3, 0xFFFF, 0, 12, 0]);
        }

        /// Steps 3 and 4: clip 10 plays on every other tick (step 4 once
        /// it ends), parts 0 and 2 darken on the others, each byte of
        /// their colour by one to its floor (0x30, 0x30, 0x40), and the
        /// core swells by 16, 12, 8 and then 4 a tick to 0x1000 as the
        /// body sinks to 2950, where step 5 is the end.
        #[test]
        fn the_dead_body_sinks_and_darkens_as_its_core_swells() {
            let step = |setup: &str| {
                let dead = "FLAGS = 12 w.life = -1 w.vars[0] = 5 w.vars[1] = 5 ";
                let names = ["joint", "set_part_rgb", "set_pos_y"];
                let (lua, log) = body(&[dead, setup].concat(), 1, &names);
                let state: Vec<i64> = eval(&lua, "return { w.r[2], w.timers[0], w.vars[14] }");
                (log, state)
            };
            let three = "w.r = { [0] = 3, 0, 3, 0 } ";
            assert_eq!(
                step(&[three, "w.timers[0] = 0xFFFF"].concat()),
                (vec!["set_pos_y(11)".to_string()], vec![3, 0, 0x10])
            );
            let (log, state) = step(&[three, "w.timers[0] = 0"].concat());
            assert_eq!(
                log,
                [
                    "joint(128)",
                    "set_part_rgb(0,8355711)",
                    "set_part_rgb(2,8355711)",
                    "set_pos_y(11)"
                ]
            );
            assert_eq!(state, [3, 1, 0x10]);
            assert_eq!(
                step(&[three, "w.timers[0] = 0 ENDS = true"].concat()).1[0],
                4
            );
            let four = "w.r = { [0] = 3, 0, 4, 0 } ";
            let (log, state) = step(&[four, "w.timers[0] = 4 w.vars[18] = 0x403031"].concat());
            assert_eq!(
                log,
                [
                    "set_part_rgb(0,4206640)",
                    "set_part_rgb(2,8355711)",
                    "set_pos_y(11)"
                ]
            );
            assert_eq!(state, [4, 5, 0x10]);
            for (swell, by) in [(0x400, 0x10), (0x401, 0xC), (0x801, 8), (0xC01, 4)] {
                let setup = format!("{four} w.timers[0] = 1 w.vars[14] = {swell}");
                assert_eq!(step(&setup).1, [4, 2, swell + by]);
            }
            let (log, state) = step(&[four, "w.timers[0] = 1 w.vars[14] = 0x1000"].concat());
            assert_eq!(log, ["set_pos_y(2952)"]);
            assert_eq!(state, [5, 2, 0x1004]);
            let (log, state) =
                step("w.r = { [0] = 3, 0, 5, 0 } w.timers[0] = 2 w.vars[14] = 0x1004");
            assert_eq!((log, state), (vec![], vec![5, 2, 0x1004]));
        }

        /// `Em36_Init` hangs parts 2 (the core) and 3 on part 0 and parts 4
        /// to 6 on the core; the dead body's core sinks on part 0 as the
        /// body does.
        #[test]
        fn the_core_and_its_parts_hang_on_the_body() {
            let (_, log) = body("", 1, &["hang_own_part"]);
            assert_eq!(
                log,
                [
                    "hang_own_part(2,0,1800,4500,0)",
                    "hang_own_part(3,0,800,500,0)",
                    "hang_own_part(4,2,1698,-1398,0)",
                    "hang_own_part(5,2,1432,-2691,1023)",
                    "hang_own_part(6,2,1430,-2284,-2078)",
                ]
            );
            let sinking = "w.r = { [0] = 3, 0, 4, 0 } FLAGS = 12 w.life = -1 w.vars[0] = 5
                           w.vars[1] = 5 w.timers[0] = 1 w.vars[14] = 0x800";
            let (_, log) = body(sinking, 1, &["hang_own_part", "set_pos_y"]);
            assert_eq!(log, ["hang_own_part(2,0,1800,3017,0)", "set_pos_y(1483)"]);
        }

        /// The neck (`Rot_neck_em_n` on part 1, by 8 a tick to 0xd4 either
        /// way, at the tick's end): the turn it leaves is kept, and the
        /// part is drawn by its low twelve bits, less 0xfff past 0x800, so
        /// one short of a turn the other way.
        #[test]
        fn the_neck_turns_on_part_1_and_draws_a_turn_back_one_short() {
            let neck = |kept: i32, by: i32| {
                let setup = format!(
                    "w.r = {{ [0] = 1, 2, 12, 0 }} w.vars[1] = 1 w.vars[20] = {kept} DRAWN = 99
                     function e:set_neck_turn(v) DRAWN = v end
                     function e:neck_turn() return DRAWN end
                     function e:rot_neck_part(joint, rate, limit)
                         LOG[#LOG + 1] = 'rot_neck_part(' .. joint .. ',' .. rate .. ',' .. limit .. ')'
                         DRAWN = DRAWN + {by}
                     end"
                );
                let (lua, log) = body(&setup, 1, &["rot_neck_part"]);
                assert_eq!(log, ["rot_neck_part(1,8,212)"]);
                eval::<(i64, i64)>(&lua, "return w.vars[20], DRAWN")
            };
            assert_eq!(neck(5, 8), (13, 13));
            assert_eq!(neck(13, -8), (5, 5));
            assert_eq!(neck(-5, -8), (-13, -12));
            assert_eq!(neck(3, -8), (-5, -4));
            assert_eq!(neck(-1, 1), (0, 0));
        }

        /// `Em37_K_mv05`, the core's thrash: back by a speed 0x20 faster a
        /// tick to -4048; 301 jerks of a `Rnd`, out and in by turns,
        /// between -5000 and 8000, with blood on part 4 on the odd ones
        /// (six `Rnd`s), smaller after 150 and after 250; out to 12000,
        /// in to 0, and still.
        #[test]
        fn the_dying_core_thrashes() {
            let step = |setup: &str| {
                let dead = "w.r = { [0] = 3, 0, 5, 0 } FLAGS = 12 w.vars[0] = 5 ";
                let (lua, log) = body(&[dead, setup].concat(), 1, &["effect"]);
                let state: Vec<i64> = eval(
                    &lua,
                    "return { w.vars[1], w.vars[12] or 0, w.vars[3] or 0, w.vars[4] or 0,
                              w.vars[15] or 0, w.drawn }",
                );
                (log, state)
            };
            let start = step("w.vars[1] = 0 w.vars[12] = 100 w.vars[15] = 9 w.vars[3] = 7");
            assert_eq!(start.1, [1, 100, 0x20, 0, 4, 0]);
            let back = step("w.vars[1] = 1 w.vars[12] = -3800 w.vars[3] = 0x100");
            assert_eq!(back.1, [2, -4056, 0x120, 0, 0, 0]);
            let jerk = "w.vars[1] = 2 w.draws = { 10, 1, 2, 3, 0x10, 1, 5 } ";
            let (log, state) = step(jerk);
            assert_eq!(log, ["effect(0,17,8116,0,4,127,126,125)"]);
            assert_eq!(state, [2, 72, 0, 1, 0, 7]);
            let (log, state) = step(&[jerk, "w.vars[4] = 1"].concat());
            assert_eq!((log, state), (vec![], vec![2, -8, 0, 2, 0, 1]));
            assert_eq!(
                step(&[jerk, "w.vars[4] = 1 w.vars[12] = -4990"].concat()).1[1],
                -4998
            );
            assert_eq!(
                step(&[jerk, "w.vars[4] = 1 w.vars[12] = -4995"].concat()).1[1],
                -5000
            );
            assert_eq!(step(&[jerk, "w.vars[12] = 7990"].concat()).1[1], 8000);
            let size = |count: u32| {
                let (log, state) = step(&format!("{jerk} w.vars[4] = {count}"));
                (log[0].clone(), state[0])
            };
            assert_eq!(size(150), ("effect(0,17,6116,0,4,127,126,125)".into(), 2));
            assert_eq!(size(250), ("effect(0,17,4068,0,4,127,126,125)".into(), 2));
            assert_eq!(size(300).1, 3);
            assert_eq!(step("w.vars[1] = 3 w.vars[12] = 11930").1[..2], [3, 11994]);
            assert_eq!(step("w.vars[1] = 3 w.vars[12] = 11990").1[..2], [4, 12054]);
            assert_eq!(step("w.vars[1] = 4 w.vars[12] = 100").1[..2], [5, -28]);
            assert_eq!(step("w.vars[1] = 5 w.vars[12] = -28").1[..2], [5, -28]);
        }

        /// `Em37_mv0e_br`'s steps 0 to 3: the tentacle shows, straight, out
        /// of the pushes with the work of its outer boxes (`Be_flg`'s 2 on
        /// both) and marked in the body's field; it grows by
        /// 0x100 a tick, onto one of clips 17 to 20 past half out, and full
        /// out lets go of the body on clip 17 or 18 for 100 to 131 ticks,
        /// then falls on clip 19 or 20. It bleeds on every second, fourth
        /// and then eighth frame of its clip, by five `Rnd`s.
        #[test]
        fn a_dying_tentacle_grows_out_and_lets_go() {
            let step = |setup: &str| {
                let dying =
                    "w.r = { [0] = 1, 14, 0, 0 } w.vars[0] = 2 SLOT = 3 w.vars[1] = 1 w.be = 0xC ";
                let names = ["clip", "joint", "slot_var_bits(0,10", "effect"];
                let (lua, log) = arm(&[dying, setup].concat(), 1, &names);
                let state: Vec<i64> = eval(
                    &lua,
                    "return { w.r[2], w.vars[4] or 0, w.vars[1], w.timers[0], w.timers[3],
                              w.drawn }",
                );
                (log, state)
            };
            let (log, state) = step("ANGLE = 5 CDIR = { 7, 9 }");
            assert_eq!(
                log,
                ["clip(0,0,0)", "slot_var_bits(0,10,0,64)", "joint(64)"]
            );
            assert_eq!(state, [1, 0x100, 1, 0, 0, 0]);
            let (lua, _) = arm(
                "w.r = { [0] = 1, 14, 0, 0 } w.vars[0] = 2 w.vars[1] = 1 w.be = 0xC ANGLE = 5
                 CDIR = { 7, 9 }",
                1,
                &[],
            );
            let shown: Vec<i64> = eval(&lua, "return { w.be, HIDDEN, ANGLE, CDIR[1], CDIR[2] }");
            assert_eq!(shown, [0xE, 0, 0, 0, 0]);
            // Its outer boxes' work takes the 2 before the tick's end puts
            // it in play, and only on the death's first tick.
            let boxed = "w.r = { [0] = 1, 14, 0, 0 } w.vars[0] = 2 w.vars[1] = 1 w.vars[6] = 7 ";
            let (_, log) = arm(boxed, 2, &["slot_be_bits"]);
            assert_eq!(
                log,
                [
                    "slot_be_bits(7,0,2)",
                    "slot_be_bits(7,1048576,1)",
                    "slot_be_bits(7,1048576,1)"
                ]
            );
            // With no such work nothing is written (slot 0 is the body's).
            let (_, log) = arm(
                "w.r = { [0] = 1, 14, 0, 0 } w.vars[1] = 1",
                1,
                &["slot_be_bits"],
            );
            assert_eq!(log, Vec::<String>::new());
            let half = "w.r[2] = 1 w.vars[4] = 0x800 MOVE_CNT = 2 w.draws = { 6, 1, 2, 3, 1, 4 }";
            let (log, state) = step(half);
            assert_eq!(
                log,
                [
                    "joint(64)",
                    "clip(19,0,31)",
                    "effect(0,17,10128,0,0,127,126,125)"
                ]
            );
            assert_eq!(state, [2, 0x900, 1, 0, 0, 6]);
            assert_eq!(
                step("w.r[2] = 1 w.vars[4] = 0x700").1,
                [1, 0x800, 1, 0, 0, 0]
            );
            let full = "w.r[2] = 2 w.vars[4] = 0xF80 w.vars[1] = 0 w.draws = { 1, 0x45 }";
            let (log, state) = step(full);
            assert_eq!(log, ["joint(128)", "clip(18,0,31)"]);
            assert_eq!(state, [3, 0x1080, 1, 105, 3, 2]);
            let (log, state) = step("w.r[2] = 2 w.vars[4] = 0xE00 MOVE_CNT = 4");
            assert_eq!(log, ["joint(128)", "effect(0,16,8096,0,0,128,128,128)"]);
            assert_eq!(state, [2, 0xF00, 1, 0, 0, 5]);
            let (log, state) = step("w.r[2] = 3 w.timers[0] = 5 ENDS = true w.draws = { 1 }");
            assert_eq!(log, ["joint(128)", "clip(18,0,31)"]);
            assert_eq!(state[..4], [3, 0, 1, 4]);
            let (log, state) = step("w.r[2] = 3 w.timers[0] = 0 MOVE_CNT = 8 w.draws = { 1 }");
            assert_eq!(
                log,
                [
                    "joint(128)",
                    "clip(20,0,63)",
                    "effect(0,0,8096,0,0,128,128,128)"
                ]
            );
            assert_eq!(state, [4, 0, 1, 0xFFFF, 3, 6]);
        }

        /// Step 4: it falls, faster by 2 a tick (by 0x20 past 0x3c, where
        /// it stops bleeding), and off the floor (a height above -50) it
        /// bounces back by what it fell that tick, a sixteenth as fast,
        /// with blood on parts 0 to 2 and sound 1; the fourth bounce
        /// leaves it lying for 150 ticks (step 5).
        #[test]
        fn a_dying_tentacle_falls_and_bounces() {
            let step = |setup: &str| {
                let dying = "w.r = { [0] = 1, 14, 4, 0 } w.vars[0] = 2 SLOT = 3 w.vars[1] = 1
                             w.timers[3] = 3 POS = { 0, -1000, 0 } ";
                let (lua, log) = arm(&[dying, setup].concat(), 1, &["joint", "effect", "sound"]);
                let state: Vec<i64> = eval(
                    &lua,
                    "return { w.r[2], POS[2], w.timers[0], w.timers[3], w.drawn }",
                );
                (log, state)
            };
            let (log, state) = step("w.timers[0] = 10 MOVE_CNT = 8");
            assert_eq!(
                log,
                [
                    "joint(64)",
                    "effect(0,0,8096,0,0,0,0,0)",
                    "effect(0,16,8096,0,0,128,128,128)"
                ]
            );
            assert_eq!(state, [4, -990, 12, 3, 7]);
            assert_eq!(step("w.timers[0] = 0xFFFF").1, [4, -1001, 1, 3, 0]);
            assert_eq!(step("w.timers[0] = 0x3A").1, [4, -942, 0x3C, 3, 0]);
            assert_eq!(
                step("w.timers[0] = 0x3B MOVE_CNT = 8").1,
                [4, -941, 0x5B, 3, 0]
            );
            let (log, state) = step("w.timers[0] = 0x20 POS = { 0, -60, 0 }");
            assert_eq!(
                log,
                [
                    "joint(64)",
                    "effect(0,0,8096,0,0,0,0,0)",
                    "effect(0,0,8096,0,1,0,0,0)",
                    "effect(0,0,8096,0,2,0,0,0)",
                    "sound(1)"
                ]
            );
            assert_eq!(state, [4, -62, 0xFFFD, 2, 6]);
            let last = step("w.timers[0] = 0x20 POS = { 0, -60, 0 } w.timers[3] = 0");
            assert_eq!(last.1, [5, -62, 0x96, 0xFF, 6]);
        }

        /// The sizes the draw scales the next part's place by
        /// (`ko_joint_trans2`): part 1's by part 0's (its length, and as the
        /// death flattens it), parts 2's and 3's by the lengths of the parts
        /// before, which follow part 0's but while a lash is stuck in the
        /// car; there part 1 is its whole way out.
        #[test]
        fn a_tentacles_parts_are_placed_by_its_sizes() {
            let sizes = |setup: &str| {
                let still = "w.r = { [0] = 1, 5, 0, 0 } w.vars[0] = 2 ";
                let (lua, log) = arm(&[still, setup].concat(), 1, &["stretch_part"]);
                let rest: Vec<i64> = eval(&lua, "return { w.vars[13] or -1 }");
                (log, rest[0])
            };
            let (log, rest) = sizes("w.vars[4] = 0x800");
            assert_eq!(
                log,
                [
                    "stretch_part(1,2048,4096,4096)",
                    "stretch_part(2,2048,4096,4096)",
                    "stretch_part(3,2048,4096,4096)"
                ]
            );
            assert_eq!(rest, 0x800);
            let (log, _) = sizes("w.vars[4] = 0x1100 w.vars[15] = 0x40 w.vars[16] = 0x20");
            assert_eq!(
                log,
                [
                    "stretch_part(1,4352,4032,4128)",
                    "stretch_part(2,4352,4096,4096)",
                    "stretch_part(3,4352,4096,4096)"
                ]
            );
            let stuck = "w.vars[4] = 0x900 w.vars[2] = 1 w.vars[13] = 0xC00 w.vars[14] = 1";
            let (log, rest) = sizes(stuck);
            assert_eq!(
                log,
                [
                    "stretch_part(1,4096,4096,4096)",
                    "stretch_part(2,3072,4096,4096)",
                    "stretch_part(3,3072,4096,4096)"
                ]
            );
            assert_eq!(rest, 0xC00);
        }

        /// Steps 5 and 6: it lies on clip 19 or 20 for 150 ticks, part 0
        /// darker by one on every fourth, bleeding every other frame; then
        /// on one of clips 9 to 11 it shrinks by 6 a tick, each byte of
        /// its colour down to its floor (0x20, 0, 0x30), until its blend
        /// is down to 0x40.
        #[test]
        fn a_dead_tentacle_darkens_and_shrinks() {
            let step = |setup: &str| {
                let dying = "w.r = { [0] = 1, 14, 5, 0 } w.vars[0] = 2 SLOT = 3 w.vars[1] = 1 ";
                let names = ["joint", "clip", "effect", "set_part_rgb"];
                let (lua, log) = arm(&[dying, setup].concat(), 1, &names);
                let state: Vec<i64> = eval(
                    &lua,
                    "return { w.r[2], w.timers[0], w.vars[4] or 0, w.drawn }",
                );
                (log, state)
            };
            let (log, state) = step("w.timers[0] = 5");
            assert_eq!(log, ["joint(64)", "set_part_rgb(0,8355711)"]);
            assert_eq!(state, [5, 4, 0, 0]);
            let (log, _) = step("w.timers[0] = 9 w.vars[12] = 0x7F7F7F");
            assert_eq!(log, ["joint(64)", "set_part_rgb(0,8289918)"]);
            let (log, state) = step("w.timers[0] = 4 MOVE_CNT = 2 ENDS = true w.draws = { 3 }");
            assert_eq!(
                log,
                [
                    "joint(64)",
                    "clip(20,0,63)",
                    "effect(0,0,8096,0,0,128,128,128)"
                ]
            );
            assert_eq!(state, [5, 3, 0, 6]);
            let (log, state) = step("w.timers[0] = 0 w.draws = { 200, 201 }");
            assert_eq!(log, ["joint(64)", "clip(11,0,127)"]);
            assert_eq!(state, [6, 0xFFFF, 0, 2]);
            let six = "w.r[2] = 6 w.timers[0] = 0xFFFF w.vars[4] = 0x1000 ";
            let (log, state) = step(&[six, "w.vars[12] = 0x302120"].concat());
            assert_eq!(log, ["joint(32)", "set_part_rgb(0,3153952)"]);
            assert_eq!(state, [6, 0xFFFF, 0xFFA, 0]);
            let (log, _) = step(&[six, "w.vars[12] = 0x312021"].concat());
            assert_eq!(log, ["joint(32)", "set_part_rgb(0,3153696)"]);
            let done = "function e:hokan() return 0x40 end";
            assert_eq!(step(&[six, done].concat()).1[0], 7);
            let (log, state) = step("w.r[2] = 7 w.timers[0] = 3 w.vars[4] = 0x100");
            assert_eq!((log, state), (vec![], vec![7, 3, 0x100, 0]));
        }
    }
}
