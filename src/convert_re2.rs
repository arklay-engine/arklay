//! `pack convert game` for Resident Evil 2 (the PC release, `bio2 1.10`).
//!
//! The install is split into two disc trees, `Pl0` (Leon) and `Pl1`
//! (Claire), and a shared `Common` tree. Everything lands in one pack with
//! the RE1 pack's folder conventions; `<s>` below is the scenario disc, `0`
//! for `Pl0` and `1` for `Pl1`. Where both discs ship a file, both copies
//! are written: identical bytes share one blob in the pack.
//!
//! | source | entry |
//! |---|---|
//! | `Pl{0,1}/Rdt/ROOM####.RDT`, its masks' depths with `Common/bin/osp.bin`'s added (`convert_re2/osp.rs`) | `room/<id>/room.xml` |
//! | ADT streams in `Common/bin/roomcut.bin` | `room/<id>/cut/<nn>.bmp`, `room/<id>/mask/<nn>.bmp` |
//! | `Common/bin/rc2000_.adt`, `rc2168_.adt` | `room/<id>/scroll/<nn>.bmp` |
//! | `Common/Data/st{0,1,2}_jp.tim`, `itemall.bin`, `itembox.tim` (TIM `k`) | `ui/status/<stem>_<k>.tim` |
//! | ADT streams in `Common/bin/itemdata.bin` | `ui/status/check_<id:02x>.tim` |
//! | `Common/file/map<nn>.adt` (TIM `k`) | `ui/status/map<nn>_<k>.tim` |
//! | `Common/file/file<nn>u.bin` (chunk `k`, an ADT stream holding a TIM) | `ui/status/file<nn>_<k>.tim` |
//! | `Common/Data/st_file.ts` | `ui/status/st_file.ts` |
//! | `Common/Data/type00.adt` | `ui/type00.bmp` |
//! | `Common/Data/Title_bg.adt` | `ui/title/title_bg.bmp` |
//! | `Common/Data/gw2.adt` | `ui/title/warning.bmp` |
//! | `Common/Data/tmoji.bin` (TIM `k`) | `ui/title/tmoji_<k>.tim` |
//! | `Common/Data/Title_o.adt`, `Title_o2.adt` | `ui/title/title_o.bmp`, `ui/title/title_o2.bmp` |
//! | `Common/Data/open0<n>.adt` (TIM `k`), `open1<n>.adt` | `ui/prologue/open0<n>_<k>.tim`, `ui/prologue/open1<n>.bmp` |
//! | `Common/Data/end00.adt` (TIM `k`), `end1<n>.adt`, `sp_e.adt` | `ui/result/end00_<k>.tim`, `ui/result/end1<n>.bmp`, `ui/result/sp_e.bmp` |
//! | `Common/Data/room.adt`, `color2.adt` | `ui/option/room.bmp`, `ui/option/color2.bmp` |
//! | `Common/Data/parts.tim`, `moji1.tim` | `ui/option/parts.tim`, `ui/option/moji1.tim` |
//! | `Common/Data/spy_logo.tim`, `tofulogo.tim` | `ui/title/spy_logo.tim`, `ui/title/tofulogo.tim` |
//! | `Common/Data/EXTITLE.adt`, `EXTITLE1.adt` (an ADT stream holding a TIM) | `ui/title/extitle.bmp`, `ui/title/extitle1.tim` |
//! | `Common/Data/SELECT_B.adt`, `Select_i.tim`, `SELECT_W.TIM` | `ui/exbattle/select_b.bmp`, `ui/exbattle/select_i.tim`, `ui/exbattle/select_w.tim` |
//! | `Common/Data/OPEN07a.tim`, `OPEN07b.tim` | `ui/exbattle/open07a.tim`, `ui/exbattle/open07b.tim` |
//! | `Common/Data/RESULT.adt`, `RES_MOJI.TIM` | `ui/exbattle/result.bmp`, `ui/exbattle/res_moji.tim` |
//! | `Common/Data/Clear1.adt`, `Clear2.adt`, `Stg.tim` | `ui/exbattle/clear1.bmp`, `ui/exbattle/clear2.bmp`, `ui/exbattle/stg.tim` |
//! | `Gallery/TITLE<n>.dat`, `Moji.dat` (each a TIM) | `ui/gallery/title<n>.tim`, `ui/gallery/moji.tim` |
//! | `Gallery/ROUGH<nn>.dat`, `ILLUST<nn>.dat`, `LEFT01.dat`, `LEFT02.dat`, `GNUM2.dat`, `movie64.dat` (each a TIM) | `ui/gallery/<stem>.tim` |
//! | `Common/Data/font0.tim`, `font1.tim` | `font/00.bmp`, `font/00.xml` (moved onto the Western cells, `convert_re2/font.rs`) |
//! | `bio2 1.10.exe`'s English tables, rooms' RDT text, CR's `exe/sys.tex` | `language/en-US.txt` (`convert_re2/exe.rs`, `text.rs`) |
//! | `bio2 1.10.exe`'s computer strings (0x533AD0 and on) | `ui/computer/rc200.txt` |
//! | `Pl0/Rdt/ROOM2000.RDT` object slot 0's TIM (else `Pl1`'s `ROOM2001.RDT`) | `ui/computer/rc200.tim` |
//! | `Pl0/emd0`, `Pl1/emd1` `EM<s><id>.EMD` | `enemy/<id>/enemy_<s>.emd` |
//! | `Pl0/emd0`, `Pl1/emd1` `EM<s><id>.TIM` | `enemy/<id>/enemy_<s>.bmp`, `enemy_<s>_clut_<nn>.bmp` |
//! | `Pl{0,1}/PLD/PL<id>.PLD` | `player/<id>/model_<s>.pld` |
//! | `Pl{0,1}/PLD/PL<id>CH.PLD` | `player/<id>/model_ch_<s>.pld` |
//! | `Pl{0,1}/PLD/PL<id>W<nn>.PLW` | `player/<id>/weapon/<nn>_<s>.plw` |
//! | `Pl{0,1}/Voice/stageN/vNNN.sap` | `voice/<s>/<NN>_<id>.wav` |
//! | `Common/Sound/BGM/{main,sub}<nn>[_<k>].sap` | `bgm/<track:03x>.wav` |
//! | `Common/Sound/{door,arms,room,enemy,core}/*.sap` | `sound/<kind>/<id>/<slot:02x>.wav` |
//! | `Common/Sound/{arms,enemy,core}/*.EDH` | `sound/<kind>/<id>/bank.edh` |
//! | RDT sections 0 and 1 (sound table, VAB header) | `room/<id>/sound.edh` |
//! | `Common/DOOR/DOOR<nn>.DO2` | `door/<nn>.do2` |
//! | `ROOM<id>.RDT`, `EM<s><id>.TIM` and `Common/Sound/BGM/{MAIN,SUB_}<nn>.BGM`, as they are | `heap/<id>.rdt`, `heap/em<s><id>.tim`, `heap/{main,sub_}<nn>.bgm`: what the original loads into `Work_buffer` ([`crate::heap2`]) |
//! | `Zmovie`, `Pl{0,1}/Zmovie` `*.bin` | `movie/<stem>.mpg` |
//! | `Pl0/PLD/PDEMO0n.DAT`, `Pl1/PLD/PDEMO1n.DAT` | `demo/<nn>.dat` |
//!
//! Every name is matched case-insensitively (the retail tree mixes
//! `em010.emd` with `EM012.EMD`, `Pl0/VOICE` with `Pl1/Voice`) and every
//! entry name is lower case. Room ids are the four characters after `ROOM`:
//! `<stage><room:02x><disc>`, where the stage is `1`-`7` or one of the letter
//! stages `A`-`G`, whose backgrounds are stage 1-7's groups by letter order.
//!
//! A room is converted into its folder's `room.xml` from what [`crate::rdt2`]
//! reads of the RDT; one the XML cannot carry exactly stays a raw
//! `room.rdt`, which the engine still loads. An enemy texture is written as
//! an indexed BMP page plus a palette swatch per further CLUT row
//! ([`emd2::texture_bmps`]). Music tracks are numbered as RE1's are
//! ([`bgm_track`]). Sound banks are split into one WAV per slot, named as
//! [`crate::se2`] describes. Each room's English name comes from Classic REbirth's
//! debug room table in the install's `ddraw.dll` ([`room_names`]), and the
//! status screen's English labels and the save screen's English
//! background from the 7z archive in the same DLL ([`sevenz`]).
//!
//! The six `Pdemo**p.dat` files are deliberately not packed: they are
//! alternate takes of the six reels (three byte-identical, three differing
//! only in their recorded inputs) that the executable's single demo path
//! template, `pl0\pld\pdemo00.dat` with its digits patched from the demo
//! index, can never name.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};

use crate::convert::{finish_pack, parallel_map, read_dir_sorted};
use crate::format::{self, Dialect};
use crate::manifest;
use crate::mask::MaskTable;
use crate::pack::PackWriter;
use crate::progress::Progress;
use crate::state::RoomId;
use crate::{adt, bmp, emd2, rdt2, sap, se2, sevenz, tim};

/// The pack id of a converted RE2 install.
pub const BASE_PACK_ID: &str = "re2";

/// How deep under the conversion root the data directory may sit.
const MAX_DEPTH: usize = 3;

/// Camera cuts a room's `roomcut.bin` pointer group holds.
const CUTS_PER_ROOM: usize = 16;

/// Room slots per stage in the `roomcut.bin` pointer table.
const ROOMS_PER_STAGE: usize = 32;

/// Classic REbirth's debug room-name table in `ddraw.dll`: 30 slots per
/// stage for stages 1-7, each a 24-byte record of a flag word, a 32-bit
/// value and a space-padded, NUL-terminated 17-character name; an unused
/// slot is all zeros.
const NAME_STAGES: usize = 7;
const NAME_SLOTS_PER_STAGE: usize = 30;
const NAME_RECORD: usize = 24;
const NAME_OFFSET: usize = 6;
/// The table's first record's name (room 100), which locates the table.
const FIRST_ROOM_NAME: &[u8] = b"BACKSTREET A     \0";

/// Phases [`convert`] reports: scan, room, cut, enemy, player, voice, bgm,
/// sound, door, movie, demo, manifest, compress, write.
const PHASES: u64 = 14;

/// The child of `dir` named `name`, matched case-insensitively.
fn child(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.exists() {
        return Some(direct);
    }
    fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
        entry
            .file_name()
            .to_str()
            .is_some_and(|found| found.eq_ignore_ascii_case(name))
            .then(|| entry.path())
    })
}

/// The child reached by following `names` from `dir`, case-insensitively.
fn path_of(dir: &Path, names: &[&str]) -> Option<PathBuf> {
    names
        .iter()
        .try_fold(dir.to_path_buf(), |dir, name| child(&dir, name))
}

/// Whether `dir` is an RE2 data directory: it holds `Pl0/Rdt`.
fn is_data_dir(dir: &Path) -> bool {
    path_of(dir, &["Pl0", "Rdt"]).is_some_and(|rdt| rdt.is_dir())
}

/// The RE2 data directory at or under `root` (breadth-first, at most
/// three levels down), if there is one.
pub fn find_data_dir(root: &Path) -> Option<PathBuf> {
    let mut queue = std::collections::VecDeque::from([(root.to_path_buf(), 0usize)]);
    while let Some((dir, depth)) = queue.pop_front() {
        if is_data_dir(&dir) {
            return Some(dir);
        }
        if depth >= MAX_DEPTH {
            continue;
        }
        // An unreadable directory is skipped rather than ending the search.
        let Ok(entries) = read_dir_sorted(&dir) else {
            continue;
        };
        for entry in entries {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                queue.push_back((entry.path(), depth + 1));
            }
        }
    }
    None
}

/// The files of `dir` (case-insensitive path), sorted by name; empty when
/// the directory is missing.
fn files_in(dir: Option<PathBuf>) -> Result<Vec<PathBuf>> {
    let Some(dir) = dir.filter(|dir| dir.is_dir()) else {
        return Ok(Vec::new());
    };
    Ok(read_dir_sorted(&dir)?
        .into_iter()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .collect())
}

/// The upper-case stem and extension of a file name.
fn upper_parts(path: &Path) -> Option<(String, String)> {
    let name = path.file_name()?.to_str()?.to_ascii_uppercase();
    let (stem, extension) = name.rsplit_once('.')?;
    Some((stem.to_owned(), extension.to_owned()))
}

/// Two ASCII hex digits as a byte. Stricter than `u8::from_str_radix`,
/// which also takes a leading `+`.
fn hex_byte(digits: &str) -> Option<u8> {
    (digits.len() == 2 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| u8::from_str_radix(digits, 16).ok())
        .flatten()
}

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).with_context(|| format!("failed to read {}", path.display()))
}

/// A room id parsed from `ROOM<id>.RDT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Re2Room {
    /// The stage character, upper case: `1`-`7` or `A`-`G`.
    pub stage: char,
    /// The room within the stage.
    pub room: u8,
    /// The disc digit.
    pub disc: u8,
}

impl Re2Room {
    /// Parse the four characters after `ROOM` (e.g. `100A` is not a room,
    /// `1000` and `G010` are).
    pub fn parse(id: &str) -> Option<Self> {
        let id = id.to_ascii_uppercase();
        let bytes = id.as_bytes();
        if bytes.len() != 4 || !id.is_ascii() {
            return None;
        }
        let stage = bytes[0] as char;
        if !matches!(stage, '1'..='7' | 'A'..='G') {
            return None;
        }
        let room = hex_byte(&id[1..3])?;
        let disc = (bytes[3] as char).to_digit(10)? as u8;
        Some(Self { stage, room, disc })
    }

    /// The zero-based stage group in `roomcut.bin`: stages `1`-`7` are 0-6
    /// and the letter stages `A`-`G` share them by letter order.
    pub fn stage_group(self) -> usize {
        match self.stage {
            '1'..='7' => self.stage as usize - '1' as usize,
            _ => self.stage as usize - 'A' as usize,
        }
    }

    /// The pack folder id, e.g. `1000` or `g010`.
    pub fn folder(self) -> String {
        format!(
            "{}{:02x}{}",
            self.stage.to_ascii_lowercase(),
            self.room,
            self.disc
        )
    }

