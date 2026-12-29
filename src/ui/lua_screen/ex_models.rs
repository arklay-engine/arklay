//! `api:ex_models`: the four players on RE 2's Extreme Battle character
//! choice ([`crate::player2::exbattle`]). The choice's script turns the
//! stage and calls the model's steps where `ExBattle` runs them; the engine
//! plays the motions and the lights and draws them.

use mlua::{IntoLuaMulti, UserDataMethods};

use crate::anim::Mat4x3;
use crate::player2::exbattle::{self, ExAssets, ExModel, WORKS};
use crate::render::{Camera, CharacterShade, EntityLight, Slots};

use super::Api;

/// The four works, their files, and what the last tick's sort left to draw.
#[derive(Default)]
pub(super) struct ExModels {
    works: Vec<ExModel>,
    assets: Vec<Option<ExAssets>>,
    /// Each work's parts and light as `ExPl_move` last sorted them.
    sorted: Vec<Option<(Vec<Mat4x3>, EntityLight)>>,
}

/// An `ex_models` call, checked before it touches the works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Load {
        disc: u8,
    },
    Place {
        slot: usize,
        x: i32,
        z: i32,
        cdir: u16,
    },
    Confirm {
        slot: usize,
    },
    Tick {
        cursor: usize,
    },
    Draw,
    Trace,
}

/// The call's arguments, which must be Lua integers, exactly as many as the
/// operation takes.
fn integers<const N: usize>(args: &[mlua::Value]) -> Option<[i64; N]> {
    if args.len() != N {
        return None;
    }
    let mut out = [0; N];
    for (out, arg) in out.iter_mut().zip(args) {
        let mlua::Value::Integer(value) = arg else {
            return None;
        };
        *out = *value;
    }
    Some(out)
}

const LAST_SLOT: i64 = WORKS as i64 - 1;
/// How far a place may be from the stage's centre.
const REACH: i64 = 0x8000;

fn parse(op: &str, args: &[mlua::Value]) -> mlua::Result<Op> {
    let error = |what: &str| Err(mlua::Error::RuntimeError(format!("ex_models: {what}")));
    let none = |op| {
        if args.is_empty() {
            Ok(op)
        } else {
            error("this operation takes no arguments")
        }
    };
    match op {
        "load" => match integers(args) {
            Some([disc @ 0..=1]) => Ok(Op::Load { disc: disc as u8 }),
            _ => error("\"load\" takes a disc of 0 or 1"),
        },
        "place" => match integers(args) {
            Some([slot @ 0..=LAST_SLOT, x, z, cdir])
                if (-REACH..REACH).contains(&x) && (-REACH..REACH).contains(&z) =>
            {
                Ok(Op::Place {
                    slot: slot as usize,
                    x: x as i32,
                    z: z as i32,
                    cdir: cdir as u16,
                })
            }
            _ => error(
                "\"place\" takes a work from 0 to 3, x and z within 0x8000 of the centre, and a turn",
            ),
        },
        "confirm" => match integers(args) {
            Some([slot @ 0..=LAST_SLOT]) => Ok(Op::Confirm {
                slot: slot as usize,
            }),
            _ => error("\"confirm\" takes a work from 0 to 3"),
        },
        "tick" => match integers(args) {
            Some([cursor @ 0..=LAST_SLOT]) => Ok(Op::Tick {
                cursor: cursor as usize,
            }),
            _ => error("\"tick\" takes the cursor, a work from 0 to 3"),
        },
        "draw" => none(Op::Draw),
        "trace" => none(Op::Trace),
        _ => error(&format!("no operation {op:?}")),
    }
}

