//! RE 2's `Work_buffer` (`0x8FF8A0`), the memory a room's data and its enemies' works are put in, as
//! far as it can be known from the files the original loads into it.
//!
//! An enemy's work isn't cleared when it's put in play: `Sce_em_set` and the enemies' inits set most
//! of it, but not all, and what they leave keeps whatever last sat at that address. A zombie's
//! `Dest` (`+0x1C4`, `+0x1C6`) is the field that shows: its walk turns toward it until `Root_ck`
//! picks one. The works aren't in a fixed array: `Set_room` loads the room's music banks and then the
//! RDT at the start of `Work_buffer`, sets `Mem_top` to the RDT's section 2 (the PlayStation's
//! samples, which the PC doesn't use), and each `Sce_em_set` puts its work at `Mem_top` and the
//! model after it. So the memory under a new work is this room's RDT, a model this room or an earlier
//! one loaded, or what an earlier room's works and parts left. [`Heap`] keeps that image: the bytes
//! that came from a file, the parts' colour and what each work held at [`Held`]'s fields as the
//! player left its room (going back to a room most often finds its works' memory as it was). A byte no
//! modelled writer put there (what the title and the prologue left, an enemy's live matrices) is
//! unknown, and so is everything from a boot that didn't load its rooms in order (a warp, a save).
//! Where a new zombie's `Dest` sits on an unknown byte, it starts at 0, as before.
//! A plant's vine grown by `Set_enemy_work` is put at `Mem_top` too, on what the inits before it left
//! there ([`Heap::grow`]). What else goes there is followed by its length: a mirror room's copy of
//! the player ([`Heap::mirror_player`]) and the joints some inits make ([`Heap::moves`]).

use crate::scd2::host::SPLAYER_SLOT;
use std::fmt;
use std::sync::Arc;

/// `Sce_em_set`'s work: the model goes after it.
pub const WORK_SIZE: usize = 0x248;
/// One `PARTS_W`.
pub const PART_SIZE: usize = 0xAC;
/// `Dest`'s offset in a work.
pub const DEST: usize = 0x1C4;
/// `Spd_x`, `Spd_y` and `Spd_z`'s offset in a work.
pub const SPD: usize = 0x144;
/// `D_life_u`'s offset in a work.
pub const D_LIFE_U: usize = 0x151;
/// `Move_cnt` and `Hokan_flg`'s offset in a work ([`Held::motion`]).
pub const MOTION: usize = 0x14D;
/// `Life`'s offset in a work ([`Held::life`]).
pub const LIFE: usize = 0x156;
/// `L_spl`'s offset in a work ([`Held::l_spl`]), `Dir_spl` after it.
pub const L_SPL: usize = 0x1F4;
/// The offset in a work of a partner's follow point, its state word and its distance
/// ([`Held::follow`]).
pub const FOLLOW: usize = 0x218;
/// G4's counts' offsets in a work ([`Held::g4_counts`]).
pub const G4_COUNTS: [usize; 2] = [0x236, 0x23B];
/// G4's spurt of blood's offset in a work ([`Held::g4_spurt`]).
pub const G4_SPURT: usize = 0x220;
/// The offset in a work of the ten bytes [`Held::g5`] keeps.
pub const G5_HELD: usize = 0x21E;
/// A zombie's wait before it may spit (`Bite`) again, in a work ([`Held::spit_wait`]).
pub const SPIT_WAIT: usize = 0x23E;
/// The last two of an embryo's six turns, in a work: the first four are at [`FOLLOW`]
/// ([`Held::last_turns`]).
pub const LAST_TURNS: usize = 0x224;
/// What `Mirror_model_cp` leaves after a player's mirrored parts for the mirrored weapon's.
const MIRROR_WEAPON_SIZE: usize = 0xD70;
/// A part's `Poly_rgb`, which `PartsWork_link` sets to 0x808080.
const PART_POLY_RGB: usize = 0x70;
/// `Snd_bgm_main` and `Snd_bgm_sub` load their bank at `Mem_top + 0x10` (rounded down to 16 bytes),
/// with `Mem_top` at the start of `Work_buffer`.
const BGM_AT: usize = 0x10;
/// The RDT's header (8 bytes and 23 section offsets), which `Set_room` relocates.
const RDT_HEADER: usize = 100;
/// `Work_buffer`'s address, which the relocated pointers hold.
const BASE: u32 = 0x8F_F8A0;
/// How far the image goes: `Work_buffer` (0x28000 bytes) runs on into `Bg_buffer`, which ends at
/// `pCom_work` (0x9800A0). The largest RDT is 0x6FDF8 bytes. Nothing past this is kept, and a
/// `Mem_top` past it is unknown.
pub const CAP: usize = 0x9800A0 - BASE as usize;
/// The models and banks [`Files::of_pack`] keeps read at once, at most.
const CACHE_ENTRIES: usize = 64;
/// `Psp_init0`'s pointer for each of the room's `rdt[7]` sprites, ahead of the enemies' inits.
const PSP_POINTER_SIZE: usize = 4;
/// `Psp_init1`'s two packets for each, after them.
const PSP_PACKETS_SIZE: usize = 0x40;
/// A vine's turn from its plant's (`+0x220`), which its first move reads and nothing sets before.
const VINE_TURN: usize = 0x220;
/// What `Jh_set` (`0x4B4970`) puts at `Mem_top` for each point of a joint: seven vectors.
const JOINT_POINT_SIZE: usize = 7 * 8;
/// What `FUN_0048a2a0` takes at the init of a vine whose `Type`'s low byte is 0: the 10 and 13
/// points of its two joints.
const VINE_JOINTS_SIZE: usize = JOINT_POINT_SIZE * (10 + 13);
/// `Computer200`'s work, which it puts at `Mem_top` and takes back on its exit.
pub const COMPUTER_SIZE: usize = 0x53E0;