    /// The byte offset of the room's 16 cut pointers in `roomcut.bin`, as
    /// the executable's `bg_load` computes it. Each stage has 32 room slots;
    /// a room number of `0x20` or more would read the next stage's pointers
    /// (see [`Re2Room::has_pointer_slot`]).
    pub fn pointer_offset(self) -> usize {
        (self.room as usize + ROOMS_PER_STAGE * self.stage_group()) << 6
    }

    /// Whether the room number fits its stage's 32 pointer slots (retail
    /// rooms stop at `0x1D`).
    pub fn has_pointer_slot(self) -> bool {
        usize::from(self.room) < ROOMS_PER_STAGE
    }
}

/// One room to pack.
struct Room {
    id: Re2Room,
    bytes: Vec<u8>,
}

/// The discovered install.
struct Layout {
    data: PathBuf,
    /// `Pl0` and `Pl1`, either may be missing (a single-disc install).
    discs: [Option<PathBuf>; 2],
    common: Option<PathBuf>,
}

impl Layout {
    fn discover(root: &Path) -> Result<Self> {
        let Some(data) = find_data_dir(root) else {
            bail!(
                "no RE2 data directory (one holding Pl0/Rdt) within {MAX_DEPTH} levels of {}",
                root.display()
            );
        };
        Ok(Self {
            discs: [child(&data, "Pl0"), child(&data, "Pl1")],
            common: child(&data, "Common"),
            data,
        })
    }

    fn disc(&self, disc: usize, names: &[&str]) -> Option<PathBuf> {
        path_of(self.discs[disc].as_ref()?, names)
    }

    fn common(&self, names: &[&str]) -> Option<PathBuf> {
        path_of(self.common.as_ref()?, names)
    }
}

/// Category counters for the verbose summary.
#[derive(Default)]
struct Tally {
    entries: BTreeMap<&'static str, (usize, usize)>,
    notes: Vec<String>,
}

impl Tally {
    fn note(&mut self, line: String) {
        self.notes.push(line);
    }

    fn add(
        &mut self,
        writer: &mut PackWriter,
        category: &'static str,
        entry: &str,
        data: Vec<u8>,
    ) -> Result<()> {
        self.add_shared(writer, category, entry, Arc::new(data))
    }

    /// Add an entry whose bytes other entries share (see
    /// [`PackWriter::add_shared`]).
    fn add_shared(
        &mut self,
        writer: &mut PackWriter,
        category: &'static str,
        entry: &str,
        data: Arc<Vec<u8>>,
    ) -> Result<()> {
        let counter = self.entries.entry(category).or_default();
        counter.0 += 1;
        counter.1 += data.len();
        writer
            .add_shared(entry, data)
            .with_context(|| format!("failed to add {entry}"))
    }

    fn summary(&self) -> Vec<u8> {
        let mut out = String::new();
        for (category, (count, bytes)) in &self.entries {
            out.push_str(&format!("{category}: {count} entries, {bytes} bytes\n"));
        }
        for note in &self.notes {
            out.push_str(note);
            out.push('\n');
        }
        out.into_bytes()
    }
}

/// The English room names in Classic REbirth's `ddraw.dll` beside the
/// install, keyed by ([`Re2Room::stage_group`], room); empty, with a
/// warning, when there is no DLL or it holds no table this reader knows.
fn find_room_names(
    dll: Option<&(PathBuf, Vec<u8>)>,
    warnings: &mut Vec<String>,
) -> BTreeMap<(usize, u8), String> {
    let names = dll.and_then(|(_, bytes)| room_names(bytes));
    names.unwrap_or_else(|| {
        warnings.push(match dll {
            Some((dll, _)) => format!("{}: no room-name table; rooms are unnamed", dll.display()),
            None => "no Classic REbirth ddraw.dll; rooms are unnamed".to_owned(),
        });
        BTreeMap::new()
    })
}

/// Classic REbirth's `ddraw.dll` beside the install, read: it sits beside the
/// executable, at or above the data directory.
fn find_ddraw(root: &Path, data: &Path) -> Option<(PathBuf, Vec<u8>)> {
    let dll = data
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .find_map(|dir| child(dir, "ddraw.dll"))?;
    let bytes = fs::read(&dll).ok()?;
    Some((dll, bytes))
}

/// The executable's names for the game's own program, which sits beside the
/// data directory or above it.
const EXE_NAMES: [&str; 2] = ["bio2 1.10.exe", "bio2.exe"];

/// The English strings of the install's executable ([`exe::ExeText`]), or a
/// warning when there is none to read. Every candidate is tried in turn, so an
/// unreadable copy (another build kept in the data directory, say) doesn't hide
/// the real one above it.
fn find_exe_text(root: &Path, data: &Path, warnings: &mut Vec<String>) -> Option<exe::ExeText> {
    let candidates: Vec<PathBuf> = data
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .flat_map(|dir| EXE_NAMES.iter().filter_map(move |name| child(dir, name)))
        .collect();
    if candidates.is_empty() {
        warnings.push(
            "no bio2 1.10.exe: the pack has no item names, descriptions or system messages"
                .to_string(),
        );
        return None;
    }
    let mut errors = Vec::new();
    for path in candidates {
        match fs::read(&path)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| exe::ExeText::read(&bytes))
        {
            Ok(text) => {
                if let Some(error) = &text.checked_error {
                    warnings.push(format!(
                        "{}: no second names for the items CHECK names: {error}",
                        path.display()
                    ));
                }
                if let Some(error) = &text.choice_error {
                    warnings.push(format!(
                        "{}: no choices for the rooms' questions: {error}",
                        path.display()
                    ));
                }
                return Some(text);
            }
            Err(error) => errors.push(format!(
                "{}: no item names or system messages: {error:#}",
                path.display()
            )),
        }
    }
    warnings.extend(errors);
    None
}

/// The room names in Classic REbirth's debug room table in `dll`, keyed by
/// (zero-based stage, room), trailing spaces trimmed; `None` when no copy of
/// the first name starts a table laid out as expected.
pub fn room_names(dll: &[u8]) -> Option<BTreeMap<(usize, u8), String>> {
    dll.windows(FIRST_ROOM_NAME.len())
        .enumerate()
        .filter(|(_, window)| *window == FIRST_ROOM_NAME)
        .find_map(|(at, _)| name_table(dll, at.checked_sub(NAME_OFFSET)?))
}

/// The room-name table starting at `start` in `dll`, if every record there
/// is empty or a name; a blank name is left out.
fn name_table(dll: &[u8], start: usize) -> Option<BTreeMap<(usize, u8), String>> {
    let table = dll.get(start..start + NAME_STAGES * NAME_SLOTS_PER_STAGE * NAME_RECORD)?;
    let mut names = BTreeMap::new();
    for (slot, record) in table.as_chunks::<NAME_RECORD>().0.iter().enumerate() {
        let name = &record[NAME_OFFSET..];
        if name.iter().all(|&byte| byte == 0) {
            continue;
        }
        let (&nul, text) = name.split_last()?;
        if nul != 0 || !text.iter().all(|byte| (b' '..=b'~').contains(byte)) {
            return None;
        }
        let text = std::str::from_utf8(text).ok()?.trim_end();
        if text.is_empty() {
            continue;
        }
        let room = u8::try_from(slot % NAME_SLOTS_PER_STAGE).ok()?;
        names.insert((slot / NAME_SLOTS_PER_STAGE, room), text.to_owned());
    }
    Some(names)
}

/// Convert the RE2 install at or under `root` into the pack `out`: with
/// [`SOURCES_ENV`] set, a pack without the checked-in files, which
/// [`layer_sources`] takes from that folder each time the pack is opened.
pub(crate) fn convert(
    root: &Path,
    out: &Path,
    jobs: usize,
    verbose: bool,
    progress: &mut Progress,
) -> Result<()> {
    let checked_in = sources_dir().is_none().then(Sources::embedded);
    convert_with(root, out, jobs, verbose, progress, checked_in.as_ref())
}

/// [`convert`] with the checked-in files to pack, or `None` for a pack
/// without them.
fn convert_with(
    root: &Path,
    out: &Path,
    jobs: usize,
    verbose: bool,
    progress: &mut Progress,
    checked_in: Option<&Sources>,
) -> Result<()> {
    progress.set_phases(PHASES);
    progress.begin("scan", 1);
    let layout = Layout::discover(root)?;
    let mut warnings = Vec::new();
    for (disc, path) in layout.discs.iter().enumerate() {
        if path.is_none() {
            warnings.push(format!(
                "no Pl{disc} directory under {}",
                layout.data.display()
            ));
        }
    }
    if layout.common.is_none() {
        warnings.push(format!(
            "no Common directory under {}",
            layout.data.display()
        ));
    }
    let rooms = scan_rooms(&layout, &mut warnings)?;
    let ddraw = find_ddraw(root, &layout.data);
    let names = find_room_names(ddraw.as_ref(), &mut warnings);
    let exe = find_exe_text(root, &layout.data, &mut warnings);
    progress.advance("scan");
    progress.end_phase();

    let mut writer = PackWriter::new();
    let mut tally = Tally::default();

    progress.begin("room", rooms.len() as u64);
    let room_banks: std::collections::HashSet<String> =
        files_in(layout.common(&["Sound", "room"]))?
            .iter()
            .filter_map(|path| upper_parts(path))
            .filter(|(_, extension)| extension == "SAP")
            .map(|(stem, _)| stem.to_ascii_lowercase())
            .collect();
    let common_bin = files_in(layout.common(&["bin"]))?;
    let read_bin = |name: &str| {
        let mut files = common_bin.iter();
        let path = files.find(|path| upper_parts(path).is_some_and(|(stem, _)| stem == name));
        path.map(|path| read(path)).transpose()
    };
    let effect_pages = read_bin("ESPDAT2")?;
    if effect_pages.is_none() && layout.common.is_some() {
        warnings.push("no Common/bin/espdat2.bin; effects draw from the RDTs' TIMs".into());
    }
    let mask_offsets = read_bin("OSP")?;
    if mask_offsets.is_none() && layout.common.is_some() {
        warnings.push("no Common/bin/osp.bin; the masks keep the RDTs' depths".into());
    }
    for room in &rooms {
        let folder = room.id.folder();
        let id = RoomId::parse(&folder)?;
        let strings = names
            .get(&(room.id.stage_group(), room.id.room))
            .map(|name| vec![("en-US".to_owned(), "name".to_owned(), name.clone())])
            .unwrap_or_default();
        let unnamed = if strings.is_empty() {
            ""
        } else {
            " without its name"
        };
        // A room the XML cannot carry exactly stays a raw RDT, which the
        // engine still loads, without the name only a `room.xml` carries.
        let rdt_entry = format!("{}/{}", id.rdt_dir(), crate::room::RDT_FILE);
        let rdt = match &mask_offsets {
            Some(osp) if room.id.has_pointer_slot() => Cow::Owned(osp::with_offsets(
                &room.bytes,
                osp,
                room.id.pointer_offset() >> 6,
            )),
            _ => Cow::Borrowed(&room.bytes),
        };
        let files = crate::room::convert_rdt2(&rdt, id, strings).unwrap_or_else(|error| {
            warnings.push(format!("{rdt_entry}: kept as an RDT{unnamed}: {error:#}"));
            vec![(rdt_entry.clone(), rdt.to_vec())]
        });
        for (entry, data) in files {
            tally.add(&mut writer, "room", &entry, data)?;
        }
        // The bytes the original loads into `Work_buffer` (`crate::heap2`).
        tally.add(
            &mut writer,
            "heap",
            &crate::heap2::rdt_entry(&id.code()),
            room.bytes.clone(),
        )?;
        match crate::rdt2::effect_container(&room.bytes) {
            Ok(Some(body)) => {
                let entry = format!("room/{folder}/{}", crate::esp2::ROOM_ENTRY);
                tally.add(&mut writer, "effect", &entry, body)?;
                // The letter stages' pages follow the others'.
                let letters = if room.id.stage.is_ascii_digit() { 0 } else { 7 };
                let streams = crate::esp2::room_streams(
                    effect_pages.as_deref().unwrap_or_default(),
                    room.id.stage_group() + letters,
                    usize::from(room.id.room),
                );
                if !streams.is_empty() {
                    let entry = format!("room/{folder}/{}", crate::esp2::ROOM_PAGES_ENTRY);
                    let body = crate::esp2::pages_entry(&streams);
                    tally.add(&mut writer, "effect", &entry, body)?;
                }
            }
            Ok(None) => {}
            Err(error) => warnings.push(format!("{}: no room effects: {error:#}", id.rdt_entry())),
        }
        match crate::rdt2::sound_sections(&room.bytes)
            .and_then(|sections| sections.map(|(edt, vh)| se2::Edh::new(edt, vh)).transpose())
        {
            Ok(Some(edh)) => {
                let entry = format!("room/{folder}/{}", se2::ROOM_EDH_NAME);
                tally.add(&mut writer, "sound", &entry, edh.to_bytes())?;
                // Room 11D has sounds its script plays, and no PC bank holds
                // them: only the PlayStation's samples in its RDT do.
                if !room_banks.contains(&format!("room{}", &folder[..3]))
                    && let Ok(Some(body)) = crate::rdt2::sound_body(&room.bytes)
                {
                    let entry = format!("room/{folder}/{}", se2::ROOM_VB_NAME);
                    tally.add(&mut writer, "sound", &entry, body.to_vec())?;
                }
            }
            Ok(None) => {}
            Err(error) => warnings.push(format!(
                "{}: no room sound table: {error:#}",
                id.rdt_entry()
            )),
        }
        progress.advance(&folder);
    }
    progress.end_phase();

    copy_backgrounds(
        &layout,
        &rooms,
        &mut writer,
        &mut tally,
        &mut warnings,
        progress,
        jobs,
    )?;
    copy_enemies(&layout, &mut writer, &mut tally, &mut warnings, progress)?;
    copy_players(&layout, &mut writer, &mut tally, &mut warnings, progress)?;
    copy_voice(&layout, &mut writer, &mut tally, &mut warnings, progress)?;
    copy_bgm(&layout, &mut writer, &mut tally, &mut warnings, progress)?;
    copy_sound_banks(&layout, &mut writer, &mut tally, &mut warnings, progress)?;
    copy_shadow(&layout, &mut writer, &mut tally, &mut warnings)?;
    copy_scroll_pictures(&layout, &mut writer, &mut tally, &mut warnings)?;
    copy_status_art(
        &layout,
        ddraw.as_ref().map(|(_, bytes)| bytes.as_slice()),
        &mut writer,
        &mut tally,
        &mut warnings,
    )?;
    copy_title_art(
        &layout,
        ddraw.as_ref().map(|(_, bytes)| bytes.as_slice()),
        &mut writer,
        &mut tally,
        &mut warnings,
    )?;
    copy_prologue_art(&layout, &mut writer, &mut tally, &mut warnings)?;
    copy_result_art(&layout, &mut writer, &mut tally, &mut warnings)?;
    copy_gallery_art(&layout, &mut writer, &mut tally, &mut warnings)?;
    copy_option_art(
        &layout,
        ddraw.as_ref().map(|(_, bytes)| bytes.as_slice()),
        &mut writer,
        &mut tally,
        &mut warnings,
    )?;
    copy_core_effects(&layout, &mut writer, &mut tally, &mut warnings)?;
    copy_die_text(&layout, &mut writer, &mut tally)?;
    copy_init_table(&layout, &mut writer, &mut tally, &mut warnings)?;
    copy_doors(&layout, &mut writer, &mut tally, &mut warnings, progress)?;
    copy_movies(&layout, &mut writer, &mut tally, &mut warnings, progress)?;
    copy_demos(&layout, &mut writer, &mut tally, &mut warnings, progress)?;

    copy_text(
        checked_in,
        &rooms,
        exe.as_ref(),
        ddraw.as_ref().map(|(_, bytes)| bytes.as_slice()),
        &mut writer,
        &mut tally,
        &mut warnings,
    )?;
    copy_font(&layout, &mut writer, &mut tally, &mut warnings)?;

    progress.begin("manifest", 1);
    let source_hash = checked_in.map_or_else(bare_source_hash, Sources::hash);
    let text = base_manifest(source_hash).render().into_bytes();
    tally.add(&mut writer, "manifest", manifest::ENTRY, text)?;
    progress.advance(manifest::ENTRY);
    progress.end_phase();

    let summary = if verbose { tally.summary() } else { Vec::new() };
    finish_pack(writer, out, jobs, progress, &warnings, &summary, verbose)
}

