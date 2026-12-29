use std::fs;
use std::path::{Path, PathBuf};

use super::*;
use crate::convert::{Game, convert_game, convert_game_as, detect_game};
use crate::pack::Pack;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("arklay-re2-{}-{label}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write(path: &Path, data: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

/// A minimal RE2 RDT: `cuts` zeroed camera records right after the header,
/// and no other section.
pub(super) fn rdt(cuts: u8) -> Vec<u8> {
    let rid = 0x64usize;
    let mut data = vec![0u8; (rid + usize::from(cuts) * 0x20).max(0x100)];
    data[1] = cuts;
    data[8..12].copy_from_slice(&(rid as u32).to_le_bytes());
    let slot = crate::rdt2::OFFSETS + crate::rdt2::RID_SLOT * 4;
    data[slot..slot + 4].copy_from_slice(&(rid as u32).to_le_bytes());
    data
}

fn riff(body: &[u8]) -> Vec<u8> {
    let mut out = b"RIFF".to_vec();
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

/// A one-WAV `.sap` around a WAV whose body is `tag`.
fn sap(tag: &[u8]) -> Vec<u8> {
    let mut out = vec![1, 0, 0, 0, 0, 0, 0, 0];
    out.extend(riff(tag));
    out
}

/// A sound-bank `.sap` holding one WAV per entry of `slots`, each with the
/// body `WAVE<slot>`.
fn bank(slots: &[u8]) -> Vec<u8> {
    let mask: u64 = slots.iter().map(|slot| 1u64 << slot).sum();
    let mut out = mask.to_le_bytes().to_vec();
    for slot in slots {
        out.extend(riff(format!("WAVE{slot}").as_bytes()));
    }
    out
}

/// A bank EDH with an empty sound table entry.
fn edh() -> Vec<u8> {
    let mut vh = vec![0; 0x820];
    vh[..4].copy_from_slice(b"pBAV");
    se2::Edh::new(&[0xff; 4], &vh).unwrap().to_bytes()
}

/// A `roomcut.bin` whose groups for `rooms` (stage group, room, cuts) point
/// at one shared uniform background stream, plus pointers left for the
/// caller to break.
fn roomcut(groups: &[(usize, u8, usize)]) -> (Vec<u8>, usize) {
    let stream = crate::adt::fixture::uniform_background(0x21);
    let table = 8 * 32 * 64;
    let mut bin = vec![0u8; table];
    let at = bin.len();
    bin.extend(&stream);
    for &(group, room, cuts) in groups {
        let base = (room as usize + 32 * group) << 6;
        for cut in 0..cuts {
            bin[base + cut * 4..base + cut * 4 + 4].copy_from_slice(&(at as u32).to_le_bytes());
        }
    }
    (bin, at)
}

/// A Classic REbirth `ddraw.dll` stand-in holding a room-name table that
/// names `rooms` ((stage group, room, name)), behind some other bytes.
pub(crate) fn ddraw(rooms: &[(usize, u8, &str)]) -> Vec<u8> {
    let mut dll = b"MZ other strings ".to_vec();
    let start = dll.len();
    dll.resize(start + NAME_STAGES * NAME_SLOTS_PER_STAGE * NAME_RECORD, 0);
    let mut put = |group: usize, room: u8, name: &str| {
        let at = start + (group * NAME_SLOTS_PER_STAGE + usize::from(room)) * NAME_RECORD;
        dll[at..at + 6].copy_from_slice(&[1, 0, 0x72, 0x49, 0xA4, 0xF3]);
        dll[at + NAME_OFFSET..at + NAME_RECORD - 1]
            .copy_from_slice(format!("{name:<17}").as_bytes());
    };
    put(0, 0, "BACKSTREET A");
    for &(group, room, name) in rooms {
        put(group, room, name);
    }
    dll.extend(b"Speed x");
    dll
}

/// A small RE2 install with every category, mixing name cases the way the
/// retail tree does.
fn make_install(root: &Path) {
    let data = root.join("data");
    write(&root.join("DDRAW.DLL"), &ddraw(&[(1, 0, "HALL")]));
    write(&data.join("Pl0/Rdt/ROOM1000.RDT"), &rdt(2));
    write(&data.join("Pl1/Rdt/room1001.rdt"), &rdt(2));
    write(&data.join("Pl0/Rdt/ROOMA010.RDT"), &rdt(1));
    write(&data.join("Pl0/Rdt/ROOM2000.RDT"), &rdt(1));
    write(&data.join("Pl0/Rdt/ROOM7050.RDT"), &[0, 0, 0, 0]);
    let (mut bin, _) = roomcut(&[(0, 0, 2), (0, 1, 1)]);
    // Room 200's only cut points past the end of the file.
    let base = 32 << 6;
    bin[base..base + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    write(&data.join("Common/bin/roomcut.bin"), &bin);

    write(&data.join("Pl0/emd0/em010.emd"), b"emd-010");
    write(
        &data.join("Pl0/emd0/EM010.TIM"),
        &crate::emd2::tests::enemy_tim(),
    );
    write(&data.join("Pl1/emd1/EM110.EMD"), b"emd-110");
    write(&data.join("Pl1/emd1/EM13A.TIM"), b"tim-13a");
    write(&data.join("Pl0/emd0/EM13A.TIM"), b"stray-13a");

    write(&data.join("Pl0/PLD/PL00.PLD"), b"leon-0");
    write(&data.join("Pl1/PLD/PL00.PLD"), b"leon-1");
    write(&data.join("Pl0/PLD/PL00CH.PLD"), b"leon-ch");
    write(&data.join("Pl0/PLD/PL0BW0A.PLW"), b"weapon");
    for (disc, take) in [(0, 0), (1, 0), (0, 1), (1, 1), (0, 2), (1, 2)] {
        let name = format!("Pl{disc}/PLD/PDEMO{disc}{take}.DAT");
        write(&data.join(name), format!("demo-{disc}{take}").as_bytes());
    }
    write(&data.join("Pl0/PLD/Pdemo00p.dat"), b"alternate");

    write(&data.join("Pl0/VOICE/stage1/v010.sap"), &sap(b"WAVEv0"));
    write(&data.join("Pl1/Voice/stage0/v000.sap"), &sap(b"WAVEv1"));
    write(&data.join("Common/Sound/BGM/main00.sap"), &sap(b"WAVEbgm"));
    write(
        &data.join("Common/Sound/BGM/main00_1.sap"),
        &sap(b"WAVEtake"),
    );
    write(&data.join("Common/Sound/BGM/SUB2F.SAP"), &sap(b"WAVEsub"));
    write(&data.join("Common/Sound/BGM/extra.sap"), &sap(b"WAVEextra"));
    write(&data.join("Common/Sound/BGM/MAIN00.BGM"), b"sequence");
    write(&data.join("Common/Sound/room/room10a.sap"), &bank(&[1, 33]));
    write(&data.join("Common/Sound/room/fs53.sap"), &bank(&[0]));
    write(&data.join("Common/Sound/room/junk.sap"), &bank(&[0]));
    write(&data.join("Common/Sound/door/door54.sap"), &bank(&[0]));
    write(&data.join("Common/Sound/arms/weapon19.sap"), &bank(&[2]));
    write(&data.join("Common/Sound/arms/ARMS13.EDH"), &edh());
    write(&data.join("Common/Sound/enemy/enemy37.sap"), &bank(&[4]));
    write(&data.join("Common/Sound/enemy/enem25.edh"), &edh());
    write(&data.join("Common/Sound/core/core22.sap"), &bank(&[5]));
    write(&data.join("Common/DOOR/DOOR1F.DO2"), b"door");
    write(&data.join("Common/DOOR/vielogo.tga"), b"logo");
    write(&data.join("Zmovie/r109.bin"), &[0, 0, 1, 0xBA, 1]);
    write(&data.join("Pl0/Zmovie/opn1stl.bin"), &[0, 0, 1, 0xBA, 2]);
    write(&data.join("Pl1/Zmovie/titlec.bin"), b"not a film");
    // The films room 200 and room 204 play (`movie_on 5` and `movie_on 10`).
    write(&data.join("Zmovie/r200.bin"), &[0, 0, 1, 0xBA, 3]);
    write(&data.join("Pl0/Zmovie/r204l.bin"), &[0, 0, 1, 0xBA, 4]);
}

fn read(pack: &Pack, path: &str) -> Vec<u8> {
    pack.read(path)
        .unwrap_or_else(|error| panic!("{path}: {error:#}"))
        .to_vec()
}

#[test]
fn room_ids_parse_and_map_to_roomcut_groups() {
    let room = Re2Room::parse("10a1").unwrap();
    assert_eq!((room.stage, room.room, room.disc), ('1', 0x0A, 1));
    assert_eq!(room.folder(), "10a1");
    assert_eq!(room.pointer_offset(), 0x0A << 6);
    let letter = Re2Room::parse("G010").unwrap();
    assert_eq!(letter.folder(), "g010");
    assert_eq!(letter.stage_group(), 6);
    assert_eq!(letter.pointer_offset(), (1 + 32 * 6) << 6);
    assert_eq!(
        Re2Room::parse("A000").unwrap().pointer_offset(),
        Re2Room::parse("1000").unwrap().pointer_offset()
    );
    for bad in ["8000", "H000", "10X0", "100", "1000a", "100A"] {
        assert!(Re2Room::parse(bad).is_none(), "{bad}");
    }
}

#[test]
fn player_and_enemy_names_map_to_entries() {
    assert_eq!(
        player_entry("PL00", "PLD", 0).unwrap(),
        "player/00/model_0.pld"
    );
    assert_eq!(
        player_entry("PL0E", "PLD", 1).unwrap(),
        "player/0e/model_1.pld"
    );
    assert_eq!(
        player_entry("PL01CH", "PLD", 1).unwrap(),
        "player/01/model_ch_1.pld"
    );
    assert_eq!(
        player_entry("PL0BW13", "PLW", 0).unwrap(),
        "player/0b/weapon/13_0.plw"
    );
    assert_eq!(player_entry("PDEMO00", "DAT", 0), None);
    assert_eq!(player_entry("PL00W1", "PLW", 0), None);
    assert_eq!(
        enemy_entry("EM02A", "EMD").unwrap(),
        ("enemy/2a/enemy_0.emd".to_string(), 0)
    );
    assert_eq!(
        enemy_entry("EM13A", "TIM").unwrap(),
        ("enemy/3a/enemy_1.tim".to_string(), 1)
    );
    assert_eq!(enemy_entry("EM210", "EMD"), None);
    assert_eq!(enemy_entry("EM010", "PLD"), None);
}

#[test]
fn game_detection_finds_the_data_directory_at_any_level() {
    let root = TempDir::new("detect");
    assert_eq!(detect_game(&root.path).unwrap(), Game::Re1);
    let install = root.path.join("a/b");
    write(&install.join("DATA/pl0/rdt/ROOM1000.RDT"), &rdt(1));
    assert_eq!(detect_game(&root.path).unwrap(), Game::Re2);
    assert_eq!(detect_game(&install).unwrap(), Game::Re2);
    assert_eq!(detect_game(&install.join("DATA")).unwrap(), Game::Re2);
    assert_eq!(
        find_data_dir(&root.path).unwrap(),
        install.join("DATA"),
        "breadth-first, case-insensitive"
    );
    // Deeper than the search reaches.
    let deep = TempDir::new("detect-deep");
    write(&deep.path.join("a/b/c/d/Pl0/Rdt/ROOM1000.RDT"), &rdt(1));
    assert_eq!(detect_game(&deep.path).unwrap(), Game::Re1);
}

/// Both discs' room and the letter stage's of the same number take their
/// masks' depths from the one part of `osp.bin`; what the original loads into
/// `Work_buffer` stays the RDT.
#[test]
fn the_masks_depths_have_osp_bins_offsets() {
    use super::osp::{self, tests::masked_rdt};
    let root = TempDir::new("convert-osp");
    make_install(&root.path);
    let data = root.path.join("data");
    let rdt = masked_rdt();
    crate::room::convert_rdt2(&rdt, RoomId::parse("1000").unwrap(), Vec::new()).unwrap();
    for name in ["Pl0/Rdt/ROOM1000.RDT", "Pl1/Rdt/ROOMA001.RDT"] {
        write(&data.join(name), &rdt);
    }
    let offsets = osp::tests::osp(0, 1, true, &[4, -5, 6]);
    write(&data.join("Common/bin/OSP.BIN"), &offsets);
    let out = root.path.join("out.akpak");
    convert_game(&root.path, &out).unwrap();
    let pack = Pack::open(&out).unwrap();
    let expected = crate::rdt2::read(&osp::with_offsets(&rdt, &offsets, 0)).unwrap();
    assert_ne!(expected, crate::rdt2::read(&rdt).unwrap());
    for id in ["1000", "a001"] {
        let text = String::from_utf8(read(&pack, &format!("room/{id}/room.xml"))).unwrap();
        let mut room = crate::room::xml::parse(&text).unwrap();
        room.strings.clear();
        assert_eq!(room, expected, "{id}");
        assert_eq!(read(&pack, &crate::heap2::rdt_entry(id)), rdt, "{id}");
    }
}

#[test]
fn converts_every_category() {
    let root = TempDir::new("convert");
    make_install(&root.path);
    let out = root.path.join("out.akpak");
    convert_game(&root.path, &out).unwrap();
    let pack = Pack::open(&out).unwrap();

    // Rooms, both discs and the letter stage; the 4-byte stub is skipped.
    // Rooms, both discs and the letter stage, as RE2 room definitions; the
    // 4-byte stub is skipped.
    // Each takes its English name from the Classic REbirth table, which has
    // none for room 101 (the letter stage's a01).
    for (id, name) in [
        ("1000", Some("BACKSTREET A")),
        ("1001", Some("BACKSTREET A")),
        ("a010", None),
        ("2000", Some("HALL")),
    ] {
        let text = String::from_utf8(read(&pack, &format!("room/{id}/room.xml"))).unwrap();
        let room = crate::room::xml::parse(&text).unwrap();
        let mut expected = crate::rdt2::read(&rdt_for(id)).unwrap();
        expected.strings = name
            .map(|name| vec![("en-US".into(), "name".into(), name.into())])
            .unwrap_or_default();
        assert_eq!(room, expected, "{id}");
        assert_eq!(room.dialect, crate::format::Dialect::Re2);
        assert!(!pack.contains(&format!("room/{id}/room.rdt")));
    }
    assert!(!pack.paths().any(|path| path.starts_with("room/7050/")));

    // One decoded background shared by every cut that points at it; room
    // 200's pointer is past the end, so it has none.
    let cut = read(&pack, "room/1000/cut/00.bmp");
    let image = crate::bmp::decode(&cut).unwrap();
    assert_eq!((image.width, image.height), (320, 240));
    for entry in [
        "room/1000/cut/01.bmp",
        "room/1001/cut/00.bmp",
        "room/a010/cut/00.bmp",
    ] {
        assert_eq!(read(&pack, entry), cut, "{entry}");
    }
    assert!(!pack.contains("room/1000/cut/02.bmp"));
    assert!(!pack.contains("room/2000/cut/00.bmp"));

    // Enemies by the name's disc digit; the stray in the other disc's
    // folder yields to the file in its own.
    // A texture is an indexed page plus a swatch per further CLUT row; one
    // that does not decode stays a TIM.
    assert_eq!(read(&pack, "enemy/10/enemy_0.emd"), b"emd-010");
    let bmps = crate::emd2::texture_bmps(&crate::emd2::tests::enemy_tim()).unwrap();
    assert_eq!(read(&pack, "enemy/10/enemy_0.bmp"), bmps[0]);
    assert_eq!(read(&pack, "enemy/10/enemy_0_clut_01.bmp"), bmps[1]);
    assert_eq!(read(&pack, "enemy/10/enemy_0_clut_02.bmp"), bmps[2]);
    assert!(!pack.contains("enemy/10/enemy_0.tim"));
    assert_eq!(read(&pack, "enemy/10/enemy_1.emd"), b"emd-110");
    assert_eq!(read(&pack, "enemy/3a/enemy_1.tim"), b"tim-13a");
    // The TIMs and the RDT, as the original loads them (`crate::heap2`).
    assert_eq!(
        read(&pack, "heap/em010.tim"),
        crate::emd2::tests::enemy_tim()
    );
    assert_eq!(read(&pack, "heap/em13a.tim"), b"tim-13a");
    assert_eq!(read(&pack, "heap/1000.rdt"), rdt(2));

    assert_eq!(read(&pack, "player/00/model_0.pld"), b"leon-0");
    assert_eq!(read(&pack, "player/00/model_1.pld"), b"leon-1");
    assert_eq!(read(&pack, "player/00/model_ch_0.pld"), b"leon-ch");
    assert_eq!(read(&pack, "player/0b/weapon/0a_0.plw"), b"weapon");

    // The `.sap` header is stripped, leaving the WAV.
    assert_eq!(read(&pack, "voice/0/01_0a.wav"), riff(b"WAVEv0"));
    assert_eq!(read(&pack, "voice/1/00_00.wav"), riff(b"WAVEv1"));
    assert_eq!(read(&pack, "bgm/000.wav"), riff(b"WAVEbgm"));
    assert_eq!(read(&pack, "bgm/200.wav"), riff(b"WAVEtake"));
    assert_eq!(read(&pack, "bgm/12f.wav"), riff(b"WAVEsub"));
    assert!(
        !pack
            .paths()
            .any(|path| read(&pack, path) == riff(b"WAVEextra"))
    );
    // The music banks' sequences are kept only as the original loads them
    // into `Work_buffer` (`crate::heap2`).
    assert_eq!(read(&pack, "heap/main00.bgm"), b"sequence");
    assert_eq!(
        pack.paths().filter(|path| path.ends_with(".bgm")).count(),
        1
    );

    // Each bank slot is its own WAV, in a hex-numbered bank folder.
    assert_eq!(read(&pack, "sound/room/10a/01.wav"), riff(b"WAVE1"));
    assert_eq!(read(&pack, "sound/room/10a/21.wav"), riff(b"WAVE33"));
    assert_eq!(read(&pack, "sound/step/35/00.wav"), riff(b"WAVE0"));
    assert_eq!(read(&pack, "sound/door/36/00.wav"), riff(b"WAVE0"));
    assert_eq!(read(&pack, "sound/arms/13/02.wav"), riff(b"WAVE2"));
    assert_eq!(read(&pack, "sound/arms/13/bank.edh"), edh());
    assert_eq!(read(&pack, "sound/enemy/25/04.wav"), riff(b"WAVE4"));
    assert_eq!(read(&pack, "sound/enemy/25/bank.edh"), edh());
    assert_eq!(read(&pack, "sound/core/16/05.wav"), riff(b"WAVE5"));
    assert!(!pack.paths().any(|path| path.contains("junk")));
    // The fixture rooms carry no sound sections.
    assert!(!pack.contains("room/1000/sound.edh"));

    assert_eq!(read(&pack, "door/1f.do2"), b"door");
    assert!(!pack.paths().any(|path| path.contains("vielogo")));

    assert_eq!(read(&pack, "movie/r109.mpg"), [0, 0, 1, 0xBA, 1]);
    assert_eq!(read(&pack, "movie/opn1stl.mpg"), [0, 0, 1, 0xBA, 2]);
    assert!(!pack.contains("movie/titlec.mpg"), "not an MPEG stream");
    assert_eq!(read(&pack, "movie/r200.mpg"), [0, 0, 1, 0xBA, 3]);
    assert_eq!(read(&pack, "movie/r204l.mpg"), [0, 0, 1, 0xBA, 4]);

    // Demo reels interleave the characters; the alternate takes are not
    // packed.
    for (index, name) in ["00", "10", "01", "11", "02", "12"].iter().enumerate() {
        assert_eq!(
            read(&pack, &format!("demo/{index:02x}.dat")),
            format!("demo-{name}").as_bytes()
        );
    }
    assert!(!pack.paths().any(|path| read(&pack, path) == b"alternate"));

    let manifest = pack.manifest().unwrap();
    assert_eq!(manifest.id, "re2");
    assert_eq!(manifest.kind, manifest::PackKind::Base);
    assert_eq!(manifest.language, None);
    // What the launcher holds the pack to, and every script it stands for.
    assert_eq!(manifest.convert_version, Some(CONVERT_VERSION));
    assert_eq!(manifest.source_hash, Some(packed_source_hash()));
    for &(entry, source) in SCRIPTS {
        assert_eq!(read(&pack, entry), source.as_bytes(), "{entry}");
    }
    let text = String::from_utf8(read(&pack, manifest::ENTRY)).unwrap();
    assert!(!text.contains("rdt =") && !text.contains("scd ="), "{text}");

    // No RE1 content rides along.
    assert!(!pack.paths().any(|path| path.ends_with("/room.lua")));
}

/// The RDT bytes [`make_install`] wrote for `id`.
fn rdt_for(id: &str) -> Vec<u8> {
    rdt(if matches!(id, "1000" | "1001") { 2 } else { 1 })
}

#[test]
fn a_missing_tree_fails_clearly_when_forced() {
    let root = TempDir::new("missing");
    let error = convert_game_as(
        &root.path,
        &root.path.join("out.akpak"),
        Some(Game::Re2),
        1,
        false,
    )
    .unwrap_err();
    assert!(
        format!("{error:#}").contains("no RE2 data directory"),
        "{error:#}"
    );
}

#[test]
fn a_rooms_only_install_still_converts() {
    let root = TempDir::new("sparse");
    write(&root.path.join("Pl0/Rdt/ROOM1000.RDT"), &rdt(1));
    let mut warnings = Vec::new();
    let layout = Layout::discover(&root.path).unwrap();
    let rooms = scan_rooms(&layout, &mut warnings).unwrap();
    assert_eq!(rooms.len(), 1);
    let out = root.path.join("out.akpak");
    convert_game(&root.path, &out).unwrap();
    let pack = Pack::open(&out).unwrap();
    assert!(pack.contains("room/1000/room.xml"));
    assert!(pack.contains(manifest::ENTRY));
}

#[test]
fn over_long_cut_counts_stop_at_the_pointer_group() {
    let root = TempDir::new("cuts");
    let data = root.path.join("data");
    write(&data.join("Pl0/Rdt/ROOM30C0.RDT"), &rdt(17));
    let (bin, _) = roomcut(&[(2, 0x0C, 16)]);
    write(&data.join("Common/bin/roomcut.bin"), &bin);
    let out = root.path.join("out.akpak");
    convert_game(&root.path, &out).unwrap();
    let pack = Pack::open(&out).unwrap();
    assert!(pack.contains("room/30c0/cut/0f.bmp"));
    assert!(!pack.contains("room/30c0/cut/10.bmp"));
}

#[test]
fn bgm_names_number_their_tracks() {
    assert_eq!(bgm_track("MAIN00"), Some(0x000));
    assert_eq!(bgm_track("main0f"), Some(0x00F));
    assert_eq!(bgm_track("sub44"), Some(0x144));
    assert_eq!(bgm_track("main00_1"), Some(0x200));
    assert_eq!(bgm_track("main00_2"), Some(0x400));
    assert_eq!(bgm_track("sub2f_1"), Some(0x32F));
    for bad in [
        "main",
        "main0",
        "main+1",
        "sub_00",
        "main00_0",
        "main00_8",
        "main00_x",
        "main00_01",
        "main00_+1",
        "core00",
    ] {
        assert_eq!(bgm_track(bad), None, "{bad}");
    }
}

#[test]
fn room_names_come_from_the_classic_rebirth_table() {
    let dll = ddraw(&[(6, 4, "CARGO TRAIN CAR"), (1, 0x1D, "P-4 LABORATORY")]);
    let names = room_names(&dll).unwrap();
    assert_eq!(names.len(), 3);
    assert_eq!(names[&(0, 0)], "BACKSTREET A");
    assert_eq!(names[&(6, 4)], "CARGO TRAIN CAR");
    assert_eq!(names[&(1, 0x1D)], "P-4 LABORATORY");
    // No table, a table cut short, or a record that is not a name.
    assert_eq!(room_names(b"MZ nothing here"), None);
    assert_eq!(room_names(&dll[..dll.len() - 200]), None);
    let mut bad = dll.clone();
    let cargo = bad.windows(5).position(|w| w == b"CARGO").unwrap();
    bad[cargo + 1] = 0x80;
    assert_eq!(room_names(&bad), None);

    // A stray copy of the first name before the table is passed over, and a
    // blank name is left out.
    let mut stray = b"MZ header BACKSTREET A     \0 junk".to_vec();
    stray.extend(&ddraw(&[(2, 3, "")]));
    assert_eq!(
        room_names(&stray).unwrap(),
        room_names(&ddraw(&[])).unwrap()
    );

    // Without the DLL the rooms convert unnamed, with a warning.
    let root = TempDir::new("unnamed");
    write(&root.path.join("Pl0/Rdt/ROOM1000.RDT"), &rdt(1));
    let mut warnings = Vec::new();
    let layout = Layout::discover(&root.path).unwrap();
    let dll = find_ddraw(&root.path, &layout.data);
    assert!(dll.is_none());
    assert!(find_room_names(dll.as_ref(), &mut warnings).is_empty());
    assert!(
        warnings.iter().any(|warning| warning.contains("ddraw.dll")),
        "{warnings:?}"
    );
}

#[test]
fn a_room_the_xml_cannot_carry_stays_an_rdt() {
    let root = TempDir::new("raw-room");
    // Two cameras declared, but no camera section.
    let mut broken = rdt(2);
    let slot = crate::rdt2::OFFSETS + crate::rdt2::RID_SLOT * 4;
    broken[slot..slot + 4].fill(0);
    write(&root.path.join("Pl0/Rdt/ROOM1000.RDT"), &broken);
    let out = root.path.join("out.akpak");
    convert_game(&root.path, &out).unwrap();
    let pack = Pack::open(&out).unwrap();
    assert_eq!(read(&pack, "room/1000/room.rdt"), broken);
    assert!(!pack.contains("room/1000/room.xml"));
}

#[test]
fn file_names_must_be_ascii_hex_where_the_game_reads_hex() {
    // Multi-byte characters must not split a slice, and `+` is not a digit.
    assert!(Re2Room::parse("1€").is_none());
    assert!(Re2Room::parse("1+F0").is_none());
    assert_eq!(enemy_entry("EMé1", "EMD"), None);
    assert_eq!(enemy_entry("EM0+1", "EMD"), None);
    assert_eq!(enemy_entry("EM2+1", "EMD"), None);
    assert_eq!(player_entry("PLé", "PLD", 0), None);
    assert_eq!(player_entry("PL+1", "PLD", 0), None);
    assert_eq!(player_entry("PL00W+1", "PLW", 0), None);
    // Rooms past the 32 pointer slots a stage has.
    assert!(Re2Room::parse("11D0").unwrap().has_pointer_slot());
    assert!(!Re2Room::parse("1200").unwrap().has_pointer_slot());
}

/// The seven `STAGEn` folders RE1 discovery requires.
fn make_re1_install(root: &Path) {
    for stage in 1..=7 {
        fs::create_dir_all(root.join(format!("STAGE{stage}"))).unwrap();
    }
}

#[test]
fn a_folder_holding_both_games_needs_an_explicit_game() {
    let root = TempDir::new("both");
    make_re1_install(&root.path.join("re1"));
    write(&root.path.join("re2/data/Pl0/Rdt/ROOM1000.RDT"), &rdt(1));
    let error = detect_game(&root.path).unwrap_err();
    assert!(format!("{error:#}").contains("--game"), "{error:#}");
    let out = root.path.join("out.akpak");
    let error = convert_game(&root.path, &out).unwrap_err();
    assert!(format!("{error:#}").contains("--game"), "{error:#}");
    convert_game_as(&root.path, &out, Some(Game::Re2), 1, false).unwrap();
    assert!(Pack::open(&out).unwrap().contains("room/1000/room.xml"));
}

#[test]
fn the_launcher_checks_an_install_for_the_game_it_builds() {
    let root = TempDir::new("launcher");
    write(&root.path.join("data/Pl0/Rdt/ROOM1000.RDT"), &rdt(1));
    let error = crate::convert::validate_install(&root.path).unwrap_err();
    assert!(
        format!("{error:#}").contains("Resident Evil 2"),
        "{error:#}"
    );
    crate::convert::validate_install_as(&root.path, Game::Re2).unwrap();
    // The launcher's conversion entry point builds the game it is given.
    let out = root.path.join("re1.akpak");
    assert!(
        crate::convert::convert_game_observed(&root.path, &out, Game::Re1, 1, false, None, None)
            .is_err()
    );
    assert!(!out.exists());
    let out = root.path.join("re2.akpak");
    crate::convert::convert_game_observed(&root.path, &out, Game::Re2, 1, false, None, None)
        .unwrap();
    assert!(Pack::open(&out).unwrap().contains("room/1000/room.xml"));
    // A folder with both keeps working for either game.
    make_re1_install(&root.path);
    crate::convert::validate_install(&root.path).unwrap();
    crate::convert::validate_install_as(&root.path, Game::Re2).unwrap();
}

#[test]
fn an_re1_install_is_not_an_re2_install() {
    let root = TempDir::new("launcher-re1");
    make_re1_install(&root.path);
    let error = crate::convert::validate_install_as(&root.path, Game::Re2).unwrap_err();
    assert!(
        format!("{error:#}").contains("not Resident Evil 2"),
        "{error:#}"
    );
}

#[cfg(unix)]
#[test]
fn an_unreadable_folder_does_not_end_the_search() {
    use std::os::unix::fs::PermissionsExt;
    let root = TempDir::new("unreadable");
    let locked = root.path.join("aaa");
    fs::create_dir_all(&locked).unwrap();
    write(&root.path.join("re2/data/Pl0/Rdt/ROOM1000.RDT"), &rdt(1));
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let found = find_data_dir(&root.path);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(found.unwrap(), root.path.join("re2/data"));
}

#[test]
fn a_corrupt_stream_costs_only_its_own_cameras() {
    let root = TempDir::new("corrupt");
    let data = root.path.join("data");
    write(&data.join("Pl0/Rdt/ROOM1000.RDT"), &rdt(2));
    let (mut bin, _) = roomcut(&[(0, 0, 1)]);
    // Cut 1 points inside the table, where the bytes are no ADT stream.
    bin[4..8].copy_from_slice(&64u32.to_le_bytes());
    write(&data.join("Common/bin/roomcut.bin"), &bin);
    let out = root.path.join("out.akpak");
    convert_game(&root.path, &out).unwrap();
    let pack = Pack::open(&out).unwrap();
    assert!(pack.contains("room/1000/cut/00.bmp"));
    assert!(!pack.contains("room/1000/cut/01.bmp"));
}

/// A 16bpp TIM of `width` x 1 texels, all `texel`.
fn tiny_tim(width: u16, texel: u8) -> Vec<u8> {
    let mut tim = vec![0x10, 0, 0, 0, 2, 0, 0, 0];
    tim.extend((12 + 2 * u32::from(width)).to_le_bytes());
    tim.extend([0, 0, 0, 0]);
    tim.extend(width.to_le_bytes());
    tim.extend(1u16.to_le_bytes());
    tim.extend(std::iter::repeat_n(texel, 2 * usize::from(width)));
    tim
}

#[test]
fn status_sheets_split_into_their_tims() {
    let (first, second) = (tiny_tim(2, 1), tiny_tim(3, 2));
    let sheet = [first.clone(), second.clone()].concat();
    let tims = split_tims(&sheet).unwrap();
    assert_eq!(tims, vec![first.as_slice(), second.as_slice()]);
    assert!(split_tims(&sheet[..sheet.len() - 1]).is_err());
}

#[test]
fn file_pages_take_only_the_english_files() {
    assert_eq!(file_number("FILE01U", "BIN").as_deref(), Some("01"));
    assert_eq!(file_number("FILE0AU", "BIN").as_deref(), Some("0a"));
    for (stem, ext) in [
        ("FILE01", "BIN"),
        ("FILE01D", "BIN"),
        ("FILE01F", "BIN"),
        ("FILE01U", "ADT"),
        ("FILE1U", "BIN"),
        ("MAP01", "ADT"),
    ] {
        assert_eq!(file_number(stem, ext), None, "{stem}.{ext}");
    }
}

#[test]
fn file_chunks_follow_the_offset_table() {
    // Three chunks of 3, 2 and 4 bytes: offsets 0, 3, 5 and the end, 9.
    let mut data = vec![0u8; 0x80];
    for (index, offset) in [0u32, 3, 5, 9].into_iter().enumerate() {
        data[index * 4..index * 4 + 4].copy_from_slice(&offset.to_le_bytes());
    }
    data.extend([1, 1, 1, 2, 2, 3, 3, 3, 3]);
    let chunks = file_chunks(&data).unwrap();
    assert_eq!(chunks, [&[1u8, 1, 1][..], &[2, 2], &[3, 3, 3, 3]]);
    // An offset past the end is an error, as is a short header.
    data.truncate(0x80 + 8);
    assert!(file_chunks(&data).is_err());
    assert!(file_chunks(&[0; 0x10]).is_err());
}

/// The option screen's two sheets are copied as they are, whatever the
/// case of their names; a picture with no ADT to decode is left out.
#[test]
fn the_option_screens_sheets_are_copied() {
    let root = TempDir::new("option-art");
    make_install(&root.path);
    let data = root.path.join("data");
    let (words, parts) = (tiny_tim(2, 1), tiny_tim(3, 2));
    write(&data.join("Common/Data/MOJI1.tim"), &words);
    write(&data.join("Common/Data/parts.TIM"), &parts);
    let out = root.path.join("out.akpak");
    convert_game(&root.path, &out).unwrap();
    let pack = Pack::open(&out).unwrap();
    assert_eq!(read(&pack, "ui/option/moji1.tim"), words);
    assert_eq!(read(&pack, "ui/option/parts.tim"), parts);
    assert!(!pack.contains("ui/option/room.bmp"));
    assert!(!pack.contains("ui/option/color2.bmp"));
}

/// The font takes the `S.T.A.R.S.` cells from the second page's file: each a
/// full 14 columns, where the Western glyphs are narrower.
#[test]
fn the_font_takes_its_second_page_from_the_install() {
    let root = TempDir::new("second-page");
    make_install(&root.path);
    let data = root.path.join("data/Common/Data");
    let out = root.path.join("out.akpak");
    let stars = || {
        convert_game(&root.path, &out).unwrap();
        let xml = read(&Pack::open(&out).unwrap(), "font/00.xml");
        let xml = String::from_utf8(xml).unwrap();
        xml.contains("<glyph cell=\"0x74\" advance=\"14\" indent=\"0\"/>")
    };
    let page = super::font::tests::font0(|_| Some((0, 5)));
    write(&data.join("Font0.TIM"), &page);
    assert!(!stars());
    write(&data.join("font1.tim"), &page);
    assert!(stars());
}

/// The boot's warning (`Load_disclaimer`): `gw2.adt`'s picture, Classic
/// REbirth's copy in `ddraw.dll`'s archive before the install's own.
#[test]
fn the_boots_warning_is_converted() {
    let colour = |pack: &Pack| {
        let image = crate::bmp::decode(&read(pack, "ui/title/warning.bmp")).unwrap();
        assert_eq!((image.width, image.height), (320, 240));
        image.rgba[..3].to_vec()
    };
    let root = TempDir::new("boot-warning");
    make_install(&root.path);
    let out = root.path.join("out.akpak");
    convert_game(&root.path, &out).unwrap();
    assert!(!Pack::open(&out).unwrap().contains("ui/title/warning.bmp"));

    let (own, english) = (
        crate::adt::fixture::uniform_background(0x21),
        crate::adt::fixture::uniform_background(0x42),
    );
    write(&root.path.join("data/Common/Data/GW2.ADT"), &own);
    convert_game(&root.path, &out).unwrap();
    let installs = colour(&Pack::open(&out).unwrap());

    let mut dll = ddraw(&[]);
    dll.extend(crate::sevenz::tests::stored(&[(
        "common/data/gw2.adt",
        &english,
    )]));
    write(&root.path.join("DDRAW.DLL"), &dll);
    convert_game(&root.path, &out).unwrap();
    assert_ne!(colour(&Pack::open(&out).unwrap()), installs);

    // An archive's copy that can't be decoded gives way to the install's.
    let mut dll = ddraw(&[]);
    dll.extend(crate::sevenz::tests::stored(&[(
        "common/data/gw2.adt",
        b"not an ADT stream",
    )]));
    write(&root.path.join("DDRAW.DLL"), &dll);
    convert_game(&root.path, &out).unwrap();
    assert_eq!(colour(&Pack::open(&out).unwrap()), installs);
}

/// Extreme Battle's result sheet has the names in Japanese in the install, and
/// in English in `ddraw.dll`'s archive, whose copy wins.
#[test]
fn extreme_battles_result_sheet_is_the_english_one() {
    let root = TempDir::new("result-sheet");
    make_install(&root.path);
    let out = root.path.join("out.akpak");
    let sheet = || {
        convert_game(&root.path, &out).unwrap();
        read(&Pack::open(&out).unwrap(), "ui/exbattle/res_moji.tim")
    };
    let (own, english) = (tiny_tim(2, 1), tiny_tim(3, 2));
    write(&root.path.join("data/Common/Data/RES_MOJI.TIM"), &own);
    assert_eq!(sheet(), own);
    let mut dll = ddraw(&[]);
    dll.extend(crate::sevenz::tests::stored(&[(
        "common/data/RES_MOJI.TIM",
        &english,
    )]));
    write(&root.path.join("DDRAW.DLL"), &dll);
    assert_eq!(sheet(), english);
}

/// Extreme Battle's rooms take their messages from `ddraw.dll`'s archive.
#[test]
fn extreme_battles_messages_are_converted_from_the_dll() {
    let root = TempDir::new("extreme-text");
    make_install(&root.path);
    let mut rdt = rdt(1);
    let at = rdt.len() as u32;
    rdt[8 + 4 * 14..12 + 4 * 14].copy_from_slice(&at.to_le_bytes());
    rdt.extend([2, 0, 0xFA, 2, 0x29, 0x4B, 0xFE, 0]);
    write(&root.path.join("data/Pl0/Rdt/ROOMF0E0.RDT"), &rdt);
    let out = root.path.join("out.akpak");
    let messages = || {
        convert_game(&root.path, &out).unwrap();
        let language = read(&Pack::open(&out).unwrap(), LANGUAGE_ENTRY);
        let language = String::from_utf8(language).unwrap();
        let of = |line: &&str| line.contains("F0E") && line.contains("_TEXT_");
        language.lines().filter(of).count()
    };
    assert_eq!(messages(), 1, "the room's own");
    let mut dll = ddraw(&[]);
    dll.extend(crate::sevenz::tests::stored(&[(
        "extreme/ROOMF0E0.tex",
        &[
            4, 0, 10, 0, 0xFA, 2, 0x24, 0x45, 0xFE, 0, 0xFA, 2, 0x31, 0x4C, 0x1B, 0xFB, 0x64,
        ],
    )]));
    write(&root.path.join("DDRAW.DLL"), &dll);
    assert_eq!(messages(), 2, "the archive's");
}

/// The save between two scenarios is named from the archive's `sys.tex`,
/// whose table is at 0x3B8, its place `n` string `0x2B + n`.
#[test]
fn the_scenarios_starts_are_named_from_the_dll() {
    let root = TempDir::new("start-places");
    make_install(&root.path);
    let letter = |letter: char| {
        (0..0xEE)
            .find(|&byte| text::decode_message(&[byte]) == letter.to_string())
            .unwrap()
    };
    let mut table = vec![0; 0x3B8 + 2 * (0x2B + 0x11)];
    let mut at = 0;
    for (place, name) in [
        (0, "Waiting Room"),
        (0xF, "Scenario A"),
        (0x10, "Scenario B"),
    ] {
        let entry = 0x3B8 + 2 * (0x2B + place);
        table[entry..entry + 2].copy_from_slice(&(at as u16).to_le_bytes());
        for byte in name.chars().map(letter).chain([0xFE]) {
            table[at] = byte;
            at += 1;
        }
    }
    let mut dll = ddraw(&[]);
    dll.extend(crate::sevenz::tests::stored(&[(SYS_TEX_7Z, &table)]));
    write(&root.path.join("DDRAW.DLL"), &dll);
    let out = root.path.join("out.akpak");
    convert_game(&root.path, &out).unwrap();
    let language = read(&Pack::open(&out).unwrap(), LANGUAGE_ENTRY);
    let language = String::from_utf8(language).unwrap();
    for line in [
        "UI_SAVE_PLACE_0F = \"Scenario A\"",
        "UI_SAVE_PLACE_10 = \"Scenario B\"",
    ] {
        assert!(language.lines().any(|found| found == line), "{line}");
    }
}

/// A file of the DLL's archive that can't be unpacked leaves the other's text,
/// and an archive that can't be read at all is one warning.
#[test]
fn a_broken_file_of_the_dll_leaves_the_others_text() {
    const NAMES: [&str; 2] = [SYS_TEX_7Z, "extreme/ROOMF0E0.tex"];
    let archive = crate::sevenz::tests::stored(&[(NAMES[0], b"places"), (NAMES[1], b"messages")]);
    let read = |archive: &[u8]| {
        let mut warnings = Vec::new();
        let (places, extreme) = dll_text(Some(archive), &mut warnings);
        let messages = extreme.get("F0E").cloned();
        assert_eq!(extreme.len(), usize::from(messages.is_some()));
        (places, messages, warnings)
    };
    let (places, messages) = (Some(b"places".to_vec()), Some(b"messages".to_vec()));
    assert_eq!(
        read(&archive),
        (places.clone(), messages.clone(), Vec::new())
    );
    // Each file has a folder of its own, a coder of one byte: 0 is a copy.
    let coders = [1, 1, 0, 1, 1, 0];
    let at = archive
        .windows(coders.len())
        .position(|bytes| bytes == coders)
        .unwrap();
    let broken = |files: &[usize]| {
        let mut archive = archive.clone();
        for file in files {
            archive[at + 3 * file + 2] = 0x7F;
        }
        read(&archive)
    };
    let (sys_tex, none, warnings) = broken(&[1]);
    assert_eq!((sys_tex, none), (places, None));
    assert!(
        matches!(&warnings[..], [line] if line.contains("no Extreme Battle messages")),
        "{warnings:?}"
    );
    let (none, tables, warnings) = broken(&[0]);
    assert_eq!((none, tables), (None, messages));
    assert!(
        matches!(&warnings[..], [line] if line.contains("no save places:")),
        "{warnings:?}"
    );
    assert_eq!(broken(&[0, 1]).2.len(), 2, "each file's own failure");
    // A header that can't be read: the word after its first, which follows
    // the two files' bytes.
    let mut unreadable = archive.clone();
    unreadable[32 + b"placesmessages".len() + 1] = 0x7F;
    let (none, tables, warnings) = read(&unreadable);
    assert_eq!((none, tables), (None, None));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
}

/// The stems of the gallery's pictures, LEON's sixty and CLAIRE's
/// thirty-five, as its warning lists them.
fn gallery_pictures() -> Vec<String> {
    (1..=60)
        .map(|n| format!("rough{n:02}"))
        .chain((1..=35).map(|n| format!("illust{n:02}")))
        .collect()
}

/// The gallery's art (`GalleryMain`, `GalleryIllustrations`): each of the
/// menu's six sheets, the pictures and their panel's three is a TIM under
/// another extension, packed as it is.
#[test]
fn the_gallerys_art_is_converted() {
    let root = TempDir::new("gallery-art");
    make_install(&root.path);
    let data = root.path.join("data");
    let words = tiny_tim(3, 6);
    for (n, name) in ["TITLE1", "Title2", "title3", "TITLE4", "TITLE5"]
        .into_iter()
        .enumerate()
    {
        let picture = tiny_tim(2, n as u8 + 1);
        write(&data.join(format!("Gallery/{name}.dat")), &picture);
    }
    // Bytes after the TIM aren't part of it.
    write(
        &data.join("Gallery/Moji.dat"),
        &[words.clone(), vec![0; 4]].concat(),
    );
    // The pictures and their panel, under whatever case the install has.
    let pictures = gallery_pictures();
    for (n, stem) in pictures.iter().enumerate() {
        let name = if n % 2 == 0 {
            stem.to_uppercase()
        } else {
            stem.clone()
        };
        write(
            &data.join(format!("Gallery/{name}.dat")),
            &tiny_tim(2, n as u8),
        );
    }
    for (n, name) in [
        "LEFT01", "left02", "GNUM2", "movie64", "3DLEFT1", "3dleft2", "gnum",
    ]
    .into_iter()
    .enumerate()
    {
        write(
            &data.join(format!("Gallery/{name}.dat")),
            &tiny_tim(3, n as u8),
        );
    }
    // The 320 x 240 layout's sheets aren't packed.
    for name in ["top32_1", "LEFT3224", "movie32", "3D3224"] {
        write(&data.join(format!("Gallery/{name}.dat")), &words);
    }
    let out = root.path.join("out.akpak");
    convert_game(&root.path, &out).unwrap();
    let pack = Pack::open(&out).unwrap();
    for n in 1..=5u8 {
        let entry = format!("ui/gallery/title{n}.tim");
        assert_eq!(read(&pack, &entry), tiny_tim(2, n), "{entry}");
    }
    assert_eq!(read(&pack, "ui/gallery/moji.tim"), words);
    for (n, stem) in pictures.iter().enumerate() {
        let entry = format!("ui/gallery/{stem}.tim");
        assert_eq!(read(&pack, &entry), tiny_tim(2, n as u8), "{entry}");
    }
    for (n, stem) in [
        "left01", "left02", "gnum2", "movie64", "3dleft1", "3dleft2", "gnum",
    ]
    .into_iter()
    .enumerate()
    {
        let entry = format!("ui/gallery/{stem}.tim");
        assert_eq!(read(&pack, &entry), tiny_tim(3, n as u8), "{entry}");
    }
    for entry in ["top32_1", "left3224", "movie32", "3d3224"] {
        assert!(
            !pack.contains(&format!("ui/gallery/{entry}.tim")),
            "{entry}"
        );
    }
    assert!(pack.contains("ui/gallery.lua"));
    assert!(pack.contains("ui/exbattle.lua"));
    assert!(pack.contains("ui/ex_result.lua"));
    let layout = Layout::discover(&root.path).unwrap();
    let mut warnings = Vec::new();
    let (mut writer, mut tally) = (PackWriter::new(), Tally::default());
    copy_gallery_art(&layout, &mut writer, &mut tally, &mut warnings).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn a_gallery_short_of_sheets_is_warned_of() {
    let root = TempDir::new("gallery-short");
    make_install(&root.path);
    let out = root.path.join("out.akpak");
    // No folder at all: the install converts, with nothing of the menu.
    convert_game(&root.path, &out).unwrap();
    assert!(!Pack::open(&out).unwrap().contains("ui/gallery/moji.tim"));
    let warned = |root: &Path| {
        let layout = Layout::discover(root).unwrap();
        let mut warnings = Vec::new();
        let (mut writer, mut tally) = (PackWriter::new(), Tally::default());
        copy_gallery_art(&layout, &mut writer, &mut tally, &mut warnings).unwrap();
        warnings
    };
    let pictures = gallery_pictures();
    assert_eq!(
        warned(&root.path),
        [
            "no Gallery/title1, title2, title3, title4, title5, moji.dat; the gallery has no menu"
                .to_owned(),
            "no Gallery/left01, left02, gnum2.dat; the gallery can't show its pictures".to_owned(),
            format!(
                "no Gallery/{}.dat; the gallery lacks those pictures",
                pictures.join(", ")
            ),
            "no Gallery/movie64.dat; the gallery can't show its movies".to_owned(),
            "no Gallery/3dleft1, 3dleft2, gnum.dat; the gallery can't show its models".to_owned(),
        ]
    );
    // Some of them: what is there is packed, and the rest named.
    let data = root.path.join("data");
    write(&data.join("Gallery/TITLE1.dat"), &tiny_tim(2, 1));
    write(&data.join("Gallery/Moji.dat"), &tiny_tim(3, 2));
    write(&data.join("Gallery/LEFT02.dat"), &tiny_tim(3, 3));
    write(&data.join("Gallery/gnum2.dat"), &tiny_tim(3, 4));
    write(&data.join("Gallery/3dleft2.dat"), &tiny_tim(3, 6));
    for stem in pictures.iter().filter(|stem| *stem != "illust07") {
        write(&data.join(format!("Gallery/{stem}.dat")), &tiny_tim(2, 5));
    }
    assert_eq!(
        warned(&root.path),
        [
            "no Gallery/title2, title3, title4, title5.dat; the gallery has no menu",
            "no Gallery/left01.dat; the gallery can't show its pictures",
            "no Gallery/illust07.dat; the gallery lacks those pictures",
            "no Gallery/movie64.dat; the gallery can't show its movies",
            "no Gallery/3dleft1, gnum.dat; the gallery can't show its models",
        ]
    );
    convert_game(&root.path, &out).unwrap();
    let pack = Pack::open(&out).unwrap();
    assert!(pack.contains("ui/gallery/title1.tim"));
    assert!(!pack.contains("ui/gallery/title2.tim"));
    // A sheet that isn't a TIM stops the conversion.
    write(&data.join("Gallery/TITLE2.dat"), &[1, 2, 3, 4]);
    assert!(convert_game(&root.path, &out).is_err());
}

/// The prologue's art (`Prologue_load`): each `open0<n>.adt` is a stream of
/// TIMs, split into its sheets, and each `open1<n>.adt` a full-screen
/// picture; the script that shows them is packed with the title's.
#[test]
fn the_prologues_art_is_converted() {
    let root = TempDir::new("prologue-art");
    make_install(&root.path);
    let data = root.path.join("data");
    let (first, second) = (tiny_tim(2, 1), tiny_tim(3, 2));
    let sheets = crate::adt::fixture::literals(&[first.clone(), second.clone()].concat());
    write(&data.join("Common/Data/open00.adt"), &sheets);
    write(&data.join("Common/Data/OPEN02.ADT"), &sheets);
    let picture = crate::adt::fixture::uniform_background(0x21);
    write(&data.join("Common/Data/open10.adt"), &picture);
    write(&data.join("Common/Data/Open11.adt"), &picture);
    let out = root.path.join("out.akpak");
    convert_game(&root.path, &out).unwrap();
    let pack = Pack::open(&out).unwrap();
    assert_eq!(read(&pack, "ui/prologue/open00_0.tim"), first);
    assert_eq!(read(&pack, "ui/prologue/open00_1.tim"), second);
    assert_eq!(read(&pack, "ui/prologue/open02_1.tim"), second);
    assert!(!pack.contains("ui/prologue/open01_0.tim"));
    let image = crate::bmp::decode(&read(&pack, "ui/prologue/open10.bmp")).unwrap();
    assert_eq!((image.width, image.height), (320, 240));
    assert!(pack.contains("ui/prologue/open11.bmp"));
    assert!(!pack.contains("ui/prologue/open12.bmp"));
    assert!(pack.contains("ui/prologue.lua"));
}

/// The results' art (`Result_init`, `Result_load_bg`): `end00.adt` is a
/// stream of TIMs, split into its sheets, and `end1<n>.adt` and `sp_e.adt`
/// full-screen pictures.
#[test]
fn the_results_art_is_converted() {
    let root = TempDir::new("result-art");
    make_install(&root.path);
    let data = root.path.join("data");
    let (first, second) = (tiny_tim(2, 1), tiny_tim(3, 2));
    let sheets = crate::adt::fixture::literals(&[first.clone(), second.clone()].concat());
    write(&data.join("Common/Data/end00.adt"), &sheets);
    let picture = crate::adt::fixture::uniform_background(0x21);
    write(&data.join("Common/Data/END15.adt"), &picture);
    write(&data.join("Common/Data/sp_e.adt"), &picture);
    let out = root.path.join("out.akpak");
    convert_game(&root.path, &out).unwrap();
    let pack = Pack::open(&out).unwrap();
    assert_eq!(read(&pack, "ui/result/end00_0.tim"), first);
    assert_eq!(read(&pack, "ui/result/end00_1.tim"), second);
    let image = crate::bmp::decode(&read(&pack, "ui/result/end15.bmp")).unwrap();
    assert_eq!((image.width, image.height), (320, 240));
    assert!(pack.contains("ui/result/sp_e.bmp"));
    assert!(!pack.contains("ui/result/end16.bmp"));
}

/// The pack says what it was converted with, so the launcher can tell a pack
/// from before a script changed: RE2's own revision and fingerprint, not
/// RE1's.
#[test]
fn the_manifest_carries_the_converters_revision_and_fingerprint() {
    let manifest = base_manifest(packed_source_hash());
    assert_eq!(manifest.convert_version, Some(CONVERT_VERSION));
    let hash = packed_source_hash();
    assert_eq!(manifest.source_hash.as_deref(), Some(hash.as_str()));
    assert_eq!(hash, packed_source_hash());
    assert_eq!(hash.len(), 16);
    assert!(hash.chars().all(|ch| ch.is_ascii_hexdigit()));
    assert_ne!(hash, crate::convert::packed_source_hash());
    assert_eq!(hash, source_hash(SCRIPTS));
    // A script's text and its entry are the fingerprint's; its checkout's
    // line endings are not.
    let of = |entry: &str, source: &str| source_hash(&[SCRIPTS[0], (entry, source)]);
    let one = of("ui/a.lua", "return 1\nend\n");
    assert_ne!(one, of("ui/a.lua", "return 2\nend\n"));
    assert_ne!(one, of("ui/b.lua", "return 1\nend\n"));
    assert_ne!(one, source_hash(&[SCRIPTS[0]]));
    assert_eq!(one, of("ui/a.lua", "return 1\r\nend\r\n"));
    // A lone carriage return ends a Lua line, so it is the text's own.
    assert_ne!(one, of("ui/a.lua", "return 1\rend\n"));
    assert_eq!(Game::Re2.packed(), (CONVERT_VERSION, hash));
    let parsed = manifest::Manifest::parse(&manifest.render()).unwrap();
    assert_eq!(parsed.convert_version, manifest.convert_version);
    assert_eq!(parsed.source_hash, manifest.source_hash);
}

/// Every file checked in under `games/re2` is one the pack takes and the
/// fingerprint covers: a script nobody listed would neither be packed nor
/// make an older pack stale.
#[test]
fn every_checked_in_file_is_packed_and_fingerprinted() {
    fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, found);
            } else {
                found.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("games/re2");
    let mut found = Vec::new();
    walk(&root, &mut found);
    assert!(found.len() > SCRIPTS.len());
    let language = root.join("language/en-US.txt");
    for path in found {
        let source = fs::read_to_string(&path).unwrap();
        if path == language {
            assert_eq!(source, text::SHARED);
            continue;
        }
        // A script's entry is its path under the folder.
        let entry = path
            .strip_prefix(&root)
            .unwrap()
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        let listed = SCRIPTS.iter().find(|(listed, _)| *listed == entry);
        assert_eq!(
            listed.map(|(_, source)| *source),
            Some(source.as_str()),
            "{entry}"
        );
    }
    let mut entries: Vec<&str> = SCRIPTS.iter().map(|(entry, _)| *entry).collect();
    entries.sort_unstable();
    entries.dedup();
    assert_eq!(entries.len(), SCRIPTS.len(), "an entry is listed twice");
}

/// A folder laid out as `games/re2` stands in for the built-in copies: the
/// checkout's own folder is what this build embeds, an edit there is what
/// the fingerprint and the pack take, and a file this build doesn't list, or
/// one missing, is an error rather than a pack that isn't what it says.
#[test]
fn a_sources_folder_stands_in_for_the_built_in_scripts() {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("games/re2");
    let built_in = Sources::embedded();
    assert_eq!(
        Sources::from_dir(&checkout).unwrap().hash(),
        built_in.hash()
    );

    let dir = TempDir::new("re2-sources");
    let root = dir.path.join("re2");
    copy_sources(&root);
    let (entry, source) = SCRIPTS[1];
    write(
        &root.join(entry),
        format!("{source}\n-- edited\n").as_bytes(),
    );
    let edited = Sources::from_dir(&root).unwrap();
    assert_ne!(edited.hash(), built_in.hash());
    let packed = edited
        .scripts
        .iter()
        .find(|(listed, _)| *listed == entry)
        .unwrap();
    assert!(packed.1.ends_with("-- edited\n"));
    write(&root.join(LANGUAGE_ENTRY), b"EXTRA = \"x\"\n");
    let language = Sources::from_dir(&root).unwrap();
    assert_eq!(language.language, "EXTRA = \"x\"\n");
    assert_ne!(language.hash(), edited.hash());

    write(&root.join("lib/new.lua"), b"return {}\n");
    let error = format!("{:#}", Sources::from_dir(&root).err().unwrap());
    assert!(
        error.contains("lib/new.lua is not a file this build packs"),
        "{error}"
    );
    fs::remove_file(root.join("lib/new.lua")).unwrap();
    fs::remove_file(root.join(entry)).unwrap();
    let error = format!("{:#}", Sources::from_dir(&root).err().unwrap());
    assert!(error.contains(&format!("no {entry}")), "{error}");
}

/// A copy of the checkout's `games/re2` under `to`.
fn copy_sources(to: &Path) {
    fn copy(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let path = entry.unwrap().path();
            let dest = to.join(path.file_name().unwrap());
            if path.is_dir() {
                copy(&path, &dest);
            } else {
                fs::copy(&path, &dest).unwrap();
            }
        }
    }
    copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("games/re2"), to);
}

/// A pack converted without the checked-in files holds none of them and
/// stands for no script, and given a sources folder it reads entry for entry
/// as the pack a conversion of that folder's files writes, with the files as
/// they are each time it is opened.
#[test]
fn a_pack_without_the_checked_in_files_takes_them_from_a_sources_folder() {
    let root = TempDir::new("bare");
    make_install(&root.path);
    let packs = TempDir::new("bare-packs");
    let convert = |name: &str, checked_in: Option<&Sources>| {
        let out = packs.path.join(name);
        let mut progress = Progress::new("test", 1);
        convert_with(&root.path, &out, 0, false, &mut progress, checked_in).unwrap();
        out
    };
    // Not `Pack::open`, which would layer the folder of a developer's
    // environment first.
    let open = |path: &Path| Pack::from_bytes(fs::read(path).unwrap()).unwrap();
    let dir = TempDir::new("bare-sources");
    copy_sources(&dir.path);
    let (entry, source) = SCRIPTS[1];
    write(
        &dir.path.join(entry),
        format!("{source}\n-- edited\n").as_bytes(),
    );
    let language = format!("{}UI_EXTRA = \"x\"\n", text::SHARED);
    write(&dir.path.join(LANGUAGE_ENTRY), language.as_bytes());

    let bare_path = convert("bare.akpak", None);
    let bare = open(&bare_path);
    for &(entry, _) in SCRIPTS {
        assert!(!bare.contains(entry), "{entry}");
    }
    let rest = String::from_utf8(read(&bare, LANGUAGE_ENTRY)).unwrap();
    assert!(!rest.contains("UI_EXTRA") && rest.contains("ROOM_100_NAME_SAVE"));
    let manifest = bare.manifest().unwrap();
    assert_eq!(manifest.convert_version, Some(CONVERT_VERSION));
    assert_eq!(manifest.source_hash, Some(bare_source_hash()));
    // No build without the switch calls it current, whatever its scripts.
    let edited = Sources::from_dir(&dir.path).unwrap();
    assert_ne!(bare_source_hash(), Sources::embedded().hash());
    assert_ne!(bare_source_hash(), edited.hash());
    // Nor does it depend on a script: converted again, it is the same file.
    assert_eq!(
        fs::read(&bare_path).unwrap(),
        fs::read(convert("again.akpak", None)).unwrap()
    );

    let full = open(&convert("full.akpak", Some(&edited)));
    let layered = |dir: &Path| {
        let mut pack = open(&bare_path);
        layer_sources_from(&mut pack, dir).map(|()| pack)
    };
    let pack = layered(&dir.path).unwrap();
    assert_eq!(
        pack.paths().collect::<Vec<_>>(),
        full.paths().collect::<Vec<_>>()
    );
    for path in full.paths().filter(|path| *path != manifest::ENTRY) {
        assert_eq!(read(&pack, path), read(&full, path), "{path}");
    }
    assert!(read(&pack, entry).ends_with(b"-- edited\n"));
    assert!(read(&pack, LANGUAGE_ENTRY).starts_with(language.as_bytes()));
    // The manifest alone says which of the two it is.
    let mut expected = full.manifest().unwrap().clone();
    assert_eq!(expected.source_hash, Some(edited.hash()));
    expected.source_hash = Some(bare_source_hash());
    assert_eq!(pack.manifest(), Some(&expected));

    // The files as they are now, each time.
    write(&dir.path.join(entry), b"return 1\n");
    assert_eq!(read(&layered(&dir.path).unwrap(), entry), b"return 1\n");
    // The list of files is the build's.
    write(&dir.path.join("lib/new.lua"), b"return {}\n");
    let error = format!("{:#}", layered(&dir.path).err().unwrap());
    assert!(
        error.contains("lib/new.lua is not a file this build packs"),
        "{error}"
    );

    fs::remove_file(dir.path.join("lib/new.lua")).unwrap();
    // The language file is held to what a conversion accepts: a line of the
    // folder's that the converter writes too is refused.
    let twice = rest.lines().next().unwrap();
    write(
        &dir.path.join(LANGUAGE_ENTRY),
        format!("{}{twice}\n", text::SHARED).as_bytes(),
    );
    let error = format!("{:#}", layered(&dir.path).err().unwrap());
    assert!(error.contains("invalid RE2 language file"), "{error}");
    write(&dir.path.join(LANGUAGE_ENTRY), text::SHARED.as_bytes());
    layered(&dir.path).unwrap();

    // A pack with its own scripts is left as it is, as is a pack without
    // them that another converter wrote.
    let mut whole = open(&packs.path.join("full.akpak"));
    layer_sources_from(&mut whole, &dir.path).unwrap();
    assert_eq!(read(&whole, entry), read(&full, entry));
    let mut other = open(&bare_path);
    let mut manifest = other.manifest().unwrap().clone();
    manifest.source_hash = Some("0123456789abcdef".to_owned());
    other
        .set_files(vec![(
            manifest::ENTRY.to_owned(),
            manifest.render().into_bytes(),
        )])
        .unwrap();
    layer_sources_from(&mut other, &dir.path).unwrap();
    assert!(!other.contains(entry));

    // Lua of the pack's own, by its name or by the manifest's list of
    // hooks, fails the open: the scripts played are the folder's alone.
    let mut hooked = open(&bare_path);
    hooked
        .set_files(vec![("lua/hook.lua".to_owned(), b"return {}".to_vec())])
        .unwrap();
    let error = format!(
        "{:#}",
        layer_sources_from(&mut hooked, &dir.path).err().unwrap()
    );
    assert!(error.contains("Lua of its own (lua/hook.lua)"), "{error}");
    let mut listed = open(&bare_path);
    let mut manifest = listed.manifest().unwrap().clone();
    manifest.lua = vec!["hook/start.txt".to_owned()];
    listed
        .set_files(vec![
            (manifest::ENTRY.to_owned(), manifest.render().into_bytes()),
            ("hook/start.txt".to_owned(), b"return {}".to_vec()),
        ])
        .unwrap();
    let error = format!(
        "{:#}",
        layer_sources_from(&mut listed, &dir.path).err().unwrap()
    );
    assert!(error.contains("lists Lua hooks"), "{error}");
}

#[test]
fn an_unreadable_exe_in_the_data_directory_does_not_hide_the_one_above_it() {
    let root = TempDir::new("exe-fallback");
    let data = root.path.join("data");
    write(&data.join("bio2.exe"), b"not the game");
    write(&root.path.join("bio2 1.10.exe"), b"nor this");
    let mut warnings = Vec::new();
    assert!(find_exe_text(&root.path, &data, &mut warnings).is_none());
    // Both copies were tried, the data directory's first.
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].contains("bio2.exe"), "{warnings:?}");
    assert!(warnings[1].contains("bio2 1.10.exe"), "{warnings:?}");

    // With a readable copy above the data directory, the unreadable one is passed over.
    write(&root.path.join("bio2 1.10.exe"), &exe::readable_image());
    let mut warnings = Vec::new();
    let text = find_exe_text(&root.path, &data, &mut warnings).expect("the copy above data");
    assert_eq!(text.names[1], [0x27, 0x4A, 0x45, 0x42, 0x41, 0xF7]);
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A mask is drawn over the background it is cut from: the converted page has
/// each level as the background has it, and only black is clear.
#[test]
fn a_mask_pages_levels_are_its_backgrounds() {
    let mut tim = vec![0x10, 0, 0, 0, 9, 0, 0, 0];
    let mut block = |header: [u16; 4], data: &[u8]| {
        tim.extend_from_slice(&(12 + data.len() as u32).to_le_bytes());
        tim.extend(header.iter().flat_map(|word| word.to_le_bytes()));
        tim.extend_from_slice(data);
    };
    // Entry `n` is grey of level `n`.
    let greys: Vec<u8> = (0..256u16)
        .flat_map(|entry| ((entry & 31) * 0x421).to_le_bytes())
        .collect();
    block([0, 480, 256, 1], &greys);
    block([0, 0, 16, 1], &(0..32).collect::<Vec<u8>>());

    let page = bmp::decode_mask(&mask_bmp(&tim).unwrap()).unwrap();

    assert_eq!((page.width, page.height), (32, 1));
    for (level, texel) in (0..32u8).zip(page.rgba.as_chunks::<4>().0) {
        let value = level << 3 | level >> 2;
        let alpha = if level == 0 { 0 } else { 255 };
        assert_eq!(*texel, [value, value, value, alpha], "level {level}");
    }
}