/// Where the heap reads the files the original loads: the pack's `heap/` entries
/// ([`rdt_entry`], [`tim_entry`], [`bgm_entry`]) and the enemies' EMDs.
pub trait Source: Send + Sync {
    fn read(&self, entry: &str) -> Option<Arc<[u8]>>;
}

/// The files, when the session has them. A session without them (a pack built before they were
/// kept, a test) knows no byte.
#[derive(Clone, Default)]
pub struct Files(pub Option<Arc<dyn Source>>);

impl Files {
    pub(crate) fn read(&self, entry: &str) -> Option<Arc<[u8]>> {
        self.0.as_ref()?.read(entry)
    }
}

impl fmt::Debug for Files {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "Files(..)"
        } else {
            "Files(none)"
        })
    }
}

impl PartialEq for Files {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}

impl Eq for Files {}

/// A pack the files are read from, opened again from its file so that the game state can hold it.
struct PackSource {
    pack: std::sync::Mutex<crate::pack::Pack>,
    /// The models and the music banks, which rooms load again and again.
    cache: std::sync::Mutex<std::collections::HashMap<String, Option<Arc<[u8]>>>>,
}

impl Source for PackSource {
    fn read(&self, entry: &str) -> Option<Arc<[u8]>> {
        let keep = !entry.ends_with(".rdt");
        if keep && let Some(bytes) = self.cache.lock().ok()?.get(entry) {
            return bytes.clone();
        }
        let bytes: Option<Arc<[u8]>> = self
            .pack
            .lock()
            .ok()?
            .read(entry)
            .ok()
            .map(|bytes| Arc::from(&*bytes));
        if keep {
            let mut cache = self.cache.lock().ok()?;
            if cache.len() >= CACHE_ENTRIES {
                cache.clear();
            }
            cache.insert(entry.to_owned(), bytes.clone());
        }
        bytes
    }
}

impl Files {
    /// The files of `pack`, when it keeps them (a pack converted before they were kept has no
    /// `heap/` entries) and was opened from a file.
    pub fn of_pack(pack: &crate::pack::Pack) -> Self {
        let Some(path) = pack.source() else {
            return Self(None);
        };
        // Every RE 2 install has room 100's RDT.
        if !pack.contains(&rdt_entry("1000")) {
            return Self(None);
        }
        match crate::pack::Pack::open(path) {
            Ok(pack) => Self(Some(Arc::new(PackSource {
                pack: std::sync::Mutex::new(pack),
                cache: Default::default(),
            }))),
            Err(_) => Self(None),
        }
    }
}

/// The pack entry of a room's RDT as the original loads it, by [`crate::state::RoomId::code`].
pub fn rdt_entry(code: &str) -> String {
    format!("heap/{code}.rdt")
}

/// The pack entry of an enemy's TIM as the original loads it (`pl<s>\emd<s>\em<s><id>.tim`).
pub fn tim_entry(id: u8, disc: u8) -> String {
    format!("heap/em{disc}{id:02x}.tim")
}

/// The pack entry of a music bank (`common\sound\bgm\main<nn>.bgm`, `sub_<nn>.bgm`).
pub fn bgm_entry(sub: bool, id: u8) -> String {
    let kind = if sub { "sub_" } else { "main" };
    format!("heap/{kind}{id:02x}.bgm")
}

/// The pack entry of an enemy's model, which the pack keeps as the original's file.
fn emd_entry(id: u8, disc: u8) -> String {
    format!("enemy/{id:02x}/enemy_{disc}.emd")
}

/// How many parts player `character`'s own model has, as disc `disc`'s file (or the other's, in a
/// pack that holds one) gives it to `PartsWork_set`: `Sce_mirror_init` copies them without the
/// weapon's (`Weapon_cls`).
pub fn player_parts(files: &Files, character: u8, disc: u8) -> Option<usize> {
    let pld = [disc & 1, !disc & 1]
        .into_iter()
        .find_map(|disc| files.read(&format!("player/{character:02x}/model_{disc}.pld")))?;
    let word = |at: usize| {
        let word = pld.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes(word.try_into().unwrap()) as usize)
    };
    // The file's third section is its TMD.
    let tmd = word(word(0)?.checked_add(8)?)?;
    Some(word(tmd.checked_add(8)?)? >> 1)
}

/// The bytes, and which of them are known.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Image {
    bytes: Vec<u8>,
    known: Vec<bool>,
}

impl Image {
    /// Grow to `end`, up to [`CAP`]; returns how far the image goes.
    fn reach(&mut self, end: usize) -> usize {
        let end = end.min(CAP);
        if self.bytes.len() < end {
            self.bytes.resize(end, 0);
            self.known.resize(end, false);
        }
        self.bytes.len()
    }

    /// Write `data` at `at`; what goes past [`CAP`] is dropped.
    fn write(&mut self, at: usize, data: &[u8]) {
        let end = at.saturating_add(data.len());
        let end = end.min(self.reach(end));
        if at >= end {
            return;
        }
        let len = end - at;
        self.bytes[at..end].copy_from_slice(&data[..len]);
        self.known[at..end].fill(true);
    }

    /// Add `by` to the word at `at` (a relocation): known when the word was.
    fn relocate(&mut self, at: usize, by: u32) {
        match self.word(at) {
            Some(word) => self.write(at, &word.wrapping_add(by).to_le_bytes()),
            None => self.forget(at, 4),
        }
    }