/// The computers' console pages: object slot 0's TIM in `ROOM2000.RDT` and
/// `ROOM6130.RDT` (Claire's rooms' are the same), which `Sce_model_init`
/// uploads as texture page 0x11 for `Computer200`'s and `Computer600`'s
/// sprites.
fn copy_computer_page(
    rooms: &[Room],
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    for (number, folders, entry) in COMPUTER_PAGES {
        let page = folders.iter().find_map(|folder| {
            let room = rooms.iter().find(|room| room.id.folder() == *folder)?;
            crate::rdt2::object_texture(&room.bytes, 0)
        });
        let Some(page) = page else {
            warnings.push(format!(
                "room {number} has no console page; {entry} not written"
            ));
            continue;
        };
        ensure!(
            tim_8bpp_size(page) == Some((256, 256)),
            "room {number}'s console page isn't an 8 bpp 256 by 256 TIM"
        );
        tally.add(writer, "ui", entry, page.to_vec())?;
    }
    Ok(())
}

/// The computers' console pages in the pack, each its room's object slot 0
/// (Leon's room, or Claire's): room 200's, and room 613's, which has the
/// keyboard too.
const COMPUTER_PAGES: [(&str, [&str; 2], &str); 2] = [
    ("200", ["2000", "2001"], "ui/computer/rc200.tim"),
    ("613", ["6130", "6131"], "ui/computer/rc600.tim"),
];

/// The size of an 8 bpp TIM with a CLUT, or `None` for any other TIM.
fn tim_8bpp_size(tim: &[u8]) -> Option<(u32, u32)> {
    let word = |at: usize| {
        tim.get(at..at + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
    };
    let half = |at: usize| {
        tim.get(at..at + 2)
            .map(|b| u32::from(u16::from_le_bytes([b[0], b[1]])))
    };
    if word(0)? != 0x10 || word(4)? != (1 | 8) {
        return None;
    }
    let image = 8 + word(8)? as usize;
    Some((half(image + 8)? * 2, half(image + 10)?))
}

/// What `ddraw.dll`'s archive has of the game's text: `sys.tex`, with the save
/// places, and Extreme Battle's messages by room. They are read apart, so that
/// one that can't be leaves the other.
fn dll_text(
    ddraw: Option<&[u8]>,
    warnings: &mut Vec<String>,
) -> (Option<Vec<u8>>, HashMap<String, Vec<u8>>) {
    let archive = ddraw.and_then(sevenz::find);
    let read = |wanted: &dyn Fn(&str) -> bool| {
        archive.map_or(Ok(Vec::new()), |archive| sevenz::extract(archive, wanted))
    };
    let places = read(&|name| name.eq_ignore_ascii_case(SYS_TEX_7Z));
    let extreme = read(&|name| text::extreme_room(name).is_some());
    let error = |result: &Result<Vec<_>>| result.as_ref().err().map(|error| format!("{error:#}"));
    match (error(&places), error(&extreme)) {
        // An archive nothing can be read from is one failure.
        (Some(error), Some(other)) if error == other => warnings.push(format!(
            "ddraw.dll: no save places or Extreme Battle messages: {error}"
        )),
        (places, extreme) => {
            for (what, error) in [
                ("save places", places),
                ("Extreme Battle messages", extreme),
            ] {
                warnings.extend(error.map(|error| format!("ddraw.dll: no {what}: {error}")));
            }
        }
    }
    let places = places.unwrap_or_default().pop().map(|(_, table)| table);
    let extreme = extreme
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(name, table)| Some((text::extreme_room(&name)?, table)))
        .collect();
    (places, extreme)
}

/// The language file, with the executable's English strings (`exe`) and the
/// save places of `ddraw.dll`'s archive, and the checked-in Lua and language
/// lines (`checked_in`), which a pack without them leaves to
/// [`layer_sources`]; the font is [`copy_font`]'s.
fn copy_text(
    checked_in: Option<&Sources>,
    rooms: &[Room],
    exe: Option<&exe::ExeText>,
    ddraw: Option<&[u8]>,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let mut sources = Vec::new();
    for room in rooms {
        match RoomId::parse(&room.id.folder()) {
            Ok(id) => sources.push((id, room.bytes.as_slice())),
            Err(error) => warnings.push(format!("{}: no text: {error:#}", room.id.folder())),
        }
    }
    let (sys_tex, extreme) = dll_text(ddraw, warnings);
    let starts = (sys_tex.as_deref()).map_or(String::new(), text::start_place_lines);
    let places = sys_tex
        .map(|table| text::save_places(&table, &sources))
        .unwrap_or_default();
    // The checked-in lines come first and the rest follows them as it is, so
    // a pack without them holds the rest alone ([`Sources::files`]).
    let shared = checked_in.map_or("", |sources| &sources.language);
    let mut language = text::language_file(shared, &sources, exe, &places, &extreme);
    language.push_str(&starts);
    crate::language::Language::parse(&language).context("invalid RE2 language file")?;
    tally.add(writer, "text", LANGUAGE_ENTRY, language.into_bytes())?;
    if let Some(exe) = exe {
        // Room 200's computer types the executable's own ASCII, control
        // codes and all, so its strings stay raw: one a line.
        tally.add(
            writer,
            "text",
            crate::game::computer2::TEXT_ENTRY,
            exe.computer
                .iter()
                .flat_map(|line| line.iter().copied().chain(*b"\n"))
                .collect(),
        )?;
    }
    copy_computer_page(rooms, writer, tally, warnings)?;
    for (entry, source) in checked_in.iter().flat_map(|sources| &sources.scripts) {
        tally.add(writer, "text", entry, source.as_bytes().to_vec())?;
    }
    for (item, xml) in text::item_definitions() {
        tally.add(
            writer,
            "text",
            &crate::item_catalog::entry(item),
            xml.into_bytes(),
        )?;
    }
    Ok(())
}

/// The font: RE2's own `font0.tim` converted, or Classic REbirth's Western
/// sheet without it.
fn copy_font(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let files = files_in(layout.common(&["Data"]))?;
    let page = |page: &str| {
        files
            .iter()
            .find(|path| upper_parts(path).is_some_and(|(name, ext)| name == page && ext == "TIM"))
    };
    let second = page("FONT1").map(|path| read(path)).transpose()?;
    let converted = match page("FONT0") {
        Some(path) => match font::sheet(&read(path)?, second.as_deref()) {
            Ok(sheet) => Some(sheet),
            Err(error) => {
                warnings.push(format!(
                    "Common/Data/font0.tim, font1.tim: {error:#}; the text uses CR's font"
                ));
                None
            }
        },
        None => {
            if layout.common.is_some() {
                warnings.push("no Common/Data/font0.tim; the text uses CR's font".to_string());
            }
            None
        }
    };
    let (sheet, xml) = converted.unwrap_or_else(|| {
        (
            crate::font::WESTERN_SHEET.to_vec(),
            // As the fingerprint reads it: whatever the checkout's line
            // endings.
            crate::font::xml::WESTERN.replace('\r', ""),
        )
    });
    let id = crate::font::WESTERN_ID;
    let stem = crate::font::xml::stem(id);
    tally.add(writer, "text", &format!("{stem}.bmp"), sheet)?;
    tally.add(
        writer,
        "text",
        &crate::font::xml::entry(id),
        xml.into_bytes(),
    )?;
    Ok(())
}

/// Revision of the RE2 pack's contents and layout, as
/// [`crate::convert::CONVERT_VERSION`] is the RE1 pack's.
///
/// Bump this whenever a change to this converter would make the same
/// installation produce a different pack: its rules, and the tables in its
/// own code (the font's widths and colours, the message codes). A change to
/// what [`packed_source_hash`] covers needs no bump. It carries on from the
/// revision the two converters shared.
pub const CONVERT_VERSION: u32 = 41;

/// The checked-in scripts the pack takes as they are: each entry and its
/// source.
const SCRIPTS: &[(&str, &str)] = &[
    (
        crate::lua::NEW_GAME_ENTRY,
        include_str!("../games/re2/game/new_game.lua"),
    ),
    (
        crate::music::INITIAL_STATE_ENTRY,
        include_str!("../games/re2/game/initial_state.lua"),
    ),
    (
        "ui/main_menu.lua",
        include_str!("../games/re2/ui/main_menu.lua"),
    ),
    (
        "ui/item_box.lua",
        include_str!("../games/re2/ui/item_box.lua"),
    ),
    (
        "ui/computer.lua",
        include_str!("../games/re2/ui/computer.lua"),
    ),
    ("ui/result.lua", include_str!("../games/re2/ui/result.lua")),
    ("ui/title.lua", include_str!("../games/re2/ui/title.lua")),
    (
        "ui/save_load.lua",
        include_str!("../games/re2/ui/save_load.lua"),
    ),
    (
        "ui/cr_text.lua",
        include_str!("../games/re2/ui/cr_text.lua"),
    ),
    (
        "ui/prologue.lua",
        include_str!("../games/re2/ui/prologue.lua"),
    ),
    (
        "ui/gallery.lua",
        include_str!("../games/re2/ui/gallery.lua"),
    ),
    (
        "ui/exbattle.lua",
        include_str!("../games/re2/ui/exbattle.lua"),
    ),
    (
        "ui/ex_result.lua",
        include_str!("../games/re2/ui/ex_result.lua"),
    ),
    (
        "lib/zombie.lua",
        include_str!("../games/re2/lib/zombie.lua"),
    ),
    (
        "enemy/10/enemy.lua",
        include_str!("../games/re2/enemy/10/enemy.lua"),
    ),
    (
        "enemy/11/enemy.lua",
        include_str!("../games/re2/enemy/11/enemy.lua"),
    ),
    (
        "enemy/12/enemy.lua",
        include_str!("../games/re2/enemy/12/enemy.lua"),
    ),
    (
        "enemy/13/enemy.lua",
        include_str!("../games/re2/enemy/13/enemy.lua"),
    ),
    (
        "enemy/15/enemy.lua",
        include_str!("../games/re2/enemy/15/enemy.lua"),
    ),
    (
        "enemy/16/enemy.lua",
        include_str!("../games/re2/enemy/16/enemy.lua"),
    ),
    (
        "enemy/17/enemy.lua",
        include_str!("../games/re2/enemy/17/enemy.lua"),
    ),
    (
        "enemy/18/enemy.lua",
        include_str!("../games/re2/enemy/18/enemy.lua"),
    ),
    (
        "enemy/1e/enemy.lua",
        include_str!("../games/re2/enemy/1e/enemy.lua"),
    ),
    (
        "enemy/1f/enemy.lua",
        include_str!("../games/re2/enemy/1f/enemy.lua"),
    ),
    (
        "enemy/20/enemy.lua",
        include_str!("../games/re2/enemy/20/enemy.lua"),
    ),
    (
        "enemy/21/enemy.lua",
        include_str!("../games/re2/enemy/21/enemy.lua"),
    ),
    (
        "enemy/2a/enemy.lua",
        include_str!("../games/re2/enemy/2a/enemy.lua"),
    ),
    (
        "lib/licker.lua",
        include_str!("../games/re2/lib/licker.lua"),
    ),
    (
        "enemy/22/enemy.lua",
        include_str!("../games/re2/enemy/22/enemy.lua"),
    ),
    (
        "enemy/24/enemy.lua",
        include_str!("../games/re2/enemy/24/enemy.lua"),
    ),
    (
        "enemy/23/enemy.lua",
        include_str!("../games/re2/enemy/23/enemy.lua"),
    ),
    (
        "enemy/30/enemy.lua",
        include_str!("../games/re2/enemy/30/enemy.lua"),
    ),
    (
        "enemy/31/enemy.lua",
        include_str!("../games/re2/enemy/31/enemy.lua"),
    ),
    (
        "enemy/33/enemy.lua",
        include_str!("../games/re2/enemy/33/enemy.lua"),
    ),
    (
        "enemy/34/enemy.lua",
        include_str!("../games/re2/enemy/34/enemy.lua"),
    ),
    (
        "enemy/36/enemy.lua",
        include_str!("../games/re2/enemy/36/enemy.lua"),
    ),
    (
        "enemy/37/enemy.lua",
        include_str!("../games/re2/enemy/37/enemy.lua"),
    ),
    (
        "enemy/25/enemy.lua",
        include_str!("../games/re2/enemy/25/enemy.lua"),
    ),
    (
        "enemy/26/enemy.lua",
        include_str!("../games/re2/enemy/26/enemy.lua"),
    ),
    (
        "enemy/27/enemy.lua",
        include_str!("../games/re2/enemy/27/enemy.lua"),
    ),
    (
        "enemy/28/enemy.lua",
        include_str!("../games/re2/enemy/28/enemy.lua"),
    ),
    (
        "enemy/29/enemy.lua",
        include_str!("../games/re2/enemy/29/enemy.lua"),
    ),
    (
        "enemy/2b/enemy.lua",
        include_str!("../games/re2/enemy/2b/enemy.lua"),
    ),
    (
        "enemy/2c/enemy.lua",
        include_str!("../games/re2/enemy/2c/enemy.lua"),
    ),
    (
        "enemy/2d/enemy.lua",
        include_str!("../games/re2/enemy/2d/enemy.lua"),
    ),
    ("lib/ivy.lua", include_str!("../games/re2/lib/ivy.lua")),
    ("lib/eyes.lua", include_str!("../games/re2/lib/eyes.lua")),
    ("lib/spurt.lua", include_str!("../games/re2/lib/spurt.lua")),
    (
        "enemy/2e/enemy.lua",
        include_str!("../games/re2/enemy/2e/enemy.lua"),
    ),
    (
        "enemy/2f/enemy.lua",
        include_str!("../games/re2/enemy/2f/enemy.lua"),
    ),
    (
        "enemy/39/enemy.lua",
        include_str!("../games/re2/enemy/39/enemy.lua"),
    ),
    (
        "enemy/3a/enemy.lua",
        include_str!("../games/re2/enemy/3a/enemy.lua"),
    ),
    (
        "enemy/3b/enemy.lua",
        include_str!("../games/re2/enemy/3b/enemy.lua"),
    ),
    (
        "enemy/3e/enemy.lua",
        include_str!("../games/re2/enemy/3e/enemy.lua"),
    ),
    (
        "enemy/3f/enemy.lua",
        include_str!("../games/re2/enemy/3f/enemy.lua"),
    ),
    (
        "ui/char_select.lua",
        include_str!("../games/re2/ui/char_select.lua"),
    ),
];