impl ExModels {
    /// `ExPl_animate`, then `ExPl_move`: each work's light (its step, at the
    /// root the last sort left) and its sort.
    fn tick(&mut self, cursor: usize) {
        for (work, assets) in self.works.iter_mut().zip(&self.assets) {
            work.animate(assets.as_ref());
        }
        self.sorted = self
            .works
            .iter_mut()
            .zip(&self.assets)
            .map(|(work, assets)| {
                work.light_step(cursor);
                let light = work.lighting(work.light_root());
                let assets = assets.as_ref()?;
                Some((work.sort(assets), light))
            })
            .collect();
    }

    fn trace(&self) -> Option<String> {
        if self.works.is_empty() {
            return None;
        }
        Some(
            self.works
                .iter()
                .map(ExModel::trace)
                .collect::<Vec<_>>()
                .join(";"),
        )
    }
}

pub(super) fn add_methods<'a, M: UserDataMethods<Api<'a>>>(methods: &mut M) {
    // `ex_models(op, ...)`: Extreme Battle's four players. `"load", disc`
    // sets the four works in their places and reads their models from disc
    // `disc`'s files (false when one is missing; that one isn't drawn);
    // `"place", work, x, z, turn` and `"confirm", work` are the choice's
    // writes to a work; `"tick", cursor` runs `ExPl_animate` and
    // `ExPl_move`; `"trace"` is the trace's `exbm`, nil before a load;
    // `"draw"` draws what the last tick sorted.
    methods.add_method_mut(
        "ex_models",
        |lua, api, (op, args): (String, mlua::Variadic<mlua::Value>)| {
            let op = parse(&op, &args)?;
            let Api {
                host,
                cx,
                framebuffer,
                ..
            } = api;
            let models = &mut host.ex_models;
            match op {
                Op::Load { disc } => {
                    models.works = (0..WORKS).map(ExModel::new).collect();
                    models.sorted = vec![None; WORKS];
                    models.assets = (0..WORKS)
                        .map(|slot| {
                            ExAssets::load(cx.pack, slot, disc)
                                .map_err(|err| crate::warning!("[lua] ex_models: {err:#}"))
                                .ok()
                        })
                        .collect();
                    let all = models.assets.iter().all(Option::is_some);
                    return all.into_lua_multi(lua);
                }
                Op::Trace => return models.trace().into_lua_multi(lua),
                _ => {}
            }
            if models.works.is_empty() {
                return mlua::Value::Nil.into_lua_multi(lua);
            }
            match op {
                Op::Place { slot, x, z, cdir } => models.works[slot].place(x, z, cdir),
                Op::Confirm { slot } => models.works[slot].confirm(),
                Op::Tick { cursor } => models.tick(cursor),
                Op::Draw => {
                    let framebuffer = framebuffer.as_deref_mut().ok_or_else(super::no_draw)?;
                    draw(framebuffer, models);
                }
                Op::Load { .. } | Op::Trace => unreachable!("answered above"),
            }
            mlua::Value::Nil.into_lua_multi(lua)
        },
    );
}

/// The view `Ex_set_view` sets.
fn view() -> Camera {
    Camera::from_set_view(exbattle::VIEW.0, exbattle::VIEW.1, exbattle::FOV)
}

/// The works that have something to draw, the farthest first by where their
/// part 0 is.
///
/// Marni draws all of a frame's opaque triangles first and then the ones it
/// queued ([`crate::render`]'s alpha queue: Ada's page has clear texels, so
/// all of hers), which leave no depth behind them. Here each model is a draw
/// of its own, so a nearer one has to come after the ones it covers.
fn far_to_near(camera: &Camera, sorted: &[Option<(Vec<Mat4x3>, EntityLight)>]) -> Vec<usize> {
    let depth = |slot: usize| {
        let (joints, _) = sorted[slot].as_ref()?;
        Some(crate::render::view_z(camera, joints.first()?))
    };
    let mut slots: Vec<_> = (0..sorted.len())
        .filter_map(|slot| Some((depth(slot)?, slot)))
        .collect();
    slots.sort_by_key(|&(depth, _)| std::cmp::Reverse(depth));
    slots.into_iter().map(|(_, slot)| slot).collect()
}