    fn forget(&mut self, at: usize, len: usize) {
        let end = at.saturating_add(len).min(self.known.len());
        if at < end {
            self.known[at..end].fill(false);
        }
    }

    fn copy_within(&mut self, from: usize, len: usize, to: usize) {
        let end = self.reach(from.max(to).saturating_add(len));
        let len = len.min(end.saturating_sub(from.max(to)));
        if len == 0 {
            return;
        }
        self.bytes.copy_within(from..from + len, to);
        self.known.copy_within(from..from + len, to);
    }

    fn word(&self, at: usize) -> Option<u32> {
        let known = self.known.get(at..at.checked_add(4)?)?;
        known
            .iter()
            .all(|&k| k)
            .then(|| u32::from_le_bytes(self.bytes[at..at + 4].try_into().unwrap()))
    }
}

/// What a new work's memory held at the fields some inits leave as they find them, each when it's
/// known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Held {
    /// The work's `Model_type`, by `Heap::model_type`.
    pub model_type: u8,
    /// `Dest`, which neither `Sce_em_set` nor the zombies' inits set.
    pub dest: Option<[i16; 2]>,
    /// `Spd_x`, `Spd_y` and `Spd_z`, which a zombie, a licker, a character and a few others keep
    /// until their first move (an embryo only the last two). Each word on its own: `Em_Zombie`
    /// tests `Spd_x` alone.
    pub spd: [Option<i16>; 3],
    /// `D_life_u`, which nothing writes for a character until a hit but the
    /// inits of five ids (`Spl_in41`, `Spl_in45` and `Spl_in5a`).
    pub d_life_u: Option<u8>,
    /// `Move_cnt` and `Hokan_flg`: `Sce_em_set` clears `Move_no` before them, but not them, and an
    /// eating dog plays the frame of clip 0 they name first, and room 603's burning arm poses from
    /// it.
    pub motion: Option<[u8; 2]>,
    /// `Life`, which the inits of three props (the ids 0x2C, 0x3E and 0x3F) don't set.
    pub life: Option<i16>,
    /// `L_spl`, which `Sce_em_set` clears but `Set_enemy_work` doesn't: only a partner's
    /// `Spl_enemy_ck` writes it after.
    pub l_spl: Option<u32>,
    /// `Dir_spl`, which neither clears. It is read only once `L_spl` has been written.
    pub dir_spl: Option<u16>,
    /// `+0x236` and `+0x23b`, the two counts of G4's that its init doesn't set: the leaps it has
    /// left from ledge to ledge, and the pounces it has chosen since its last leap to one.
    pub g4_counts: [Option<u8>; 2],
    /// `+0x220` to `+0x223`: the step of the spurt a magnum starts in G4, its drops so far and
    /// its direction (a word), which its init doesn't set either.
    pub g4_spurt: Option<[u8; 4]>,
    /// `+0x21E` to `+0x227`, of which G5's init sets only `+0x223` to `+0x225`: the speed and the
    /// place of its core's sway, what its hits have added up to with the ticks to the next step
    /// down, and its flags' word.
    pub g5: [Option<u8>; 10],
    /// `+0x218` to `+0x21F`: a partner's follow point (x, z), the state word whose low two bits
    /// choose it and her distance from it, which `_Spl`'s first `Spl_Root_ck_sys` reads before
    /// `Spl_Init`.
    pub follow: Option<[i16; 4]>,
    /// `+0x220`, a grown vine's turn from its plant's until its first move.
    pub vine_turn: Option<i16>,
    /// `+0x23E`: the ticks before a zombie may spit, which no init sets.
    pub spit_wait: Option<u8>,
    /// `+0x224` and `+0x226`: the last two of the six turns an embryo's crawl goes by, after
    /// `follow`'s four. No init sets them.
    pub last_turns: Option<[i16; 2]>,
}

impl Held {
    /// `spd` with the words the memory held over it.
    pub fn speed_over(&self, spd: [i16; 3]) -> [i16; 3] {
        std::array::from_fn(|i| self.spd[i].unwrap_or(spd[i]))
    }

    /// What the memory under a work at `at` holds.
    fn under(image: &Image, at: usize, model_type: u8) -> Self {
        Self {
            model_type,
            dest: words(image, at + DEST),
            spd: std::array::from_fn(|i| words(image, at + SPD + 2 * i).map(|[word]| word)),
            d_life_u: byte(image, at + D_LIFE_U),
            motion: byte(image, at + MOTION)
                .zip(byte(image, at + MOTION + 1))
                .map(<[u8; 2]>::from),
            life: words(image, at + LIFE).map(|[life]| life),
            l_spl: image.word(at + L_SPL),
            dir_spl: words(image, at + L_SPL + 4).map(|[dir]| dir as u16),
            g4_counts: G4_COUNTS.map(|offset| byte(image, at + offset)),
            g4_spurt: words(image, at + G4_SPURT).map(|[step, dir]: [i16; 2]| {
                let ([step, drops], [low, high]) = (step.to_le_bytes(), dir.to_le_bytes());
                [step, drops, low, high]
            }),
            g5: std::array::from_fn(|i| byte(image, at + G5_HELD + i)),
            follow: words(image, at + FOLLOW),
            vine_turn: words(image, at + VINE_TURN).map(|[turn]| turn),
            spit_wait: byte(image, at + SPIT_WAIT),
            last_turns: words(image, at + LAST_TURNS),
        }
    }