/// A stable fingerprint of what an RE2 pack takes from this engine's own
/// files and from the rest of the engine: the conversion revision, the
/// checked-in scripts, the language file and the interface's lines of RE1's,
/// the item definitions (their stacks are the engine's item table's) and the
/// Western font. The launcher compares it with a pack's manifest, so a
/// changed script reaches a pack converted before it. What the converter's
/// own code decides is [`CONVERT_VERSION`]'s to say.
///
/// The Western font's description is only packed when the installation has
/// no font the converter can use, and no pack says which it was: a change to
/// it asks every pack for a rebuild.
///
/// With [`SOURCES_ENV`] set it is the fingerprint of a pack without the
/// scripts and the language file's own lines, which is what a conversion
/// run with it writes: they are then no pack's, but that folder's.
pub fn packed_source_hash() -> String {
    match sources_dir() {
        Some(_) => bare_source_hash(),
        None => Sources::embedded().hash(),
    }
}

/// The fingerprint of a pack converted without the checked-in files
/// ([`SOURCES_ENV`]): [`packed_source_hash`] less the scripts and the
/// language file's own lines, and never a pack's that holds them.
fn bare_source_hash() -> String {
    let mut hash = crate::convert::SourceHash::new();
    hash.feed(b"without the checked-in files");
    hash.feed(&CONVERT_VERSION.to_le_bytes());
    hash_engine_sources(&mut hash);
    hash.finish()
}

/// [`packed_source_hash`] over `scripts` and the embedded language file.
#[cfg(test)]
fn source_hash(scripts: &[(&str, &str)]) -> String {
    hash_sources(scripts.iter().copied(), text::SHARED)
}

/// The development switch: a folder laid out as `games/re2` whose files the
/// game is played from in place of the copies built into this binary, so
/// that an edit to a script needs no new build and no new pack. With it set
/// a conversion leaves those files out of the pack, which then depends on
/// the installation and the converter alone, and such a pack is given the
/// folder's files each time it is opened. Shipped builds read it like any
/// other; nothing sets it but a developer.
pub const SOURCES_ENV: &str = "ARKLAY_RE2_SOURCES";

/// The folder [`SOURCES_ENV`] names, when it is set.
fn sources_dir() -> Option<PathBuf> {
    std::env::var_os(SOURCES_ENV)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

/// With [`SOURCES_ENV`] set, give a just-opened RE2 pack that was converted
/// without the checked-in files (by this converter: [`bare_source_hash`])
/// the files of that folder as they are now, so that it reads entry for
/// entry as the pack a conversion of those files would write, but for its
/// manifest's fingerprint. A file there that this build doesn't list, one
/// missing, or a language file a conversion would refuse fails the open, as
/// does Lua of the pack's own, which no conversion puts there: the scripts
/// played are the folder's alone. Any other pack is left as it is: one that
/// holds its own scripts is judged by its fingerprint, which with the
/// variable set is no longer current.
pub(crate) fn layer_sources(pack: &mut crate::pack::Pack) -> Result<()> {
    match sources_dir() {
        Some(dir) => layer_sources_from(pack, &dir)
            .with_context(|| format!("{SOURCES_ENV}={}", dir.display())),
        None => Ok(()),
    }
}

/// [`layer_sources`] from `dir`.
fn layer_sources_from(pack: &mut crate::pack::Pack, dir: &Path) -> Result<()> {
    let bare = pack.manifest().is_some_and(|manifest| {
        manifest.id == BASE_PACK_ID
            && manifest.kind == manifest::PackKind::Base
            && manifest.source_hash.as_deref() == Some(bare_source_hash().as_str())
    });
    if !bare {
        return Ok(());
    }
    let hooks = pack
        .manifest()
        .is_some_and(|manifest| !manifest.lua.is_empty());
    if let Some(own) = pack
        .own_paths()
        .find(|path| crate::pack::extension_of(path) == "lua")
    {
        bail!(
            "the pack holds Lua of its own ({own}), which no conversion without the checked-in files writes"
        );
    }
    ensure!(
        !hooks,
        "the pack's manifest lists Lua hooks, which no conversion without the checked-in files writes"
    );
    let rest = String::from_utf8(pack.read(LANGUAGE_ENTRY)?.into_owned())
        .context("the pack's language file is not UTF-8")?;
    pack.set_files(Sources::from_dir(dir)?.files(&rest)?)
}

/// The checked-in files a pack takes as they are: the scripts and the
/// language file's own lines.
struct Sources {
    scripts: Vec<(&'static str, std::borrow::Cow<'static, str>)>,
    language: std::borrow::Cow<'static, str>,
}

impl Sources {
    fn embedded() -> Self {
        Self {
            scripts: SCRIPTS
                .iter()
                .map(|&(entry, source)| (entry, source.into()))
                .collect(),
            language: text::SHARED.into(),
        }
    }

    /// Every file this build packs, read from `dir`. A file there that this
    /// build doesn't list is an error, as is one missing: the list is the
    /// build's, so a new script needs a new build.
    fn from_dir(dir: &Path) -> Result<Self> {
        fn walk(dir: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
            for entry in read_dir_sorted(dir)? {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, found)?;
                } else {
                    found.push(path);
                }
            }
            Ok(())
        }
        let mut found = Vec::new();
        walk(dir, &mut found)?;
        let mut scripts: Vec<_> = SCRIPTS.iter().map(|&(entry, _)| (entry, None)).collect();
        let mut language = None;
        for path in found {
            let entry = path
                .strip_prefix(dir)?
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            let text =
                fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
            if entry == LANGUAGE_ENTRY {
                language = Some(text);
            } else if let Some(slot) = scripts.iter_mut().find(|(listed, _)| *listed == entry) {
                slot.1 = Some(text);
            } else {
                bail!("{entry} is not a file this build packs: build arklay again");
            }
        }
        let scripts = scripts
            .into_iter()
            .map(|(entry, text)| match text {
                Some(text) => Ok((entry, text.into())),
                None => Err(anyhow::anyhow!("no {entry}, which this build packs")),
            })
            .collect::<Result<_>>()?;
        let language = language.with_context(|| format!("no {LANGUAGE_ENTRY}"))?;
        Ok(Self {
            scripts,
            language: language.into(),
        })
    }

    fn hash(&self) -> String {
        hash_sources(
            self.scripts
                .iter()
                .map(|(entry, source)| (*entry, source.as_ref())),
            &self.language,
        )
    }

    /// The pack entries a conversion writes from these files: each script,
    /// and the language file, whose own lines come before `rest`, the lines
    /// the converter adds ([`text::language_file`]), and which must parse as
    /// a conversion's does.
    fn files(self, rest: &str) -> Result<Vec<(String, Vec<u8>)>> {
        let language = format!("{}{rest}", self.language);
        crate::language::Language::parse(&language).context("invalid RE2 language file")?;
        Ok(self
            .scripts
            .into_iter()
            .map(|(entry, source)| (entry.to_owned(), source.into_owned().into_bytes()))
            .chain([(LANGUAGE_ENTRY.to_owned(), language.into_bytes())])
            .collect())
    }
}

/// The language file's entry, under `games/re2` and in the pack.
const LANGUAGE_ENTRY: &str = "language/en-US.txt";

/// [`packed_source_hash`] over `scripts` and the language file's own lines.
/// Text is fed without its carriage returns, so a checkout's line endings are
/// no part of the fingerprint.
fn hash_sources<'a>(scripts: impl Iterator<Item = (&'a str, &'a str)>, language: &str) -> String {
    let mut hash = crate::convert::SourceHash::new();
    hash.feed(&CONVERT_VERSION.to_le_bytes());
    for (entry, source) in scripts {
        hash.text(entry, source);
    }
    hash.text(LANGUAGE_ENTRY, language);
    hash_engine_sources(&mut hash);
    hash.finish()
}

/// What every RE2 pack takes from the rest of the engine, whether or not it
/// holds the checked-in files: the interface's lines of RE1's language file,
/// the item definitions and the Western font.
fn hash_engine_sources(hash: &mut crate::convert::SourceHash) {
    for line in text::interface_lines() {
        hash.text("language/ui", line);
    }
    for (item, xml) in text::item_definitions() {
        hash.text(&crate::item_catalog::entry(item), &xml);
    }
    hash.file("font/sheet", crate::font::WESTERN_SHEET);
    hash.text("font/xml", crate::font::xml::WESTERN);
}

/// The RE2 pack's self-description.
/// `source_hash` is the fingerprint of the checked-in files packed
/// ([`Sources::hash`]).
fn base_manifest(source_hash: String) -> manifest::Manifest {
    let mut manifest = manifest::Manifest::base(BASE_PACK_ID);
    manifest.name = Some("Resident Evil 2".to_string());
    manifest.version = Some(env!("CARGO_PKG_VERSION").to_string());
    manifest.convert_version = Some(CONVERT_VERSION);
    manifest.source_hash = Some(source_hash);
    manifest.tags = vec![manifest::TAG_OFFICIAL.to_string()];
    // A new game starts on the street, room 100 (Leon's disc is variant 0,
    // Claire's 1).
    manifest.start_room = Some(START_ROOM.to_string());
    manifest.start_pos = Some(START_POS);
    manifest.start_angle = Some(START_ANGLE);
    manifest.start_health = Some(START_HEALTH);
    manifest
}

/// The room a new RE2 game starts in.
const START_ROOM: &str = "100";
/// Where a new game places the player, facing and health (`Title_game_init`).
const START_POS: [i32; 3] = [18802, 0, -3164];
const START_ANGLE: u16 = 0x800;
const START_HEALTH: i16 = 200;

/// Every `ROOM####.RDT` of both discs, in id order. A file that is not an
/// RE2 RDT (the retail `ROOM7051.RDT` is a broken stub) is skipped with a
/// warning.
fn scan_rooms(layout: &Layout, warnings: &mut Vec<String>) -> Result<Vec<Room>> {
    let mut rooms = Vec::new();
    for disc in 0..2 {
        let Some(dir) = layout.disc(disc, &["Rdt"]) else {
            if layout.discs[disc].is_some() {
                warnings.push(format!(
                    "no Pl{disc}/Rdt directory; its rooms will be missing"
                ));
            }
            continue;
        };
        for path in files_in(Some(dir))? {
            let Some((stem, extension)) = upper_parts(&path) else {
                continue;
            };
            let Some(id) = stem.strip_prefix("ROOM").and_then(Re2Room::parse) else {
                continue;
            };
            if extension != "RDT" {
                continue;
            }
            let bytes = read(&path)?;
            match format::rdt(&bytes).dialect() {
                Some(Dialect::Re2) => rooms.push(Room { id, bytes }),
                _ => warnings.push(format!(
                    "{}: not an RE2 RDT; skipped",
                    path.file_name().unwrap_or_default().to_string_lossy()
                )),
            }
        }
    }
    rooms.sort_by_key(|room| room.id);
    // Two names for one room (`ROOM1000.RDT` and `room1000.rdt` in one
    // folder on a case-sensitive file system): keep the first.
    let before = rooms.len();
    rooms.dedup_by_key(|room| room.id);
    if rooms.len() < before {
        warnings.push(format!(
            "{} duplicate room file(s) differing only in name case; the first of each kept",
            before - rooms.len()
        ));
    }
    Ok(rooms)
}