/// `ExPl_sort`'s draws of the four, through `MarniSortEmdGallery` under
/// one depth buffer: each part lit by its work's light and the ambient,
/// at `Poly_rgb`'s colour. Ada's part 0 is a skin over her joints
/// (`FUN_004eb380`: `MulJh`, then `Ex_sort_jh`).
fn draw(framebuffer: &mut crate::render::Framebuffer, models: &ExModels) {
    let camera = view();
    let offset = super::draw::band_centre(framebuffer, [0, 0]);
    framebuffer.with_display(|framebuffer| {
        framebuffer.hold_depth();
        for slot in far_to_near(&camera, &models.sorted) {
            let (Some((joints, light)), Some(assets)) =
                (&models.sorted[slot], &models.assets[slot])
            else {
                continue;
            };
            let mesh = &assets.body.mesh;
            let skin = crate::joint_skin::Skin::of_player(exbattle::IDS[slot]);
            let bent = skin.and_then(|skin| skin.bent(mesh, joints));
            framebuffer.draw_character_shaped(
                &assets.body,
                bent.as_ref().unwrap_or(mesh),
                joints,
                &camera,
                offset,
                &CharacterShade::Lit {
                    light: *light,
                    modulate: exbattle::POLY_RGB.saturating_mul(2),
                },
                true,
                Slots::All,
            );
        }
        framebuffer.release_depth();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(v: i64) -> mlua::Value {
        mlua::Value::Integer(v)
    }

    #[test]
    fn the_calls_are_checked_before_the_works() {
        assert_eq!(parse("load", &[int(1)]).unwrap(), Op::Load { disc: 1 });
        assert!(parse("load", &[int(2)]).is_err());
        assert_eq!(
            parse("place", &[int(3), int(-2250), int(0), int(2048)]).unwrap(),
            Op::Place {
                slot: 3,
                x: -2250,
                z: 0,
                cdir: 2048
            }
        );
        assert!(parse("place", &[int(4), int(0), int(0), int(0)]).is_err());
        assert!(parse("tick", &[]).is_err());
        assert!(parse("draw", &[int(0)]).is_err());
        assert!(parse("spin", &[]).is_err());
    }

    /// The four are drawn from the farthest to the nearest, whatever their
    /// slots; one with no model isn't.
    #[test]
    fn the_nearest_work_is_drawn_last() {
        let camera = view();
        let light = ExModel::new(0).lighting([0; 3]);
        // The eye is at (0x1446, -0x960, 0x30C) and looks down x.
        let at = |x: i32| {
            let part = |t| Mat4x3 {
                r: crate::anim::IDENTITY_MATRIX,
                t,
            };
            // The other parts don't count.
            Some((vec![part([x, 0, 0]), part([-9000, 0, 0])], light))
        };
        let order = |works: &[Option<_>]| far_to_near(&camera, works);
        assert_eq!(order(&[at(2000), at(0), at(1000), at(-2000)]), [3, 1, 2, 0]);
        assert_eq!(order(&[at(-2000), at(0), None, at(2000)]), [0, 1, 3]);
        assert_eq!(order(&[None, Some((Vec::new(), light))]), [0usize; 0]);
    }

    /// Under the GPU renderer each work is a model of its own, queued in the
    /// order they cover each other, and Ada's part 0 is bent to her joints.
    #[test]
    fn the_works_are_queued_far_to_near_with_adas_skin_bent() {
        use crate::model::{Emd, PacketMix, Skeleton, Texture8, TmdObject, TmdPrim};
        let prim = |vertices| TmdPrim {
            vertices,
            normals: [0; 3],
            uv: [[0, 0]; 3],
            clut: 0x7800,
            tsb: 0x80,
            textured: true,
            blend: false,
            mix: PacketMix::Weighted,
            raw_y: false,
            flat_color: None,
            quad: None,
            uv_nudge: [0; 3],
        };
        let mut objects = vec![TmdObject::default(); 13];
        // Three of the 199 vertices her skin's table names, which follow her
        // part 1 (`0x52C5EC`'s last row).
        let mut vertices = vec![[0, 0, 0]; 199];
        [vertices[58], vertices[61], vertices[62]] = [[0, 0, -300], [0, 0, 300], [0, -900, 0]];
        objects[0] = TmdObject {
            eighths: Vec::new(),
            vertices,
            normals: vec![[-4096, 0, 0]],
            prims: vec![prim([58, 61, 62]), prim([58, 62, 61])],
            size: crate::model::DrawSize::Whole,
        };
        let body = Emd {
            marni: None,
            skeleton: Skeleton {
                relative: vec![[0; 3]; 13],
                children: vec![Vec::new(); 13],
            },
            keyframes: Vec::new(),
            clips: Vec::new(),
            damage_clips: Vec::new(),
            damage_keyframes: Vec::new(),
            banks: Vec::new(),
            mesh: crate::model::Tmd { objects },
            texture: Texture8 {
                width: 1,
                height: 1,
                indices: vec![1],
                palettes: vec![[0, 0, 0, 255], [200, 200, 200, 255]],
                stp: Vec::new(),
            },
            morphs: Vec::new(),
            triangles: Vec::new(),
        };
        // The view Z of the corners queued for each work, in their order: the
        // works by their slots, each at an x with its other parts lifted.
        let queued = |works: &[(usize, i32)]| {
            let mut models = ExModels {
                works: (0..WORKS).map(ExModel::new).collect(),
                sorted: vec![None; WORKS],
                assets: (0..WORKS)
                    .map(|_| Some(ExAssets::new(body.clone())))
                    .collect(),
            };
            for &(slot, x) in works {
                let part = |y| Mat4x3 {
                    r: crate::anim::IDENTITY_MATRIX,
                    t: [x, y, 0],
                };
                let mut joints = vec![part(-2000); 13];
                joints[0] = part(-1000);
                models.sorted[slot] = Some((joints, ExModel::new(slot).lighting([0; 3])));
            }
            let mut framebuffer = crate::render::Framebuffer::new();
            framebuffer.record();
            draw(&mut framebuffer, &models);
            let list = framebuffer.list().expect("recording");
            assert_eq!(list.error, None);
            let models = list.items.iter().filter_map(|item| match &item.kind {
                crate::draw2d::Kind::Model(model) => Some(model.vertices.clone()),
                _ => None,
            });
            models.collect::<Vec<_>>()
        };
        let depth = |vertices: &[crate::hires::ModelVertex]| vertices[0].clip[3];
        for works in [[(0, 1000), (3, -1000)], [(0, -1000), (3, 1000)]] {
            let order = queued(&works);
            assert_eq!(order.len(), 2, "{works:?}");
            assert!(depth(&order[0]) > depth(&order[1]), "{works:?}");
        }
        let alone = |slot| queued(&[(slot, 0)]).remove(0);
        let places = |slot| alone(slot).iter().map(|v| v.clip).collect::<Vec<_>>();
        assert_eq!(places(1), places(3), "nobody else's is");
        assert_ne!(places(0), places(1));
    }

    /// Before a load there are no works: a trace is nil and the steps do
    /// nothing. After one, the trace has the four works' motions.
    #[test]
    fn the_trace_has_the_four_works_once_loaded() {
        let mut models = ExModels::default();
        assert_eq!(models.trace(), None);
        models.works = (0..WORKS).map(ExModel::new).collect();
        models.assets = (0..WORKS).map(|_| None).collect();
        models.tick(1);
        assert_eq!(
            models.trace().as_deref(),
            Some("0,00000000;1,00000000;1,00000000;1,00000000")
        );
        assert_eq!(models.works[1].light.state, 1);
    }
}