    /// A work at `at`, which started with `start`, ends its room with these. One that was unknown
    /// at the start and is still 0 hasn't been set, so it stays unknown.
    fn leave(&self, image: &mut Image, at: usize, start: &Self) {
        fn put<const N: usize>(image: &mut Image, at: usize, now: Option<[u8; N]>, known: bool) {
            if let Some(now) = now.filter(|now| known || *now != [0; N]) {
                image.write(at, &now);
            }
        }
        let bytes = |words: [i16; 2]| {
            let [a, b] = words.map(i16::to_le_bytes);
            [a[0], a[1], b[0], b[1]]
        };
        put(image, at + DEST, self.dest.map(bytes), start.dest.is_some());
        for (i, (now, held)) in self.spd.iter().zip(start.spd).enumerate() {
            let now = now.map(i16::to_le_bytes);
            put(image, at + SPD + 2 * i, now, held.is_some());
        }
        let life = self.d_life_u.map(|life| [life]);
        put(image, at + D_LIFE_U, life, start.d_life_u.is_some());
        put(image, at + MOTION, self.motion, start.motion.is_some());
        let wait = self.spit_wait.map(|wait| [wait]);
        put(image, at + SPIT_WAIT, wait, start.spit_wait.is_some());
    }
}

/// The byte at `at`, when it's known.
fn byte(image: &Image, at: usize) -> Option<u8> {
    image
        .known
        .get(at)
        .copied()
        .unwrap_or(false)
        .then(|| image.bytes[at])
}

/// The `N` signed words at `at`, when every byte is known.
fn words<const N: usize>(image: &Image, at: usize) -> Option<[i16; N]> {
    let known = image.known.get(at..at.checked_add(N * 2)?)?;
    known.iter().all(|&k| k).then(|| {
        std::array::from_fn(|i| {
            i16::from_le_bytes([image.bytes[at + 2 * i], image.bytes[at + 2 * i + 1]])
        })
    })
}

/// A work put in play this room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Work {
    slot: usize,
    at: usize,
    id: u8,
    /// Its parts, 0 while they aren't known.
    parts: usize,
    /// What its memory held as it was put in play.
    start: Held,
}

/// The model `Sce_em_set` loaded last (`C_id`), which the next work of the same id shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Model {
    id: u8,
    parts: usize,
}

/// Where a room's RDT has its RBJ section (`rdt + 0x60`), its section 0 (`rdt + 8`) and its section
/// 2 (`rdt + 0x10`), which `Replace_rdt` leaves alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RbjSections {
    rbj: usize,
    effects: usize,
    end: usize,
}

/// See the module docs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Heap {
    /// Copied on write: a game state's clone shares it.
    image: Arc<Image>,
    /// The session has no sound device (`DirectSoundEnable` 0): no bank is loaded.
    pub silent: bool,
    /// `Mem_top`'s offset in `Work_buffer`, while it's known.
    top: Option<usize>,
    model: Option<Model>,
    /// `C_id`: the id of the last `Sce_em_set`.
    id: Option<u8>,
    /// `C_kind`, as `Em_kind_search` gives it.
    kind: u8,
    /// `Bgm`: the music word `Snd_bgm_set` last set, when it's known.
    bgm: Option<u16>,
    /// The room's works, in the order they were put in play.
    works: Vec<Work>,
    /// A work put in play by the load's scripts has an init that allocates an unknown length after
    /// it, at its first move: `Mem_top` stops being known once the load ends.
    pending_init: bool,
    /// The RDT's sprites (`rdt[7]`), for [`Heap::after_load`].
    sprites: u8,
    /// Between [`Heap::after_load`] and [`Heap::after_inits`]: `Psp_init1` is still to come.
    in_inits: bool,
    /// The slots of the works whose init is still to run and the length it takes at `Mem_top`
    /// ([`init_size`], [`VINE_JOINTS_SIZE`]).
    inits: Vec<(usize, usize)>,
    /// The RDT's sections [`Heap::rbj_reset`] moves.
    rbj: Option<RbjSections>,
    /// Where `Mem_top` last was, once it stops being known: what the room put from there on isn't
    /// followed, so the image isn't what is there ([`Heap::byte`]).
    lost: Option<usize>,
    /// The image as the load found it, so that a load whose init runs again (a setup script's flags)
    /// starts from it again.
    before: Option<(Arc<Image>, Option<u16>)>,
}

impl Heap {
    /// Nothing known: the new game's first room, a warp, a load.
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// `Set_room`'s writes before the room's scripts: the music banks `Snd_bgm_set` loads for the
    /// room's music word (`bgm`), the RDT, and `Mem_top` at its section 2. `again` is a load whose
    /// init runs a second time, which starts from the image the first found.
    pub fn enter_room(&mut self, files: &Files, code: &str, bgm: u16, again: bool) {
        if let Some(lost) = self.lost.take() {
            // The last room's: what went there isn't known here either.
            Arc::make_mut(&mut self.image).forget(lost, CAP);
        }
        if again && let Some((image, word)) = self.before.clone() {
            self.image = image;
            self.bgm = word;
        }
        self.before = Some((Arc::clone(&self.image), self.bgm));
        self.works.clear();
        self.pending_init = false;
        self.in_inits = false;
        self.inits.clear();
        self.model = None;
        self.id = None;
        self.kind = 0xFF;
        self.top = None;
        self.rbj = None;
        self.load_bgm(files, bgm);
        let Some(rdt) = files.read(&rdt_entry(code)) else {
            // Without the room's bytes nothing after them is known.
            self.image = Default::default();
            return;
        };
        self.sprites = rdt.get(7).copied().unwrap_or(0);
        let image = Arc::make_mut(&mut self.image);
        image.write(0, &rdt);
        relocate_rdt(image, &rdt);
        let section = |slot: usize| {
            let at = 8 + slot * 4;
            rdt.get(at..at + 4)
                .map(|word| u32::from_le_bytes(word.try_into().unwrap()) as usize)
        };
        let top = section(2).filter(|&vb| vb != 0).unwrap_or(rdt.len());
        self.rbj = section(22)
            .filter(|&rbj| rbj != 0)
            .zip(section(0))
            .map(|(rbj, effects)| RbjSections {
                rbj,
                effects,
                end: top,
            });
        self.top = Some(top).filter(|&top| top < CAP);
    }