/// Decode each room's camera backgrounds from `roomcut.bin`.
///
/// The cut count is byte 1 of the RDT. Each unique stream is decoded once and
/// written under every room folder that points at it, sharing one buffer. A
/// zero pointer, one past the end of the file, or a stream that fails to
/// decode warns and produces no entry. A camera with a mask table also gets
/// the stream's mask page ([`adt::mask_page`]) as an indexed BMP, as RE1's
/// mask pages are.
fn copy_backgrounds(
    layout: &Layout,
    rooms: &[Room],
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
    progress: &mut Progress,
    jobs: usize,
) -> Result<()> {
    let Some(path) = layout.common(&["bin", "roomcut.bin"]) else {
        warnings.push("no Common/bin/roomcut.bin; every room background will be missing".into());
        progress.begin("cut", 0);
        progress.end_phase();
        return Ok(());
    };
    let bin = read(&path)?;
    let mut streams: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut masked = HashSet::new();
    let mut zero = 0usize;
    let mut outside = 0usize;
    for room in rooms {
        if !room.id.has_pointer_slot() {
            warnings.push(format!(
                "room {}: room number past roomcut.bin's {ROOMS_PER_STAGE} slots per stage; \
                 no background packed",
                room.id.folder()
            ));
            continue;
        }
        let cuts = usize::from(room.bytes[1]);
        if cuts > CUTS_PER_ROOM {
            // The executable would read the next room's first pointer.
            let dropped = if cuts - 1 == CUTS_PER_ROOM {
                format!("cut {CUTS_PER_ROOM:02x} has")
            } else {
                format!("cuts {CUTS_PER_ROOM:02x}-{:02x} have", cuts - 1)
            };
            warnings.push(format!(
                "room {}: {cuts} camera cuts but roomcut.bin holds {CUTS_PER_ROOM} per room; \
                 {dropped} no background",
                room.id.folder()
            ));
        }
        let cuts = cuts.min(CUTS_PER_ROOM);
        let base = room.id.pointer_offset();
        let folder = room.id.folder();
        for cut in 0..cuts {
            let entry = format!("room/{folder}/cut/{cut:02x}.bmp");
            let pointer = bin
                .get(base + cut * 4..base + cut * 4 + 4)
                .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()) as usize);
            match pointer {
                Some(0) => zero += 1,
                Some(pointer) if pointer < bin.len() => {
                    if camera_has_masks(&room.bytes, cut) {
                        masked.insert(entry.clone());
                    }
                    streams.entry(pointer).or_default().push(entry)
                }
                _ => outside += 1,
            }
        }
    }
    if zero > 0 {
        warnings.push(format!(
            "{zero} camera cut(s) have a zero roomcut.bin pointer; no background packed"
        ));
    }
    if outside > 0 {
        warnings.push(format!(
            "{outside} camera cut(s) point past the end of roomcut.bin; no background packed"
        ));
    }

    let streams: Vec<(usize, Vec<String>)> = streams.into_iter().collect();
    tally.note(format!(
        "cut: {} unique roomcut.bin streams decoded",
        streams.len()
    ));
    let total = streams
        .iter()
        .map(|(_, entries)| entries.len() as u64)
        .sum();
    progress.begin("cut", total);
    let decoded = parallel_map(streams.len(), jobs, progress, |index| {
        let (pointer, entries) = &streams[index];
        let wants_mask = entries.iter().any(|entry| masked.contains(entry));
        // A corrupt stream costs only its own cameras.
        let bmps = adt::decode(&bin[*pointer..])
            .and_then(|decoded| {
                let background = bmp::encode_to_vec(&adt::frame_image(&decoded)?)?;
                let mask = adt::mask_page(&decoded)
                    .filter(|_| wants_mask)
                    .map(|tim| mask_bmp(tim).map_err(|error| format!("{error:#}")));
                Ok((background, mask))
            })
            .map_err(|error| format!("{error:#}"));
        Ok((entries[0].clone(), entries.len() as u64, bmps))
    })?;
    progress.end_phase();
    for ((pointer, entries), (_, bmps)) in streams.iter().zip(decoded) {
        match bmps {
            Ok((bmp, mask)) => {
                let bmp = Arc::new(bmp);
                for entry in entries {
                    tally.add_shared(writer, "cut", entry, Arc::clone(&bmp))?;
                }
                let masked: Vec<&String> = entries
                    .iter()
                    .filter(|entry| masked.contains(*entry))
                    .collect();
                match mask {
                    _ if masked.is_empty() => {}
                    Some(Ok(mask)) => {
                        let mask = Arc::new(mask);
                        for entry in masked {
                            let entry = entry.replacen("/cut/", "/mask/", 1);
                            tally.add_shared(writer, "mask", &entry, Arc::clone(&mask))?;
                        }
                    }
                    Some(Err(error)) => warnings.push(format!(
                        "roomcut.bin stream at {pointer:#x} has a mask page that does not \
                         decode ({error}); no mask page for {}",
                        masked
                            .iter()
                            .map(|entry| entry.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )),
                    None => warnings.push(format!(
                        "roomcut.bin stream at {pointer:#x} has no mask page; the masks of {} \
                         will not draw",
                        masked
                            .iter()
                            .map(|entry| entry.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )),
                }
            }
            Err(error) => warnings.push(format!(
                "roomcut.bin stream at {pointer:#x} does not decode ({error}); \
                 no background for {}",
                entries.join(", ")
            )),
        }
    }
    Ok(())
}

/// A stream's mask page as an indexed BMP. Its levels are widened as the
/// background's are, which it is drawn over.
fn mask_bmp(tim: &[u8]) -> Result<Vec<u8>> {
    bmp::encode_texture8_to_vec(&tim::decode_8bpp_widened(tim, tim::Widen::Repeated)?)
}

/// Whether camera `cut` of RDT `bytes` has mask sprites. Every camera
/// record points at a table; `Psp_set` skips one whose first word is `-1`,
/// which [`MaskTable::parse_re2`] reads as empty.
fn camera_has_masks(bytes: &[u8], cut: usize) -> bool {
    mask_table_offset(bytes, cut)
        .and_then(|table| MaskTable::parse_re2(bytes, table).ok())
        .is_some_and(|table| !table.sprites.is_empty())
}

/// The word of camera `cut` of RDT `bytes` that says where its mask table is.
fn mask_table_offset(bytes: &[u8], cut: usize) -> Option<u32> {
    let word = |at: usize| {
        bytes
            .get(at..at + 4)
            .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
    };
    let rid = word(rdt2::OFFSETS + rdt2::RID_SLOT * 4)?;
    word(rid as usize + cut * rdt2::CAMERA_SIZE + 0x1C)
}

/// The pack entry for an enemy file name, e.g. `EM13A.TIM` is
/// `enemy/3a/enemy_1.tim`, and the disc its name says it belongs to.
fn enemy_entry(stem: &str, extension: &str) -> Option<(String, usize)> {
    let name = stem
        .strip_prefix("EM")
        .filter(|name| name.len() == 3 && name.is_ascii())?;
    let disc = match &name[..1] {
        "0" => 0,
        "1" => 1,
        _ => return None,
    };
    let id = hex_byte(&name[1..])?;
    let extension = extension.to_ascii_lowercase();
    matches!(extension.as_str(), "emd" | "tim")
        .then(|| (format!("enemy/{id:02x}/enemy_{disc}.{extension}"), disc))
}

/// `EM<s><id>.EMD`/`.TIM` of both discs' enemy folders. The name's disc
/// digit decides the entry. A file filed under the other disc's folder (the
/// retail `Pl0/emd0/EM13A.TIM`) yields to the one in its own folder, with a
/// warning.
fn copy_enemies(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
    progress: &mut Progress,
) -> Result<()> {
    let mut files: BTreeMap<String, (PathBuf, bool)> = BTreeMap::new();
    for folder in 0..2 {
        let dir = match layout.disc(folder, &[&format!("emd{folder}")]) {
            Some(dir) => dir,
            None => {
                if layout.discs[folder].is_some() {
                    warnings.push(format!(
                        "no Pl{folder}/emd{folder} directory; its enemies will be missing"
                    ));
                }
                continue;
            }
        };
        for path in files_in(Some(dir))? {
            let Some((entry, disc)) =
                upper_parts(&path).and_then(|(stem, extension)| enemy_entry(&stem, &extension))
            else {
                continue;
            };
            let home = disc == folder;
            match files.get(&entry) {
                Some((kept, true)) if !home => {
                    warnings.push(format!(
                        "{}: filed under the other disc; {} kept",
                        path.display(),
                        kept.display()
                    ));
                }
                Some((stray, false)) if home => {
                    warnings.push(format!(
                        "{}: filed under the other disc; {} kept",
                        stray.display(),
                        path.display()
                    ));
                    files.insert(entry, (path, home));
                }
                Some(_) => bail!("{} duplicates {entry}", path.display()),
                None => {
                    files.insert(entry, (path, home));
                }
            }
        }
    }
    progress.begin("enemy", files.len() as u64);
    for (entry, (path, _)) in files {
        let data = read(&path)?;
        if let Some((id, disc)) = entry
            .strip_suffix(".tim")
            .and_then(|stem| stem.strip_prefix("enemy/"))
            .and_then(|rest| rest.split_once("/enemy_"))
            .and_then(|(id, disc)| Some((hex_byte(id)?, disc.parse::<u8>().ok()?)))
        {
            // As the original loads it into `Work_buffer` (`crate::heap2`).
            tally.add(
                writer,
                "heap",
                &crate::heap2::tim_entry(id, disc),
                data.clone(),
            )?;
        }
        let Some(stem) = entry.strip_suffix(".tim") else {
            tally.add(writer, "enemy", &entry, data)?;
            progress.advance(&entry);
            continue;
        };
        match emd2::texture_bmps(&data) {
            Ok(bmps) => {
                for (row, bmp) in bmps.into_iter().enumerate() {
                    let entry = match row {
                        0 => format!("{stem}.bmp"),
                        row => emd2::clut_entry(stem, row),
                    };
                    tally.add(writer, "enemy", &entry, bmp)?;
                }
            }
            Err(error) => {
                warnings.push(format!("{}: kept as a TIM: {error:#}", path.display()));
                tally.add(writer, "enemy", &entry, data)?;
            }
        }
        progress.advance(&entry);
    }
    progress.end_phase();
    Ok(())
}

/// The pack entry for a player file name, e.g. `PL0BW0A.PLW` on disc 1 is
/// `player/0b/weapon/0a_1.plw`.
fn player_entry(stem: &str, extension: &str, disc: usize) -> Option<String> {
    let rest = stem.strip_prefix("PL").filter(|rest| rest.is_ascii())?;
    let id = hex_byte(rest.get(..2)?)?;
    let tail = &rest[2..];
    match (extension, tail) {
        ("PLD", "") => Some(format!("player/{id:02x}/model_{disc}.pld")),
        ("PLD", "CH") => Some(format!("player/{id:02x}/model_ch_{disc}.pld")),
        ("PLW", weapon) if weapon.len() == 3 && weapon.starts_with('W') => {
            let weapon = hex_byte(&weapon[1..])?;
            Some(format!("player/{id:02x}/weapon/{weapon:02x}_{disc}.plw"))
        }
        _ => None,
    }
}

/// Every `PL*.PLD`, `PL*CH.PLD` and `PL*W*.PLW` of both discs.
fn copy_players(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
    progress: &mut Progress,
) -> Result<()> {
    let mut files = Vec::new();
    for disc in 0..2 {
        match layout.disc(disc, &["PLD"]) {
            Some(dir) => files.extend(files_in(Some(dir))?.into_iter().map(|path| (disc, path))),
            None if layout.discs[disc].is_some() => warnings.push(format!(
                "no Pl{disc}/PLD directory; its players will be missing"
            )),
            None => {}
        }
    }
    let files: Vec<(String, PathBuf)> = files
        .into_iter()
        .filter_map(|(disc, path)| {
            let (stem, extension) = upper_parts(&path)?;
            Some((player_entry(&stem, &extension, disc)?, path))
        })
        .collect();
    progress.begin("player", files.len() as u64);
    for (entry, path) in files {
        tally.add(writer, "player", &entry, read(&path)?)?;
        progress.advance(&entry);
    }
    progress.end_phase();
    Ok(())
}

/// The WAV body of a one-WAV `.sap` file.
fn sap_wav(path: &Path) -> Result<Vec<u8>> {
    let data = read(path)?;
    Ok(sap::single_wav(&data)
        .with_context(|| format!("{}", path.display()))?
        .to_vec())
}

/// `Pl{0,1}/Voice/stageN/vNNN.sap` as `voice/<s>/<NN>_<id>.wav`.
fn copy_voice(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
    progress: &mut Progress,
) -> Result<()> {
    let mut files = Vec::new();
    for disc in 0..2 {
        let Some(voice) = layout.disc(disc, &["Voice"]) else {
            if layout.discs[disc].is_some() {
                warnings.push(format!(
                    "no Pl{disc}/Voice directory; its voice lines will be missing"
                ));
            }
            continue;
        };
        for stage_dir in read_dir_sorted(&voice)? {
            let name = stage_dir.file_name().to_string_lossy().to_ascii_lowercase();
            let Some(stage) = name
                .strip_prefix("stage")
                .and_then(|n| n.parse::<u8>().ok())
            else {
                continue;
            };
            for path in files_in(Some(stage_dir.path()))? {
                let Some((stem, extension)) = upper_parts(&path) else {
                    continue;
                };
                let Some(id) = stem.strip_prefix('V').and_then(|id| id.parse::<u16>().ok()) else {
                    continue;
                };
                if extension == "SAP" {
                    files.push((format!("voice/{disc}/{stage:02}_{id:02x}.wav"), path));
                }
            }
        }
    }
    progress.begin("voice", files.len() as u64);
    for (entry, path) in files {
        tally.add(writer, "voice", &entry, sap_wav(&path)?)?;
        progress.advance(&entry);
    }
    progress.end_phase();
    Ok(())
}

/// The track id of a BGM file stem, which names its `bgm/<id:03x>` entry:
/// `main<nn>` is `0nn`, `sub<nn>` is `1nn`, and an alternate take
/// `<name>_<k>` adds `0x200 * k` (`main00_1` is `200`, `sub2f_1` is `32f`).
///
/// The two-digit numbers are the executable's own hex track numbers (the
/// `common\sound\bgm\%s.sap` names it formats), so `main0f` is `00f`.
pub fn bgm_track(stem: &str) -> Option<u16> {
    let stem = stem.to_ascii_lowercase();
    let (name, take) = match stem.split_once('_') {
        Some((name, take)) => (
            name,
            match take.as_bytes() {
                &[digit @ b'1'..=b'7'] => u16::from(digit - b'0'),
                _ => return None,
            },
        ),
        None => (stem.as_str(), 0),
    };
    let (bank, number) = if let Some(number) = name.strip_prefix("main") {
        (0, number)
    } else {
        (1, name.strip_prefix("sub")?)
    };
    Some(take * 0x200 + bank * 0x100 + u16::from(hex_byte(number)?))
}

/// `Common/Sound/BGM/*.sap` as `bgm/<track:03x>.wav` ([`bgm_track`]); a
/// file the numbering does not cover is skipped with a warning.
fn copy_bgm(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
    progress: &mut Progress,
) -> Result<()> {
    let dir = layout.common(&["Sound", "BGM"]);
    if dir.is_none() && layout.common.is_some() {
        warnings.push("no Common/Sound/BGM directory; the music will be missing".into());
    }
    let all = files_in(dir)?;
    // The banks' `.BGM` files, as the original loads them into `Work_buffer` (`crate::heap2`).
    for path in &all {
        let Some((stem, extension)) = upper_parts(path) else {
            continue;
        };
        if extension != "BGM" {
            continue;
        }
        let bank = stem
            .strip_prefix("MAIN")
            .map(|id| (false, id))
            .or_else(|| stem.strip_prefix("SUB_").map(|id| (true, id)))
            .and_then(|(sub, id)| Some((sub, hex_byte(id)?)));
        match bank {
            Some((sub, id)) => tally.add(
                writer,
                "heap",
                &crate::heap2::bgm_entry(sub, id),
                read(path)?,
            )?,
            None => warnings.push(format!(
                "{}: not a numbered BGM bank; skipped",
                path.display()
            )),
        }
    }
    let files: Vec<PathBuf> = all
        .into_iter()
        .filter(|path| upper_parts(path).is_some_and(|(_, extension)| extension == "SAP"))
        .collect();
    progress.begin("bgm", files.len() as u64);
    for path in files {
        let (stem, _) = upper_parts(&path).unwrap();
        let Some(track) = bgm_track(&stem) else {
            warnings.push(format!(
                "{}: not a numbered BGM track; skipped",
                path.display()
            ));
            progress.advance(&stem);
            continue;
        };
        let entry = format!("bgm/{track:03x}.wav");
        tally.add(writer, "bgm", &entry, sap_wav(&path)?)?;
        progress.advance(&entry);
    }
    progress.end_phase();
    Ok(())
}

/// The `Common/Sound` sound banks: every `.sap`'s WAVs as
/// `sound/<kind>/<id>/<slot:02x>.wav` and every `.EDH` as
/// `sound/<kind>/<id>/bank.edh` ([`se2`]). A file the naming does not cover
/// is skipped with a warning.
fn copy_sound_banks(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
    progress: &mut Progress,
) -> Result<()> {
    let mut files = Vec::new();
    for kind in ["door", "arms", "room", "enemy", "core"] {
        let dir = layout.common(&["Sound", kind]);
        if dir.is_none() && layout.common.is_some() {
            warnings.push(format!(
                "no Common/Sound/{kind} directory; its sound bank will be missing"
            ));
        }
        files.extend(
            files_in(dir)?
                .into_iter()
                .filter_map(|path| upper_parts(&path).map(|parts| (path, parts)))
                .filter(|(_, (_, extension))| matches!(extension.as_str(), "SAP" | "EDH")),
        );
    }
    progress.begin("sound", files.len() as u64);
    for (path, (stem, extension)) in files {
        let bank = if extension == "SAP" {
            se2::sap_bank(&stem)
        } else {
            se2::edh_bank(&stem)
        };
        let Some((folder, id)) = bank else {
            warnings.push(format!(
                "{}: not a numbered sound bank; skipped",
                path.display()
            ));
            progress.advance(&stem);
            continue;
        };
        let dir = se2::bank_dir(folder, &id);
        let data = read(&path)?;
        if extension == "EDH" {
            se2::Edh::parse(&data).with_context(|| format!("{}", path.display()))?;
            tally.add(writer, "sound", &format!("{dir}/{}", se2::EDH_NAME), data)?;
        } else {
            for (slot, wav) in sap::slots(&data).with_context(|| format!("{}", path.display()))? {
                let entry = format!("{}.wav", se2::slot_stem(&dir, slot));
                tally.add(writer, "sound", &entry, wav.to_vec())?;
            }
        }
        progress.advance(&dir);
    }
    progress.end_phase();
    Ok(())
}

/// The pictures `Bg_loadPC` loads above a camera's background: the file's stem
/// and the rooms and camera it belongs to, for both characters.
const SCROLL_PICTURES: [(&str, [&str; 2], usize); 2] = [
    ("RC2000_", ["2000", "2001"], 0x0b),
    ("RC2168_", ["2160", "2161"], 0x08),
];

/// `Common/bin/rc*_.adt`, for the rooms whose background scrolls.
fn copy_scroll_pictures(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let files = files_in(layout.common(&["bin"]))?;
    for (stem, rooms, cut) in SCROLL_PICTURES {
        let Some(path) = files
            .iter()
            .find(|path| upper_parts(path).is_some_and(|(name, _)| name == stem))
        else {
            if layout.common.is_some() {
                warnings.push(format!("no Common/bin/{stem}.adt; its room won't scroll"));
            }
            continue;
        };
        let decoded = adt::decode(&read(path)?).with_context(|| format!("{}", path.display()))?;
        let picture = bmp::encode_to_vec(&adt::frame_image(&decoded)?)?;
        for room in rooms {
            let entry = format!("room/{room}/scroll/{cut:02x}.bmp");
            tally.add(writer, "scroll", &entry, picture.clone())?;
        }
    }
    Ok(())
}

/// The status screen's sheets, each a run of TIMs: `Common/Data/st<n>_jp.tim`
/// (one per character), `Common/Data/itemall.bin`, the item icons, and
/// `Common/Data/itembox.tim`, the item box's panel.
const STATUS_SHEETS: [&str; 5] = ["ST0_JP", "ST1_JP", "ST2_JP", "ITEMALL", "ITEMBOX"];

/// The status screen's art, as `ui/status/<stem>_<k>.tim` per TIM `k` of each
/// [`STATUS_SHEETS`] file, and CHECK's pictures from `Common/bin/itemdata.bin`
/// as `ui/status/check_<id:02x>.tim`.
///
/// The `st*_jp.tim` in the data folder carry Japanese command labels; Classic
/// REbirth's `ddraw.dll` holds English copies in a 7z archive ([`sevenz`]),
/// which win when present.
fn copy_status_art(
    layout: &Layout,
    ddraw: Option<&[u8]>,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let english: BTreeMap<String, Vec<u8>> = ddraw
        .and_then(sevenz::find)
        .map(|archive| {
            sevenz::extract(archive, |name| {
                let name = name.to_ascii_lowercase();
                (name.starts_with("common/data/st") && name.ends_with("_jp.tim"))
                    || name == SAVE_BACKGROUND_7Z
            })
        })
        .transpose()
        .unwrap_or_else(|error| {
            warnings.push(format!("ddraw.dll: no English status art: {error:#}"));
            None
        })
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(name, data)| {
            let leaf = name.rsplit('/').next()?;
            Some((leaf.to_ascii_uppercase(), data))
        })
        .collect();
    let data_files = files_in(layout.common(&["Data"]))?;
    for stem in STATUS_SHEETS {
        let bytes = match english.get(&format!("{stem}.TIM")) {
            Some(bytes) => bytes.clone(),
            None => match data_files
                .iter()
                .find(|path| upper_parts(path).is_some_and(|(name, _)| name == stem))
            {
                Some(path) => read(path)?,
                None => {
                    if layout.common.is_some() {
                        warnings.push(format!("no Common/Data/{stem}; the status screen lacks it"));
                    }
                    continue;
                }
            },
        };
        let tims = split_tims(&bytes).with_context(|| format!("Common/Data/{stem}"))?;
        for (index, tim) in tims.into_iter().enumerate() {
            let entry = format!("ui/status/{}_{index}.tim", stem.to_ascii_lowercase());
            tally.add(writer, "status", &entry, tim.to_vec())?;
        }
    }
    copy_save_background(
        layout,
        english.get("TYPE00.ADT"),
        &data_files,
        writer,
        tally,
        warnings,
    )?;
    copy_maps(layout, writer, tally, warnings)?;
    copy_files(layout, writer, tally, warnings)?;
    if let Some(path) = data_files
        .iter()
        .find(|path| upper_parts(path).is_some_and(|(stem, ext)| stem == "ST_FILE" && ext == "TS"))
    {
        tally.add(writer, "status", "ui/status/st_file.ts", read(path)?)?;
    }
    let itemdata = files_in(layout.common(&["bin"]))?
        .into_iter()
        .find(|path| upper_parts(path).is_some_and(|(stem, _)| stem == "ITEMDATA"));
    match itemdata {
        Some(path) => {
            let bytes = read(&path)?;
            for (id, tim) in
                check_pictures(&bytes).with_context(|| format!("{}", path.display()))?
            {
                tally.add(
                    writer,
                    "status",
                    &format!("ui/status/check_{id:02x}.tim"),
                    tim,
                )?;
            }
        }
        None if layout.common.is_some() => {
            warnings.push("no Common/bin/itemdata.bin; CHECK shows no picture".into());
        }
        None => {}
    }
    Ok(())
}

