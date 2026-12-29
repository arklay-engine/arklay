//! RE2 conversion against the retail PC install: `ARKLAY_RE2_ROOT` names the
//! directory holding `data/` (or `data/` itself). Without it every test here
//! skips. The RE1 half of the detection census also reads `ARKLAY_RE1_ROOT`
//! when it is set.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use arklay::adpcm;
use arklay::convert::{Game, convert_game_as};
use arklay::format::{self, Detection, Dialect};
use arklay::pack::Pack;
use arklay::verify;

fn re2_root() -> Option<PathBuf> {
    std::env::var_os("ARKLAY_RE2_ROOT").map(PathBuf::from)
}

/// The retail tree converted once for the whole module, or the pack
/// `ARKLAY_RE2_PACK` names, which saves the conversion.
fn pack() -> Option<&'static Pack> {
    static PACK: OnceLock<Pack> = OnceLock::new();
    let root = re2_root()?;
    Some(PACK.get_or_init(|| {
        if let Some(pack) = std::env::var_os("ARKLAY_RE2_PACK") {
            return Pack::open(Path::new(&pack)).unwrap();
        }
        let dir = std::env::temp_dir().join(format!("arklay-re2-real-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let out = dir.join("re2.akpak");
        let jobs = std::thread::available_parallelism().map_or(1, usize::from);
        convert_game_as(&root, &out, Some(Game::Re2), jobs, false).unwrap();
        let pack = Pack::open(&out).unwrap();
        // The pack is memory-mapped or read whole; either way the file can go.
        let _ = fs::remove_dir_all(&dir);
        pack
    }))
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn with_extension(root: &Path, extension: &str) -> Vec<PathBuf> {
    let mut all = Vec::new();
    files(root, &mut all);
    all.retain(|path| {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
    });
    all.sort();
    all
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap()
        .to_string_lossy()
        .to_ascii_uppercase()
}

#[test]
#[ignore]
fn the_retail_tree_converts_every_category() {
    let Some(pack) = pack() else {
        return;
    };
    let mut categories = BTreeMap::<&str, usize>::new();
    for path in pack.paths() {
        let category = match path.split('/').collect::<Vec<_>>().as_slice() {
            ["room", _, "cut", _] => "cut",
            ["room", _, "sound.edh"] => "sound",
            ["room", _, "mask", _] => "mask",
            [first, ..] => first.trim_end_matches(".toml"),
            [] => unreachable!(),
        };
        *categories.entry(category).or_default() += 1;
    }
    let expected = [
        ("bgm", 118),
        ("cut", 5028),
        ("demo", 6),
        ("door", 55),
        ("enemy", 384),
        ("font", 2),
        ("game", 2),
        ("item", 103),
        ("language", 1),
        ("manifest", 1),
        ("mask", 3394),
        ("movie", 26),
        ("player", 221),
        // Each room's definition and compiled script, and the 176 rooms'
        // own player animations.
        ("room", 1710),
        ("sound", 2768),
        ("ui", 4),
        ("voice", 599),
    ];
    assert_eq!(categories, BTreeMap::from(expected));

    // `roomcut.bin` holds 1242 distinct streams for the 5028 in-range
    // cameras; some of those differ only in encoding and decode to the same
    // 1205 images.
    let mut distinct = HashSet::new();
    for path in pack.paths().filter(|path| path.contains("/cut/")) {
        let data = pack.read(path).unwrap();
        let mut hasher = DefaultHasher::new();
        data.hash(&mut hasher);
        distinct.insert(hasher.finish());
    }
    assert_eq!(distinct.len(), 1205);
    let image = arklay::bmp::decode(&pack.read("room/1000/cut/00.bmp").unwrap()).unwrap();
    assert_eq!((image.width, image.height), (320, 240));

    let manifest = pack.manifest().unwrap();
    assert_eq!(manifest.id, "re2");
    assert_eq!(manifest.language, None);

    // Every room is a room definition, every texture a BMP and every track
    // a numbered `bgm/<id:03x>`.
    assert!(
        !pack
            .paths()
            .any(|path| path.ends_with(".rdt") || path.ends_with(".tim"))
    );
    assert_eq!(
        pack.paths()
            .filter(|path| path.ends_with("/room.xml"))
            .count(),
        501
    );
    for path in pack.paths().filter(|path| path.starts_with("bgm/")) {
        let id = path
            .strip_prefix("bgm/")
            .and_then(|name| name.strip_suffix(".wav"))
            .unwrap();
        assert!(
            id.len() == 3 && u16::from_str_radix(id, 16).is_ok(),
            "{path}"
        );
    }
    for track in [
        "bgm/000.wav",
        "bgm/144.wav",
        "bgm/200.wav",
        "bgm/32f.wav",
        "bgm/400.wav",
    ] {
        assert!(pack.contains(track), "{track}");
    }
}

/// Every retail enemy texture is stored exactly: the page BMP and its CLUT
/// swatches read back as the TIM.
#[test]
#[ignore]
fn every_enemy_texture_round_trips_through_its_bmps() {
    let (Some(pack), Some(root)) = (pack(), re2_root()) else {
        return;
    };
    let mut checked = 0;
    for path in with_extension(&root, "tim") {
        let name = name(&path);
        let Some(rest) = name
            .strip_prefix("EM")
            .and_then(|rest| rest.strip_suffix(".TIM"))
        else {
            continue;
        };
        let disc = &rest[..1];
        // The stray disc-1 copy under `Pl0/emd0` is not packed.
        let folder = path
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy();
        if !folder.eq_ignore_ascii_case(&format!("emd{disc}")) {
            continue;
        }
        let stem = format!("enemy/{}/enemy_{disc}", rest[1..].to_ascii_lowercase());
        let mut swatches = Vec::new();
        for row in 1.. {
            let entry = arklay::emd2::clut_entry(&stem, row);
            if !pack.contains(&entry) {
                break;
            }
            swatches.push(pack.read(&entry).unwrap().to_vec());
        }
        let page = pack.read(&format!("{stem}.bmp")).unwrap();
        let texture = arklay::emd2::texture_from_bmps(&page, &swatches).unwrap();
        let expected = arklay::tim::decode_8bpp(&fs::read(&path).unwrap()).unwrap();
        assert!(texture == expected, "{stem}");
        checked += 1;
    }
    assert_eq!(checked, 118);
}

#[test]
#[ignore]
fn the_converted_pack_verifies() {
    let Some(pack) = pack() else {
        return;
    };
    let report = verify::verify_pack(pack, false);
    assert!(report.valid(), "{:?}", report.failures);
    let count = |format: verify::Format| {
        report
            .formats
            .get(&format)
            .map_or(0, |stats| stats.entries as usize)
    };
    assert_eq!(count(verify::Format::RoomXml), 501);
    assert_eq!(count(verify::Format::Re2Rdt), 0);
    assert_eq!(count(verify::Format::Re2Emd), 116);
    assert_eq!(count(verify::Format::Pld), 40);
    assert_eq!(count(verify::Format::Plw), 181);
    assert_eq!(count(verify::Format::AdpcmWav), 2893);
    assert_eq!(count(verify::Format::Wav), 4);
    assert_eq!(count(verify::Format::Edh), 588);
    assert_eq!(count(verify::Format::Do2), 55);
    assert_eq!(count(verify::Format::Mpeg), 26);
    // Every recognised format parses, so strict mode fails only what it can't
    // read: the demo reels, the rooms' compiled scripts and the font's layout.
    let strict = verify::verify_pack(pack, true);
    assert!(
        strict
            .failures
            .iter()
            .all(|failure| failure.path.starts_with("demo/")
                || failure.path.ends_with("/room.akscr")
                || failure.path == "font/00.xml"),
        "{:?}",
        strict.failures
    );
}

#[test]
#[ignore]
fn detection_separates_the_dialects() {
    let Some(re2) = re2_root() else {
        return;
    };
    let mut wrong = Vec::new();
    for path in with_extension(&re2, "rdt") {
        let detection = format::rdt(&fs::read(&path).unwrap());
        // The retail ROOM7051.RDT is a broken Claire-only stub.
        let expected = if name(&path) == "ROOM7051.RDT" {
            detection
        } else {
            Detection::Dialect(Dialect::Re2)
        };
        if detection != expected {
            wrong.push((path, detection));
        }
    }
    for path in with_extension(&re2, "emd") {
        let detection = format::emd(&fs::read(&path).unwrap());
        if detection != Detection::Dialect(Dialect::Re2) {
            wrong.push((path, detection));
        }
    }
    if let Some(re1) = std::env::var_os("ARKLAY_RE1_ROOT").map(PathBuf::from) {
        for path in with_extension(&re1, "rdt") {
            let data = fs::read(&path).unwrap();
            // RE1 ships four-byte placeholder RDTs; those are nothing at all.
            let expected = if data.len() <= 4 {
                Detection::Unknown
            } else {
                Detection::Dialect(Dialect::Re1)
            };
            let detection = format::rdt(&data);
            if detection != expected {
                wrong.push((path, detection));
            }
        }
        for path in with_extension(&re1, "emd") {
            let detection = format::emd(&fs::read(&path).unwrap());
            if detection != Detection::Dialect(Dialect::Re1) {
                wrong.push((path, detection));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Every converted RE2 room reads into a room with cameras, collision and
/// each camera's lights, and every camera but the retail data's known gaps has a background.
#[test]
#[ignore]
fn every_room_loads_with_its_backgrounds() {
    let Some(pack) = pack() else {
        return;
    };
    let ids = arklay::room::ids(pack);
    assert_eq!(ids.len(), 501, "every converted RDT");
    let (mut cameras, mut missing, mut masked, mut footsteps) = (0, Vec::new(), 0, 0);
    for id in ids {
        let loaded = arklay::room::load(pack, id)
            .unwrap_or_else(|error| panic!("room {}: {error:#}", id.code()));
        assert_eq!(loaded.dialect, Dialect::Re2, "room {}", id.code());
        let folder = arklay::room::Folder::of(pack, id);
        let room = &loaded.state;
        assert!(!room.cuts.is_empty(), "room {} has cameras", id.code());
        assert!(room.sca.is_some(), "room {} has collision", id.code());
        assert!(
            !room.zones.is_empty(),
            "room {} has switch zones",
            id.code()
        );
        // Not every zone names one of the room's cameras: 11C0 keeps groups
        // for cameras 13 and 14 it does not have.
        assert!(
            room.zones.iter().any(|zone| zone.cam_from == 0),
            "room {} has camera 0's switch zones",
            id.code()
        );
        footsteps += room.footstep_zones.len();
        assert!(
            loaded.own_scripts(pack).unwrap().init.is_empty(),
            "an RE2 room's scripts run on scd2::vm, not the RE1 VM"
        );
        for cut in &room.cuts {
            cameras += 1;
            assert!(
                cut.light.is_some(),
                "room {} camera {} has its LIT lights",
                id.code(),
                cut.index
            );
            if pack
                .read_asset(&folder.cut_stem(cut.index), arklay::pack::AssetClass::Image)
                .unwrap()
                .is_none()
            {
                missing.push(format!("{}/{:02x}", id.code(), cut.index));
            }
            if cut.masks.is_empty() {
                continue;
            }
            // A camera with mask sprites has its mask page, and every
            // sprite's texels lie on that 256-wide page.
            masked += 1;
            let page = pack
                .read(&format!("{}.bmp", folder.mask_stem(cut.index)))
                .unwrap_or_else(|error| {
                    panic!("room {} camera {}: {error:#}", id.code(), cut.index)
                });
            let page = arklay::bmp::decode_mask(&page).unwrap();
            for sprite in &cut.masks {
                let (width, height) = sprite.size;
                assert!(
                    u32::from(sprite.uv.0) + u32::from(width) <= page.width
                        && u32::from(sprite.uv.1) + u32::from(height) <= page.height,
                    "room {} camera {}: sprite {sprite:?} is off its {}x{} page",
                    id.code(),
                    cut.index,
                    page.width,
                    page.height
                );
            }
        }
    }
    eprintln!("{cameras} cameras, no background for {missing:?}");
    assert_eq!(masked, 3394, "cameras with mask sprites");
    assert_eq!(footsteps, 1387, "footstep zones (FLR)");
    // Room 7071's first eight cameras point past the end of `roomcut.bin`,
    // and the 17-camera rooms' 17th has no pointer slot.
    let mut expected: Vec<String> = ["30c0/10", "30c1/10", "c0c0/10", "c0c1/10"]
        .map(String::from)
        .into();
    expected.extend((0..8).map(|cut| format!("7071/{cut:02x}")));
    expected.sort();
    missing.sort();
    assert_eq!(missing, expected);
}

/// The TeamX RE2 HD pack names a mask page by `bio2hd.asi`'s hash of the
/// page as the mask decoder keys it; these are the pack's own names for two
/// cameras' masks.
/// Every door a room's init sets up leads somewhere real: the destination
/// room loads, the arrival camera exists and the door's DO2 is in the pack.
#[test]
#[ignore]
fn every_door_leads_to_a_room_a_camera_and_an_animation() {
    use arklay::game::GameState;
    use arklay::scd2::{host::GameHost, vm::Vm};
    let Some(pack) = pack() else {
        return;
    };
    let mut rooms = 0;
    let mut doors = 0;
    let mut problems = Vec::new();
    for id in arklay::room::ids(pack) {
        let code = id.code();
        let loaded = arklay::room::load(pack, id).unwrap();
        let scripts = loaded
            .re2_scripts(pack)
            .unwrap()
            .expect("the room has scripts");
        let mut game = GameState::new(id, &loaded.state);
        Vm::new(&scripts).run_init(&mut GameHost { game: &mut game });
        rooms += 1;
        for door in game.doors.iter().flatten() {
            doors += 1;
            let re2 = door.re2.unwrap();
            let target = arklay::state::RoomId {
                stage: re2.stage,
                room: re2.room,
                ..id
            };
            let Ok(destination) = arklay::room::load(pack, target) else {
                problems.push(format!(
                    "{code} door {}: no room {}",
                    door.slot,
                    target.code()
                ));
                continue;
            };
            if usize::from(re2.cut) >= destination.state.cuts.len() {
                problems.push(format!(
                    "{code} door {}: {} has no camera {}",
                    door.slot,
                    target.code(),
                    re2.cut
                ));
            }
            if pack.read(&arklay::door2::entry(door.door_type)).is_err() {
                problems.push(format!(
                    "{code} door {}: no DO2 {:02x}",
                    door.slot, door.door_type
                ));
            }
        }
    }
    eprintln!("{rooms} rooms, {doors} doors, {} problems", problems.len());
    assert!(rooms > 200, "{rooms} rooms");
    assert!(doors > 400, "{doors} doors");
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
#[ignore]
fn the_mask_pages_carry_their_hd_names() {
    let Some(pack) = pack() else {
        return;
    };
    for (entry, hash) in [
        ("room/1000/mask/00.bmp", 0x07B2_E200),
        ("room/20a0/mask/01.bmp", 0xCC65_7C42),
    ] {
        let page = arklay::bmp::decode_mask(&pack.read(entry).unwrap()).unwrap();
        assert!(
            arklay::hires::image_candidates(&page)
                .iter()
                .any(|candidate| candidate.hash == hash && candidate.frame == [256, 256]),
            "{entry} is named {hash:08X}"
        );
    }
}

/// The TeamX RE2 HD pack's backgrounds are named by `bio2hd.asi`'s hash of
/// each camera's main page; `ARKLAY_RE2_HD` names the extracted pack (the
/// directory holding `hires/`). The pack has no file for the rooms and
/// camera states it skipped, so a few cameras stay unmatched.
#[test]
#[ignore]
fn the_hd_pack_names_most_backgrounds() {
    let (Some(pack), Some(hd)) = (pack(), std::env::var_os("ARKLAY_RE2_HD").map(PathBuf::from))
    else {
        return;
    };
    let names: HashSet<u32> = with_extension(&hd.join("hires/bgd"), "webp")
        .iter()
        .filter_map(|path| u32::from_str_radix(path.file_stem()?.to_str()?.get(..8)?, 16).ok())
        .collect();
    // The lab's green light (`Bg_colorize`) as the engine puts it on a
    // picture: two levels of 31 more green, the rest widened with ones.
    let light = |mut image: arklay::state::Image| {
        let wide = |five: u8| if five == 0 { 0 } else { five << 3 | 7 };
        for [r, g, b, _] in image.rgba.as_chunks_mut::<4>().0 {
            (*r, *g, *b) = (wide(*r >> 3), wide(((*g >> 3) + 2).min(31)), wide(*b >> 3));
        }
        image
    };
    let lab = ["609", "60a", "60b", "60c", "60e", "60f", "610", "616"];
    let mut lit = 0;
    let (mut matched, mut unmatched) = (0, Vec::new());
    for path in pack.paths().filter(|path| path.contains("/cut/")) {
        let image = arklay::bmp::decode(&pack.read(path).unwrap()).unwrap();
        if lab
            .iter()
            .any(|id| path.starts_with(&format!("room/{id}0/")))
        {
            let named = arklay::hires::image_candidates(&light(image.clone()));
            lit += usize::from(named.iter().any(|named| names.contains(&named.hash)));
        }
        let candidates = arklay::hires::image_candidates(&image);
        if candidates
            .iter()
            .any(|candidate| names.contains(&candidate.hash))
        {
            matched += 1;
        } else {
            unmatched.push(path.to_string());
        }
    }
    eprintln!(
        "{matched} of {} backgrounds have an HD file; unmatched: {unmatched:#?}",
        matched + unmatched.len()
    );
    assert!(
        matched * 10 >= (matched + unmatched.len()) * 9,
        "{matched} matched"
    );
    assert_eq!(lit, 53, "the lab's lit backgrounds");
}

/// Every RE2 model of the pack: the enemy EMDs, the player PLDs (body and
/// `ch` variants) and the weapon PLWs.
fn models(pack: &Pack) -> Vec<String> {
    let mut models: Vec<String> = pack
        .paths()
        .filter(|path| {
            (path.starts_with("enemy/") && path.ends_with(".emd"))
                || (path.starts_with("player/")
                    && (path.ends_with(".pld") || path.ends_with(".plw")))
        })
        .map(str::to_owned)
        .collect();
    models.sort();
    models
}

/// Each model parses through the viewer, every clip frame names one of its
/// bank's keyframes and every primitive its object's vertices, and it draws
/// textured and animates when stood in room 100: the frame differs from the
/// empty room in many colours, and a clip with more than one keyframe draws
/// differently eight ticks on. `ARKLAY_RE2_MODEL_SHOTS` names a directory
/// to write each model's frame to as a BMP (the contact sheet's tiles), with
/// the empty room as `room.bmp`.
#[test]
#[ignore]
fn every_model_parses_draws_textured_and_animates() {
    use arklay::engine::{ModelView, model_view_frames};
    use arklay::model_viewer;

    let Some(pack) = pack() else {
        return;
    };
    let shots = std::env::var_os("ARKLAY_RE2_MODEL_SHOTS").map(PathBuf::from);
    if let Some(dir) = &shots {
        fs::create_dir_all(dir).unwrap();
    }
    let room = arklay::state::RoomId::from_room_and_player("100", 0).unwrap();
    let empty = model_view_frames(pack, room, None, &[0], None)
        .unwrap()
        .remove(0);
    if let Some(dir) = &shots {
        let data = arklay::bmp::encode_to_vec(&empty).unwrap();
        fs::write(dir.join("room.bmp"), data).unwrap();
    }
    let models = models(pack);
    assert_eq!(models.len(), 116 + 40 + 181, "{models:?}");
    let mut failures = Vec::new();
    for entry in &models {
        let model = match model_viewer::load(pack, entry) {
            Ok(model) => model,
            Err(error) => {
                failures.push(format!("{entry}: {error:#}"));
                continue;
            }
        };
        let banks = std::iter::once((&model.keyframes, &model.clips)).chain(
            model
                .banks
                .iter()
                .map(|bank| (&bank.keyframes, &bank.clips)),
        );
        for (index, (keyframes, clips)) in banks.enumerate() {
            let bad = clips
                .iter()
                .flat_map(|clip| &clip.frames)
                .find(|frame| usize::from(frame.keyframe) >= keyframes.len());
            if let Some(frame) = bad {
                failures.push(format!(
                    "{entry}: bank {index} names keyframe {} of {}",
                    frame.keyframe,
                    keyframes.len()
                ));
            }
        }
        for (index, object) in model.mesh.objects.iter().enumerate() {
            let bad = object.prims.iter().any(|prim| {
                prim.vertices
                    .iter()
                    .any(|&vertex| usize::from(vertex) >= object.vertices.len())
            });
            if bad {
                failures.push(format!("{entry}: object {index} names a missing vertex"));
            }
        }
        let view = ModelView {
            entry,
            bank: 0,
            clip: 0,
            pos: None,
        };
        let frames = model_view_frames(pack, room, Some(view), &[0, 8], None).unwrap();
        let changed: HashSet<[u8; 4]> = frames[0]
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(empty.rgba.as_chunks::<4>().0)
            .filter(|(drawn, room)| drawn != room)
            .map(|(drawn, _)| *drawn)
            .collect();
        if changed.len() < 8 {
            failures.push(format!(
                "{entry}: draws {} distinct colours over the room",
                changed.len()
            ));
        }
        let moving = model.clips.first().is_some_and(|clip| {
            clip.frames.iter().any(|frame| {
                model.keyframes.get(usize::from(frame.keyframe)) != model.keyframes.first()
            })
        });
        if moving && frames[0].rgba == frames[1].rgba {
            failures.push(format!("{entry}: clip 0 does not animate"));
        }
        if let Some(dir) = &shots {
            let name = entry.replace('/', "_");
            let data = arklay::bmp::encode_to_vec(&frames[0]).unwrap();
            fs::write(dir.join(format!("{name}.bmp")), data).unwrap();
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The TeamX RE2 HD pack's model skins are named by `bio2hd.asi`'s hash of
/// each 128-texel page through its own CLUT row; `ARKLAY_RE2_HD` names the
/// extracted pack. At least nine in ten bare enemy and player pages must have
/// a skin. A PLW loads as its player body with the weapon pasted into page 1,
/// so each one is a weapon-composited page. The pack has skins for about four
/// in five of those (144 of 181).
#[test]
#[ignore]
fn the_hd_pack_names_most_model_pages() {
    let (Some(pack), Some(hd)) = (pack(), std::env::var_os("ARKLAY_RE2_HD").map(PathBuf::from))
    else {
        return;
    };
    let mut names = HashSet::new();
    for class in ["skin", "skin2"] {
        for entry in fs::read_dir(hd.join("hires").join(class)).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            if let Some(hash) = name
                .get(..8)
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            {
                names.insert(hash);
            }
        }
    }
    let (mut matched, mut unmatched) = (0, Vec::new());
    for entry in models(pack).iter().filter(|entry| !entry.ends_with(".plw")) {
        let model = arklay::model_viewer::load(pack, entry).unwrap();
        let texture = &model.texture;
        for page in 0..(texture.width as usize / 128).min(texture.palettes.len() / 256) {
            let candidates = arklay::hires::page_candidates(texture, page);
            if candidates.iter().any(|candidate| {
                candidate.origin == [page as u32 * 128, 0] && names.contains(&candidate.hash)
            }) {
                matched += 1;
            } else {
                unmatched.push(format!("{entry} page {page}"));
            }
        }
    }
    eprintln!(
        "{matched} of {} model pages have an HD skin; unmatched: {unmatched:#?}",
        matched + unmatched.len()
    );
    assert!(
        matched * 20 >= (matched + unmatched.len()) * 19,
        "{matched} matched"
    );
    // The weapon composites, hashed through CLUT row 1 like a body's page 1.
    let (mut composited, mut named) = (0, 0);
    for entry in models(pack).iter().filter(|entry| entry.ends_with(".plw")) {
        let model = arklay::model_viewer::load(pack, entry).unwrap();
        let texture = &model.texture;
        if texture.width < 256 || texture.palettes.len() / 256 < 2 {
            continue;
        }
        composited += 1;
        let candidates = arklay::hires::page_candidates(texture, 1);
        if candidates
            .iter()
            .any(|candidate| candidate.origin == [128, 0] && names.contains(&candidate.hash))
        {
            named += 1;
        }
    }
    eprintln!("{named} of {composited} weapon-composited pages have an HD skin");
    assert!(named * 4 >= composited * 3 && named > 0, "{named} matched");
}

/// Every room's init and main scripts parse, rebuild byte for byte, and
/// round-trip through `.s` and `.akscr` to the same bytes.
#[test]
#[ignore]
fn every_room_script_round_trips() {
    use arklay::scd2::{akscr, asm, reader};

    let Some(root) = re2_root() else {
        return;
    };
    let mut rooms = 0;
    let mut procedures = 0;
    let mut fallbacks = 0;
    let mut failures = Vec::new();
    for path in with_extension(&root, "rdt") {
        let data = fs::read(&path).unwrap();
        if format::rdt(&data).dialect() != Some(Dialect::Re2) {
            continue;
        }
        let (scripts, spans) = match reader::parse_with_spans(&data) {
            Ok(parsed) => parsed,
            Err(error) => {
                failures.push(format!("{}: {error:#}", path.display()));
                continue;
            }
        };
        rooms += 1;
        let lists = [&scripts.init, &scripts.main];
        for (list, span) in lists.iter().zip(spans) {
            procedures += list.procs.len();
            if let Some(span) = span
                && list.to_bytes() != data[span.start..span.start + span.len]
            {
                failures.push(format!("{}: a list does not rebuild", path.display()));
            }
        }
        match asm::assemble(&asm::render(&scripts)) {
            Ok(back) if back == scripts => {}
            Ok(_) => failures.push(format!("{}: .s round trip differs", path.display())),
            Err(error) => failures.push(format!("{}: .s: {error:#}", path.display())),
        }
        let text = akscr::decompile(&scripts);
        fallbacks += text.matches('@').count();
        match akscr::compile(&text) {
            Ok(back)
                if back.init.to_bytes() == scripts.init.to_bytes()
                    && back.main.to_bytes() == scripts.main.to_bytes() => {}
            Ok(_) => failures.push(format!("{}: .akscr round trip differs", path.display())),
            Err(error) => failures.push(format!("{}: .akscr: {error:#}", path.display())),
        }
    }
    eprintln!("{rooms} rooms, {procedures} procedures, {fallbacks} raw block instructions");
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(rooms > 0);
    // Every retail block decompiles to its structured form.
    assert_eq!(fallbacks, 0);
}

/// The packed WAVs: every voice line, BGM track and sound-bank slot.
fn wav_entries(pack: &Pack) -> Vec<String> {
    let mut entries: Vec<String> = pack
        .paths()
        .filter(|path| {
            path.ends_with(".wav")
                && ["voice/", "bgm/", "sound/"]
                    .iter()
                    .any(|prefix| path.starts_with(prefix))
        })
        .map(str::to_owned)
        .collect();
    entries.sort();
    entries
}

/// ffmpeg's decode of `wav` as interleaved 16-bit samples.
fn ffmpeg_decode(dir: &Path, name: &str, wav: &[u8]) -> Vec<i16> {
    let input = dir.join(format!("{name}.wav"));
    fs::write(&input, wav).unwrap();
    let output = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&input)
        .args(["-f", "s16le", "-acodec", "pcm_s16le", "pipe:1"])
        .output()
        .unwrap();
    fs::remove_file(&input).unwrap();
    assert!(
        output.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
        .stdout
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| i16::from_le_bytes(pair))
        .collect()
}

/// A WAV's `fmt ` and `data` chunk bodies.
fn wav_chunks(wav: &[u8]) -> (&[u8], &[u8]) {
    let (mut fmt, mut data) = (None, None);
    let mut at = 12;
    while at + 8 <= wav.len() {
        let size = u32::from_le_bytes(wav[at + 4..at + 8].try_into().unwrap()) as usize;
        let body = &wav[at + 8..(at + 8 + size).min(wav.len())];
        match &wav[at..at + 4] {
            b"fmt " => fmt = Some(body),
            b"data" => data = Some(body),
            _ => {}
        }
        at += 8 + size + (size & 1);
    }
    (fmt.unwrap(), data.unwrap())
}

/// Every converted WAV decodes, and the MS-ADPCM decoder agrees with
/// ffmpeg's `adpcm_ms` on every distinct one. With ffmpeg's rounding (a
/// division) the samples are identical; with the port's (a shift, what the
/// engine plays) they differ only where a negative prediction rounds the
/// other way and the filter carries that through the block.
#[test]
#[ignore]
fn every_wav_decodes_and_matches_ffmpeg() {
    let Some(pack) = pack() else {
        return;
    };
    let entries = wav_entries(pack);
    let mut distinct = BTreeMap::new();
    let mut adpcm = 0;
    for entry in &entries {
        let data = pack.read(entry).unwrap().to_vec();
        let wav =
            arklay::audio::parse_wav(&data).unwrap_or_else(|error| panic!("{entry}: {error:#}"));
        assert!(!wav.data.is_empty(), "{entry}");
        // The few PCM slots pass through undecoded.
        if format::wav_codec(&data) != Some(format::WAV_MS_ADPCM) {
            continue;
        }
        adpcm += 1;
        let mut hasher = DefaultHasher::new();
        data.hash(&mut hasher);
        distinct
            .entry(hasher.finish())
            .or_insert((entry.clone(), data, wav));
    }
    eprintln!(
        "{} WAVs ({adpcm} MS-ADPCM), {} distinct",
        entries.len(),
        distinct.len()
    );
    assert!(entries.len() > 2000);

    if std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_err()
    {
        eprintln!("ffmpeg is not installed: skipping the cross-check");
        return;
    }
    let dir = std::env::temp_dir().join(format!("arklay-re2-ffmpeg-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let work: Vec<_> = distinct.values().collect();
    let jobs = std::thread::available_parallelism().map_or(1, usize::from);
    let results: Vec<(String, usize, u32, usize)> = std::thread::scope(|scope| {
        let handles: Vec<_> = work
            .chunks(work.len().div_ceil(jobs))
            .enumerate()
            .map(|(job, chunk)| {
                let dir = &dir;
                scope.spawn(move || {
                    chunk
                        .iter()
                        .enumerate()
                        .map(|(index, (entry, data, wav))| {
                            let ours: Vec<i16> = wav
                                .data
                                .as_chunks::<2>()
                                .0
                                .iter()
                                .map(|&pair| i16::from_le_bytes(pair))
                                .collect();
                            let theirs = ffmpeg_decode(dir, &format!("{job}_{index}"), data);
                            assert_eq!(ours.len(), theirs.len(), "{entry}: sample count");
                            let (fmt, body) = wav_chunks(data);
                            let format = adpcm::Format::parse(fmt).unwrap();
                            let divided =
                                adpcm::decode_with(&format, body, adpcm::Rounding::Divide).unwrap();
                            assert!(divided == theirs, "{entry}: differs from ffmpeg");
                            let mut max = 0u32;
                            let mut differing = 0;
                            for (a, b) in ours.iter().zip(&theirs) {
                                let diff = (i32::from(*a) - i32::from(*b)).unsigned_abs();
                                max = max.max(diff);
                                differing += usize::from(diff != 0);
                            }
                            (entry.clone(), ours.len(), max, differing)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    });
    let _ = fs::remove_dir_all(&dir);
    let samples: usize = results.iter().map(|r| r.1).sum();
    let differing: usize = results.iter().map(|r| r.3).sum();
    let worst = results.iter().max_by_key(|r| r.2).unwrap();
    eprintln!(
        "{} files, {samples} samples: {differing} differ, worst {} by {}",
        results.len(),
        worst.0,
        worst.2
    );
    assert!(worst.2 <= MAX_FFMPEG_DIFFERENCE, "{worst:?}");
}

/// The largest sample difference the shift's rounding makes against
/// ffmpeg's (79 in the retail data).
const MAX_FFMPEG_DIFFERENCE: u32 = 128;

/// Every room's sound banks load through `se2` the way `SsLoadBanks` fills
/// them. Some table entries name slots no bank fills; the game plays nothing
/// for those, so their count is pinned rather than required to be zero.
#[test]
#[ignore]
fn every_room_sound_bank_resolves() {
    use arklay::se2::{Banks, Edh, Kind};
    let Some(pack) = pack() else {
        return;
    };
    let mut rooms = 0;
    let mut sounds = 0;
    let mut tables = 0;
    let mut named_but_empty = Vec::new();
    for path in pack.paths().filter(|path| path.ends_with("/room.xml")) {
        let folder = path.split('/').nth(1).unwrap();
        let (stage, room) = (folder.as_bytes()[0], &folder[1..3]);
        // The letter stages are stages 1-7 by letter order.
        let stage = match stage {
            b'1'..=b'7' => stage - b'0',
            b'a'..=b'g' => stage - b'a' + 1,
            _ => panic!("{folder}"),
        };
        let room = u8::from_str_radix(room, 16).unwrap();
        let table = pack
            .read(&format!("room/{folder}/{}", arklay::se2::ROOM_EDH_NAME))
            .ok()
            .map(|data| Edh::parse(&data).unwrap());
        tables += usize::from(table.is_some());
        let mut banks = Banks::new();
        banks.load_room(pack, stage - 1, room, table.clone());
        rooms += 1;
        for slot in 0..48 {
            if banks.stem(Kind::Room, slot).is_some() {
                sounds += 1;
            } else if table
                .as_ref()
                .and_then(|table| table.volume(slot))
                .is_some()
            {
                named_but_empty.push(format!("{folder}:{slot:02x}"));
            }
        }
    }
    eprintln!(
        "{rooms} rooms, {tables} sound tables, {sounds} room sounds, {} table slots without a sound",
        named_but_empty.len()
    );
    assert_eq!(rooms, 501);
    assert_eq!(tables, 476);
    assert_eq!(sounds, ROOM_SOUNDS);
    assert_eq!(named_but_empty.len(), ROOM_TABLE_SLOTS_WITHOUT_SOUND);
}

/// The room sounds the retail rooms load, over all 501 rooms.
const ROOM_SOUNDS: usize = 5256;
/// The room table entries that name a slot no bank fills.
const ROOM_TABLE_SLOTS_WITHOUT_SOUND: usize = 304;

/// Every BGM track the executable's music tables name is a packed track,
/// apart from the names the retail install ships no `.sap` for.
#[test]
#[ignore]
fn every_music_table_track_is_packed() {
    use arklay::bgm2;
    let Some(pack) = pack() else {
        return;
    };
    let mut missing = std::collections::BTreeSet::new();
    let mut found = 0;
    let names = (0..bgm2::MAIN_TRACKS.len() as u8)
        .flat_map(|id| bgm2::main_tracks(id).into_iter().flatten())
        .chain(
            (0..bgm2::SUB_TRACKS.len() as u8)
                .flat_map(|id| bgm2::sub_tracks(id).into_iter().flatten()),
        );
    for name in names {
        let stem = bgm2::track_stem(name).unwrap();
        if pack.contains(&format!("{stem}.wav")) {
            found += 1;
        } else {
            missing.insert(name);
        }
    }
    eprintln!("{found} track references packed; no file for {missing:?}");
    assert_eq!(missing, ["main26"].into_iter().collect());
}

/// Every retail film by pack stem, with `ffprobe`'s count of video pictures
/// and of MP2 audio frames.
const FILMS: [(&str, usize, u64); 26] = [
    ("opn1stl", 4162, 5314),
    ("opn2ndl", 2999, 3829),
    ("opn2ndrl", 2999, 3829),
    ("r108l", 1351, 1726),
    ("r204l", 534, 683),
    ("r409", 4306, 5501),
    ("r700l", 2094, 2673),
    ("r703l", 3191, 4074),
    ("r704l", 9173, 11715),
    ("title_l", 997, 1270),
    ("opn1stc", 4076, 5204),
    ("opn2ndc", 2999, 3829),
    ("opn2ndrc", 2999, 3829),
    ("r108c", 1351, 1726),
    ("r204c", 534, 683),
    ("r408", 4306, 5501),
    ("r700c", 3031, 3869),
    ("r703c", 2396, 3058),
    ("r704c", 9173, 11715),
    ("titlec", 997, 1270),
    ("r109", 690, 881),
    ("r10b", 150, 192),
    ("r200", 120, 154),
    ("r505", 600, 764),
    ("r602", 194, 246),
    ("staff", 4616, 5876),
];

#[test]
#[ignore]
fn every_film_plays_end_to_end() {
    use arklay::movie::{MovieSession, MovieTick};
    use arklay::mpeg::Film;

    let Some(pack) = pack() else {
        return;
    };
    let films: Vec<_> = pack
        .paths()
        .filter(|path| path.starts_with("movie/"))
        .collect();
    assert_eq!(films.len(), FILMS.len(), "{films:?}");
    let results: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = FILMS
            .iter()
            .map(|&(name, pictures, mp2_frames)| {
                scope.spawn(move || {
                    let data = pack.read(&format!("movie/{name}.mpg")).unwrap();
                    // Every picture decodes cleanly at the film's own size.
                    let start = std::time::Instant::now();
                    let mut film = Film::open(&data).unwrap();
                    assert_eq!(film.size(), (640, 480), "{name}");
                    assert_eq!(film.frame_rate(), (30_000, 1001), "{name}");
                    assert_eq!(film.frame_count(), pictures, "{name}");
                    for index in 1..pictures {
                        film.present(index).unwrap();
                        assert_eq!(film.frame_index(), Some(index), "{name}");
                    }
                    let per_frame = start.elapsed().as_secs_f64() / pictures as f64;
                    assert_eq!(film.damaged_slices(), 0, "{name}");
                    assert_eq!(
                        film.audio_frames(),
                        Some((mp2_frames * 1152, 44_100)),
                        "{name}"
                    );
                    // ffprobe's duration ends half a frame before the last
                    // picture's display period does.
                    let duration = pictures as f64 * 1001.0 / 30_000.0;
                    let probed = (pictures as f64 - 0.5) * 1001.0 / 30_000.0;
                    assert!((duration - probed).abs() < 1001.0 / 30_000.0, "{name}");

                    // The movie path plays it by name to the last frame,
                    // queueing the whole soundtrack.
                    let mut session = MovieSession::open_named(pack, name).unwrap();
                    assert_eq!(session.frame_count(), pictures, "{name}");
                    let mut audio = session.take_audio().len() as u64;
                    loop {
                        match session.tick(0, None) {
                            MovieTick::Finished => break,
                            MovieTick::Skipped => panic!("{name} skipped"),
                            MovieTick::Advanced | MovieTick::Waiting => {}
                        }
                        audio += session.take_audio().len() as u64;
                    }
                    assert_eq!(session.frame_index(), pictures - 1, "{name}");
                    assert_eq!(audio, session.samples_before(pictures) * 2, "{name}");
                    format!(
                        "{name}: {pictures} frames, {duration:.3} s, {:.2} ms/frame",
                        per_frame * 1000.0
                    )
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect()
    });
    for line in results {
        println!("{line}");
    }
}

/// The decode against ffmpeg's on the opening seconds of a retail film,
/// when `ffmpeg` is on `PATH`.
#[test]
#[ignore]
fn a_film_matches_ffmpeg() {
    use arklay::mpeg::Film;
    use std::process::{Command, Stdio};

    let Some(pack) = pack() else {
        return;
    };
    const FRAMES: usize = 60;
    let data = pack.read("movie/r10b.mpg").unwrap();
    let dir = std::env::temp_dir().join(format!("arklay-re2-ffmpeg-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("r10b.mpg");
    fs::write(&input, &data).unwrap();
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&input)
        .args([
            "-frames:v",
            &FRAMES.to_string(),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-",
        ])
        .stderr(Stdio::inherit())
        .output();
    let _ = fs::remove_dir_all(&dir);
    let Ok(output) = output else {
        eprintln!("ffmpeg is not on PATH; skipping");
        return;
    };
    assert!(output.status.success());
    let size = 640 * 480 * 4;
    assert_eq!(output.stdout.len(), FRAMES * size);
    let mut film = Film::open(&data).unwrap();
    for index in 0..FRAMES {
        film.present(index).unwrap();
        let got = &film.frame().rgba;
        let expected = &output.stdout[index * size..(index + 1) * size];
        let error: f64 = got
            .iter()
            .zip(expected)
            .enumerate()
            .filter(|(at, _)| at % 4 != 3)
            .map(|(_, (&a, &b))| (f64::from(a) - f64::from(b)).powi(2))
            .sum::<f64>()
            / (640.0 * 480.0 * 3.0);
        let psnr = 10.0 * (255.0f64 * 255.0 / error.max(1e-9)).log10();
        assert!(psnr > 35.0, "frame {index}: {psnr:.1} dB");
    }
}

#[test]
#[ignore]
fn every_door_parses_and_plays_to_the_end() {
    use arklay::door2;
    let Some(root) = re2_root() else {
        return;
    };
    let doors = with_extension(&root, "DO2");
    assert_eq!(doors.len(), usize::from(door2::RETAIL_COUNT));
    let mut fade_only = Vec::new();
    for path in &doors {
        let data = fs::read(path).unwrap();
        let do2 = door2::parse(&data).unwrap_or_else(|err| panic!("{}: {err:#}", name(path)));
        assert!(!do2.mesh.objects.is_empty(), "{}", name(path));
        let id = u8::from_str_radix(&name(path)[4..6], 16).unwrap();
        // The variants the procedures switch on, and the top-bit flag.
        for kind in [0, 1, 2, 3, 0x80, 0x81] {
            let mut vm = door2::vm::Vm::new(
                &do2,
                door2::vm::DoorParams {
                    kind,
                    door: id,
                    ambient: [0; 3],
                },
            );
            let mut frames = 0;
            let mut drew = false;
            while !vm.step().done {
                drew |= vm.frame().orders.iter().any(|order| order.flags != 0);
                frames += 1;
                assert!(frames < 3000, "{} variant {kind} never ends", name(path));
            }
            assert_eq!(vm.faults(), 0, "{} variant {kind}", name(path));
            if kind == 0 {
                assert!(frames > 30, "{} plays {frames} frames", name(path));
                if !drew {
                    fade_only.push(name(path));
                }
            }
        }
    }
    // These show no part: a fade to black, a wait and a fade back (0x32 and
    // 0x34 are the doors that print "please wait").
    assert_eq!(
        fade_only,
        [
            "DOOR20.DO2",
            "DOOR21.DO2",
            "DOOR32.DO2",
            "DOOR34.DO2",
            "DOOR36.DO2"
        ]
    );
}

#[test]
#[ignore]
fn every_packed_door_plays_through_the_transition() {
    use arklay::door2;
    let Some(pack) = pack() else {
        return;
    };
    let (mut silent, mut off_bank) = (Vec::new(), Vec::new());
    for id in 0..door2::RETAIL_COUNT {
        let mut drawn = 0;
        let door = arklay::engine::simulate_do2(pack, id, 0, |_, framebuffer| {
            drawn += usize::from(framebuffer.rgba.chunks(4).any(|pixel| pixel[..3] != [0; 3]));
            Ok(())
        })
        .unwrap_or_else(|err| panic!("door {id:02x}: {err:#}"));
        assert!(door.timeline.len() > 30, "door {id:02x}");
        assert!(!door.sounds.is_empty(), "door {id:02x} plays no sound");
        if door.playable_sounds != door.sounds.len() {
            silent.push(id);
        }
        if door.bank_sounds != door.sounds.len() {
            off_bank.push(id);
        }
        if ![0x20, 0x21, 0x32, 0x34, 0x36].contains(&id) {
            assert!(drawn > 10, "door {id:02x} drew {drawn} frames");
        }
    }
    // Every sound plays from the PC door bank (`door%02d.sap`) but the
    // second sound of doors 33 and 35, whose banks hold slot 0 only and
    // whose sound table names a tone their VAB lacks: silent in the original
    // too.
    assert_eq!(off_bank, [0x33, 0x35]);
    assert_eq!(silent, [0x33, 0x35]);
}

/// Flags of RE 2's scripts: each one's bank, index and whether it's raised.
type Re2Flags = Vec<(u8, u8, bool)>;

/// One way a room starts one of its events.
#[derive(Clone, PartialEq)]
struct Re2Start {
    /// The main procedure.
    event: u8,
    /// The flags the scripts ask for.
    flags: Re2Flags,
    /// The variables they ask for (variable, value).
    vars: Vec<(u8, u16)>,
}

impl Re2Start {
    /// This one, reached by `way`, under its flags and variables too. Where
    /// the two can't both hold, the way changes a flag it has asked for before
    /// it comes here (room 10B's `main_05` asks for 4:18 down, raises it, and
    /// starts `main_0A`, which asks for it up), so this one's own holds.
    fn after(&self, way: &Self) -> Self {
        let mut start = self.clone();
        let flags = way.flags.iter();
        start.flags.extend(
            flags.filter(|(bank, index, raised)| !self.flags.contains(&(*bank, *index, !raised))),
        );
        let vars = way.vars.iter();
        start
            .vars
            .extend(vars.filter(|(var, _)| self.vars.iter().all(|(own, _)| own != var)));
        start.flags.sort();
        start.flags.dedup();
        start.vars.sort();
        start.vars.dedup();
        start
    }

    /// Two of its tests can't both hold: no play starts it.
    fn contradicts(&self) -> bool {
        let opposite = |&(bank, index, raised): &(u8, u8, bool)| (bank, index, !raised);
        self.flags
            .iter()
            .any(|flag| self.flags.contains(&opposite(flag)))
    }

    /// What it asks for, as `4:52 !4:26 v27=1545`.
    fn asked(&self) -> String {
        let flags = self.flags.iter().map(|&(bank, index, raised)| {
            let not = if raised { "" } else { "!" };
            format!(" {not}{bank}:{index}")
        });
        let vars = self.vars.iter();
        let vars = vars.map(|(var, value)| format!(" v{var}={value}"));
        flags.chain(vars).collect()
    }
}

/// What a room's main procedures start.
struct Re2Events {
    /// The events its areas and its own two procedures (with what those call)
    /// start.
    first: Vec<Re2Start>,
    /// The other procedures that take the game from the player and that something
    /// starts or calls: parts of an event, most of them.
    parts: Vec<Re2Start>,
    /// Each instruction that takes the game from the player, in a procedure
    /// that something reaches: its offset, and as a start, its procedure and
    /// what the `if`s around it ask for.
    stops: Vec<(usize, Re2Start)>,
    /// Those behind an `if`, under the ways to their procedure.
    branches: Vec<(usize, Re2Start)>,
    /// Those that do and that nothing does.
    unreached: Vec<u8>,
}

/// The events a room's scripts start, each with the flags the `if`s around
/// its start ask for, and those around the calls that lead to it.
fn re2_events(scripts: &arklay::scd2::Scripts) -> Re2Events {
    use arklay::scd2::vm::PLAYER_STOPS;
    /// `gosub`, the instruction an event's record holds.
    const GOSUB: i64 = 0x18;
    /// The area kind that starts an event (`Sce_event`).
    const EVENT_AREA: i64 = 5;
    /// The banks a room's own scripts keep while it runs: its flags, and the
    /// answer to the last question.
    const LIVE: [i64; 2] = [5, 11];
    /// The variables that hold more than the room's own play: the last room,
    /// and who the player is.
    const KEPT_VARS: [i64; 2] = [27, 32];
    /// The most ways to one procedure that are followed: more than any room
    /// has.
    const WAYS: usize = 64;
    /// An `if` or an `else`: where it ends, and the tests it passes on.
    struct Block {
        end: usize,
        flags: Re2Flags,
        vars: Vec<(u8, u16)>,
        /// Whether it tests anything else than the story's flags.
        other: bool,
    }
    /// How an instruction leads to another procedure.
    #[derive(Clone, Copy, PartialEq)]
    enum By {
        Call,
        Start,
        Area,
    }
    let count = scripts.main.procs.len();
    // Each lead from a procedure to another: its procedure, how, and where to.
    let mut leads: Vec<(usize, By, Re2Start)> = Vec::new();
    let mut stops = vec![false; count];
    let mut stops_at = Vec::new();
    for (index, procedure) in scripts.main.procs.iter().enumerate() {
        let mut blocks: Vec<Block> = Vec::new();
        let mut testing = false;
        for insn in &procedure.insns {
            while blocks.last().is_some_and(|block| insn.offset >= block.end) {
                blocks.pop();
            }
            let values = insn.operands();
            let mnemonic = insn.op().mnemonic;
            let was_testing = std::mem::replace(&mut testing, false);
            let (by, event) = match mnemonic {
                "if" => {
                    testing = true;
                    blocks.push(Block {
                        end: insn.end() + values[1] as usize,
                        flags: Vec::new(),
                        vars: Vec::new(),
                        other: false,
                    });
                    continue;
                }
                // The `if`'s length takes the `else` in.
                "else" => {
                    let mut block = blocks.pop().unwrap();
                    block.end = insn.offset + values[1] as usize;
                    // One test's opposite is known; of several, any may fail.
                    block.other |= block.flags.len() != 1 || !block.vars.is_empty();
                    block.vars.clear();
                    if block.other {
                        block.flags.clear();
                    }
                    for (_, _, raised) in &mut block.flags {
                        *raised = !*raised;
                    }
                    blocks.push(block);
                    continue;
                }
                // Room 114's: the tests go on after it.
                "work_copy" if was_testing => {
                    testing = true;
                    continue;
                }
                "ck" | "cmp" | "member_cmp" | "keep_item_ck" if was_testing => {
                    testing = true;
                    let block = blocks.last_mut().unwrap();
                    if mnemonic == "ck" && !LIVE.contains(&values[0]) {
                        let [bank, index, raised] = values[..] else {
                            unreachable!()
                        };
                        block.flags.push((bank as u8, index as u8, raised != 0));
                    } else if let ("cmp", [_, var, 0, value]) = (mnemonic, &values[..])
                        && KEPT_VARS.contains(var)
                    {
                        block.vars.push((*var as u8, *value as u16));
                    } else {
                        block.other = true;
                    }
                    continue;
                }
                "set"
                    if values[2] == 1
                        && PLAYER_STOPS
                            .map(|(b, i)| [b, i].map(i64::from))
                            .contains(&[values[0], values[1]]) =>
                {
                    stops[index] = true;
                    let mut stop = Re2Start {
                        event: index as u8,
                        flags: blocks.iter().flat_map(|b| b.flags.clone()).collect(),
                        vars: blocks.iter().flat_map(|b| b.vars.clone()).collect(),
                    };
                    stop.flags.sort();
                    stop.flags.dedup();
                    stops_at.push((insn.offset, stop));
                    continue;
                }
                "aot_set" | "aot_set_4p" | "aot_reset" => match values[values.len() - 6..] {
                    [_, _, GOSUB, event, ..] if values[1] == EVENT_AREA => (By::Area, event),
                    _ => continue,
                },
                // `evt_chain` starts it on the task's own place.
                "evt_exec" | "evt_chain" => (By::Start, values[2]),
                "gosub" => (By::Call, values[0]),
                _ => continue,
            };
            // The room's own two are its frame.
            if !(2..count as i64).contains(&event) {
                continue;
            }
            let start = Re2Start {
                event: event as u8,
                flags: blocks.iter().flat_map(|b| b.flags.clone()).collect(),
                vars: blocks.iter().flat_map(|b| b.vars.clone()).collect(),
            };
            leads.push((index, by, start));
        }
    }
    // The ways to each procedure from the room's own two.
    let nothing = Re2Start {
        event: 0,
        flags: Vec::new(),
        vars: Vec::new(),
    };
    let mut ways: Vec<Vec<Re2Start>> = vec![Vec::new(); count];
    // Which of them are parts of the room's own two, by calls alone.
    let mut own = vec![false; count];
    for index in 0..count.min(2) {
        ways[index].push(nothing.clone());
        own[index] = true;
    }
    let mut events = Re2Events {
        first: Vec::new(),
        parts: Vec::new(),
        stops: Vec::new(),
        branches: Vec::new(),
        unreached: Vec::new(),
    };
    let mut grown = true;
    while grown {
        grown = false;
        for (from, by, lead) in &leads {
            let to = usize::from(lead.event);
            if own[*from] && *by == By::Call && !own[to] {
                own[to] = true;
                grown = true;
            }
            for way in ways[*from].clone() {
                let start = lead.after(&way);
                if !start.contradicts() && !ways[to].contains(&start) {
                    assert!(ways[to].len() < WAYS, "main_{to:02X} has more ways");
                    ways[to].push(start);
                    grown = true;
                }
            }
        }
    }
    for (from, by, lead) in &leads {
        let first = *by == By::Area || *by == By::Start && own[*from];
        let to = usize::from(lead.event);
        if !first && !stops[to] {
            continue;
        }
        let list = if first {
            &mut events.first
        } else {
            &mut events.parts
        };
        for way in &ways[*from] {
            let start = lead.after(way);
            if !start.contradicts() && !list.contains(&start) {
                list.push(start);
            }
        }
    }
    let unreached = (2..count).filter(|&index| stops[index] && ways[index].is_empty());
    events.unreached = unreached.map(|index| index as u8).collect();
    stops_at.retain(|(_, stop)| stop.event >= 2 && !events.unreached.contains(&stop.event));
    for (at, stop) in &stops_at {
        if stop.flags.is_empty() && stop.vars.is_empty() {
            continue;
        }
        for way in &ways[usize::from(stop.event)] {
            let start = (*at, stop.after(way));
            if !start.1.contradicts() && !events.branches.contains(&start) {
                events.branches.push(start);
            }
        }
    }
    events.stops = stops_at;
    events
}

/// The rooms a room's doors lead to, each with where the player comes in.
fn re2_doors(scripts: &arklay::scd2::Scripts) -> Vec<([u8; 2], arklay::engine::Re2Entrance)> {
    let procedures = scripts.init.procs.iter().chain(&scripts.main.procs);
    let insns = procedures.flat_map(|procedure| &procedure.insns);
    insns
        .filter_map(|insn| {
            let next = match insn.op().mnemonic {
                "door_aot_set" => 9,
                "door_aot_set_4p" => 13,
                _ => return None,
            };
            let values = insn.operands();
            let [x, y, z, angle, stage, room, cut] = values[next..next + 7] else {
                unreachable!()
            };
            let entrance = arklay::engine::Re2Entrance {
                pos: [x, y, z].map(|value| value as i32),
                angle: angle as u16 & 0x0FFF,
                cut: cut as u8,
            };
            Some(([stage as u8 + 1, room as u8], entrance))
        })
        .collect()
}

/// What the story has set by the time an event can be reached, where the
/// event's own scripts don't ask for it: the event's room and procedure, and
/// the flag. In each the room's arrival scene, which the flag marks as shown,
/// leads the player out before they could walk to the event: Marvin's in 202,
/// Ada's (scenario B: Sherry's) in 607 and scenario B's lift ride into 700.
const STORY_FLAGS: [(&str, u8, (u8, u8, bool)); 6] = [
    ("2021", 0x02, (4, 7, true)),
    ("6070", 0x0B, (4, 130, true)),
    ("7000", 0x03, (4, 138, true)),
    ("7000", 0x04, (4, 138, true)),
    ("7001", 0x03, (4, 138, true)),
    ("7001", 0x04, (4, 138, true)),
];

/// The events that fail in a place the walk tries before one they play to
/// their end from, each looked at, with what comes of the tries that fail.
/// The walk stops at the first place that works, so this isn't every event
/// that can hold the player somewhere. From places it doesn't come to, room
/// 30A's `main_03` and room 614's do, and so they do in the original, and room
/// 10A's `main_04` (Claire), 301's `main_02`, 40E's `main_11` and 612's
/// `main_02` (Claire) do where the original never starts them: 10A's from a
/// door, when it starts as an item is used elsewhere, and 40E's from an edge
/// of its area that the furniture pushes the player off first (from where it
/// puts them, the original and the engine play it alike to its end). Room 216's
/// scene with Ada holds a Leon who starts it where her body and the fence push
/// him out of its area. The original pushes him out too, so nobody can start
/// it there.
const SOME_PLACES: [(&str, &str); 2] = [
    ("2160 A main_02 !4:89", "held: by the input stop"),
    ("2160 B main_02 !4:89", "held: by the input stop"),
];

/// The events the walk can't play. Ada's scene in room 410 starts as she
/// comes in, and leaves the room before she can walk to the area of
/// `main_0F`. She comes from room 409: from the room's other door, which she
/// never uses, the scene would wait for a walk that the ledge stops. Room
/// 617's `main_0D` starts as G changes in the fight and waits for a mark he
/// sets while he does, so here, where he hasn't been fought, it waits for
/// ever; the oracle's `g4_second_617` plays it. Room 40A's `main_0B` waits, once
/// the alligator is dead (7:0), for the mark it leaves as it dies; the oracle's
/// `alligator_blast_40a` plays it.
///
/// With each, what its tries may come to, separated by `|`.
const NEVER_PLAYED: [(&str, &str); 11] = [
    ("4100 A main_0F !1:1 v32=14", "never ran|the entry holds"),
    (
        "4100 B main_0F 1:1 !29:3 v32=14",
        "never ran|the entry holds",
    ),
    (
        "4100 B main_0F 1:1 29:3 v32=14",
        "never ran|the entry holds",
    ),
    ("6170 A main_0D", "held: by the input stop"),
    ("6170 B main_0D", "held: by the input stop"),
    ("6171 A main_0D", "held: by the input stop"),
    ("6171 B main_0D", "held: by the input stop"),
    ("40a0 A main_0B !4:51 7:0 !29:3", "held: by the input stop"),
    ("40a0 B main_0B !4:51 7:0 !29:3", "held: by the input stop"),
    ("40a1 A main_0B !4:51 7:0 !29:3", "held: by the input stop"),
    ("40a1 B main_0B !4:51 7:0 !29:3", "held: by the input stop"),
];

/// The procedures that take the game from the player and that nothing in their
/// room's scripts starts or calls, or only a procedure that nothing starts
/// (208's and 504's): the original can't play them either.
const UNREACHED: [&str; 18] = [
    "2040 main_07",
    "2041 main_07",
    "2080 main_06",
    "2081 main_06",
    "3011 main_04",
    "4001 main_06",
    "5040 main_0C",
    "5041 main_0C",
    "60c0 main_07",
    "60c1 main_07",
    "60f0 main_02",
    "60f1 main_02",
    "6120 main_04",
    "6121 main_0F",
    "6150 main_0B",
    "6150 main_0C",
    "6151 main_06",
    "6151 main_07",
];

/// The places in procedures that run in the walk, by the flags around them,
/// where they take the game from the player and that the walk never comes to,
/// so of these it doesn't show that they give it back. They wait for what the
/// player does in the room first (20D, 40E, 603), for the camera of a place
/// they walk to (102, 21B, 40A), for an item to be used (601) or for G's last
/// form to be beaten (704).
const NO_STOP: [&str; 20] = [
    "1020 main_06",
    "1021 main_06",
    "20d0 main_06",
    "20d0 main_07",
    "20d0 main_08",
    "20d1 main_06",
    "20d1 main_07",
    "20d1 main_08",
    "21b1 main_16",
    "40a0 main_0B !7:0",
    "40a1 main_0B !7:0",
    "40e1 main_12",
    "6010 main_1B !4:139",
    "6011 main_19 !4:139",
    "6030 main_0A",
    "6030 main_0C",
    "6031 main_0A",
    "6031 main_0C",
    "7040 main_07",
    "7041 main_07",
];

/// Every event of the game's rooms hands the player their input back: one that
/// kept it would soft-lock the game. Each starts in its room under the flags
/// its room's scripts ask for, for each character and scenario, and with none
/// of the story's others: the ones an area starts, and the ones the room's own
/// two procedures start. A part of an event that takes the game from the
/// player ([`arklay::scd2::vm::PLAYER_STOPS`]) and that none of those reached
/// is then started by itself, and so is one that has run and not come to a
/// place where it does, under the flags around that place.
///
/// Every one of them has to run, but for [`NEVER_PLAYED`], and so has every
/// procedure that takes the game from the player, but for [`UNREACHED`], and to
/// each place where it does, but for [`NO_STOP`], or the walk fails too. What it doesn't
/// show: the questions are all answered yes, the player holds no item, no blow
/// kills them but a hold that does by itself, and an event sees no more of the
/// story than its own scripts ask for.
///
/// `ARKLAY_RE2_ROOMS` names the rooms to walk, by prefix and separated by
/// commas (`6,70`), so the walk can be shared out over several processes.
#[test]
#[ignore]
fn no_event_holds_the_player_for_good() {
    use arklay::engine::{Re2Entrance, Re2EventEnd, Re2EventSetup, simulate_re2_event};
    use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
    use std::sync::atomic::{AtomicUsize, Ordering};
    /// An event to play: its room, how it starts, and whether in scenario B.
    type Job = (arklay::state::RoomId, Re2Start, bool);
    let Some(pack) = pack() else {
        return;
    };
    let chosen = std::env::var("ARKLAY_RE2_ROOMS").unwrap_or_default();
    let chosen = chosen.to_lowercase();
    let chosen: Vec<_> = chosen
        .split(',')
        .filter(|prefix| !prefix.is_empty())
        .collect();
    let in_walk =
        |name: &str| chosen.is_empty() || chosen.iter().any(|prefix| name.starts_with(prefix));
    // The letter stages are Extreme Battle's.
    let ids = arklay::room::ids(pack).into_iter();
    let ids: Vec<_> = ids.filter(|id| id.stage <= 7).collect();
    for prefix in &chosen {
        let known = ids.iter().any(|id| id.code().starts_with(prefix));
        assert!(known, "no room starts with {prefix:?}");
    }
    // Where the doors of the game put the player down, by room.
    let mut entrances = HashMap::<_, Vec<Re2Entrance>>::new();
    let (mut first, mut parts) = (Vec::<Job>::new(), Vec::<Job>::new());
    let mut branches = Vec::<(usize, Job)>::new();
    // The procedures that take the game from the player, each of which has to
    // run and to do it, those of them that nothing starts, and the entries of
    // `STORY_FLAGS` that a start takes.
    let mut wanted = HashSet::new();
    let mut wanted_stops = Vec::new();
    let mut unreached = BTreeSet::new();
    let mut story_used = HashSet::new();
    for id in ids {
        let loaded = arklay::room::load(pack, id).unwrap();
        let Some(scripts) = loaded.re2_scripts(pack).unwrap() else {
            continue;
        };
        for (to, entrance) in re2_doors(&scripts) {
            let to = (to, id.player_flag);
            entrances.entry(to).or_default().push(entrance);
        }
        let code = id.code();
        if !in_walk(&code) {
            continue;
        }
        let events = re2_events(&scripts);
        let nothing_starts = events.unreached.iter();
        unreached.extend(nothing_starts.map(|event| format!("{code} main_{event:02X}")));
        let (mut asked_for, mut others) = (HashSet::new(), HashSet::new());
        // The jobs of a start, or none when it is only the other character's
        // or Extreme Battle's.
        let mut jobs_of = |mut start: Re2Start| {
            let story = STORY_FLAGS.iter();
            let story = story.filter(|(room, event, _)| *room == code && *event == start.event);
            start.flags.extend(story.map(|entry| {
                story_used.insert(entry);
                entry.2
            }));
            // `fg_status`'s index 0 is the character, 1 scenario B and 6
            // Extreme Battle.
            let asks = |index, raised| start.flags.contains(&(1, index, raised));
            if asks(0, id.player_flag == 0) || asks(6, true) {
                return Vec::new();
            }
            let scenarios = [false, true].into_iter().filter(|b| !asks(1, !b));
            scenarios
                .map(|b| (id, start.clone(), b))
                .collect::<Vec<Job>>()
        };
        for (jobs, starts) in [(&mut first, events.first), (&mut parts, events.parts)] {
            for start in starts {
                let event = start.event;
                let new = jobs_of(start);
                let list = if new.is_empty() {
                    &mut others
                } else {
                    &mut asked_for
                };
                list.insert(event);
                jobs.extend(new);
            }
        }
        for (at, start) in events.branches {
            branches.extend(jobs_of(start).into_iter().map(|job| (at, job)));
        }
        for (at, stop) in events.stops {
            let asks = |index, raised| stop.flags.contains(&(1, index, raised));
            let of_others = others.contains(&stop.event) && !asked_for.contains(&stop.event);
            if !of_others {
                wanted.insert((id, stop.event));
                if !asks(0, id.player_flag == 0) && !asks(6, true) {
                    wanted_stops.push((id, at, stop));
                }
            }
        }
    }
    let saves = std::env::temp_dir().join(format!("arklay-re2-events-{}", std::process::id()));
    /// What came of a job's tries.
    #[derive(Default)]
    struct Played {
        /// The tries that didn't get the event played to its end: where, and
        /// what came of it.
        tries: Vec<(String, String)>,
        /// One did.
        ended: bool,
        /// The procedures that ran.
        started: BTreeSet<u8>,
        /// Where they took the game from the player.
        stopped: BTreeSet<(u8, usize)>,
    }
    let play = |(id, start, b): &Job| {
        let mut played = Played::default();
        // Without a partner, then with one: a scene the two play together
        // waits for ever without them. And from the middle of the event's
        // area, then from its sides: what the player walks round as the scene
        // starts may be in it.
        let doors = entrances.get(&([id.stage, id.room], id.player_flag));
        let doors = doors.map_or(&[][..], Vec::as_slice);
        for (spot, partner) in (0..5).flat_map(|spot| [(spot, false), (spot, true)]) {
            let setup = Re2EventSetup {
                scenario_b: *b,
                partner,
                flags: start.flags.clone(),
                vars: start.vars.clone(),
                entrance: doors.get(spot % doors.len().max(1)).copied(),
                event: start.event,
                spot,
            };
            let how = match simulate_re2_event(pack, *id, &setup, &saves) {
                Ok(run) => {
                    let ran = run.started.contains(&start.event);
                    played.started.extend(run.started);
                    played.stopped.extend(run.stopped);
                    match run.end {
                        Re2EventEnd::Held(how) => format!("held: {how}"),
                        Re2EventEnd::DiedHeld => "died in it".into(),
                        Re2EventEnd::EntryHeld(how) => format!("the entry holds: {how}"),
                        end if !ran => format!("never ran: {end:?}"),
                        _ => {
                            played.ended = true;
                            break;
                        }
                    }
                }
                Err(err) => format!("failed: {err:#}"),
            };
            let with = if partner { "with" } else { "without" };
            let place = format!("spot {spot} {with} a partner");
            played.tries.push((place, how));
        }
        played
    };
    let walk = |jobs: &[Job]| -> Vec<Played> {
        let next = AtomicUsize::new(0);
        let work = || {
            let mut done = Vec::new();
            loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(job) = jobs.get(index) else {
                    return done;
                };
                done.push((index, play(job)));
            }
        };
        let mut done: Vec<_> = std::thread::scope(|scope| {
            let threads = std::thread::available_parallelism().map_or(1, usize::from);
            let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
            let done = workers.into_iter().flat_map(|w| w.join().unwrap());
            done.collect()
        });
        done.sort_by_key(|&(index, _)| index);
        done.into_iter().map(|(_, played)| played).collect()
    };
    let named = |(id, start, b): &Job| {
        let scenario = if *b { "B" } else { "A" };
        let (event, asked) = (start.event, start.asked());
        format!("{} {scenario} main_{event:02X}{asked}", id.code())
    };
    let (mut ran, mut stopped) = (HashSet::new(), HashSet::new());
    let (mut held, mut in_places) = (BTreeMap::new(), BTreeMap::new());
    let mut take = |jobs: &[Job]| {
        for (job, played) in jobs.iter().zip(walk(jobs)) {
            ran.extend(played.started.iter().map(|&proc| (job.0, proc)));
            stopped.extend(played.stopped.iter().map(|&at| (job.0, at)));
            if !played.ended {
                held.insert(named(job), played.tries);
            } else if !played.tries.is_empty() {
                in_places.insert(named(job), played.tries);
            }
        }
        (ran.clone(), stopped.clone())
    };
    let (reached, _) = take(&first);
    parts.retain(|(id, start, _)| !reached.contains(&(*id, start.event)));
    let (_, reached) = take(&parts);
    branches.retain(|(at, (id, start, _))| !reached.contains(&(*id, (start.event, *at))));
    let branches: Vec<_> = branches.into_iter().map(|(_, job)| job).collect();
    let (ran, stopped) = take(&branches);
    println!(
        "{} events, {} parts of events and {} branches of them",
        first.len(),
        parts.len(),
        branches.len()
    );
    assert!(!first.is_empty(), "no event ran");
    let mut failures = Vec::new();
    // The known ones have to be what they were too.
    for (what, found, known) in [
        ("don't play to their end", held, &NEVER_PLAYED[..]),
        ("only play from some places", in_places, &SOME_PLACES[..]),
    ] {
        let known: BTreeMap<_, _> = known.iter().copied().collect();
        let as_known = |name: &str, tries: &[(String, String)]| {
            let why = known.get(name);
            why.is_some_and(|why| {
                let mut ends = tries.iter().map(|(_, how)| how);
                ends.all(|how| why.split('|').any(|why| how.starts_with(why)))
            })
        };
        let new = found.iter();
        let new = new.filter(|(name, tries)| !as_known(name, tries));
        let new: Vec<_> = new.collect();
        for (name, tries) in &new {
            println!("{name}: {tries:#?}");
        }
        let new: Vec<_> = new.iter().map(|(name, _)| name).collect();
        let gone = known.keys();
        let gone = gone.filter(|name| in_walk(name) && !found.contains_key(**name));
        let gone: Vec<_> = gone.collect();
        failures.extend((!new.is_empty()).then(|| format!("{what}: {new:#?}")));
        failures.extend((!gone.is_empty()).then(|| format!("no longer {what}: {gone:#?}")));
    }
    // Each procedure that takes the game from the player ran, started or on
    // the way, and did it.
    let silent = wanted.iter().filter(|(id, event)| {
        let (room, event_name) = (id.code(), format!(" main_{event:02X}"));
        let mut known = NEVER_PLAYED.iter();
        !ran.contains(&(*id, *event))
            && !known.any(|(name, _)| name.starts_with(&room) && name.contains(&event_name))
    });
    let silent = silent.map(|(id, event)| format!("{} main_{event:02X}", id.code()));
    let silent: BTreeSet<_> = silent.collect();
    failures.extend((!silent.is_empty()).then(|| format!("never ran: {silent:?}")));
    let no_stop = wanted_stops.iter().filter(|(id, at, stop)| {
        ran.contains(&(*id, stop.event)) && !stopped.contains(&(*id, (stop.event, *at)))
    });
    let no_stop = no_stop.map(|(id, _, stop)| {
        let (event, asked) = (stop.event, stop.asked());
        format!("{} main_{event:02X}{asked}", id.code())
    });
    for (what, found, known) in [
        ("are started by nothing", unreached, &UNREACHED[..]),
        ("never stop the player", no_stop.collect(), &NO_STOP[..]),
    ] {
        let known = known.iter().filter(|name| in_walk(name));
        let known: BTreeSet<_> = known.map(|name| name.to_string()).collect();
        let new: Vec<_> = found.difference(&known).collect();
        let gone: Vec<_> = known.difference(&found).collect();
        failures.extend((!new.is_empty()).then(|| format!("{what}: {new:?}")));
        failures.extend((!gone.is_empty()).then(|| format!("no longer {what}: {gone:?}")));
    }
    let stale = STORY_FLAGS.iter();
    let stale = stale.filter(|entry| in_walk(entry.0) && !story_used.contains(entry));
    let stale: Vec<_> = stale.collect();
    failures.extend((!stale.is_empty()).then(|| format!("no start takes: {stale:?}")));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