    /// `rbj_reset` (`Replace_rdt`, `0x4DEFF0`): the RBJ section keeps the banks whose bits of
    /// `dropped` (`fg_rbj_set`, from its top bit) are down, moved down over the others, with their
    /// table after them; then sections 0 and 1 (up to section 2) are copied down and their pointers
    /// and `Mem_top` with them. The copy goes to the new end times four (the original adds the
    /// offset to an `int *`), not to where the pointers say.
    pub fn rbj_reset(&mut self, dropped: u32) {
        let Some(sections) = self.rbj else {
            return;
        };
        let image = Arc::make_mut(&mut self.image);
        let RbjSections { rbj, effects, end } = sections;
        self.top = if rbj < effects && effects <= end {
            replace_rdt(image, sections, dropped).filter(|&top| top < CAP)
        } else {
            None
        };
        if self.top.is_none() {
            // A table or an order of the sections no room has: what it would move is unknown.
            image.forget(rbj, usize::MAX / 2);
        }
    }

    /// `Snd_bgm_set`: `Snd_bgm_main` loads the main bank when its id changed, and `Snd_bgm_sub` the
    /// sub bank when its id changed or the main was loaded, both at [`BGM_AT`]; an id of 0xFF loads
    /// nothing. (`Snd_bgm_set` returns early under `fg_system`'s 0x2000, the attract demos, which
    /// don't play rooms here. A new game's `Snd_sys_init_sub2` sets `Bgm` to 0xFFFF, so its first room
    /// loads both banks; arklay leaves that room's banks unknown, which changes no run's `Dest`.)
    /// Without a sound device it returns at once.
    fn load_bgm(&mut self, files: &Files, word: u16) {
        if self.silent {
            return;
        }
        let [main, sub] = word.to_le_bytes();
        let last = self.bgm.map(u16::to_le_bytes);
        self.bgm = Some(word);
        let image = Arc::make_mut(&mut self.image);
        let load = |sub_bank: bool, id: u8, image: &mut Image| {
            if id == 0xFF {
                return;
            }
            match files.read(&bgm_entry(sub_bank, id & 0x3F)) {
                Some(bytes) => image.write(BGM_AT, &bytes),
                None => image.forget(BGM_AT, usize::MAX / 2),
            }
        };
        let Some([last_main, last_sub]) = last else {
            // Whether the banks load depends on the music before: what they'd write isn't known.
            image.forget(BGM_AT, usize::MAX / 2);
            return;
        };
        let main_loaded = main & 0x3F != last_main & 0x3F;
        if main_loaded {
            load(false, main, image);
        }
        if main_loaded || sub & 0x3F != last_sub & 0x3F {
            load(true, sub, image);
        }
    }

    /// `Sce_em_set` where the id isn't the last one's: a kind that differs from the last clears the
    /// script's `Model_type`'s 0x80, which is there to share the last kind's animations. A zombie
    /// 0x1F left with neither that nor 0x40 draws its skin (`Em10_Init`).
    fn model_type(&mut self, id: u8, model_type: u8) -> u8 {
        if self.id == Some(id) {
            return model_type;
        }
        self.id = Some(id);
        // `Em_kind_search` only ever finds id 0x10: its loop stops at the first entry whose next id
        // isn't 0xFF.
        let kind = if id == 0x10 { 0x10 } else { 0x80 };
        if std::mem::replace(&mut self.kind, kind) == kind {
            model_type
        } else {
            model_type & 0x7F
        }
    }

    /// `Sce_em_set` puts enemy `id` (model type `model_type`, as the script gives it) in `slot`: its
    /// work at `Mem_top`, its model after it unless the last `Sce_em_set` loaded the same id, and its
    /// parts. Returns what the work's memory holds ([`Held`]). `disc` is the scenario's (0 Leon,
    /// 1 Claire), whose folder the files come from, and `file` the model's there ([`model_file`]);
    /// `mirror` is `fg_status`'s 0x10000, with which
    /// `Mirror_model_cp` copies the parts after themselves; `loading` is a set by the load's scripts.
    #[allow(clippy::too_many_arguments)]
    pub fn em_set(
        &mut self,
        files: &Files,
        slot: usize,
        id: u8,
        file: u8,
        model_type: u8,
        disc: u8,
        mirror: bool,
        loading: bool,
    ) -> Held {
        if !loading {
            self.after_inits();
        }
        let model_type = self.model_type(id, model_type);
        let Some(at) = self.top else {
            self.forget_slot(slot);
            return Held {
                model_type,
                ..Held::default()
            };
        };
        // The slot's pointer goes to the new work: an init its last one still waits for never runs.
        self.inits.retain(|&(waiting, _)| waiting != slot);
        let image = Arc::make_mut(&mut self.image);
        let held = Held::under(image, at, model_type);
        self.works.push(Work {
            slot,
            at,
            id,
            parts: 0,
            start: held,
        });
        image.forget(at, WORK_SIZE);
        let buffer = at + WORK_SIZE;
        let parts = match self.model.filter(|model| model.id == id) {
            Some(model) => {
                self.top = Some(buffer);
                model.parts
            }
            None => match load_model(image, files, buffer, file, model_type, disc) {
                Some((end, parts)) => {
                    self.model = Some(Model { id, parts });
                    self.top = Some(end);
                    parts
                }
                None => {
                    self.model = None;
                    self.lose_top(buffer);
                    return held;
                }
            },
        };
        let Some(top) = self.top.filter(|&top| top < CAP) else {
            self.top = None;
            return held;
        };
        if let Some(work) = self.works.last_mut() {
            work.parts = parts;
        }
        let mut end = set_parts(image, top, parts);
        if mirror {
            // `Mirror_model_cp`: the mirror's parts are a copy of the work's, after them, and a
            // player's are followed by its mirrored weapon's (0xD70 bytes).
            image.copy_within(top, parts * PART_SIZE, end);
            end += parts * PART_SIZE;
            if id < 0x10 {
                image.forget(end, MIRROR_WEAPON_SIZE);
                end += MIRROR_WEAPON_SIZE;
            }
        }
        self.top = Some(end).filter(|&top| top < CAP);
        match init_size(id) {
            Some(0) => {}
            Some(size) => self.inits.push((slot, size)),
            // An init whose length isn't known, at its first move.
            None if loading => self.pending_init = true,
            None => self.lose_top(end),
        }
        held
    }

