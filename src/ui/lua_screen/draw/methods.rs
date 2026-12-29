//! The Lua method registrations, split out of the parent module (#266).
//! mlua turns each registered closure into generic glue that is costly to
//! compile, and moving these closures' spans recompiles all of it. In their
//! own file, edits to the parent module no longer move them.

use super::*;

/// Register the handle-based art and drawing methods.
pub(in crate::ui::lua_screen) fn add_methods<'a, M: UserDataMethods<Api<'a>>>(methods: &mut M) {
    // ---- layout --------------------------------------------------------
    methods.add_method("width", |_lua, api, ()| Ok(api.host.layout.0));
    methods.add_method("height", |_lua, api, ()| Ok(api.host.layout.1));

    // ---- art -----------------------------------------------------------
    methods.add_method("has_image", |_lua, api, stem: String| {
        Ok(api.cx.pack.has_asset(&stem, AssetClass::Image))
    });

    methods.add_method_mut(
        "picture",
        |_lua, api, (stem, key, geometry): (String, Option<Value>, Option<String>)| {
            let key = match key {
                Some(Value::Nil) | None => None,
                Some(value) => Some(colour_rgb(&value)?),
            };
            // "shipped" pins the art to the original sheet's size; the
            // default lets a replacement be authored at any size.
            let geometry = match geometry.as_deref() {
                None | Some("free") => Geometry::Free,
                Some("shipped") => Geometry::Shipped,
                Some(other) => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "unknown picture geometry {other:?}"
                    )));
                }
            };
            let pack: &Pack = api.cx.pack;
            let cache_key = format!("picture:{stem}:{key:?}:{geometry:?}");
            Ok(loaded(api.host.assets.load(cache_key, || {
                crate::ui::load_picture(pack, &stem, geometry, key).map(Asset::Picture)
            })))
        },
    );

    methods.add_method_mut("page", |_lua, api, stem: String| {
        let pack: &Pack = api.cx.pack;
        let cache_key = format!("page:{stem}");
        Ok(loaded(api.host.assets.load(cache_key, || {
            crate::ui::load_page(pack, &stem).map(Asset::Page)
        })))
    });

    // `item_icon(item)`: the item's 40x30 inventory icon as a picture handle,
    // from its folder's `item.bmp`; nil and a message when it has none.
    //
    // The handle's HD names are registered so a named
    // `hires/item/<id>/item` (or the CR `hires/data/item_all/<row>`)
    // replacement wins over the content hash while the frame is captured.
    methods.add_method_mut("item_icon", |_lua, api, item: u8| {
        let pack: &Pack = api.cx.pack;
        let Some(entry) = crate::item_art::icon_entry(item) else {
            return Ok((None, Some(format!("item {item:#04x} has no icon"))));
        };
        let stem = crate::assets::stem(&entry).to_string();
        let cache_key = format!("icon:{item:02x}");
        if let Some(handle) = api.host.assets.handle(&cache_key) {
            return Ok((Some(handle), None));
        }
        let result = api.host.assets.load_icon(cache_key, || {
            crate::ui::load_picture(pack, &stem, Geometry::Shipped, Some([0, 0, 0]))
                .map(Asset::Picture)
        });
        if let Ok(handle) = result {
            api.host
                .assets
                .set_hd_names(handle, crate::item_art::icon_hd_names(item));
        }
        Ok(loaded(result))
    });

    // `indexed_page(stem)`: a page that is always indexed - a true-colour
    // replacement is re-indexed colour for colour - for the screens that
    // composite by texel index (`page_lut`).
    methods.add_method_mut("indexed_page", |_lua, api, stem: String| {
        let pack: &Pack = api.cx.pack;
        let cache_key = format!("indexed:{stem}");
        Ok(loaded(api.host.assets.load(cache_key, || {
            let asset = pack
                .read_asset(&stem, AssetClass::Image)?
                .ok_or_else(|| anyhow::anyhow!("missing {stem}"))?;
            crate::assets::decode_texture(&asset, Geometry::Shipped)
                .map(|texture| Asset::Page(Artwork::Indexed(texture)))
                .map_err(|err| err.context(format!("invalid {}", asset.path())))
        })))
    });

    // `item_model(item)`: the item viewer's model for `item`; nil and a
    // message when the item has none or its file is missing.
    //
    // The model is the item folder's `model.tmd` with its `model.bmp` page.
    methods.add_method_mut("item_model", |_lua, api, item: u8| {
        let pack: &Pack = api.cx.pack;
        let cache_key = format!("item-model:{item:02x}");
        let result = api.host.assets.load(cache_key, || {
            let Some(model) = crate::item_art::load_model(pack, item)? else {
                anyhow::bail!("item {item:#04x} has no model");
            };
            Ok(Asset::Model(model.ivm, model.bytes))
        });
        if let Ok(handle) = result {
            api.host
                .assets
                .set_hd_names(handle, crate::item_art::model_hd_names(item));
        }
        Ok(loaded(result))
    });

    // `re2_binders_model()`: RE 2's FILE binders (`ui/status/st_file.ts`);
    // nil and a message when the pack has none.
    methods.add_method_mut("re2_binders_model", |_lua, api, ()| {
        let pack: &Pack = api.cx.pack;
        Ok(loaded(api.host.assets.load(
            "re2-binders".to_owned(),
            || {
                use crate::game::status2::binders;
                let bytes = pack.read(binders::ENTRY)?;
                let model = binders::parse(&bytes)?;
                Ok(Asset::Model(Arc::new(model), bytes.len()))
            },
        )))
    });

    // `draw_re2_binders(model, page, top)`: FILE's three binders and their
    // labels as the original draws them, from `page` (a `re2_items()`
    // table: its `binder`, `slot`, `sub`, `command`, `zoom`, `view_zoom`,
    // `spin` and `files`), with the panel's top at `top`
    // ([`crate::game::status2::binders::polygons`]).
    methods.add_method_mut(
        "draw_re2_binders",
        |_lua, api, (handle, page, top): (usize, mlua::Table, i32)| {
            use crate::game::status2::binders;
            use crate::scd2::host::{FILE_SLOTS, NO_FILE};
            let mut files = [NO_FILE; FILE_SLOTS];
            if let Some(held) = page.get::<Option<mlua::Table>>("files")? {
                for (index, file) in files.iter_mut().enumerate() {
                    *file = held.get::<Option<u8>>(index + 1)?.unwrap_or(NO_FILE);
                }
            }
            let field = |name: &str| -> mlua::Result<i64> {
                Ok(page.get::<Option<i64>>(name)?.unwrap_or(0))
            };
            let at = binders::BinderView {
                front: field("binder")? as u8,
                slot: field("slot")? as i8,
                sub: field("sub")? as u8,
                command: field("command")? as u8,
                zoom: field("zoom")? as i16,
                view_zoom: field("view_zoom")? as i16,
                spin: field("spin")? as i16,
                files,
                top,
            };
            let Api {
                host, framebuffer, ..
            } = api;
            let framebuffer = framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            let model = host.assets.model(handle)?;
            let polygons = binders::polygons(model, &at);
            // The page has a CLUT row per binder, so a replacement of one
            // row's colours doesn't apply.
            framebuffer.draw_screen_polygons(model, &polygons, None);
            Ok(())
        },
    );

    // `model_objects(model)`: the number of objects a model carries.
    methods.add_method("model_objects", |_lua, api, handle: usize| {
        Ok(api.host.assets.model(handle)?.objects.len())
    });

    // `release(handle)`: drop art the screen no longer draws, so a screen
    // that pages through more art than the cache holds stays in budget.
    methods.add_method_mut("release", |_lua, api, handle: usize| {
        api.host.assets.release(handle);
        Ok(())
    });

    methods.add_method("art_size", |_lua, api, handle: usize| {
        Ok(api.host.assets.get(handle)?.size())
    });

    // `page_palette(page, row)`: an indexed page's CLUT row as a table of
    // `0xRRGGBB` colours keyed by texel index (`0..=255`); nil for an RGBA
    // page.
    methods.add_method(
        "page_palette",
        |lua, api, (handle, row): (usize, Option<usize>)| {
            let Artwork::Indexed(texture) = api.host.assets.page(handle)? else {
                return Ok(None);
            };
            let row = row.unwrap_or(0);
            let table = lua.create_table()?;
            for index in 0..=255u8 {
                let [r, g, b, _] = texture.palette(row, index);
                table.set(
                    index,
                    (i64::from(r) << 16) | (i64::from(g) << 8) | i64::from(b),
                )?;
            }
            Ok(Some(table))
        },
    );

    // `page_stp(page, row)`: the indices of an indexed page's CLUT row whose
    // colour carries the PSX semi-transparency (STP) bit, as a set
    // (`stp[index] == true`); nil for an RGBA page.
    methods.add_method(
        "page_stp",
        |lua, api, (handle, row): (usize, Option<usize>)| {
            let Artwork::Indexed(texture) = api.host.assets.page(handle)? else {
                return Ok(None);
            };
            let row = row.unwrap_or(0);
            let table = lua.create_table()?;
            for index in 0..=255u8 {
                if texture.palette_stp(row, index) {
                    table.set(index, true)?;
                }
            }
            Ok(Some(table))
        },
    );

    // ---- primitives ----------------------------------------------------
    methods.add_method_mut("clear", |_lua, api, ()| {
        api.framebuffer.as_deref_mut().ok_or_else(no_draw)?.clear();
        Ok(())
    });

    methods.add_method_mut(
        "fill_rect",
        |_lua, api, (x, y, w, h, r, g, b, a): (i32, i32, i32, i32, i64, i64, i64, Option<i64>)| {
            let framebuffer = api.framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            framebuffer.fill_rect(
                rect(x, y, w, h),
                [byte(r), byte(g), byte(b), byte(a.unwrap_or(255))],
            );
            Ok(())
        },
    );

    // `line(x0, y0, x1, y1, r, g, b)`: a one-pixel line as the original's
    // GPU primitive draws it - a half-pixel quad, so the far end of each axis
    // is excluded, and each colour byte through the primitive's
    // `byte / 256 * 255` conversion (0xD8 draws as 0xD7).
    methods.add_method_mut(
        "line",
        |_lua, api, (x0, y0, x1, y1, r, g, b): (i32, i32, i32, i32, i64, i64, i64)| {
            let framebuffer = api.framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            framebuffer.draw_line(
                [coord(x0), coord(y0)],
                [coord(x1), coord(y1)],
                [
                    line_colour(byte(r)),
                    line_colour(byte(g)),
                    line_colour(byte(b)),
                ],
            );
            Ok(())
        },
    );

    // `effect_scene({from, to, fov}, {{x, z} x4})`: give the screen its own
    // billboard pool, seen through that camera and drawn only inside the
    // switch-zone quad. It holds the global weapon-FX types (`core00`).
    methods.add_method_mut(
        "effect_scene",
        |_lua, api, (camera, zone): (Table, Table)| {
            let corner = |index: usize| -> mlua::Result<[i16; 2]> {
                let point: Table = zone.get(index + 1)?;
                Ok([point.get(1)?, point.get(2)?])
            };
            let zone = [corner(0)?, corner(1)?, corner(2)?, corner(3)?];
            let cut = crate::state::Cut {
                pos: triple(&camera, "from")?,
                look_at: triple(&camera, "to")?,
                fov: field(&camera, "fov")?,
                ..crate::state::Cut::default()
            };
            api.host.effects = Some(Box::new(crate::engine::EffectScene::new(
                api.cx.pack,
                cut,
                zone,
            )));
            Ok(())
        },
    );

    // `spawn_effect(type, group, x, y, z)`: `Effect_CreateBillboard` in the
    // screen's pool; the first slot, or nil.
    methods.add_method_mut(
        "spawn_effect",
        |_lua, api, (effect_type, group, x, y, z): (u8, u8, i32, i32, i32)| {
            let scene = api.host.effects.as_deref_mut().ok_or_else(no_scene)?;
            Ok(scene.spawn(effect_type, group, [x, y, z]))
        },
    );

    // `kill_effects(type, group)`: free every slot of that type and group.
    methods.add_method_mut(
        "kill_effects",
        |_lua, api, (effect_type, group): (u8, u8)| {
            let scene = api.host.effects.as_deref_mut().ok_or_else(no_scene)?;
            scene.kill(effect_type, group);
            Ok(())
        },
    );

    // `update_effects()`: one tick of the screen's pool.
    methods.add_method_mut("update_effects", |_lua, api, ()| {
        let scene = api.host.effects.as_deref_mut().ok_or_else(no_scene)?;
        scene.tick();
        Ok(())
    });

    // `draw_effects()`: draw the screen's live billboards.
    methods.add_method_mut("draw_effects", |_lua, api, ()| {
        let Api {
            host, framebuffer, ..
        } = api;
        let framebuffer = framebuffer.as_deref_mut().ok_or_else(no_draw)?;
        let scene = host.effects.as_deref_mut().ok_or_else(no_scene)?;
        scene.draw(framebuffer, band_centre(framebuffer, [0, 0]));
        Ok(())
    });

    // `draw_ivm(model, {joints = {...}, objects = {{...}, ...}, camera =
    // {from, to, fov, screen = {x, y}}, light})`: object `i` takes the
    // joint chain `objects[i]`, and every object past the list the one
    // composed `joints` chain. `screen` offsets the projection centre,
    // which sits at the layout's centre (see [`band_centre`]).
    // While the GPU renderer draws the frame, the model renders on the GPU,
    // cut to the clip rect ([`Framebuffer::draw_ivm_captured`]).
    methods.add_method_mut("draw_ivm", |_lua, api, (handle, spec): (usize, Table)| {
        let Api {
            host, framebuffer, ..
        } = api;
        let framebuffer = framebuffer.as_deref_mut().ok_or_else(no_draw)?;
        let model = host.assets.model(handle)?;
        let joint = joint_matrix(spec.get("joints")?)?;
        let camera: Table = spec.get("camera")?;
        let screen = match camera.get::<Option<Table>>("screen")? {
            Some(offset) => [offset.get(1)?, offset.get(2)?],
            None => [0, 0],
        };
        let mut camera = Camera::from_points(
            triple(&camera, "from")?,
            triple(&camera, "to")?,
            field(&camera, "fov")?,
        );
        camera.screen = band_centre(framebuffer, screen);
        let light = match spec.get::<Option<Table>>("light")? {
            Some(table) => Some(light(&table)?),
            None => None,
        };
        let mut joints = vec![joint; model.objects.len()];
        if let Some(objects) = spec.get::<Option<Table>>("objects")? {
            for (slot, chain) in joints.iter_mut().zip(objects.sequence_values::<Table>()) {
                *slot = joint_matrix(Some(chain?))?;
            }
        }
        let page = hd_art(&host.assets, api.cx.pack, framebuffer, handle, 0);
        framebuffer.draw_ivm_captured(model, &joints, &camera, light.as_ref(), page);
        Ok(())
    });

    // `character_model(entry, moves)`: the model of the pack's `entry`, as
    // the model viewer loads one (an enemy's `.emd`, a player's `.pld`, a
    // weapon's `.plw`), with each `{part, page}` of `moves` moved to that
    // page of its texture (`Texture_Move`); nil and a message when it
    // can't load.
    methods.add_method_mut(
        "character_model",
        |_lua, api, (entry, moves): (String, Option<Table>)| {
            // The numbers as Lua gave them, checked as the model loads: a
            // move it can't take is the call's nil and message.
            let mut pages: Vec<(i64, i64)> = Vec::new();
            if let Some(moves) = moves {
                for item in moves.sequence_values::<Table>() {
                    let item = item?;
                    pages.push((item.get(1)?, item.get(2)?));
                }
            }
            let pack: &Pack = api.cx.pack;
            let cache_key = format!("character:{entry}:{pages:?}");
            Ok(loaded(api.host.assets.load(cache_key, || {
                let data = pack.read(&entry)?;
                let mut model = crate::model_viewer::load_with(pack, &entry, &data)?;
                for &(part, page) in &pages {
                    let object = usize::try_from(part)
                        .ok()
                        .and_then(|part| model.mesh.objects.get_mut(part))
                        .ok_or_else(|| {
                            anyhow::anyhow!("{entry} has no part {part} to move to page {page}")
                        })?;
                    let page = u8::try_from(page)
                        .ok()
                        .filter(|page| *page <= 0xF)
                        .ok_or_else(|| {
                            anyhow::anyhow!("{entry}'s part {part}: page {page} is past 15")
                        })?;
                    object
                        .texture_move(page, &model.texture)
                        .map_err(|why| anyhow::anyhow!("{entry}'s part {part}: {why}"))?;
                }
                let held = model.decoded_bytes();
                Ok(Asset::Character(Arc::new(model), held))
            })))
        },
    );

    // `draw_character(model, {pose, turn = {x, y, z}, view, parts})`:
    // a character's model standing at the origin, turned by `turn`, in the
    // pose of [`character_pose`] and its textures' own colours, as RE 2's
    // gallery shows one. `view` is `{from, to, fov}`, RE 2's `Set_view`, or
    // `{at = {x, y, z}, fov}`, which looks down Z with the origin at `at`
    // in front of it; `screen` moves the drawn model by `{x, y}` pixels
    // from the layout's centre (see [`band_centre`]).
    // The mesh's objects past the skeleton's joints draw only where `parts`
    // places them ([`extra_parts`]). False when the model has no such pose.
    methods.add_method_mut(
        "draw_character",
        |_lua, api, (handle, spec): (usize, Table)| {
            let Api {
                host, framebuffer, ..
            } = api;
            let framebuffer = framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            let model = host.assets.character(handle)?;
            let Some(pose) = character_pose(model, spec.get("pose")?)? else {
                return Ok(false);
            };
            let turn = match spec.get::<Option<Table>>("turn")? {
                Some(_) => triple(&spec, "turn")?,
                None => [0; 3],
            };
            let arithmetic = anim::Arithmetic::Re2;
            let entity = anim::Mat4x3 {
                r: arithmetic.rotation(turn.map(|angle| angle as i16)),
                t: [0; 3],
            };
            let local = arithmetic.joint_locals(&model.skeleton, &pose);
            let mut joints = arithmetic.joint_worlds(&model.skeleton, &local, &entity, &[]);
            extra_parts(&mut joints, spec.get("parts")?)?;
            let view: Table = spec.get("view")?;
            let fov = field(&view, "fov")?;
            // The near plane is at half of it, and has to be before the eye.
            if fov < 2 {
                return Err(mlua::Error::RuntimeError(format!(
                    "a view's fov is {fov}: it is the distance to the screen, 2 or more"
                )));
            }
            let camera = if view.contains_key("at")? {
                Camera::from_view(anim::IDENTITY_MATRIX, triple(&view, "at")?, fov)
            } else {
                Camera::from_set_view(triple(&view, "from")?, triple(&view, "to")?, fov)
            };
            let screen = match view.get::<Option<Table>>("screen")? {
                Some(offset) => [offset.get(1)?, offset.get(2)?],
                None => [0, 0],
            };
            let offset = band_centre(framebuffer, screen);
            framebuffer.draw_character_unlit(model, &joints, &camera, offset);
            Ok(true)
        },
    );

    // `draw_actor(name, {from, to, fov})`: an engine-owned actor through
    // the screen's camera; false when the engine has no such actor.
    methods.add_method_mut(
        "draw_actor",
        |_lua, api, (name, camera): (String, Table)| {
            let mut camera = Camera::from_points(
                triple(&camera, "from")?,
                triple(&camera, "to")?,
                field(&camera, "fov")?,
            );
            let Api {
                framebuffer,
                actors,
                ..
            } = api;
            let framebuffer = framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            camera.screen = band_centre(framebuffer, [0, 0]);
            Ok(actors
                .as_deref_mut()
                .is_some_and(|draw| draw(&name, &camera, framebuffer)))
        },
    );

    // `grid_text(x, y, scale, bytes)`: raw font-sheet cells, see
    // [`draw_grid_text`]. Without a font nothing draws.
    methods.add_method_mut(
        "grid_text",
        |_lua, api, (x, y, scale, text): (i32, i32, i64, mlua::String)| {
            let Some(font) = api.cx.font else {
                return Ok(());
            };
            let framebuffer = api.framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            draw_grid_text(
                framebuffer,
                font,
                [coord(x), coord(y)],
                byte(scale),
                &text.as_bytes(),
            );
            Ok(())
        },
    );

    // `grid_glyph_width()`: how far `grid_text` advances per cell, 0 without a
    // font.
    methods.add_method("grid_glyph_width", |_lua, api, ()| {
        Ok(api.cx.font.map_or(0, |font| font.metrics.glyph_w))
    });

    // `clip(x, y, w, h)`: clip the rest of this draw to a screen rect;
    // `clip()` lifts it.
    methods.add_method_mut(
        "clip",
        |_lua, api, (x, y, w, h): (Option<i32>, Option<i32>, Option<i32>, Option<i32>)| {
            let framebuffer = api.framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            framebuffer.set_clip_rect(match (x, y, w, h) {
                (Some(x), Some(y), Some(w), Some(h)) => Some(rect(x, y, w, h)),
                _ => None,
            });
            Ok(())
        },
    );

    // `darken(alpha)`: blend the whole frame towards black by `alpha`/255
    // (the screens' black fade rect).
    methods.add_method_mut("darken", |_lua, api, alpha: i64| {
        let framebuffer = api.framebuffer.as_deref_mut().ok_or_else(no_draw)?;
        framebuffer.fade_to_black_weighted(byte(alpha));
        Ok(())
    });

    // `page_ramp(page, sx, sy, w, h, dx, dy, ramp)`: an unscaled page rect
    // modulated by `2 * ramp` and half-blended over the frame (the FILE
    // reader's backdrop pieces).
    methods.add_method_mut(
        "page_ramp",
        |_lua,
         api,
         (handle, sx, sy, w, h, dx, dy, ramp): (usize, i32, i32, i32, i32, i32, i32, i64)| {
            let Api {
                host, framebuffer, ..
            } = api;
            let framebuffer = framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            let art = host.assets.page(handle)?;
            let (src, dst, ramp) = (rect(sx, sy, w, h), rect(dx, dy, w, h), byte(ramp));
            let draw = |framebuffer: &mut Framebuffer| {
                framebuffer.draw_page_sprite_ramp(art, src, dst, 0, ramp);
            };
            match hd_art(&host.assets, api.cx.pack, framebuffer, handle, 0) {
                Some(hd) => {
                    let (corners, uv) = sprite_quad(&hd, src, dst, [false; 2]);
                    // `2 * ramp`, unclamped like the software modulation.
                    let colour = [f32::from(ramp) * 2.0 / 255.0; 3];
                    framebuffer.draw_replaced(hd, corners, uv, colour, draw);
                }
                None => draw(framebuffer),
            }
            Ok(())
        },
    );

    // `fade_tile(mode, level[, x, y, w, h])`: RE 2's fade, a grey tile of
    // `level` over the frame (or the rect) in PlayStation blend `mode` (0
    // average, 1 add, 2 subtract, 3 a quarter added).
    #[allow(clippy::type_complexity)]
    methods.add_method_mut(
        "fade_tile",
        |_lua,
         api,
         (mode, level, x, y, w, h): (
            i64,
            i64,
            Option<i32>,
            Option<i32>,
            Option<i32>,
            Option<i32>,
        )| {
            let framebuffer = api.framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            let dst = match (x, y, w, h) {
                (Some(x), Some(y), Some(w), Some(h)) => rect(x, y, w, h),
                _ => rect(0, 0, framebuffer.width as i32, framebuffer.height as i32),
            };
            framebuffer.psx_tile(dst, byte(mode), byte(level));
            Ok(())
        },
    );

    methods.add_method_mut(
        "blend_black_rect",
        |_lua, api, (x, y, w, h, alpha): (i32, i32, i32, i32, i64)| {
            let framebuffer = api.framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            framebuffer.blend_black_rect(rect(x, y, w, h), byte(alpha));
            Ok(())
        },
    );

    #[allow(clippy::type_complexity)]
    methods.add_method_mut(
        "picture_sprite_scaled",
        |_lua,
         api,
         (handle, sx, sy, sw, sh, dx, dy, dw, dh, scale, cell): (
            usize,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            i64,
            Option<Table>,
        )| {
            let Api {
                host, framebuffer, ..
            } = api;
            let framebuffer = framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            let image = host.assets.picture(handle)?;
            let (src, dst, scale) = (rect(sx, sy, sw, sh), rect(dx, dy, dw, dh), byte(scale));
            let cell = match cell {
                Some(cell) => Some(rect(cell.get(1)?, cell.get(2)?, cell.get(3)?, cell.get(4)?)),
                None => None,
            };
            let draw = |framebuffer: &mut Framebuffer| {
                framebuffer.draw_rgba_sprite_scaled(image, src, dst, scale);
            };
            // A cell is its own upload: its replacement covers the cell, so
            // the source rect is taken relative to the cell's corner.
            let hd = match cell {
                Some(cell) if framebuffer.records() => host
                    .assets
                    .cell_replacement(api.cx.pack, handle, cell)
                    .map(|hd| (hd, [src[0] - cell[0], src[1] - cell[1], src[2], src[3]])),
                Some(_) => None,
                None => {
                    hd_art(&host.assets, api.cx.pack, framebuffer, handle, 0).map(|hd| (hd, src))
                }
            };
            match hd {
                Some((hd, src)) => {
                    let (corners, uv) = sprite_quad(&hd, src, dst, [false; 2]);
                    let colour = sprite_colour(Tint::White, scale);
                    framebuffer.draw_replaced(hd, corners, uv, colour, |framebuffer| {
                        // A cell is drawn as one quad, so its HD art covers
                        // the cell's keyed-clear texels too.
                        if cell.is_some() {
                            framebuffer.punch_rect(dst);
                        }
                        draw(framebuffer);
                    });
                }
                None => draw(framebuffer),
            }
            Ok(())
        },
    );

    methods.add_method_mut(
        "draw_background",
        |_lua, api, (handle, x, y, r, g, b): (usize, i32, i32, Option<i64>, Option<i64>, Option<i64>)| {
            let Api {
                host, framebuffer, ..
            } = api;
            let framebuffer = framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            let image = host.assets.picture(handle)?;
            let colour = [
                byte(r.unwrap_or(255)),
                byte(g.unwrap_or(255)),
                byte(b.unwrap_or(255)),
            ];
            let origin = [coord(x), coord(y)];
            let draw = |framebuffer: &mut Framebuffer| {
                framebuffer.draw_background(image, origin, colour);
            };
            match hd_art(&host.assets, api.cx.pack, framebuffer, handle, 0) {
                Some(hd) => {
                    let (corners, uv) = background_quad(&hd, image, framebuffer, origin);
                    let colour = colour.map(|channel| f32::from(channel) / 255.0);
                    // A background ignores the clip, so its quad must too.
                    let clip = framebuffer.clip.take();
                    framebuffer.draw_replaced(hd, corners, uv, colour, draw);
                    framebuffer.clip = clip;
                }
                None => draw(framebuffer),
            }
            Ok(())
        },
    );

    // `page_lut(page, sx, sy, w, h, dx, dy, lut[, whole[, options]])`: an
    // indexed-page rect drawn through `lut`, a table of `0xRRGGBB` colours
    // keyed by texel index; an index without an entry is transparent, index
    // 0 included. The screens composite remapped palettes with it (the map's
    // tinted and room-highlighted plans). With `whole`, a lookup that tints
    // every index alike lets an HD replacement cover the whole rect, as
    // `page_sprite_mirrored`'s does, for art the HD page redraws.
    // `options.dw`/`options.dh` stretch the rect over a destination of that
    // size (nearest sampling), and `options.blend` mixes it in as
    // `page_sprite_scaled`'s does: a name (`"half"` averages it with the
    // frame, `"add"` adds it, `"smooth"` smooths a stretched one; opaque by
    // default) or an alpha, which draws
    // from the page itself, never a replacement, and which the software
    // renderer smooths when the rect is stretched.
    #[allow(clippy::type_complexity)]
    methods.add_method_mut(
        "page_lut",
        |_lua,
         api,
         (handle, sx, sy, w, h, dx, dy, lut, whole, options): (
            usize,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            Table,
            Option<bool>,
            Option<Table>,
        )| {
            let (size, blend) = match &options {
                Some(options) => (
                    [
                        options.get::<Option<i32>>("dw")?,
                        options.get::<Option<i32>>("dh")?,
                    ],
                    sprite_blend_value(options.get::<Option<Value>>("blend")?.as_ref())?,
                ),
                None => ([None; 2], SpriteBlend::Opaque),
            };
            let Api {
                host, framebuffer, ..
            } = api;
            let Artwork::Indexed(texture) = host.assets.page(handle)? else {
                return Err(mlua::Error::RuntimeError(format!(
                    "art handle {handle} is not an indexed page"
                )));
            };
            let mut colours = [None; 256];
            for (index, colour) in colours.iter_mut().enumerate() {
                if let Some(rgb) = lut.get::<Option<i64>>(index)? {
                    *colour = Some([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]);
                }
            }
            let framebuffer = framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            let [dw, dh] = [size[0].unwrap_or(w), size[1].unwrap_or(h)];
            let (src, dst) = (rect(sx, sy, w, h), rect(dx, dy, dw, dh));
            let draw = |framebuffer: &mut Framebuffer| {
                framebuffer.draw_indexed_sprite_lut(texture, src, dst, &colours, blend);
            };
            // The HD page through CLUT row 0, recoloured on the GPU by the
            // original's indices, so the lookup applies at its resolution.
            // A replacement's quad carries no alpha, so a rectangle at a
            // weight draws from the page itself.
            let hd = match blend {
                SpriteBlend::Alpha(_) => None,
                _ => hd_art(&host.assets, api.cx.pack, framebuffer, handle, 0),
            };
            match hd {
                Some(art) => {
                    let (corners, uv) = sprite_quad(&art, src, dst, [false; 2]);
                    let palette = std::array::from_fn(|index| {
                        let [r, g, b, _] = texture.palette(0, index as u8);
                        [r, g, b]
                    });
                    let whole = match whole {
                        Some(true) => hires::Recolour::whole(&palette, &colours),
                        _ => None,
                    };
                    let (lut, whole) = match whole {
                        Some(lut) => (lut, true),
                        None => (hires::Recolour::lut(&palette, &colours), false),
                    };
                    let draw = |framebuffer: &mut Framebuffer| {
                        if whole {
                            framebuffer.punch_rect(dst);
                        }
                        draw(framebuffer);
                    };
                    let recoloured = hires::Recoloured {
                        art,
                        indices: host.assets.indices(handle)?,
                        lut,
                    };
                    framebuffer.draw_replaced(
                        hires::QuadImage::Recoloured(Arc::new(recoloured)),
                        corners,
                        uv,
                        [1.0; 3],
                        draw,
                    );
                }
                None => draw(framebuffer),
            }
            Ok(())
        },
    );

    // `page_sprite_mirrored(page, sx, sy, sw, sh, dx, dy, dw, dh, clut,
    // brightness, mirror_u, mirror_v[, whole])`: a sheet region flipped per
    // axis. With `whole`, an HD replacement covers the region's keyed-clear
    // texels too and its own alpha says what shows. That suits art the HD
    // page redraws rather than upscales: cut to the original's drawn texels,
    // it would come out in pieces.
    #[allow(clippy::type_complexity)]
    methods.add_method_mut(
        "page_sprite_mirrored",
        |_lua,
         api,
         (handle, sx, sy, sw, sh, dx, dy, dw, dh, clut, brightness, mirror_u, mirror_v, whole): (
            usize,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            usize,
            i64,
            bool,
            bool,
            Option<bool>,
        )| {
            let Api {
                host, framebuffer, ..
            } = api;
            let framebuffer = framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            let art = host.assets.page(handle)?;
            let (src, dst, row) = (rect(sx, sy, sw, sh), rect(dx, dy, dw, dh), clut.min(255));
            let (brightness, mirror) = (byte(brightness), [mirror_u, mirror_v]);
            let draw = |framebuffer: &mut Framebuffer| {
                framebuffer.draw_page_sprite_mirrored(
                    art,
                    src,
                    dst,
                    row,
                    brightness,
                    Tint::White,
                    mirror,
                );
            };
            match hd_art(&host.assets, api.cx.pack, framebuffer, handle, row) {
                Some(hd) => {
                    let (corners, uv) = sprite_quad(&hd, src, dst, mirror);
                    let scale = crate::render::brightness_scale(brightness);
                    let colour = sprite_colour(Tint::White, scale);
                    framebuffer.draw_replaced(hd, corners, uv, colour, |framebuffer| {
                        if whole == Some(true) {
                            framebuffer.punch_rect(dst);
                        }
                        draw(framebuffer);
                    });
                }
                None => draw(framebuffer),
            }
            Ok(())
        },
    );

    #[allow(clippy::type_complexity)]
    methods.add_method_mut(
        "page_sprite_scaled",
        |_lua,
         api,
         (handle, sx, sy, sw, sh, dx, dy, dw, dh, clut, scale, tint, blend): (
            usize,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            usize,
            i64,
            Option<Value>,
            Option<Value>,
        )| {
            let tint = match tint {
                Some(Value::Nil) | None => crate::font::Tint::White,
                Some(value) => colour_tint(&value)?,
            };
            let blend = sprite_blend_value(blend.as_ref())?;
            let Api {
                host, framebuffer, ..
            } = api;
            let framebuffer = framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            let art = host.assets.page(handle)?;
            let (src, dst, row) = (rect(sx, sy, sw, sh), rect(dx, dy, dw, dh), clut.min(255));
            let scale = byte(scale);
            let draw = |framebuffer: &mut Framebuffer| {
                framebuffer.draw_page_sprite_scaled(art, src, dst, row, scale, tint, blend);
            };
            // A replacement's quad carries no alpha, so a sprite at a
            // weight draws from the page itself.
            let hd = match blend {
                SpriteBlend::Alpha(_) => None,
                _ => hd_art(&host.assets, api.cx.pack, framebuffer, handle, row),
            };
            match hd {
                Some(hd) => {
                    let (corners, uv) = sprite_quad(&hd, src, dst, [false; 2]);
                    let colour = sprite_colour(tint, scale);
                    framebuffer.draw_replaced(hd, corners, uv, colour, draw);
                }
                None => draw(framebuffer),
            }
            Ok(())
        },
    );

    // `page_sprite_modulated(page, sx, sy, sw, sh, dx, dy, dw, dh, clut,
    // rgb, widen[, blend])`: a sheet region as RE 2's PC version draws a
    // sprite ([`modulated_colours`]): `rgb` is `{r, g, b}` with 0x80 the
    // texel as it is (the default), and `widen` how the page's colours
    // became 8-bit ([`Widen`]). An HD replacement is drawn under the same
    // colour instead, in its own colours; so is a page that isn't indexed.
    // A row without one takes the first row's, recoloured as `page_lut`
    // recolours it.
    #[allow(clippy::type_complexity)]
    methods.add_method_mut(
        "page_sprite_modulated",
        |_lua,
         api,
         (handle, sx, sy, sw, sh, dx, dy, dw, dh, clut, rgb, widen, blend): (
            usize,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            usize,
            Option<Table>,
            Option<String>,
            Option<Value>,
        )| {
            let rgb = match rgb {
                Some(rgb) => {
                    let channel = |at: usize| rgb.get::<i64>(at).map(byte);
                    [channel(1)?, channel(2)?, channel(3)?]
                }
                None => [0x80; 3],
            };
            let widen = Widen::named(widen.as_deref())?;
            let blend = sprite_blend_value(blend.as_ref())?;
            let Api {
                host, framebuffer, ..
            } = api;
            let framebuffer = framebuffer.as_deref_mut().ok_or_else(no_draw)?;
            let art = host.assets.page(handle)?;
            if [sw, sh, dw, dh].iter().any(|&side| side <= 0) {
                return Ok(());
            }
            let (src, dst, row) = (rect(sx, sy, sw, sh), rect(dx, dy, dw, dh), clut.min(255));
            // The colour as a multiplier, for what has colours of its own.
            let [r, g, b] = rgb.map(|channel| byte(i64::from(channel) * 2));
            let tint = crate::font::Tint::Rgb(r, g, b);
            // That version's half blend is the sprite at 128 of 255, and an
            // opaque one is on its display.
            let mixed = match blend {
                SpriteBlend::Half => SpriteBlend::Alpha(128),
                SpriteBlend::Opaque => SpriteBlend::Smooth,
                other => other,
            };
            let colours = match art {
                Artwork::Indexed(texture) => Some(modulated_colours(texture, row, rgb, widen)),
                Artwork::Rgba(_) => None,
            };
            // A row with nothing to show (one the page hasn't) draws nothing.
            if colours.is_some_and(|colours| colours.iter().all(Option::is_none)) {
                return Ok(());
            }
            let paint = |framebuffer: &mut Framebuffer, dst| match (art, &colours) {
                (Artwork::Indexed(texture), Some(colours)) => {
                    framebuffer.draw_indexed_sprite_lut(texture, src, dst, colours, mixed);
                }
                _ => framebuffer.draw_page_sprite_scaled(art, src, dst, row, 255, tint, mixed),
            };
            // One not drawn at its own size takes its texels on the display.
            // A weighted one samples its display pixels by itself (and has
            // the later texel where one is between two, the other the first:
            // the original's goes either way with its place on the screen).
            let in_place = (sw, sh) == (dw, dh) || matches!(mixed, SpriteBlend::Alpha(_));
            let draw = |framebuffer: &mut Framebuffer| {
                if in_place {
                    return paint(framebuffer, dst);
                }
                framebuffer.with_display(|display| {
                    let scale = display.scale as i32;
                    paint(display, dst.map(|side| side * scale));
                });
            };
            if matches!(blend, SpriteBlend::Alpha(_)) {
                draw(framebuffer);
                return Ok(());
            }
            // The row's own HD page under the colour, or the page's first
            // row's recoloured by the original's indices, as a page made
            // from one row serves the others (the map's rooms).
            let pack = api.cx.pack;
            if let Some(hd) = hd_art(&host.assets, pack, framebuffer, handle, row) {
                let (corners, uv) = sprite_quad(&hd, src, dst, [false; 2]);
                framebuffer.draw_replaced(hd, corners, uv, sprite_colour(tint, 255), draw);
                return Ok(());
            }
            let first = match (art, &colours) {
                (Artwork::Indexed(texture), Some(colours)) if row != 0 => {
                    hd_art(&host.assets, pack, framebuffer, handle, 0)
                        .map(|hd| (hd, texture, colours))
                }
                _ => None,
            };
            let Some((hd, texture, colours)) = first else {
                draw(framebuffer);
                return Ok(());
            };
            let (corners, uv) = sprite_quad(&hd, src, dst, [false; 2]);
            let palette = std::array::from_fn(|index| {
                let [r, g, b, _] = texture.palette(0, index as u8);
                [r, g, b]
            });
            let recoloured = hires::Recoloured {
                art: hd,
                indices: host.assets.indices(handle)?,
                lut: hires::Recolour::lut(&palette, colours),
            };
            let image = hires::QuadImage::Recoloured(Arc::new(recoloured));
            framebuffer.draw_replaced(image, corners, uv, [1.0; 3], draw);
            Ok(())
        },
    );
}