/// The MAP page's floors, `Common/file/map<nn>.adt` (the English files carry
/// no language letter), each decoded to its TIMs as
/// `ui/status/map<nn>_<k>.tim`: the executable loads the stream whole and
/// uploads its five TIMs (`0x4FA2D4`).
fn copy_maps(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let mut found = false;
    for path in files_in(layout.common(&["file"]))? {
        let Some((stem, ext)) = upper_parts(&path) else {
            continue;
        };
        let Some(number) = stem.strip_prefix("MAP") else {
            continue;
        };
        if ext != "ADT" || number.len() != 2 || !number.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        found = true;
        let decoded = adt::decode(&read(&path)?).with_context(|| format!("{}", path.display()))?;
        let tims = split_tims(&decoded).with_context(|| format!("{}", path.display()))?;
        for (index, tim) in tims.into_iter().enumerate() {
            tally.add(
                writer,
                "status",
                &format!("ui/status/map{number}_{index}.tim"),
                tim.to_vec(),
            )?;
        }
    }
    if !found && layout.common.is_some() {
        warnings.push("no Common/file/map<nn>.adt; the MAP page has no map".into());
    }
    Ok(())
}

/// The FILE page's files, `Common/file/file<nn>u.bin` (the English ones;
/// `d`, `f` and no letter are German, French and Japanese), each chunk
/// decoded to its TIM as `ui/status/file<nn>_<k>.tim`: chunk 0 is texture
/// 0x1E, chunk 1 the picture (0x1F) and chunk `2 + page` the page (0x1D), as
/// `St_menu0_file`'s sub 0xB and `St_init02` load them (`DecompressFilePage`,
/// `0x43C890`).
fn copy_files(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let mut found = false;
    for path in files_in(layout.common(&["file"]))? {
        let Some(number) = upper_parts(&path).and_then(|(stem, ext)| file_number(&stem, &ext))
        else {
            continue;
        };
        found = true;
        let bytes = read(&path)?;
        let chunks = file_chunks(&bytes).with_context(|| format!("{}", path.display()))?;
        for (index, chunk) in chunks.into_iter().enumerate() {
            let decoded =
                adt::decode(chunk).with_context(|| format!("{} chunk {index}", path.display()))?;
            let tim = split_tims(&decoded)
                .with_context(|| format!("{} chunk {index}", path.display()))?
                .into_iter()
                .next()
                .with_context(|| format!("{} chunk {index} holds no TIM", path.display()))?;
            tally.add(
                writer,
                "status",
                &format!("ui/status/file{number}_{index}.tim"),
                tim.to_vec(),
            )?;
        }
    }
    if !found && layout.common.is_some() {
        warnings.push("no Common/file/file<nn>u.bin; the FILE page shows no pages".into());
    }
    Ok(())
}

/// The file number (two hex digits, lower case) of an English file's upper
/// case `stem` and `ext`: `FILE<nn>U`, `.BIN`.
fn file_number(stem: &str, ext: &str) -> Option<String> {
    let number = stem.strip_prefix("FILE")?.strip_suffix('U')?;
    (ext == "BIN" && number.len() == 2 && number.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| number.to_ascii_lowercase())
}

/// The bytes of a file's header: 32 dword offsets, from the end of it.
const FILE_HEADER: usize = 0x80;

/// A file's chunks: the header's offsets (relative to its end) start with
/// 0 and end at the first zero after it; the last one is the file's end.
fn file_chunks(data: &[u8]) -> Result<Vec<&[u8]>> {
    let header = data
        .get(..FILE_HEADER)
        .context("the file's offset table is truncated")?;
    let mut offsets = vec![0usize];
    for word in header.as_chunks::<4>().0.iter().skip(1) {
        let offset = u32::from_le_bytes(*word) as usize;
        if offset == 0 {
            break;
        }
        offsets.push(offset);
    }
    let body = &data[FILE_HEADER..];
    let mut chunks = Vec::with_capacity(offsets.len());
    for pair in offsets.windows(2) {
        let chunk = body.get(pair[0]..pair[1]).with_context(|| {
            format!(
                "chunk at {:#x} to {:#x} is out of the file",
                pair[0], pair[1]
            )
        })?;
        chunks.push(chunk);
    }
    if chunks.is_empty() {
        bail!("the file has no chunk");
    }
    Ok(chunks)
}

/// The option screen's art (`Config_set_data`, `0x44AD40`): its background,
/// `Common/Data/room.adt`, and MONITOR TUNING's picture, `color2.adt`, as
/// `ui/option/room.bmp` and `ui/option/color2.bmp`, and the two sheets the
/// executable uploads as textures 0x1A and 0x1B, `parts.tim` and `moji1.tim`,
/// as they are. `color2.adt` and `parts.tim` are the copies in `ddraw.dll`'s
/// archive when it has them.
fn copy_option_art(
    layout: &Layout,
    ddraw: Option<&[u8]>,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let data_files = files_in(layout.common(&["Data"]))?;
    let mut patched: BTreeMap<String, Vec<u8>> = ddraw
        .and_then(sevenz::find)
        .map(|archive| {
            sevenz::extract(archive, |name| {
                let name = name.to_ascii_lowercase();
                name == "common/data/color2.adt" || name == "common/data/parts.tim"
            })
        })
        .transpose()
        .unwrap_or_else(|error| {
            warnings.push(format!(
                "ddraw.dll: its option art is unread, the game folder's is used: {error:#}"
            ));
            None
        })
        .unwrap_or_default()
        .into_iter()
        .map(|(name, bytes)| (name.to_ascii_lowercase(), bytes))
        .collect();
    for (stem, extension) in [
        ("ROOM", "ADT"),
        ("COLOR2", "ADT"),
        ("PARTS", "TIM"),
        ("MOJI1", "TIM"),
    ] {
        let file = format!("{stem}.{extension}").to_ascii_lowercase();
        let bytes = match patched.remove(&format!("common/data/{file}")) {
            Some(bytes) => bytes,
            None => match data_files.iter().find(|path| {
                upper_parts(path).is_some_and(|(name, ext)| name == stem && ext == extension)
            }) {
                Some(path) => read(path)?,
                None => {
                    if layout.common.is_some() {
                        warnings.push(format!("no Common/Data/{file}; the option screen lacks it"));
                    }
                    continue;
                }
            },
        };
        let entry = stem.to_ascii_lowercase();
        if extension == "ADT" {
            let decoded = adt::decode(&bytes).with_context(|| format!("Common/Data/{file}"))?;
            let image =
                adt::frame_image(&decoded).with_context(|| format!("Common/Data/{file}"))?;
            tally.add(
                writer,
                "ui",
                &format!("ui/option/{entry}.bmp"),
                bmp::encode_to_vec(&image)?,
            )?;
        } else {
            tally.add(writer, "ui", &format!("ui/option/{entry}.tim"), bytes)?;
        }
    }
    Ok(())
}