    /// The scripts put the vine in `slot` in play with its `Type`'s low byte 0: its init takes the
    /// 0x508 bytes of its joints at `Mem_top`.
    pub fn vine_joints(&mut self, slot: usize) {
        self.inits.push((slot, VINE_JOINTS_SIZE));
    }

    /// The scripts put Ada in `slot` with her `Type`'s low byte's 0x80, with which her init leaves
    /// out `Aida_Jh_init` (`0x4EFDCC`): nothing goes at `Mem_top` for her. No room does.
    pub fn no_joints(&mut self, slot: usize) {
        self.inits.retain(|&(waiting, _)| waiting != slot);
    }

    /// The work in `slot` moves: at the first since the scripts put it in play, its init runs.
    pub fn moves(&mut self, slot: usize) {
        self.run_inits(|queued| queued == slot);
    }

    /// `Set_enemy_work` puts a work of the last one of its id's model in `slot`, for the work in
    /// `parent`: at `Mem_top`, its parts after it. `loading` is `Em_init_move`'s pass, which has run
    /// the inits of the slots under `parent` by then. Returns what the work's memory holds.
    pub fn grow(&mut self, slot: usize, id: u8, parent: usize, loading: bool) -> Held {
        if loading {
            // In their order: the partner's before the enemies'.
            self.run_inits(|slot| slot < parent || slot == SPLAYER_SLOT);
        } else {
            self.after_inits();
        }
        let Some(at) = self.top else {
            self.forget_slot(slot);
            return Held::default();
        };
        let parts = self.works.iter().rev().find(|work| work.id == id);
        let parts = parts.map_or(0, |work| work.parts);
        let image = Arc::make_mut(&mut self.image);
        let held = Held::under(image, at, 0);
        self.works.push(Work {
            slot,
            at,
            id,
            parts,
            start: held,
        });
        image.forget(at, WORK_SIZE);
        if parts == 0 {
            // Without its parts' count, where it ends isn't known.
            self.lose_top(at + WORK_SIZE);
        } else {
            self.top = Some(set_parts(image, at + WORK_SIZE, parts)).filter(|&top| top < CAP);
        }
        held
    }

    /// `slot` is given a work whose place isn't known: what it leaves says nothing of the works the
    /// slot had before it.
    fn forget_slot(&mut self, slot: usize) {
        self.works.retain(|work| work.slot != slot);
    }

    /// Something that isn't followed goes to `Mem_top`, at `from`: nothing from there on is known
    /// for the rest of the room, and neither is `Mem_top`.
    fn lose_top(&mut self, from: usize) {
        self.top = None;
        self.lost = Some(self.lost.map_or(from, |lost| lost.min(from)));
    }

    /// The inits still to run of the works in the slots `run` takes: what they put at `Mem_top`
    /// (their joints' vectors, turned each frame) isn't known, but where it ends is.
    fn run_inits(&mut self, run: impl Fn(usize) -> bool) {
        let mut len = 0;
        self.inits.retain(|&(slot, size)| {
            let runs = run(slot);
            len += if runs { size } else { 0 };
            !runs
        });
        self.take(len);
    }

    /// `len` bytes at `Mem_top` go to something this doesn't follow, for the rest of the room.
    fn take(&mut self, len: usize) {
        if let Some(top) = self.top {
            Arc::make_mut(&mut self.image).forget(top, len);
            self.top = Some(top + len).filter(|&top| top < CAP);
        }
    }

    /// `Sce_mirror_init`, which the load's scripts are followed by when `fg_status`'s 0x10000 is up:
    /// a copy of the player's `parts` ([`player_parts`]) goes to `Mem_top` (`Mirror_model_cp`), with
    /// room for the mirrored weapon's. Where their number isn't known, neither is where it ends.
    pub fn mirror_player(&mut self, parts: Option<usize>) {
        match (parts, self.top) {
            (Some(parts), _) => self.take(parts * PART_SIZE + MIRROR_WEAPON_SIZE),
            (None, Some(top)) => self.lose_top(top),
            (None, None) => {}
        }
    }

    /// `Psp_init0`, after the load's scripts: a pointer for each of the RDT's `rdt[7]` sprites. The
    /// enemies' inits (`Em_init_move`) are next, and [`Self::after_inits`] what follows them.
    pub fn after_load(&mut self) {
        let sprites = usize::from(self.sprites);
        self.take(sprites * PSP_POINTER_SIZE);
        if std::mem::take(&mut self.pending_init) {
            // How much the inits take isn't known, so nor is where the packets go: at least their
            // length past the pointers is written, by the inits or by them.
            let from = self.top;
            self.take(sprites * PSP_PACKETS_SIZE);
            if let Some(from) = from {
                self.lose_top(from);
            }
        }
        self.in_inits = true;
    }

    /// `Em_init_move` has run the enemies' inits: `Psp_init1`'s two packets for each sprite. Nothing
    /// once the load is over.
    pub fn after_inits(&mut self) {
        if std::mem::take(&mut self.in_inits) {
            self.run_inits(|_| true);
            self.take(usize::from(self.sprites) * PSP_PACKETS_SIZE);
        }
    }

    /// The byte at `Mem_top + offset`, when it's known.
    pub fn top_byte(&self, offset: usize) -> Option<u8> {
        self.byte(self.top? + offset)
    }

    /// The byte at `at`, counted from the room's RDT, when it's known: past where `Mem_top` was
    /// lost, nothing is.
    pub fn byte(&self, at: usize) -> Option<u8> {
        if self.lost.is_some_and(|lost| at >= lost) {
            return None;
        }
        byte(&self.image, at)
    }

    /// Something writes `value` at `at`, counted from the room's RDT.
    pub fn write_byte(&mut self, at: usize, value: u8) {
        Arc::make_mut(&mut self.image).write(at, &[value]);
    }

    /// Write `byte` at `Mem_top + offset`, when `Mem_top` is known.
    pub fn write_top_byte(&mut self, offset: usize, byte: u8) {
        if let Some(top) = self.top {
            Arc::make_mut(&mut self.image).write(top + offset, &[byte]);
        }
    }

    /// Something writes `len` bytes the model doesn't follow at `Mem_top` and gives them back
    /// (the computer's work).
    pub fn scratch(&mut self, len: usize) {
        if let Some(top) = self.top {
            Arc::make_mut(&mut self.image).forget(top, len);
        }
    }

    /// The room ends: each work's memory keeps what it holds then. `now` gives the fields of
    /// [`Held`] the work in a slot is known to hold, or `None` for a slot that holds none now.
    pub fn leave_room(&mut self, now: impl Fn(usize) -> Option<Held>) {
        self.before = None;
        let works = std::mem::take(&mut self.works);
        let image = Arc::make_mut(&mut self.image);
        for (index, work) in works.iter().enumerate() {
            // A slot given another work since says nothing of this one, whose fields stay unknown.
            let last = works[index + 1..]
                .iter()
                .all(|later| later.slot != work.slot);
            if last && let Some(now) = now(work.slot) {
                now.leave(image, work.at, &work.start);
            }
        }
    }
}

/// `PartsWork_set` and `PartsWork_link` for `parts` parts at `at`: their fields are unknown but for
/// `Poly_rgb`. Returns where they end.
fn set_parts(image: &mut Image, at: usize, parts: usize) -> usize {
    image.forget(at, parts * PART_SIZE);
    for part in 0..parts {
        image.write(
            at + part * PART_SIZE + PART_POLY_RGB,
            &0x80_8080u32.to_le_bytes(),
        );
    }
    at + parts * PART_SIZE
}

/// [`crate::rdt2::replace::replace_rdt`] on the image, whose RDT is at its start with its offsets
/// made pointers: returns `Mem_top`, or `None` when the RDT isn't one it can walk.
fn replace_rdt(image: &mut Image, sections: RbjSections, dropped: u32) -> Option<usize> {
    let RbjSections { rbj, end, .. } = sections;
    let raw = |at: usize| Some(image.word(at)?.wrapping_sub(BASE));
    let header = [
        (8, raw(8)?),
        (0xC, raw(0xC)?),
        (0x10, end as u32),
        (0x60, rbj as u32),
    ];
    // Twice, with the bytes nobody knows as 0 and as 0xFF: what comes out the same is known.
    let run = |unknown: u8| {
        let known = image.known.iter().copied().chain(std::iter::repeat(false));
        let bytes = image.bytes.iter().copied().chain(std::iter::repeat(0));
        let mut bytes: Vec<u8> = bytes
            .zip(known)
            .map(|(byte, known)| if known { byte } else { unknown })
            .take(CAP)
            .collect();
        for (at, offset) in header {
            bytes[at..at + 4].copy_from_slice(&offset.to_le_bytes());
        }
        let replaced = crate::rdt2::replace::replace_rdt(&mut bytes, dropped)?;
        Some((bytes, replaced))
    };
    let (low, replaced) = run(0)?;
    let (high, other) = run(0xFF)?;
    if replaced != other {
        return None;
    }
    // From the banks on: its last copy goes four times as far into the section as the pointers say.
    let moved = end.max(rbj + (replaced.edt - rbj) * 4 + end - header[0].1 as usize);
    for at in rbj..moved.min(CAP) {
        if low[at] == high[at] {
            image.write(at, &low[at..=at]);
        } else {
            image.forget(at, 1);
        }
    }
    for (at, offset) in [(8, replaced.edt), (0xC, replaced.vh)] {
        image.write(at, &BASE.wrapping_add(offset as u32).to_le_bytes());
    }
    Some(replaced.top)
}