/// The title's menu sheets in the 7z archive of `ddraw.dll`.
const TITLE_MOJI_7Z: &str = "common/data/tmoji.bin";

/// Extreme Battle's result sheet in the 7z archive of `ddraw.dll`.
const RESULT_MOJI_7Z: &str = "common/data/res_moji.tim";

/// The boot's warning in the 7z archive of `ddraw.dll`.
const WARNING_7Z: &str = "common/data/gw2.adt";

/// The title's art (`Title_bg_load`, `0x503810`): its background,
/// `Common/Data/Title_bg.adt`, as `ui/title/title_bg.bmp`, and the three TIMs
/// of `Common/Data/tmoji.bin` (the copy in `ddraw.dll`'s archive when there
/// is one), which the executable uploads as textures 0x12 to 0x14: the menu's
/// words and the logo, as `ui/title/tmoji_<k>.tim`. With them the picture
/// the boot shows before the title (`Load_disclaimer`, `0x4C4FF0`),
/// `Common/Data/gw2.adt` (the archive's copy first, as the sheets), as
/// `ui/title/warning.bmp`.
fn copy_title_art(
    layout: &Layout,
    ddraw: Option<&[u8]>,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let data_files = files_in(layout.common(&["Data"]))?;
    let find = |stem: &str| {
        data_files
            .iter()
            .find(|path| upper_parts(path).is_some_and(|(name, _)| name == stem))
    };
    match find("TITLE_BG") {
        Some(path) => {
            let decoded =
                adt::decode(&read(path)?).with_context(|| format!("{}", path.display()))?;
            let image =
                adt::frame_image(&decoded).with_context(|| format!("{}", path.display()))?;
            tally.add(
                writer,
                "ui",
                "ui/title/title_bg.bmp",
                bmp::encode_to_vec(&image)?,
            )?;
        }
        None if layout.common.is_some() => {
            warnings.push("no Common/Data/Title_bg.adt; the title has no background".into());
        }
        None => {}
    }
    let archived = |name: &'static str, warnings: &mut Vec<String>| {
        ddraw
            .and_then(sevenz::find)
            .map(|archive| sevenz::extract(archive, |entry| entry.eq_ignore_ascii_case(name)))
            .transpose()
            .unwrap_or_else(|error| {
                warnings.push(format!("ddraw.dll: no {name}: {error:#}"));
                None
            })
            .and_then(|mut files| (!files.is_empty()).then(|| files.remove(0).1))
    };
    // The archive's copy that can't be shown gives way to the install's.
    let picture = |bytes: &[u8]| adt::decode(bytes).and_then(|decoded| adt::frame_image(&decoded));
    let english = archived(WARNING_7Z, warnings).and_then(|bytes| {
        picture(&bytes)
            .map_err(|error| warnings.push(format!("ddraw.dll: gw2.adt: {error:#}")))
            .ok()
    });
    let warning = match (english, find("GW2")) {
        (Some(image), _) => Some(image),
        (None, Some(path)) => {
            Some(picture(&read(path)?).with_context(|| format!("{}", path.display()))?)
        }
        (None, None) => None,
    };
    match warning {
        Some(image) => {
            tally.add(
                writer,
                "ui",
                "ui/title/warning.bmp",
                bmp::encode_to_vec(&image)?,
            )?;
        }
        None if layout.common.is_some() => {
            warnings.push("no Common/Data/gw2.adt; the boot has no warning".into());
        }
        None => {}
    }
    // The 4th Survivor's and To-fu's titles (`Load_title_survivor`): their
    // backgrounds and their logos' sheets (texture 0x15).
    for (stem, entry) in [("TITLE_O", "title_o"), ("TITLE_O2", "title_o2")] {
        if let Some(path) = find(stem) {
            let decoded =
                adt::decode(&read(path)?).with_context(|| format!("{}", path.display()))?;
            let image =
                adt::frame_image(&decoded).with_context(|| format!("{}", path.display()))?;
            tally.add(
                writer,
                "ui",
                &format!("ui/title/{entry}.bmp"),
                bmp::encode_to_vec(&image)?,
            )?;
        } else if layout.common.is_some() {
            warnings.push(format!(
                "no Common/Data/{entry}.adt; SPECIAL's title has no background"
            ));
        }
    }
    for (stem, entry) in [("SPY_LOGO", "spy_logo"), ("TOFULOGO", "tofulogo")] {
        if let Some(path) = find(stem) {
            tally.add(writer, "ui", &format!("ui/title/{entry}.tim"), read(path)?)?;
        } else if layout.common.is_some() {
            warnings.push(format!(
                "no Common/Data/{entry}.tim; SPECIAL's title has no logo"
            ));
        }
    }
    // Extreme Battle's title (`Load_title_extreme`): its background, and its
    // logo's sheet (texture 0x16), an ADT stream holding a TIM.
    if let Some(path) = find("EXTITLE") {
        let decoded = adt::decode(&read(path)?).with_context(|| format!("{}", path.display()))?;
        let image = adt::frame_image(&decoded).with_context(|| format!("{}", path.display()))?;
        tally.add(
            writer,
            "ui",
            "ui/title/extitle.bmp",
            bmp::encode_to_vec(&image)?,
        )?;
    } else if layout.common.is_some() {
        warnings.push("no Common/Data/EXTITLE.adt; EX.BATTLE's title has no background".into());
    }
    if let Some(path) = find("EXTITLE1") {
        let decoded =
            adt::decode_sheets(&read(path)?).with_context(|| format!("{}", path.display()))?;
        tally.add(writer, "ui", "ui/title/extitle1.tim", decoded)?;
    } else if layout.common.is_some() {
        warnings.push("no Common/Data/EXTITLE1.adt; EX.BATTLE's title has no logo".into());
    }
    // Extreme Battle's character choice (`ExBattle_load`): its background,
    // and its two sheets, the start items' pictures (texture 0x19) and the
    // frame, the arrows and the font (0x18).
    if let Some(path) = find("SELECT_B") {
        let decoded = adt::decode(&read(path)?).with_context(|| format!("{}", path.display()))?;
        let image = adt::frame_image(&decoded).with_context(|| format!("{}", path.display()))?;
        tally.add(
            writer,
            "ui",
            "ui/exbattle/select_b.bmp",
            bmp::encode_to_vec(&image)?,
        )?;
    } else if layout.common.is_some() {
        warnings
            .push("no Common/Data/SELECT_B.adt; Extreme Battle's choice has no background".into());
    }
    // RESULT's records (`Load_ex_result`): their background and their
    // sheet (texture 0x17), whose copy in the archive has the characters'
    // names in English.
    if let Some(path) = find("RESULT") {
        let decoded = adt::decode(&read(path)?).with_context(|| format!("{}", path.display()))?;
        let image = adt::frame_image(&decoded).with_context(|| format!("{}", path.display()))?;
        tally.add(
            writer,
            "ui",
            "ui/exbattle/result.bmp",
            bmp::encode_to_vec(&image)?,
        )?;
    } else if layout.common.is_some() {
        warnings.push("no Common/Data/RESULT.adt; RESULT's records have no background".into());
    }
    let sheet = match archived(RESULT_MOJI_7Z, warnings) {
        Some(bytes) => Some(bytes),
        None => find("RES_MOJI").map(|path| read(path)).transpose()?,
    };
    if let Some(sheet) = sheet {
        tally.add(writer, "ui", "ui/exbattle/res_moji.tim", sheet)?;
    } else if layout.common.is_some() {
        warnings.push("no Common/Data/RES_MOJI.TIM; RESULT's records have no sheet".into());
    }
    for (stem, entry) in [("SELECT_I", "select_i"), ("SELECT_W", "select_w")] {
        if let Some(path) = find(stem) {
            tally.add(
                writer,
                "ui",
                &format!("ui/exbattle/{entry}.tim"),
                read(path)?,
            )?;
        } else if layout.common.is_some() {
            warnings.push(format!(
                "no Common/Data/{entry}.tim; Extreme Battle's choice has no sheet"
            ));
        }
    }
    // Extreme Battle's opening (`Load_open5_7`): the static's two pictures
    // (textures 0x13 and 0x14). `OPEN05.TIM`, the Japanese lines, isn't
    // drawn by Classic REbirth's build.
    for (stem, entry) in [("OPEN07A", "open07a"), ("OPEN07B", "open07b")] {
        if let Some(path) = find(stem) {
            tally.add(
                writer,
                "ui",
                &format!("ui/exbattle/{entry}.tim"),
                read(path)?,
            )?;
        } else if layout.common.is_some() {
            warnings.push(format!(
                "no Common/Data/{entry}.tim; Extreme Battle's opening has no static"
            ));
        }
    }
    // Extreme Battle's door (`Ex_trans_mv00`): the two stage-clear pictures
    // and the banner's sheet (texture 0x12).
    for (stem, entry) in [("CLEAR1", "clear1"), ("CLEAR2", "clear2")] {
        if let Some(path) = find(stem) {
            let decoded =
                adt::decode(&read(path)?).with_context(|| format!("{}", path.display()))?;
            let image =
                adt::frame_image(&decoded).with_context(|| format!("{}", path.display()))?;
            tally.add(
                writer,
                "ui",
                &format!("ui/exbattle/{entry}.bmp"),
                bmp::encode_to_vec(&image)?,
            )?;
        } else if layout.common.is_some() {
            warnings.push(format!(
                "no Common/Data/{entry}.adt; Extreme Battle's stage clear has no picture"
            ));
        }
    }
    if let Some(path) = find("STG") {
        tally.add(writer, "ui", "ui/exbattle/stg.tim", read(path)?)?;
    } else if layout.common.is_some() {
        warnings.push("no Common/Data/Stg.tim; Extreme Battle's stage clear has no banner".into());
    }
    let bytes = match archived(TITLE_MOJI_7Z, warnings) {
        Some(bytes) => bytes,
        None => match find("TMOJI") {
            Some(path) => read(path)?,
            None => {
                if layout.common.is_some() {
                    warnings.push("no Common/Data/tmoji.bin; the title has no menu".into());
                }
                return Ok(());
            }
        },
    };
    let tims = split_tims(&bytes).context("Common/Data/tmoji.bin")?;
    for (index, tim) in tims.into_iter().enumerate() {
        tally.add(
            writer,
            "ui",
            &format!("ui/title/tmoji_{index}.tim"),
            tim.to_vec(),
        )?;
    }
    Ok(())
}

/// The prologue's art (`Prologue_load`, `0x4CF1F0`): the sheets of its
/// pictures and lines, `Common/Data/open00.adt` to `open04.adt`, each an ADT
/// stream of TIMs laid end to end (textures 0x12 to 0x1F), as
/// `ui/prologue/open0<n>_<k>.tim`, and its full-screen pictures,
/// `open10.adt` to `open14.adt`, as `ui/prologue/open1<n>.bmp`.
fn copy_prologue_art(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let data_files = files_in(layout.common(&["Data"]))?;
    let find = |stem: &str| {
        data_files
            .iter()
            .find(|path| upper_parts(path).is_some_and(|(name, ext)| name == stem && ext == "ADT"))
    };
    let mut missing = Vec::new();
    for n in 0..5 {
        let stem = format!("OPEN0{n}");
        let Some(path) = find(&stem) else {
            missing.push(stem);
            continue;
        };
        let decoded = adt::decode(&read(path)?).with_context(|| format!("{}", path.display()))?;
        let tims = split_tims(&decoded).with_context(|| format!("{}", path.display()))?;
        for (index, tim) in tims.into_iter().enumerate() {
            let entry = format!("ui/prologue/open0{n}_{index}.tim");
            tally.add(writer, "ui", &entry, tim.to_vec())?;
        }
    }
    for n in 0..5 {
        let stem = format!("OPEN1{n}");
        let Some(path) = find(&stem) else {
            missing.push(stem);
            continue;
        };
        let decoded = adt::decode(&read(path)?).with_context(|| format!("{}", path.display()))?;
        let image = adt::frame_image(&decoded).with_context(|| format!("{}", path.display()))?;
        let entry = format!("ui/prologue/open1{n}.bmp");
        tally.add(writer, "ui", &entry, bmp::encode_to_vec(&image)?)?;
    }
    if !missing.is_empty() && layout.common.is_some() {
        warnings.push(format!(
            "no Common/Data/{}.adt; the prologue lacks its art",
            missing.join(", ").to_lowercase()
        ));
    }
    Ok(())
}

/// The results' art (`Result_init`, `Result_load_bg`, `0x4B5840`,
/// `0x4B78B0`): `Common/Data/end00.adt`, an ADT stream of the four sheets of
/// its words and pieces (textures 0x12 to 0x15), as
/// `ui/result/end00_<k>.tim`; its full-screen pictures, `end10.adt` to
/// `end18.adt` (`Result_load_bg`'s index: the character, the special
/// weapon's, the 4th Survivor's and To-fu's), as `ui/result/end1<n>.bmp`;
/// and HARD's, `sp_e.adt`, as `ui/result/sp_e.bmp`.
fn copy_result_art(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let data_files = files_in(layout.common(&["Data"]))?;
    let find = |stem: &str| {
        data_files
            .iter()
            .find(|path| upper_parts(path).is_some_and(|(name, ext)| name == stem && ext == "ADT"))
    };
    match find("END00") {
        Some(path) => {
            let decoded =
                adt::decode_sheets(&read(path)?).with_context(|| format!("{}", path.display()))?;
            let tims = split_tims(&decoded).with_context(|| format!("{}", path.display()))?;
            for (index, tim) in tims.into_iter().enumerate() {
                let entry = format!("ui/result/end00_{index}.tim");
                tally.add(writer, "ui", &entry, tim.to_vec())?;
            }
        }
        None if layout.common.is_some() => {
            warnings.push("no Common/Data/end00.adt; the results have no words".into());
        }
        None => {}
    }
    let pictures = (0..9)
        .map(|n| (format!("END1{n}"), format!("end1{n}")))
        .chain([("SP_E".to_string(), "sp_e".to_string())]);
    for (stem, name) in pictures {
        let Some(path) = find(&stem) else {
            continue;
        };
        let decoded = adt::decode(&read(path)?).with_context(|| format!("{}", path.display()))?;
        let image = adt::frame_image(&decoded).with_context(|| format!("{}", path.display()))?;
        let entry = format!("ui/result/{name}.bmp");
        tally.add(writer, "ui", &entry, bmp::encode_to_vec(&image)?)?;
    }
    Ok(())
}