/// `Emd_load` into `buffer`: the TIM, then the EMD over it, the model type's moves (0x80 moves the
/// TMD down to the first sub-animation's offset, 0x40 moves what follows the sub-animations down
/// over the main ones), and `Mem_top` past the TMD. Returns that end and the parts' count.
fn load_model(
    image: &mut Image,
    files: &Files,
    buffer: usize,
    id: u8,
    model_type: u8,
    disc: u8,
) -> Option<(usize, usize)> {
    match files.read(&tim_entry(id, disc)) {
        Some(tim) => image.write(buffer, &tim),
        None => image.forget(buffer, 0x40000),
    }
    let emd = files.read(&emd_entry(id, disc))?;
    image.write(buffer, &emd);
    let word = |at: usize| {
        emd.get(at..at + 4)
            .map(|word| u32::from_le_bytes(word.try_into().unwrap()) as usize)
    };
    let footer = word(0)?;
    let sections: Vec<usize> = (0..8)
        .map(|k| word(footer + k * 4))
        .collect::<Option<_>>()?;
    let (main_seq, sub0_seq, tmd) = (sections[1], sections[3], sections[7]);
    if tmd > emd.len() || sub0_seq > tmd || main_seq > sub0_seq {
        return None;
    }
    let mut tmd_at = tmd;
    if model_type & 0x80 != 0 {
        image.copy_within(buffer + tmd, emd.len() - tmd, buffer + sub0_seq);
        tmd_at = sub0_seq;
    }
    if model_type & 0x40 != 0 {
        image.copy_within(buffer + sub0_seq, emd.len() - sub0_seq, buffer + main_seq);
        tmd_at -= sub0_seq - main_seq;
    }
    let tmd = buffer + tmd_at;
    let size = image.word(tmd)? as usize;
    let parts = image.word(tmd + 8)? as usize >> 1;
    map_tmd(image, tmd);
    Some((tmd + (size & !3), parts))
}

/// `Mapping_tmd`'s `mapModelingData(tmd + 4)`: the word at `tmd + 4` becomes 1, and each of the
/// `word(tmd + 8)` objects (0x1C bytes from `tmd + 0xC`) has `tmd + 0xC`'s address added to its
/// dwords 0, 2, 4 and 6.
fn map_tmd(image: &mut Image, tmd: usize) {
    let objects = image.word(tmd + 8);
    image.write(tmd + 4, &1u32.to_le_bytes());
    let table = tmd + 0xC;
    let Some(objects) = objects.map(|n| n as usize).filter(|&n| n != 0) else {
        // An unknown count, or 0 (where the original's loop runs on): the table is unknown.
        image.forget(table, CAP);
        return;
    };
    let by = BASE.wrapping_add(table as u32);
    for object in 0..objects.min(CAP / 0x1C) {
        for dword in [0, 2, 4, 6] {
            image.relocate(table + object * 0x1C + dword * 4, by);
        }
    }
}

/// `Set_room`'s relocations: the header's nonzero section offsets, the `+0x1C` word of each of
/// section 7's `rdt[1]` 0x20-byte entries, and both words of each of section 10's `rdt[2]` 8-byte
/// pairs, each made an address in `Work_buffer`.
fn relocate_rdt(image: &mut Image, rdt: &[u8]) {
    let word = |at: usize| {
        rdt.get(at..at + 4)
            .map(|word| u32::from_le_bytes(word.try_into().unwrap()) as usize)
    };
    for at in (8..RDT_HEADER).step_by(4) {
        if word(at).is_some_and(|offset| offset != 0) {
            image.relocate(at, BASE);
        }
    }
    let count = |at: usize| usize::from(rdt.get(at).copied().unwrap_or(0));
    if count(1) != 0
        && let Some(cameras) = word(8 + 7 * 4)
    {
        for entry in 0..count(1) {
            image.relocate(cameras + 0x1C + entry * 0x20, BASE);
        }
    }
    if count(2) != 0
        && let Some(models) = word(8 + 10 * 4)
    {
        for pair in 0..count(2) {
            image.relocate(models + pair * 8, BASE);
            image.relocate(models + pair * 8 + 4, BASE);
        }
    }
}

/// The file `Emd_load` (`0x4B1660`) reads the model of `id` from: ids 0x50 to 0x5A take another
/// character's with a zapping flag up (`flag`). The TIM and the EMD both go by it, and `C_id` by the
/// script's.
pub fn model_file(id: u8, flag: impl Fn(u8) -> bool) -> u8 {
    match id {
        0x50..=0x5A if id & 1 == 0 && flag(0xF) => 0x5A,
        0x50..=0x5A if id & 1 == 0 && flag(5) => 0x58,
        0x50..=0x5A if id & 1 == 1 && flag(6) => 0x59,
        _ => id,
    }
}

/// How much the id's init puts at `Mem_top` at its first move, when it's known: `Jh_set`'s vectors
/// for the points of its joints, or nothing. Those that write `Mem_top` are Mr. X's (`0x47D440`: 34,
/// 38, 38, 2 and 2 points), `Em_28`'s (`0x4771D0`: 52), G4's (`0x49B920`: 61), Ada's for both her ids
/// (`0x4EFC70`: 73, 23, 23, 18 and 18, but for [`Heap::no_joints`]) and the vines' ([`Heap::vine_joints`]). What an enemy makes with `Set_enemy_work` goes by [`Heap::grow`].
/// Not followed: G5's (`0x4A4760`, `0x4A89B0`), whose joints wait on a word of slot 1's work and
/// whose arms make their own works, Leon's as a partner (`0x4F02E0`, id 0x5A), whom no room places,
/// and ids no room's scripts use.
fn init_size(id: u8) -> Option<usize> {
    let points = match id {
        0x2A => 34 + 38 + 38 + 2 + 2,
        0x28 => 52,
        0x34 => 61,
        0x41 | 0x43 => 73 + 23 + 23 + 18 + 18,
        0x10..=0x31 | 0x33 | 0x39..=0x3B | 0x3E..=0x59 => 0,
        _ => return None,
    };
    Some(points * JOINT_POINT_SIZE)
}

#[cfg(test)]
pub(crate) mod tests;