/// DATA GALLERY's art at 640 x 480, each file a TIM under another extension,
/// kept as it is in `ui/gallery/<stem>.tim` (`ui/gallery.lua`).
///
/// The menu (`GalleryMain`, `0x439A80`): the five sheets of its picture,
/// `Gallery/TITLE1.dat` to `TITLE5.dat`, and its rows' words,
/// `Gallery/Moji.dat`. It needs all six: with one missing the gallery closes
/// as it opens.
///
/// The pictures (`GalleryIllustrations`, `0x438DA0`): the panel beside them,
/// `LEFT01.dat` and `LEFT02.dat`, and its digits, `GNUM2.dat`, without which
/// the gallery closes as the pictures open; and the pictures themselves,
/// LEON's `ROUGH01.dat` to `ROUGH60.dat` and CLAIRE's `ILLUST01.dat` to
/// `ILLUST35.dat`, where a missing one shows as none.
///
/// The movies (`GalleryMovie`, `0x437F30`): their words, `movie64.dat`,
/// without which the gallery closes as the movies open.
///
/// The models (`Gallery3DArt`, `0x4375B0`): their panel, `3DLEFT1.dat` and
/// `3DLEFT2.dat`, and its digits, `gnum.dat`, without which the gallery
/// closes as the models open.
fn copy_gallery_art(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let files = files_in(child(&layout.data, "Gallery"))?;
    let mut copy = |stem: &str| -> Result<bool> {
        let Some(path) = files
            .iter()
            .find(|path| upper_parts(path).is_some_and(|(name, ext)| name == stem && ext == "DAT"))
        else {
            return Ok(false);
        };
        let bytes = read(path)?;
        let len = tim::byte_len(&bytes).with_context(|| format!("{}", path.display()))?;
        let entry = format!("ui/gallery/{}.tim", stem.to_ascii_lowercase());
        tally.add(writer, "ui", &entry, bytes[..len].to_vec())?;
        Ok(true)
    };
    let pictures = (1..=60)
        .map(|n| format!("ROUGH{n:02}"))
        .chain((1..=35).map(|n| format!("ILLUST{n:02}")));
    let sets: [(Vec<String>, &str); 5] = [
        (
            ["TITLE1", "TITLE2", "TITLE3", "TITLE4", "TITLE5", "MOJI"]
                .map(str::to_owned)
                .to_vec(),
            "the gallery has no menu",
        ),
        (
            ["LEFT01", "LEFT02", "GNUM2"].map(str::to_owned).to_vec(),
            "the gallery can't show its pictures",
        ),
        (pictures.collect(), "the gallery lacks those pictures"),
        (
            vec!["MOVIE64".to_owned()],
            "the gallery can't show its movies",
        ),
        (
            ["3DLEFT1", "3DLEFT2", "GNUM"].map(str::to_owned).to_vec(),
            "the gallery can't show its models",
        ),
    ];
    for (stems, effect) in sets {
        let mut missing = Vec::new();
        for stem in stems {
            if !copy(&stem)? {
                missing.push(stem.to_ascii_lowercase());
            }
        }
        if !missing.is_empty() && layout.common.is_some() {
            warnings.push(format!("no Gallery/{}.dat; {effect}", missing.join(", ")));
        }
    }
    Ok(())
}

/// The save screen's background in the 7z archive of `ddraw.dll`.
const SAVE_BACKGROUND_7Z: &str = "common/data/type00.adt";

/// Classic REbirth's save-screen strings in `ddraw.dll`'s archive, which name
/// the save places ([`text::save_places`]).
const SYS_TEX_7Z: &str = "exe/sys.tex";

/// The save screen's background, `Common/Data/type00.adt` (the English copy
/// in `ddraw.dll`'s archive when there is one), as `ui/type00.bmp`: the
/// entry RE 1's save screen draws behind its rows.
fn copy_save_background(
    layout: &Layout,
    english: Option<&Vec<u8>>,
    data_files: &[PathBuf],
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let bytes = match english {
        Some(bytes) => bytes.clone(),
        None => match data_files
            .iter()
            .find(|path| upper_parts(path).is_some_and(|(stem, _)| stem == "TYPE00"))
        {
            Some(path) => read(path)?,
            None => {
                if layout.common.is_some() {
                    warnings.push(
                        "no Common/Data/type00.adt; the save screen has no background".into(),
                    );
                }
                return Ok(());
            }
        },
    };
    let image = save_background(&bytes).context("Common/Data/type00.adt")?;
    tally.add(writer, "ui", "ui/type00.bmp", bmp::encode_to_vec(&image)?)?;
    Ok(())
}

/// `type00.adt` decoded: a TIM, or a background's two pages.
fn save_background(bytes: &[u8]) -> Result<crate::state::Image> {
    let decoded = adt::decode(bytes)?;
    if decoded.starts_with(&[0x10, 0, 0, 0]) {
        return tim::decode(&decoded);
    }
    adt::frame_image(&decoded)
}

/// The TIMs laid end to end in `data`.
fn split_tims(data: &[u8]) -> Result<Vec<&[u8]>> {
    let mut tims = Vec::new();
    let mut rest = data;
    while !rest.is_empty() {
        let len = tim::byte_len(rest)?;
        let (tim, tail) = rest.split_at_checked(len).context("TIM is truncated")?;
        tims.push(tim);
        rest = tail;
    }
    Ok(tims)
}

/// Pictures `itemdata.bin` holds: one ADT stream per item id, behind a
/// table of their offsets.
const CHECK_PICTURES: usize = 100;

/// CHECK's pictures in `itemdata.bin`, by item id, each decoded to its TIM.
/// The executable loads entry `id` for the item checked (0x4FE090).
fn check_pictures(data: &[u8]) -> Result<Vec<(usize, Vec<u8>)>> {
    let table = data
        .get(..CHECK_PICTURES * 4)
        .context("itemdata.bin's offset table is truncated")?;
    let offsets: Vec<usize> = table
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word) as usize)
        .collect();
    let mut out = Vec::with_capacity(CHECK_PICTURES);
    for (id, &start) in offsets.iter().enumerate() {
        let end = offsets
            .get(id + 1)
            .copied()
            .filter(|&end| end > start)
            .unwrap_or(data.len());
        let stream = data
            .get(start..end)
            .with_context(|| format!("picture {id:#04x} is past the file"))?;
        let tim = adt::decode(stream).with_context(|| format!("picture {id:#04x}"))?;
        out.push((id, tim));
    }
    Ok(out)
}

/// `Common/Data/Kage.adt`, the shadows' texture, as [`crate::shadow::KAGE_ENTRY`].
fn copy_shadow(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let path = files_in(layout.common(&["Data"]))?
        .into_iter()
        .find(|path| upper_parts(path).is_some_and(|(stem, _)| stem == "KAGE"));
    let Some(path) = path else {
        if layout.common.is_some() {
            warnings.push("no Common/Data/Kage.adt; there will be no shadows".into());
        }
        return Ok(());
    };
    let tim = adt::decode(&read(&path)?).with_context(|| format!("{}", path.display()))?;
    tally.add(writer, "shadow", crate::shadow::KAGE_ENTRY, tim)?;
    Ok(())
}

/// `Common/Data/CORE00.ESP`, `espcore.bin` and the Direct3D pages `tex216.adt`
/// and `tex316.adt`, the effects every room shares.
fn copy_core_effects(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let files = files_in(layout.common(&["Data"]))?;
    let find = |wanted: &str| {
        files
            .iter()
            .find(|path| upper_parts(path).is_some_and(|(stem, _)| stem == wanted))
    };
    let (Some(esp), Some(sheet)) = (find("CORE00"), find("ESPCORE")) else {
        if layout.common.is_some() {
            warnings.push("no Common/Data/CORE00.ESP or espcore.bin; no shared effects".into());
        }
        return Ok(());
    };
    let body = crate::esp2::core_container(&read(esp)?, &read(sheet)?)
        .with_context(|| format!("{}", esp.display()))?;
    tally.add(writer, "effect", crate::esp2::CORE_ENTRY, body)?;
    let (Some(first), Some(second)) = (find("TEX216"), find("TEX316")) else {
        warnings.push(
            "no Common/Data/tex216.adt or tex316.adt; shared effects draw from espcore.bin".into(),
        );
        return Ok(());
    };
    let body = crate::esp2::pages_entry(&[&read(first)?, &read(second)?]);
    tally.add(writer, "effect", crate::esp2::CORE_PAGES_ENTRY, body)?;
    Ok(())
}

/// `Common/Data/died*.die`, whose TIMs hold the game over's text, as
/// [`crate::die2::text_entry`]. The rest of each file isn't used.
fn copy_die_text(layout: &Layout, writer: &mut PackWriter, tally: &mut Tally) -> Result<()> {
    for path in files_in(layout.common(&["Data"]))? {
        let Some((stem, extension)) = upper_parts(&path) else {
            continue;
        };
        if extension == "DIE" {
            let entry = format!("die/{}.tim", stem.to_lowercase());
            tally.add(writer, "die", &entry, read(&path)?)?;
        }
    }
    Ok(())
}

/// `Common/Data/INIT_TBL.DAT`, the state a new game starts from.
fn copy_init_table(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let files = files_in(layout.common(&["Data"]))?;
    let Some(path) = files
        .iter()
        .find(|path| upper_parts(path).is_some_and(|(stem, _)| stem == "INIT_TBL"))
    else {
        if layout.common.is_some() {
            warnings.push("no Common/Data/INIT_TBL.DAT; a new game has no room music".into());
        }
        return Ok(());
    };
    tally.add(writer, "game", crate::bgm2::INIT_TABLE_ENTRY, read(path)?)?;
    Ok(())
}

/// `Common/DOOR/DOOR<nn>.DO2` as `door/<nn>.do2`.
fn copy_doors(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
    progress: &mut Progress,
) -> Result<()> {
    let dir = layout.common(&["DOOR"]);
    if dir.is_none() && layout.common.is_some() {
        warnings.push("no Common/DOOR directory; the doors will be missing".into());
    }
    let mut doors = Vec::new();
    for path in files_in(dir)? {
        let Some((stem, extension)) = upper_parts(&path) else {
            continue;
        };
        let id = stem
            .strip_prefix("DOOR")
            .and_then(|id| u8::from_str_radix(id, 16).ok());
        if let (Some(id), "DO2") = (id, extension.as_str()) {
            doors.push((format!("door/{id:02x}.do2"), path));
        }
    }
    progress.begin("door", doors.len() as u64);
    for (entry, path) in doors {
        tally.add(writer, "door", &entry, read(&path)?)?;
        progress.advance(&entry);
    }
    progress.end_phase();
    Ok(())
}

/// Every `*.bin` film of `Zmovie`, `Pl0/Zmovie` and `Pl1/Zmovie`, as
/// `movie/<stem>.mpg`.
fn copy_movies(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
    progress: &mut Progress,
) -> Result<()> {
    // The shared films sit beside `data` in some installs and inside it in
    // others.
    let shared = child(&layout.data, "Zmovie").or_else(|| {
        layout
            .data
            .parent()
            .and_then(|parent| child(parent, "Zmovie"))
    });
    let dirs = [
        shared,
        layout.disc(0, &["Zmovie"]),
        layout.disc(1, &["Zmovie"]),
    ];
    if dirs.iter().all(Option::is_none) {
        warnings.push("no Zmovie directory; the films will be missing".into());
    }
    let mut films = BTreeMap::new();
    for dir in dirs {
        for path in files_in(dir)? {
            if let Some((stem, extension)) = upper_parts(&path)
                && extension == "BIN"
            {
                match films.entry(format!("movie/{}.mpg", stem.to_ascii_lowercase())) {
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        slot.insert(path);
                    }
                    std::collections::btree_map::Entry::Occupied(kept) => {
                        warnings.push(format!(
                            "{}: same film name as {}; the first kept",
                            path.display(),
                            kept.get().display()
                        ));
                    }
                }
            }
        }
    }
    progress.begin("movie", films.len() as u64);
    for (entry, path) in films {
        let data = read(&path)?;
        if !format::is_mpeg_program(&data) {
            warnings.push(format!(
                "{}: not an MPEG program stream; skipped",
                path.display()
            ));
            progress.advance(&entry);
            continue;
        }
        tally.add(writer, "movie", &entry, data)?;
        progress.advance(&entry);
    }
    progress.end_phase();
    Ok(())
}

/// The six demo reels in interleaved character order:
/// `PDEMO00`, `PDEMO10`, `PDEMO01`, `PDEMO11`, `PDEMO02`, `PDEMO12`.
fn copy_demos(
    layout: &Layout,
    writer: &mut PackWriter,
    tally: &mut Tally,
    warnings: &mut Vec<String>,
    progress: &mut Progress,
) -> Result<()> {
    progress.begin("demo", 6);
    for index in 0..6usize {
        let disc = index % 2;
        let name = format!("PDEMO{disc}{}.DAT", index / 2);
        let entry = format!("demo/{index:02x}.dat");
        match layout.disc(disc, &["PLD", &name]) {
            Some(path) => tally.add(writer, "demo", &entry, read(&path)?)?,
            None if layout.discs[disc].is_some() => {
                warnings.push(format!("no Pl{disc}/PLD/{name}; {entry} will be missing"))
            }
            None => {}
        }
        progress.advance(&entry);
    }
    progress.end_phase();
    Ok(())
}

mod exe;
mod font;
mod osp;
mod text;

pub(crate) use font::STRAIGHT_QUOTE;

#[cfg(test)]
mod tests;
