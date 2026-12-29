//! RE2 sound effects: the `.sap` sound banks and `bio2.exe`'s SE dispatch.
//!
//! The PC release keeps each bank's sounds as one `.sap` under
//! `Common/Sound` (see [`crate::sap`]: a WAV per mask bit, the bit being the
//! slot). `pack convert game` writes every bank as one WAV per slot, named as the
//! executable formats the source file (`SsLoadSap`) but with the bank number
//! in hex, the way the rest of the pack numbers things:
//!
//! | source | entry | kind |
//! |---|---|---|
//! | `door/door%02d.sap` | `sound/door/<id:02x>/<slot:02x>.wav` | 0, 4 slots |
//! | `arms/weapon%02d.sap` | `sound/arms/<id:02x>/<slot:02x>.wav` | 1, 32 slots |
//! | `room/room%d%02x.sap` | `sound/room/<stage><room:02x>/<slot:02x>.wav` | 2, 48 slots |
//! | `room/fs%02d.sap` | `sound/step/<id:02x>/<slot:02x>.wav` | room slots 23-31 |
//! | `enemy/enemy%02d.sap` | `sound/enemy/<id:02x>/<slot:02x>.wav` | 3, 32 slots |
//! | `core/core%02d.sap` | `sound/core/<id:02x>/<slot:02x>.wav` | 4, 22 slots |
//! | `{arms,enemy,core}/*.EDH` | `sound/<kind>/<id:02x>/bank.edh` | |
//! | RDT sections 0 and 1 | `room/<id>/sound.edh` | |
//!
//! The `.sap` names count in decimal (`enemy37.sap`) and the `.EDH` names in
//! hex (`enem25.edh`) for the same bank, so both land in `sound/enemy/25/`.
//! The room bank's `<stage>` is the stage number (`1`-`7`); `room000` is a
//! shared bank some rooms add on top of their own.
//!
//! An EDH ([`Edh`]) is a bank's sound table (the EDT, four bytes per slot)
//! followed by a PlayStation VAB header (VH), whose tone attributes give each
//! slot's volume. A room carries its EDT and VH in its RDT's first two
//! sections; the converter stores them in the same layout.
//!
//! [`Banks`] mirrors the executable's buffer arrays (`BufferDoor`,
//! `BufferArms`, `BufferRoom`, `BufferEnemy`, `BufferCore`) as `SsLoadBanks`
//! fills them, and [`Banks::play`] resolves a `Snd_se_on` sound id to the
//! slot's pack stem and gain. The per-room special cases in `Snd_se_on` and
//! `SsPlay` (room 70A's slot shift, the forced volumes of a few rooms) are not
//! modelled yet.

use anyhow::{Result, ensure};

use crate::pack::{AssetClass, Pack};

/// The pack folder every bank sits under.
pub const DIR: &str = "sound";

/// The footstep sets' folder under [`DIR`].
pub const STEP_FOLDER: &str = "step";

/// A bank's sound table and VAB header, beside its slots.
pub const EDH_NAME: &str = "bank.edh";

/// A room's sound table and VAB header, in its room folder.
pub const ROOM_EDH_NAME: &str = "sound.edh";

/// The slots a room bank's footstep sets fill: set `n` of the room's three
/// (`footstep_tbl`) starts at slot `23 + 3n` (`SsLoadSteps`).
pub const STEP_BASE: u8 = 0x17;

/// The shared core bank `SsLoadBanks` adds to every core bank but `0x15`.
const SHARED_CORE: u8 = 0x16;

/// The core bank whose load skips [`SHARED_CORE`].
const SOLO_CORE: u8 = 0x15;

/// The enemy banks a room with reverb byte 1 swaps for their echoing copy
/// `id + 0x3d` (`Snd_load_em`).
const ECHO_ENEMIES: [u8; 2] = [0x25, 0x26];

/// `Snd_load_core`'s table: the bank of each id it's given.
const CORE_BANKS: [u8; 32] = [
    0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11, 0x12, 0x13, 0x14,
    0x15, 0, 0, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0,
];
/// The offset of an echoing enemy bank.
const ECHO_OFFSET: u8 = 0x3d;

/// Rooms per stage in [`FOOTSTEPS`].
const FOOTSTEP_ROOMS: usize = 29;

/// The kind of a sound bank: the high byte of a sound id and the `type`
/// of the executable's `SsPlay`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Door,
    Arms,
    Room,
    Enemy,
    Core,
}

impl Kind {
    pub const ALL: [Self; 5] = [Self::Door, Self::Arms, Self::Room, Self::Enemy, Self::Core];

    /// The kind of `SsPlay` type `value`.
    pub fn from_type(value: u8) -> Option<Self> {
        Self::ALL.get(usize::from(value)).copied()
    }

    /// The `SsPlay` type.
    pub fn index(self) -> usize {
        self as usize
    }

    /// The bank folder under [`DIR`].
    pub fn folder(self) -> &'static str {
        match self {
            Self::Door => "door",
            Self::Arms => "arms",
            Self::Room => "room",
            Self::Enemy => "enemy",
            Self::Core => "core",
        }
    }

    /// The slots the kind's buffer array holds (`SsCreateBuffer` refuses
    /// any past them).
    pub fn slots(self) -> usize {
        match self {
            Self::Door => 4,
            Self::Arms | Self::Enemy => 32,
            Self::Room => 48,
            Self::Core => 22,
        }
    }
}

/// The pack folder of bank `id` in `folder` (a [`Kind::folder`] or
/// [`STEP_FOLDER`]).
pub fn bank_dir(folder: &str, id: &str) -> String {
    format!("{DIR}/{folder}/{id}")
}

/// The pack stem of `slot` in the bank folder `dir`.
pub fn slot_stem(dir: &str, slot: u8) -> String {
    format!("{dir}/{slot:02x}")
}

/// The room bank id of stage `stage` (1-7, or 0 for the shared `room000`)
/// and room `room`: `room%d%02x`'s digits.
pub fn room_bank(stage: u8, room: u8) -> String {
    format!("{stage}{room:02x}")
}

/// The bank folder (`folder`, id) of a `Common/Sound` `.sap` stem, matched
/// case-insensitively.
pub fn sap_bank(stem: &str) -> Option<(&'static str, String)> {
    let stem = stem.to_ascii_lowercase();
    let decimal = |prefix: &str| -> Option<String> {
        let digits = stem.strip_prefix(prefix)?;
        (digits.len() == 2 && digits.bytes().all(|b| b.is_ascii_digit()))
            .then(|| format!("{:02x}", digits.parse::<u8>().unwrap()))
    };
    if let Some(id) = decimal("door") {
        return Some(("door", id));
    }
    if let Some(id) = decimal("weapon") {
        return Some(("arms", id));
    }
    if let Some(id) = decimal("enemy") {
        return Some(("enemy", id));
    }
    if let Some(id) = decimal("core") {
        return Some(("core", id));
    }
    if let Some(id) = decimal("fs") {
        return Some((STEP_FOLDER, id));
    }
    let digits = stem.strip_prefix("room")?;
    let bytes = digits.as_bytes();
    (bytes.len() == 3 && bytes[0].is_ascii_digit() && bytes[1..].iter().all(u8::is_ascii_hexdigit))
        .then(|| ("room", digits.to_owned()))
}

/// The bank folder (`folder`, id) of a `Common/Sound` `.EDH` stem, matched
/// case-insensitively.
pub fn edh_bank(stem: &str) -> Option<(&'static str, String)> {
    let stem = stem.to_ascii_lowercase();
    let hex = |prefix: &str| -> Option<String> {
        let digits = stem.strip_prefix(prefix)?;
        (digits.len() == 2 && digits.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| digits.to_owned())
    };
    if let Some(id) = hex("arms") {
        return Some(("arms", id));
    }
    if let Some(id) = hex("enem") {
        return Some(("enemy", id));
    }
    hex("core").map(|id| ("core", id))
}

/// A bank's sound table (EDT) and VAB header (VH).
///
/// The file is the EDT, the VH, then an 8-byte footer whose first `u32` is
/// the VH's offset (the executable reads it at `size - 8`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edh {
    table: Vec<u8>,
    header: Vec<u8>,
}

/// The VAB header's fixed part before the program table.
const VH_HEADER: usize = 0x20;
/// The program table: 128 programs of 16 bytes.
const VH_PROGRAMS: usize = 128 * 0x10;
/// One tone attribute record; 16 per program.
const VH_TONE: usize = 0x20;
/// A tone's volume byte.
const TONE_VOLUME: usize = 2;
/// The EDH footer after the VH.
const FOOTER: usize = 8;

impl Edh {
    /// Read an EDH file.
    pub fn parse(data: &[u8]) -> Result<Self> {
        ensure!(data.len() >= FOOTER, "EDH is shorter than its footer");
        let body = data.len() - FOOTER;
        let offset = u32::from_le_bytes(data[body..body + 4].try_into().unwrap()) as usize;
        ensure!(
            offset <= body && offset.is_multiple_of(4),
            "EDH VH offset 0x{offset:x} is not inside its {body}-byte body"
        );
        Self::new(&data[..offset], &data[offset..body])
    }

    /// The pair from a sound table and a VAB header (an RDT's first two
    /// sections).
    pub fn new(table: &[u8], header: &[u8]) -> Result<Self> {
        ensure!(
            table.len().is_multiple_of(4),
            "EDT of {} bytes is not whole entries",
            table.len()
        );
        ensure!(
            header.len() >= VH_HEADER + VH_PROGRAMS && header.starts_with(b"pBAV"),
            "EDH has no VAB header"
        );
        Ok(Self {
            table: table.to_vec(),
            header: header.to_vec(),
        })
    }

    /// The VAB header it holds.
    pub fn vab_header(&self) -> &[u8] {
        &self.header
    }

    /// The EDH file bytes ([`Self::parse`] reads them back).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = self.table.clone();
        out.extend(&self.header);
        out.extend((self.table.len() as u32).to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out
    }

    /// The table's entry for `slot`, if the table has one that is not the
    /// `ffffffff` filler.
    pub fn entry(&self, slot: u8) -> Option<[u8; 4]> {
        let at = usize::from(slot) * 4;
        let entry: [u8; 4] = self.table.get(at..at + 4)?.try_into().ok()?;
        (entry != [0xff; 4]).then_some(entry)
    }

    /// The volume (0-127) of `slot`'s tone: entry byte 1's low seven bits
    /// pick the program and byte 2's high nibble its tone (`Snd_se_on`).
    pub fn volume(&self, slot: u8) -> Option<u8> {
        let entry = self.entry(slot)?;
        let tone = usize::from(entry[1] & 0x7f) * 16 + usize::from(entry[2] >> 4);
        self.header
            .get(VH_HEADER + VH_PROGRAMS + tone * VH_TONE + TONE_VOLUME)
            .copied()
    }
}

/// What [`RoomSound::read`] finds for a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomTone {
    /// The table's word is `ffffffff`: nothing plays.
    Silent,
    /// An unplaced sound's level.
    Level(u16),
    /// Its tone's byte is one the heap doesn't know.
    Unknown,
}

/// The room bank's table and tones as `Snd_se_on` and `Snd_se_walk` read them
/// after the room's `rbj_reset`: `Replace_rdt` leaves their pointers on what
/// its compaction left after the kept animation banks, not on the sound
/// sections ([`crate::rdt2::replace`]). The samples aren't affected: `SsPlay`
/// plays the slot's buffer, which `SsLoadBanks` made at the load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomSound {
    /// The RDT as `Replace_rdt` left it.
    image: Vec<u8>,
    /// `pEdt_adr[2]`, `0x6934A8` and `Mem_top`, as offsets in it.
    edt: usize,
    vh: usize,
    top: usize,
}

impl RoomSound {
    /// `Replace_rdt` with `fg_rbj_set` as `flags` on a room's RDT, the file
    /// as the original loads it; returns `fg_rbj_set` as it leaves it too.
    /// `None` for an RDT it does nothing to, or one it can't be followed on.
    pub fn replace(rdt: &[u8], flags: u32) -> Option<(Self, u32)> {
        Self {
            image: rdt.to_vec(),
            edt: 0,
            vh: 0,
            top: 0,
        }
        .replace_again(flags)
    }

    /// A second `rbj_reset` in the same load, on what the first left.
    pub fn replace_again(mut self, flags: u32) -> Option<(Self, u32)> {
        let replaced = crate::rdt2::replace::replace_rdt(&mut self.image, flags)?;
        self.edt = replaced.edt;
        self.vh = replaced.vh;
        self.top = replaced.top;
        Some((self, replaced.flags))
    }

    /// What `Snd_se_on` finds for `slot` as it is called, and writes: its own
    /// `level` goes into the tone before it is read, into `heap` too, for a
    /// later room's works. (In a room with no `rbj_reset` that write isn't
    /// followed.)
    pub fn read(
        self: &mut std::sync::Arc<Self>,
        heap: &mut crate::heap2::Heap,
        slot: u8,
        level: Option<u8>,
    ) -> RoomTone {
        if !self.plays(slot) {
            return RoomTone::Silent;
        }
        // A tone the pointers put at or past `Mem_top` is in what the room's
        // later allocations left there, which the heap has.
        let held = self.volume(slot);
        if let Some(level) = level {
            if let Some(at) = self.volume_at(slot) {
                heap.write_byte(at, level);
            }
            if held.is_some() {
                std::sync::Arc::make_mut(self).set_volume(slot, level);
            }
        }
        level
            .or(held)
            .or_else(|| heap.byte(self.volume_at(slot)?))
            .map_or(RoomTone::Unknown, |byte| {
                RoomTone::Level(unplaced_level(byte))
            })
    }

    /// Whether `Snd_se_on` and `Snd_se_walk` play `slot`: its table word
    /// isn't `ffffffff`. The table is always below `Mem_top`.
    pub fn plays(&self, slot: u8) -> bool {
        let at = self.edt + usize::from(slot) * 4;
        self.image
            .get(at..at + 4)
            .is_some_and(|word| word != [0xff; 4])
    }

    /// Where `slot`'s tone's volume byte is read: the table's byte 1 picks
    /// the program and byte 2's high nibble its tone, as [`Edh::volume`].
    pub fn volume_at(&self, slot: u8) -> Option<usize> {
        let at = self.edt + usize::from(slot) * 4;
        let entry = self.image.get(at..at + 4)?;
        let tone = usize::from(entry[1] & 0x7f) * 16 + usize::from(entry[2] >> 4);
        Some(self.vh + VH_HEADER + VH_PROGRAMS + tone * VH_TONE + TONE_VOLUME)
    }

    /// `slot`'s tone's volume byte, when it is below `Mem_top`: from there
    /// on the room's later allocations decide it, which the heap follows
    /// ([`crate::heap2::Heap::byte`] at [`Self::volume_at`]).
    pub fn volume(&self, slot: u8) -> Option<u8> {
        let at = self.volume_at(slot).filter(|&at| at < self.top)?;
        self.image.get(at).copied()
    }

    /// `Snd_se_on` writes a level into `slot`'s tone (its 0x6E cases), where
    /// every slot that reads that byte finds it afterwards.
    pub fn set_volume(&mut self, slot: u8, volume: u8) {
        if let Some(byte) = self
            .volume_at(slot)
            .filter(|&at| at < self.top)
            .and_then(|at| self.image.get_mut(at))
        {
            *byte = volume;
        }
    }
}

/// `Snd_se_on`'s level for a sound it doesn't place (`0x4EDB31`): the tone's
/// volume byte as a signed char, in `Vol_3D_l` and `Vol_3D_r`. A real tone's
/// is at most 0x7F; a byte from 0x80 up, which only the pointers
/// [`RoomSound`] follows find, reads as 0xFF80 and up, and `SsSetVol` plays
/// that at full volume.
pub fn unplaced_level(volume: u8) -> u16 {
    volume as i8 as u16
}

/// The DirectSound attenuation in millibels of an SE volume (0-127), as
/// `SsSetVol` converts it: full scale at 127, -100 dB at 0.
pub fn volume_millibels(volume: i32) -> i32 {
    let millibels = if volume < 0x20 {
        volume * 0x103 - 10000
    } else {
        (volume * 9 - 0x477) * 2
    };
    millibels.clamp(-10000, 0)
}

/// The mixer gain of an SE volume (0-127).
pub fn volume_gain(volume: u8) -> f32 {
    scaled_gain(volume, 100)
}

/// [`volume_gain`] under a volume setting of `percent`: `SsSetVol` scales the
/// level by `Bgm_vol` or `Sfx_vol` ahead of its curve.
pub fn scaled_gain(volume: impl Into<i32>, percent: i32) -> f32 {
    crate::sfx::volume_gain(volume_millibels(volume.into() * percent / 100))
}

/// A `Snd_se_on` sound id: the bank kind in the high byte, the slot in the
/// next, and the 3D flag (non-zero: pan from the source position) in the
/// low byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoundId {
    pub kind: Kind,
    pub slot: u8,
    pub positional: bool,
    /// A wall between it and the camera lowers it (`Snd_se_3D`, unless its
    /// flag is 2).
    pub muffled: bool,
}

impl SoundId {
    /// Split a sound id; one whose kind is not a bank is none.
    pub fn decode(id: u32) -> Option<Self> {
        Some(Self {
            kind: Kind::from_type((id >> 24) as u8)?,
            slot: (id >> 16) as u8,
            positional: id & 0xff != 0,
            muffled: id & 0xff != 2,
        })
    }
}

/// `BYTE_0053ad48`: the two sound types of each enemy bank. A room's first two
/// enemies' types choose its bank, whatever their order.
const ENEMY_BANKS: [(u8, u8); 0x49] = [
    (3, 0),
    (5, 0),
    (6, 0),
    (36, 0),
    (46, 0),
    (47, 0),
    (12, 0),
    (13, 0),
    (14, 0),
    (51, 0),
    (15, 0),
    (16, 0),
    (18, 0),
    (19, 0),
    (48, 0),
    (50, 0),
    (20, 0),
    (22, 0),
    (23, 0),
    (24, 0),
    (28, 0),
    (33, 0),
    (35, 0),
    (34, 0),
    (38, 0),
    (39, 0),
    (26, 0),
    (40, 0),
    (0, 29),
    (0, 30),
    (0, 31),
    (0, 32),
    (1, 2),
    (3, 4),
    (3, 6),
    (3, 42),
    (3, 10),
    (3, 31),
    (3, 32),
    (4, 6),
    (5, 6),
    (5, 10),
    (5, 17),
    (5, 31),
    (5, 32),
    (6, 43),
    (6, 31),
    (6, 32),
    (7, 8),
    (7, 41),
    (9, 41),
    (9, 11),
    (9, 45),
    (37, 31),
    (37, 32),
    (42, 43),
    (42, 44),
    (46, 32),
    (47, 32),
    (20, 21),
    (18, 32),
    (28, 32),
    (35, 31),
    (35, 32),
    (49, 40),
    (16, 31),
    (16, 32),
    (22, 31),
    (22, 32),
    (23, 40),
    (19, 31),
    (19, 32),
    (52, 0),
];

/// `Sce_se_set`: the enemy bank for a room's two sound types, and whether the
/// first type is the second of the bank's pair.
pub fn enemy_bank(types: [u8; 2]) -> Option<(u8, bool)> {
    let [low, high] = types;
    if low == 0 && high == 0 {
        return None;
    }
    ENEMY_BANKS.iter().zip(0u8..).find_map(|(&(a, b), bank)| {
        if a == low && (high == 0 || high == b) {
            Some((bank, false))
        } else if b == low && (high == 0 || high == a) {
            Some((bank, true))
        } else {
            None
        }
    })
}

/// `Sce_se_set`: whether an enemy of sound type `kind` plays the bank's second
/// half (`Be_flg`'s `0x2000`, which `Snd_se_enem` adds `0x10` for).
pub fn second_half(kind: u8, types: [u8; 2], swapped: bool) -> bool {
    if kind == types[0] {
        swapped
    } else {
        kind == types[1] && !swapped
    }
}

/// A resolved sound: the pack stem to play and its gain.
#[derive(Clone, Debug, PartialEq)]
pub struct Play<'a> {
    pub stem: &'a str,
    pub gain: f32,
}

/// The VB beside a room's [`ROOM_EDH_NAME`], for a room the PC game has no bank
/// for.
pub const ROOM_VB_NAME: &str = "sound.vb";

/// The sounds loaded per kind, as `SsLoadBanks` leaves the buffer arrays.
#[derive(Clone, Debug)]
pub struct Banks {
    slots: [Vec<Option<String>>; 5],
    tables: [Option<Edh>; 5],
}

impl Default for Banks {
    fn default() -> Self {
        Self::new()
    }
}

impl Banks {
    pub fn new() -> Self {
        Self {
            slots: Kind::ALL.map(|kind| vec![None; kind.slots()]),
            tables: Default::default(),
        }
    }

    /// Drop `kind`'s sounds and table (`SsUnloadGroup`).
    pub fn unload(&mut self, kind: Kind) {
        self.slots[kind.index()].fill(None);
        self.tables[kind.index()] = None;
    }

    /// `Snd_load_em` in a room whose enemies have no bank (`0x98E543` is
    /// 0xFF): `SsUnloadGroup(3)`, with the last bank's table left where
    /// `pEdt_adr[3]` points. A slot it leaves out still plays nothing, and one
    /// it has is asked for and plays an empty buffer.
    pub fn release_enemy(&mut self) {
        self.slots[Kind::Enemy.index()].fill(None);
    }

    /// Fill `kind`'s slots from bank folder `dir`, its slot `n` going to slot
    /// `base + n`; slots the bank leaves empty keep what they hold. Returns
    /// whether the folder held any sound.
    fn load_dir(&mut self, pack: &Pack, kind: Kind, dir: &str, base: u8, count: u8) -> bool {
        let mut any = false;
        for slot in 0..count {
            let target = usize::from(base) + usize::from(slot);
            if target >= kind.slots() {
                break;
            }
            let stem = slot_stem(dir, slot);
            if pack.has_asset(&stem, AssetClass::Audio) {
                self.slots[kind.index()][target] = Some(stem);
                any = true;
            }
        }
        any
    }

    /// Read `dir`'s [`EDH_NAME`] as `kind`'s table, if it has one that
    /// parses.
    fn load_table(&mut self, pack: &Pack, kind: Kind, dir: &str) {
        let entry = format!("{dir}/{EDH_NAME}");
        self.tables[kind.index()] = pack
            .read(&entry)
            .ok()
            .and_then(|data| Edh::parse(&data).ok());
    }

    /// Set `kind`'s sound table: the door kind's comes from a core EDH and
    /// the room's from the room folder's [`ROOM_EDH_NAME`].
    pub fn set_table(&mut self, kind: Kind, table: Option<Edh>) {
        self.tables[kind.index()] = table;
    }

    /// Load door bank `id` (`door%02d.sap`), replacing the door sounds.
    pub fn load_door(&mut self, pack: &Pack, id: u8) {
        self.slots[Kind::Door.index()].fill(None);
        self.load_dir(
            pack,
            Kind::Door,
            &bank_dir("door", &format!("{id:02x}")),
            0,
            48,
        );
    }

    /// Load weapon bank `id` (`weapon%02d.sap`, `ARMS%02X.EDH`), replacing
    /// the weapon sounds.
    pub fn load_arms(&mut self, pack: &Pack, id: u8) {
        self.unload(Kind::Arms);
        let dir = bank_dir("arms", &format!("{id:02x}"));
        self.load_dir(pack, Kind::Arms, &dir, 0, 48);
        self.load_table(pack, Kind::Arms, &dir);
    }

    /// Load the enemy bank of enemy `id` (`ENEM%02X.EDH` and
    /// `enemy%02d.sap`), replacing the enemy sounds. In a room whose RDT
    /// header byte 6 is 1, enemies `25` and `26` take their echoing sounds
    /// from bank `id + 0x3d` (`Snd_load_em`).
    pub fn load_enemy(&mut self, pack: &Pack, id: u8, reverb: u8) {
        self.unload(Kind::Enemy);
        let bank = if reverb == 1 && ECHO_ENEMIES.contains(&id) {
            id.wrapping_add(ECHO_OFFSET)
        } else {
            id
        };
        let dir = bank_dir("enemy", &format!("{bank:02x}"));
        self.load_dir(pack, Kind::Enemy, &dir, 0, 48);
        self.load_table(pack, Kind::Enemy, &bank_dir("enemy", &format!("{id:02x}")));
    }

    /// Load the core bank of `id` (`Snd_load_core`'s table: `core%02d.sap`,
    /// `CORE%02X.EDH`) and, for every bank but `15`, the shared bank `16` over
    /// it, replacing the core sounds.
    pub fn load_core(&mut self, pack: &Pack, id: u8) {
        self.unload(Kind::Core);
        let id = CORE_BANKS.get(usize::from(id)).copied().unwrap_or(id);
        let dir = bank_dir("core", &format!("{id:02x}"));
        self.load_dir(pack, Kind::Core, &dir, 0, 48);
        if id != SOLO_CORE {
            let shared = bank_dir("core", &format!("{SHARED_CORE:02x}"));
            self.load_dir(pack, Kind::Core, &shared, 0, 48);
        }
        self.load_table(pack, Kind::Core, &dir);
    }

    /// Load the room bank of `stage` (0-based, as the scripts number it) and
    /// `room`, replacing the room sounds: the room's own `.sap`, its three
    /// footstep sets at slots 23, 26 and 29 ([`footsteps`]), then the shared
    /// `room000` for the rooms [`shares_room000`] names. `table` is the
    /// room's [`ROOM_EDH_NAME`].
    pub fn load_room(&mut self, pack: &Pack, stage: u8, room: u8, table: Option<Edh>) {
        self.unload(Kind::Room);
        let Some(bank_stage) = stage.checked_add(1) else {
            return;
        };
        let dir = bank_dir("room", &room_bank(bank_stage, room));
        self.load_dir(pack, Kind::Room, &dir, 0, 48);
        for (set, step) in footsteps(stage, room).into_iter().enumerate() {
            if let Some(step) = step {
                let dir = bank_dir(STEP_FOLDER, &format!("{step:02x}"));
                self.load_dir(pack, Kind::Room, &dir, STEP_BASE + 3 * set as u8, 3);
            }
        }
        if shares_room000(stage, room) {
            self.load_dir(pack, Kind::Room, &bank_dir("room", &room_bank(0, 0)), 0, 48);
        }
        self.tables[Kind::Room.index()] = table;
    }

    /// Whether `kind` has a table (`pEdt_adr`'s and the VH's pointers are
    /// set).
    pub fn has_table(&self, kind: Kind) -> bool {
        self.tables[kind.index()].is_some()
    }

    /// What `kind`'s table says of `slot`: `None` for a kind with a table that
    /// leaves it out, so that `Snd_se_on` plays nothing, or else its volume.
    pub fn volume(&self, kind: Kind, slot: u8) -> Option<u8> {
        match &self.tables[kind.index()] {
            Some(table) => {
                table.entry(slot)?;
                Some(table.volume(slot).unwrap_or(0x7f))
            }
            None => Some(0x7f),
        }
    }

    /// The program and tone `kind`'s table plays for `slot`.
    pub fn tone(&self, kind: Kind, slot: u8) -> Option<(usize, usize)> {
        let entry = self.tables[kind.index()].as_ref()?.entry(slot)?;
        Some((usize::from(entry[1] & 0x7f), usize::from(entry[2] >> 4)))
    }

    /// The pack stem loaded in `kind`'s `slot`.
    pub fn stem(&self, kind: Kind, slot: u8) -> Option<&str> {
        self.slots[kind.index()].get(usize::from(slot))?.as_deref()
    }

    /// The sound `Snd_se_on` plays for `id`: the slot's stem, at the
    /// volume its table gives (full scale without a table entry). The 3D
    /// pan and volume of a positional sound are the caller's.
    pub fn play(&self, id: SoundId) -> Option<Play<'_>> {
        let stem = self.stem(id.kind, id.slot)?;
        let volume = self.tables[id.kind.index()]
            .as_ref()
            .and_then(|table| table.volume(id.slot))
            .unwrap_or(0x7f);
        Some(Play {
            stem,
            gain: volume_gain(volume),
        })
    }
}

/// What `Snd_se_3D` hears of a sound at `sound`, from a camera at `from`
/// looking at `to`: its volume (0-127) and `SsSetPan`'s argument. In
/// stereo the distance leaves out the x axis; under MONO (`SpeakerConfig`
/// 1) it is the whole distance, and the pan is 0.
pub fn place(from: [i32; 3], to: [i32; 3], sound: [i32; 3], mono: bool) -> (u8, i32) {
    let dx = (from[0] - sound[0]).abs();
    let dy = (from[1] - sound[1]).abs();
    let dz = (from[2] - sound[2]).abs();
    let root = crate::sca::square_root0;
    let squared = if mono {
        let flat = root(dz.wrapping_mul(dz).wrapping_add(dx.wrapping_mul(dx)));
        flat.wrapping_mul(flat).wrapping_add(dy.wrapping_mul(dy))
    } else {
        dz.wrapping_mul(dz).wrapping_add(dy.wrapping_mul(dy))
    };
    let distance = (root(squared) / 250).min(127);
    let volume = 127 - distance * 77 / 127;
    if mono {
        return (volume as u8, 0);
    }
    let to_sound = se_dir_ck(from[0], from[2], sound[0], sound[2]);
    let to_look = se_dir_ck(from[0], from[2], to[0], to[2]);
    let turn = (to_sound - to_look) & 0xfff;
    let pan = if matches!(turn, 0 | 0x800) {
        0
    } else {
        let mut side = turn & 0x7ff;
        if side & 0x400 != 0 {
            side = 0x800 - side;
        }
        // The executable's own single-precision constants.
        let angle = f64::from(128 - side / 8) * 0.703125 * f64::from(0.017444445f32);
        let sign = if turn & 0x800 != 0 { -1.0 } else { 1.0 };
        (f64::from(distance) * angle.cos() * sign) as i32
    };
    (volume as u8, pan)
}

/// What a wall between the sound and the camera leaves of `Snd_se_3D`'s
/// volume: 85% in stereo, 65% under MONO.
pub fn muffled(volume: u8, mono: bool) -> u8 {
    (u32::from(volume) * if mono { 0x41 } else { 0x55 } / 100) as u8
}

/// What `Snd_se_on` (`0x4ED950`) adds to `Snd_se_3D`'s volume of a
/// positional sound in room `stage`/`room` (`stage` is `scd_var_stage` plus
/// one, [`crate::state::RoomId::re2_stage`]):
/// 10 for the weapon's own sounds of its first program (`louder`), and 0x14
/// for slot 10 of any bank in room 10A (`Bgm_ck_room(0, 10, -1)`, which
/// leaves the type unchecked). The level is clamped to 0x7F after both. An
/// `enemy` sound is `Snd_se_enem`'s, which adds neither.
pub fn positional_volume(
    volume: u8,
    louder: bool,
    enemy: bool,
    stage: u8,
    room: u8,
    slot: u8,
) -> u8 {
    let mut volume = u16::from(volume);
    if louder && !enemy {
        volume += 10;
    }
    if !enemy && (stage, room, slot) == (1, 0x0a, 10) {
        volume += 0x14;
    }
    volume.min(0x7f) as u8
}

/// `Snd_se_on`'s own cases for sound `id` in room `stage`/`room` with player
/// `player`: the sound as it plays, and the level it plays at unplaced in
/// place of its tone's. The room bank's slot 0x14 is 0x6E everywhere; in
/// room 404 with Ada the player (`0x4EDA8C`) the bank's slots 10 to 14 are
/// placed, and 15 to 17 are 0x6E too.
///
/// `stage` is `scd_var_stage` plus one ([`crate::state::RoomId::re2_stage`]),
/// which is what the original tests: Extreme Battle's letter stages count
/// as the stages their rooms are files of, so room D04 with Ada is a "404".
///
/// `extreme_cut` is `scd_var_cut` in a game with `fg_system`'s `0x1000000`
/// (Extreme Battle). There the door bank's sounds are 0x6E in three places
/// (`Bgm_ck_room` from `0x4EDA1B`): stage 5's room 4 at cut 7, and stage 3's
/// room 0xA at cut 5 and room 4 at cut 3. The room bank's cases are the
/// same in both kinds of game.
pub fn room_case(
    stage: u8,
    room: u8,
    extreme_cut: Option<usize>,
    player: u8,
    id: SoundId,
) -> (SoundId, Option<u8>) {
    if id.kind == Kind::Door {
        let forced = extreme_cut
            .is_some_and(|cut| matches!((stage, room, cut), (5, 4, 7) | (3, 0xA, 5) | (3, 4, 3)));
        return (id, forced.then_some(0x6e));
    }
    if id.kind != Kind::Room {
        return (id, None);
    }
    let ada_404 = (stage, room) == (4, 4) && player == crate::game::pl_change2::ADA;
    if ada_404 && (10..15).contains(&id.slot) {
        let placed = SoundId {
            positional: true,
            muffled: true,
            ..id
        };
        return (placed, None);
    }
    let forced = id.slot == 0x14 || ada_404 && (15..18).contains(&id.slot);
    (id, forced.then_some(0x6e))
}

/// What `Snd_se_on` (`0x4ED950`) does around a room bank sound's own `SsPlay`
/// in the rooms it names, after the sound's level and pan are set
/// (`0x4EDB8E` on).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RoomPlay {
    /// A slot it starts as a loop first (`SsPlay(2, slot, 1)`), at the level
    /// and pan that slot's buffer holds: nothing sets them.
    pub before: Option<u8>,
    /// The sound's own `SsPlay` loops.
    pub looped: bool,
    /// A slot it plays after it, and whether at full level (`SsSetVol` with
    /// 0x7F) or at the sound's own; from the centre either way.
    pub after: Option<(u8, bool)>,
    /// A slot it stops after it (`SsStopGroup`).
    pub stop: Option<u8>,
}

/// [`RoomPlay`] for sound `id` in room `stage`/`room` (`stage` is
/// `scd_var_stage` plus one, as [`room_case`]'s). Only the room bank has any.
///
/// - Room 112: slot 7 starts as a loop and then plays again without one
///   (`0x4EDBBE`, `0x4EDC40`), which restarts it; slot 8 stops it.
/// - Room 408: slot 0xF starts slot 0x2F as a loop; slots 0xE and 0x10 stop
///   it.
/// - Room 601: slot 0xD starts slot 0x2F as a loop; slot 0xE stops it.
/// - Room 60C: slot 0xD loops; slot 0xE stops it.
/// - Room 200: slot 0x12 plays slot 0x13 too, at 0x7F.
/// - Room 21A: slot 0xE plays slot 10 too, at its own level
///   (`max(Vol_3D_l, Vol_3D_r)`), panned by `Vol_3D_r - Vol_3D_l`, which is
///   0: `Snd_se_3D` and the unplaced path both give the two the same level.
pub fn room_play(stage: u8, room: u8, id: SoundId) -> RoomPlay {
    let mut play = RoomPlay::default();
    if id.kind != Kind::Room {
        return play;
    }
    match (stage, room, id.slot) {
        (1, 0x12, 7) => play.before = Some(7),
        (1, 0x12, 8) => play.stop = Some(7),
        (4, 8, 0xF) => play.before = Some(0x2F),
        (4, 8, 0xE | 0x10) => play.stop = Some(0x2F),
        (6, 1, 0xD) => play.before = Some(0x2F),
        (6, 1, 0xE) => play.stop = Some(0x2F),
        (6, 0xC, 0xD) => play.looped = true,
        (6, 0xC, 0xE) => play.stop = Some(0xD),
        (2, 0, 0x12) => play.after = Some((0x13, true)),
        (2, 0x1A, 0xE) => play.after = Some((10, false)),
        _ => {}
    }
    play
}

/// What `SsPlay` plays for a room slot in Extreme Battle's last scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastScenePlay {
    /// The slot whose buffer sounds, at the level and pan it holds: the ones
    /// just set are the asked slot's own. Nothing in the scene sets the
    /// buffers it reaches, so they sound at full level from the centre, the
    /// footsteps too, however far off.
    pub buffer: u8,
    /// A second slot it plays, ahead of the first's sound but after its
    /// call, and that one's buffer.
    pub also: Option<(u8, u8)>,
}

/// `SsPlay`'s (`0x4338F0`) own case, for sound `id` in room `stage`/`room`
/// (as [`room_case`]'s, with its `extreme_cut`): in stage 7's room 0 at cut
/// 10 under Extreme Battle (`Room_ck_room70A`, `0x4EF0D0`: the mode's last
/// scene) a room slot below 0x22 plays the buffer six slots higher. Slot
/// 0xB, the flash's, whose buffer is 0x11, plays slot 0xC too, by a call of
/// `SsPlay` itself, which moves it six higher as well.
pub fn last_scene_play(
    stage: u8,
    room: u8,
    extreme_cut: Option<usize>,
    id: SoundId,
) -> Option<LastScenePlay> {
    if id.kind != Kind::Room || (stage, room, extreme_cut) != (7, 0, Some(10)) {
        return None;
    }
    let buffer = |slot: u8| if slot < 0x22 { slot + 6 } else { slot };
    Some(LastScenePlay {
        buffer: buffer(id.slot),
        also: (buffer(id.slot) == 0x11).then(|| (0xC, buffer(0xC))),
    })
}

/// `Snd_se_dir_ck`: the 12-bit yaw from one point to another.
pub(crate) fn se_dir_ck(from_x: i32, from_z: i32, to_x: i32, to_z: i32) -> i32 {
    let dx = to_x - from_x;
    let dz = to_z - from_z;
    if dx == 0 {
        return if dz > 0 { 0xC00 } else { 0x400 };
    }
    let half_turn = if dx < 0 { 0x800 } else { 0 };
    -(crate::player2::catan(dz.wrapping_mul(0x1000) / dx) + half_turn) & 0xFFF
}

/// `Floor_check`: the low byte of the last footstep zone on floor `floor`
/// holding `x`, `z`, or 0x1d without one.
pub fn floor_sound(zones: &[crate::state::FootstepZone], x: i32, z: i32, floor: u8) -> u8 {
    zones
        .iter()
        .rev()
        .find(|zone| {
            let offset_x = x - i32::from(zone.base_x as i16);
            let offset_z = z - i32::from(zone.base_z as i16);
            zone.flags & 0x80 == 0
                && (zone.flags & 0x7f) as u8 == floor
                && (0..=i32::from(zone.width)).contains(&offset_x)
                && (0..=i32::from(zone.height)).contains(&offset_z)
        })
        .map_or(0x1d, |zone| zone.sound_data as u8)
}

/// `Flr_set` (`0x4E8BE0`, `flr_set(index, on)`): `on` 1 turns floor zone
/// `index` on, clearing its flags' `0x80`, and anything else turns it off. An
/// index past the room's zones changes nothing.
pub fn flr_set(zones: &mut [crate::state::FootstepZone], index: u8, on: u8) {
    if let Some(zone) = zones.get_mut(usize::from(index)) {
        if on == 1 {
            zone.flags &= !0x80;
        } else {
            zone.flags |= 0x80;
        }
    }
}

/// `Snd_se_walk`'s sound column for a footfall in water.
const WATER_FOOTSTEP: u8 = 0x1A;
/// `Snd_se_walk`'s sound slot for a footfall on a room object.
pub const OBJECT_FOOTSTEP: u8 = 6;
/// TO-FU's `Id`.
const TOFU: u8 = 0xD;
/// The core bank's slot of TO-FU's walk, left foot (`0x4EDF93`).
const TOFU_FOOTSTEP: u8 = 0xB;

/// What `Snd_se_walk` adds to TO-FU's slot for the right foot (part 7) on dry
/// ground (`0x4EE28F`), once the bank's table has passed the slot without it:
/// his bank's table has no entry for the two it makes, 0xD and 0xE.
pub fn right_footstep(step: &crate::player::Footstep, walker: u8) -> u8 {
    if walker == TOFU && step.right && !step.water {
        2
    } else {
        0
    }
}

/// `Snd_se_walk`'s sound for a footfall, the player's or a script
/// character's: the room bank's slot of the zone on the walker's `Floor`
/// (`+0x106`) under the foot (or the water's), plus the walk's or run's 0 or
/// 1, placed in 3D from where it fell. On a room object (`pOn_om`) every
/// footfall is the slot [`OBJECT_FOOTSTEP`].
///
/// TO-FU (`walker` is the work's `Id`) steps from the core bank whatever the
/// floor: slot 0xB and the walk's or run's 0 or 1, or the object's 6, and
/// [`right_footstep`] more. In water he has the room's splash.
pub fn footstep_sound(
    zones: &[crate::state::FootstepZone],
    step: &crate::player::Footstep,
    floor: u8,
    on_object: bool,
    walker: u8,
) -> SoundId {
    if walker == TOFU && !step.water {
        let slot = if on_object {
            OBJECT_FOOTSTEP
        } else {
            step.sound_type + TOFU_FOOTSTEP
        };
        return SoundId {
            kind: Kind::Core,
            slot,
            positional: true,
            muffled: true,
        };
    }
    let zone = if step.water {
        WATER_FOOTSTEP
    } else {
        floor_sound(zones, step.pos[0], step.pos[2], floor)
    };
    SoundId {
        kind: Kind::Room,
        slot: if on_object {
            OBJECT_FOOTSTEP
        } else {
            step.sound_type + (zone & 0x7f)
        },
        positional: true,
        muffled: true,
    }
}

/// The three footstep sets (`fs%02d`) a room bank loads, from `bio2.exe`'s
/// `footstep_tbl` (`stage * 29 + room`, stage 0-based).
pub fn footsteps(stage: u8, room: u8) -> [Option<u8>; 3] {
    let row = usize::from(stage) * FOOTSTEP_ROOMS + usize::from(room);
    let sets = if usize::from(room) < FOOTSTEP_ROOMS {
        FOOTSTEPS.get(row).copied().unwrap_or([-1; 3])
    } else {
        [-1; 3]
    };
    sets.map(|set| u8::try_from(set).ok())
}

/// Whether the room bank of `stage` (0-based) and `room` also loads the
/// shared `room000` (`Room_fs_ck`).
pub fn shares_room000(stage: u8, room: u8) -> bool {
    matches!(
        (stage, room),
        (0, 0x0f)
            | (1, 0x01 | 0x08)
            | (2, 0x0c | 0x0d)
            | (3, 0x01 | 0x03)
            | (4, 0x03)
            | (5, 0x03 | 0x07 | 0x12)
            | (6, 0x01 | 0x04)
    )
}

/// `footstep_tbl` (`0x522208` in `bio2 1.10.exe`): each room's three
/// footstep sets, `-1` for none, 29 rooms per stage.
#[rustfmt::skip]
const FOOTSTEPS: [[i8; 3]; 7 * FOOTSTEP_ROOMS] = [
    // stage 1
    [0, 1, 2], [-1, -1, 3], [-1, 4, 2], [5, 6, 7], [-1, 1, 2], [-1, 8, 2],
    [-1, 9, 10], [-1, 11, 7], [-1, 12, 10], [-1, 14, 13], [-1, 3, 18], [-1, 15, 16],
    [17, 16, 18], [-1, 19, 3], [-1, 16, 3], [-1, -1, 16], [-1, -1, 20], [-1, 17, 21],
    [-1, 17, 18], [-1, -1, 22], [-1, 23, 21], [-1, 24, 25], [12, 11, 7], [-1, -1, 20],
    [26, 27, 28], [-1, -1, 2], [-1, 23, 21], [-1, 27, 2], [-1, 12, 10],
    // stage 2
    [20, 29, 29], [-1, -1, 25], [-1, 30, 25], [-1, 32, 31], [-1, 30, 25], [-1, 36, 33],
    [18, 37, 25], [-1, -1, 28], [-1, 31, 3], [-1, -1, 33], [-1, -1, 38], [-1, 12, 25],
    [-1, 15, 16], [39, 21, 10], [-1, -1, 40], [-1, 41, 40], [-1, -1, 40], [-1, -1, 28],
    [-1, -1, 28], [-1, 42, 28], [-1, -1, 28], [-1, -1, 28], [-1, -1, 28], [-1, -1, -1],
    [-1, -1, -1], [-1, -1, 28], [0, 3, 33], [-1, 16, 3], [-1, -1, -1],
    // stage 3
    [-1, -1, 28], [-1, -1, 28], [-1, 49, 28], [-1, 42, 28], [42, 49, 28], [7, 42, 28],
    [42, 50, 28], [42, 28, 6], [-1, -1, 28], [-1, -1, 26], [0, 49, 28], [-1, -1, 28],
    [-1, -1, 28], [-1, -1, 28], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1],
    [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1],
    [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1],
    // stage 4
    [-1, 49, 28], [-1, 42, 28], [-1, 49, 28], [-1, 42, 28], [-1, 51, 42], [-1, 52, 28],
    [-1, -1, -1], [-1, 52, 28], [42, -1, 28], [42, -1, 28], [-1, 42, 28], [-1, -1, 28],
    [-1, 28, 42], [-1, 53, 26], [28, 53, 26], [-1, -1, 28], [-1, 52, 28], [-1, -1, -1],
    [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1],
    [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1],
    // stage 5
    [-1, -1, 34], [-1, -1, 34], [-1, 42, 34], [-1, -1, 35], [-1, 42, 34], [-1, -1, 42],
    [-1, 42, 34], [-1, 42, 26], [-1, 42, 34], [-1, -1, 42], [-1, -1, -1], [-1, -1, -1],
    [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1],
    [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1],
    [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1],
    // stage 6
    [-1, -1, 42], [-1, -1, 43], [26, 42, 28], [-1, -1, 42], [26, 44, -1], [26, 44, 42],
    [-1, 42, 34], [-1, -1, 35], [-1, 26, 45], [-1, -1, 43], [-1, -1, 43], [-1, -1, 28],
    [-1, 44, 28], [-1, -1, 46], [-1, 26, -1], [36, 0, 34], [-1, -1, 28], [-1, 26, 45],
    [-1, -1, 47], [-1, -1, 48], [26, 42, 28], [-1, 26, 28], [28, 42, 47], [-1, 26, 28],
    [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1],
    // stage 7
    [26, 42, 28], [12, 42, 28], [-1, 0, 28], [26, 42, 28], [-1, 42, 28], [-1, -1, -1],
    [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1],
    [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1],
    [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1],
    [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1], [-1, -1, -1],
];

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A room's RDT whose second animation bank `rbj_reset` drops, and its
    /// sound sections as the bank's table.
    ///
    /// The real table has slot 1 (tone 0 of program 0, volume 70), slot 2
    /// (tone 1, volume 90) and slot 3 (tone 0). With the bank dropped the
    /// pointers are on its bytes, where the table reads: slot 0 on tone 0
    /// (volume 0xDB there), slot 1 `ffffffff`, slot 2 on tone 2, which is
    /// past `Mem_top`, and slots 3 and 0x14 on tone 1 (volume 0x46).
    pub(crate) fn dropped_bank_room() -> (Vec<u8>, Edh) {
        const SLOTS: usize = 48;
        let tone = |index: usize| VH_HEADER + VH_PROGRAMS + index * VH_TONE + TONE_VOLUME;
        let mut table = vec![0xff; SLOTS * 4];
        table[4..8].copy_from_slice(&[0, 0, 0x00, 0]);
        table[8..12].copy_from_slice(&[0, 0, 0x10, 0]);
        table[12..16].copy_from_slice(&[0, 0, 0x00, 0]);
        let mut header = vec![0; VH_HEADER + VH_PROGRAMS + 2 * VH_TONE];
        header[..4].copy_from_slice(b"pBAV");
        header[tone(0)] = 70;
        header[tone(1)] = 90;
        // `Replace_rdt` puts the one kept bank's table over the dropped
        // bank's first 8 bytes and leaves the table's pointer after it.
        let mut dropped = vec![0; 0x1000];
        let edt = 8;
        let vh = edt + table.len();
        dropped[edt + 4..edt + 8].copy_from_slice(&[0xff; 4]);
        dropped[edt + 8..edt + 12].copy_from_slice(&[0, 0, 0x20, 0]);
        dropped[edt + 12..edt + 16].copy_from_slice(&[0, 0, 0x10, 0]);
        dropped[edt + 0x14 * 4..edt + 0x14 * 4 + 4].copy_from_slice(&[0, 0, 0x10, 0]);
        dropped[vh + tone(0)] = 0xDB;
        dropped[vh + tone(1)] = 0x46;
        dropped[vh + tone(2)] = 0x55;
        // The kept bank is long enough for the misplaced copy of the sound
        // sections (four times the kept banks' length from the RBJ's start)
        // to land past what the pointers claim.
        let banks = [vec![0x10; 0x400], dropped];
        let (rdt, _) = crate::rdt2::replace::tests::rdt_of(&banks, &table, &header, 0x2000);
        (rdt, Edh::new(&table, &header).unwrap())
    }

    /// After `rbj_reset` the room bank's table and tones are the bytes
    /// `Replace_rdt` left the pointers on: a slot the real table has may not
    /// play, one it lacks may, and a tone's volume is whatever byte is
    /// there, known only below `Mem_top`.
    #[test]
    fn the_room_bank_reads_what_replace_rdt_left() {
        let (rdt, real) = dropped_bank_room();
        assert_eq!(real.entry(0), None);
        assert_eq!(real.volume(1), Some(70));
        // No bank dropped: the pointers stay on the sound sections.
        let (kept, flags) = RoomSound::replace(&rdt, 0).unwrap();
        assert_eq!(flags, 0);
        for slot in 0..4 {
            assert_eq!(kept.plays(slot), real.entry(slot).is_some(), "slot {slot}");
            if kept.plays(slot) {
                assert_eq!(kept.volume(slot), real.volume(slot), "slot {slot}");
            }
        }
        // The second bank dropped (bit 30): its bytes are the table.
        let (mut sound, flags) = RoomSound::replace(&rdt, 0x4000_0000).unwrap();
        assert_eq!(flags, 0, "shifted out, once for each of the two banks");
        assert!(sound.plays(0));
        assert_eq!(sound.volume(0), Some(0xDB));
        assert!(!sound.plays(1));
        assert!(sound.plays(2));
        assert_eq!(sound.volume(2), None, "its tone is past `Mem_top`");
        assert_eq!(sound.volume(3), Some(0x46));
        // `Snd_se_on`'s write for slot 0x14 lands in the tone slot 3 reads.
        sound.set_volume(0x14, 0x6e);
        assert_eq!(sound.volume(3), Some(0x6e));
        assert_eq!(sound.volume(0), Some(0xDB));
        // A write past `Mem_top` isn't kept.
        sound.set_volume(2, 0x6e);
        assert_eq!(sound.volume(2), None);
        // A room without animation banks has nothing to follow.
        let mut none = rdt.clone();
        none[0x60..0x64].fill(0);
        assert_eq!(RoomSound::replace(&none, 0x4000_0000), None);
    }

    /// `SsPlay`'s case for Extreme Battle's last scene (`se_g00_flash`).
    #[test]
    fn the_last_scene_plays_buffers_six_slots_higher() {
        let play = |stage, room, cut, kind: u32, slot: u32| {
            let id = SoundId::decode(kind << 24 | slot << 16).unwrap();
            last_scene_play(stage, room, cut, id)
        };
        let flash = LastScenePlay {
            buffer: 0x11,
            also: Some((0xC, 0x12)),
        };
        assert_eq!(play(7, 0, Some(10), 2, 0xB), Some(flash));
        for (slot, buffer) in [(0xC, 0x12), (0x21, 0x27), (0x22, 0x22), (0x11, 0x17)] {
            let one = LastScenePlay { buffer, also: None };
            assert_eq!(play(7, 0, Some(10), 2, slot), Some(one), "{slot:#x}");
        }
        // Another cut or room, a main game, and the other banks.
        assert_eq!(play(7, 0, Some(9), 2, 0xB), None);
        assert_eq!(play(7, 1, Some(10), 2, 0xB), None);
        assert_eq!(play(7, 0, None, 2, 0xB), None);
        assert_eq!(play(7, 0, Some(10), 1, 0xB), None);
    }

    /// `Snd_se_on`'s cases by room and slot, from `0x4EDB8E` on.
    #[test]
    fn snd_se_ons_room_cases() {
        let play = |stage: u8, room: u8, slot: u8| {
            let id = SoundId::decode(0x0200_0000 | u32::from(slot) << 16).unwrap();
            room_play(stage, room, id)
        };
        let none = RoomPlay::default();
        // Room 601: slot 0xD starts 0x2F as a loop, slot 0xE stops it.
        assert_eq!(play(6, 1, 0xD).before, Some(0x2F));
        assert_eq!(play(6, 1, 0xE).stop, Some(0x2F));
        // Room 408: slot 0xF starts it, slots 0xE and 0x10 stop it.
        assert_eq!(play(4, 8, 0xF).before, Some(0x2F));
        assert_eq!(play(4, 8, 0xE).stop, Some(0x2F));
        assert_eq!(play(4, 8, 0x10).stop, Some(0x2F));
        // Room 60C: slot 0xD itself loops, and slot 0xE stops it.
        assert_eq!(
            play(6, 0xC, 0xD),
            RoomPlay {
                looped: true,
                ..none
            }
        );
        assert_eq!(play(6, 0xC, 0xE).stop, Some(0xD));
        // Room 112: slot 7 starts as a loop before its own play, slot 8
        // stops it.
        assert_eq!(play(1, 0x12, 7).before, Some(7));
        assert_eq!(play(1, 0x12, 8).stop, Some(7));
        // Rooms 200 and 21A: a second slot, at full level and at the
        // sound's own.
        assert_eq!(play(2, 0, 0x12).after, Some((0x13, true)));
        assert_eq!(play(2, 0x1A, 0xE).after, Some((10, false)));
        // The same slots elsewhere, and the other banks' there, have none.
        for (stage, room, slot) in [(6, 2, 0xD), (4, 7, 0xF), (2, 1, 0x12), (6, 1, 0xF)] {
            assert_eq!(play(stage, room, slot), none, "{stage}{room:02x} {slot:#x}");
        }
        let arms = SoundId::decode(0x010D_0000).unwrap();
        assert_eq!(room_play(6, 1, arms), none);
    }

    #[test]
    fn an_unplaced_level_is_the_tones_byte_sign_extended() {
        assert_eq!(unplaced_level(0x46), 0x46);
        assert_eq!(unplaced_level(0x7f), 0x7f);
        assert_eq!(unplaced_level(0xDB), 0xFFDB);
        // `SsSetVol` takes it as a large volume: no attenuation.
        assert_eq!(volume_millibels(i32::from(unplaced_level(0xDB))), 0);
    }

    #[test]
    fn a_footstep_plays_its_zones_slot_or_the_waters() {
        let step = crate::player::Footstep {
            pos: [0, 0, 0],
            frame: 8,
            sound_type: 1,
            water: false,
            right: false,
        };
        let id = footstep_sound(&[], &step, 0, false, 0);
        assert_eq!((id.kind, id.slot, id.positional), (Kind::Room, 0x1e, true));
        let water = crate::player::Footstep {
            water: true,
            ..step
        };
        assert_eq!(footstep_sound(&[], &water, 0, false, 0).slot, 0x1b);
        // On a room object, the walk, the run and the water alike.
        assert_eq!(footstep_sound(&[], &step, 0, true, 0).slot, 6);
        assert_eq!(footstep_sound(&[], &water, 0, true, 0).slot, 6);
        // The other foot sounds the same.
        let right = crate::player::Footstep {
            right: true,
            ..step
        };
        assert_eq!(footstep_sound(&[], &right, 0, false, 0).slot, 0x1e);
        assert_eq!(right_footstep(&right, 0), 0);
    }

    /// TO-FU's steps come from the core bank: 0xB and 0xD for his walk's two
    /// feet, 0xC and 0xE for his run's, 6 and 8 on a room object. In water
    /// he splashes as anyone does, whichever foot.
    #[test]
    fn tofus_footsteps_are_the_core_banks() {
        let slot = |sound_type, right, water, on_object| {
            let step = crate::player::Footstep {
                pos: [0, 0, 0],
                frame: 8,
                sound_type,
                water,
                right,
            };
            let id = footstep_sound(&[], &step, 0, on_object, TOFU);
            assert!(id.positional && id.muffled);
            (id.kind, id.slot + right_footstep(&step, TOFU))
        };
        assert_eq!(slot(0, false, false, false), (Kind::Core, 0xB));
        assert_eq!(slot(1, false, false, false), (Kind::Core, 0xC));
        assert_eq!(slot(0, true, false, false), (Kind::Core, 0xD));
        assert_eq!(slot(1, true, false, false), (Kind::Core, 0xE));
        assert_eq!(slot(1, false, false, true), (Kind::Core, 6));
        assert_eq!(slot(0, true, false, true), (Kind::Core, 8));
        assert_eq!(slot(1, true, true, false), (Kind::Room, 0x1b));
    }

    #[test]
    fn enemy_bank_follows_the_pairs_in_either_order() {
        assert_eq!(enemy_bank([0, 0]), None);
        assert_eq!(enemy_bank([3, 0]), Some((0, false)));
        assert_eq!(enemy_bank([3, 31]), Some((0x25, false)));
        assert_eq!(enemy_bank([31, 3]), Some((0x25, true)));
        assert_eq!(enemy_bank([29, 0]), Some((0x1C, true)));
        assert_eq!(enemy_bank([60, 0]), None);
    }

    #[test]
    fn the_second_type_of_a_pair_plays_the_second_half() {
        assert!(!second_half(3, [3, 31], false));
        assert!(second_half(31, [3, 31], false));
        assert!(second_half(31, [31, 3], true));
        assert!(!second_half(3, [31, 3], true));
        assert!(!second_half(7, [3, 31], false));
    }

    #[test]
    fn a_sound_fades_with_distance_and_pans_to_its_side() {
        let (from, to) = ([0, 0, 0], [0, 0, 10_000]);
        assert_eq!(place(from, to, [0, 0, 0], false).0, 127);
        let (far, _) = place(from, to, [0, 0, 40_000], false);
        assert_eq!(far, 127 - 77);
        // Ahead of the camera, nothing to either side.
        assert_eq!(place(from, to, [0, 0, 5000], false).1, 0);
        let left = place(from, to, [-5000, 0, 5000], false).1;
        let right = place(from, to, [5000, 0, 5000], false).1;
        assert!(left != 0 && right != 0 && left.signum() != right.signum());
    }

    /// Under MONO a sound is heard by its whole distance, x included, with
    /// no pan, and a wall takes more of it (`Snd_se_3D`'s `SpeakerConfig`
    /// 1 branch).
    #[test]
    fn mono_hears_the_whole_distance_and_no_pan() {
        let (from, to) = ([0, 0, 0], [0, 0, 10_000]);
        // 12500 to the side: nothing in stereo, and in mono 49 steps of 250
        // by `square_root0`'s root (127 - 49 * 77 / 127); 5000 up and ahead is
        // 19 (127 - 19 * 77 / 127).
        assert_eq!(place(from, to, [12_500, 0, 0], false).0, 127);
        assert_eq!(place(from, to, [12_500, 0, 0], true), (98, 0));
        assert_eq!(place(from, to, [-5000, 0, 5000], true).1, 0);
        assert_eq!(place(from, to, [0, 3000, 4000], true).0, 116);
        assert_eq!((muffled(100, false), muffled(100, true)), (85, 65));
    }

    #[test]
    fn room_10a_raises_slot_10_but_not_an_enemys() {
        // 10A's blast (`main_05`'s `se_on(2, 266, ..)`) from cut 8: 75 after
        // the wall, 95 in the original.
        assert_eq!(positional_volume(75, false, false, 1, 0x0a, 10), 95);
        assert_eq!(positional_volume(75, false, false, 1, 0x0a, 11), 75);
        assert_eq!(positional_volume(75, false, false, 1, 0x0b, 10), 75);
        assert_eq!(positional_volume(75, false, false, 2, 0x0a, 10), 75);
        assert_eq!(positional_volume(75, true, false, 1, 0x0a, 10), 105);
        assert_eq!(positional_volume(120, true, false, 2, 0, 3), 0x7f);
        assert_eq!(positional_volume(120, false, false, 1, 0x0a, 10), 0x7f);
        // A zombie's slot 10 in 10A (`route_200_heart`'s 97) is `Snd_se_enem`'s.
        assert_eq!(positional_volume(97, false, true, 1, 0x0a, 10), 97);
    }

    #[test]
    fn room_404_places_and_levels_its_bank_for_ada() {
        let room = |slot: u8| SoundId {
            kind: Kind::Room,
            slot,
            positional: false,
            muffled: false,
        };
        let ada = crate::game::pl_change2::ADA;
        assert_eq!(
            room_case(4, 4, None, ada, room(0x11)),
            (room(0x11), Some(0x6e))
        );
        let (placed, level) = room_case(4, 4, None, ada, room(12));
        assert!(placed.positional && placed.muffled && level.is_none());
        assert_eq!(
            room_case(4, 4, None, 0, room(0x11)),
            (room(0x11), None),
            "Leon"
        );
        assert_eq!(room_case(4, 5, None, ada, room(0x11)), (room(0x11), None));
        assert_eq!(
            room_case(1, 0, None, 0, room(0x14)),
            (room(0x14), Some(0x6e))
        );
        // Under Extreme Battle too: only the door bank takes the other
        // branch.
        assert_eq!(
            room_case(1, 0, Some(0), 0, room(0x14)),
            (room(0x14), Some(0x6e))
        );
    }

    /// Under Extreme Battle (`fg_system`'s `0x1000000`) `Snd_se_on` levels
    /// the door bank's sounds at 0x6E in three rooms at one cut each
    /// (`Bgm_ck_room(4, 4, 7)`, `(2, 10, 5)` and `(2, 4, 3)`, whose stages
    /// count from 0), and nowhere in a main game.
    #[test]
    fn extreme_battle_levels_the_door_bank_in_three_places() {
        let door = SoundId {
            kind: Kind::Door,
            slot: 1,
            positional: false,
            muffled: false,
        };
        for (stage, room, cut) in [(5, 4, 7), (3, 0xA, 5), (3, 4, 3)] {
            assert_eq!(
                room_case(stage, room, Some(cut), 0, door),
                (door, Some(0x6e)),
                "{stage}{room:02x} cut {cut}"
            );
            assert_eq!(room_case(stage, room, Some(cut + 1), 0, door), (door, None));
            assert_eq!(room_case(stage, room, None, 0, door), (door, None));
        }
        assert_eq!(room_case(5, 7, Some(7), 0, door), (door, None));
        // The arms bank is neither's.
        let arms = SoundId {
            kind: Kind::Arms,
            ..door
        };
        assert_eq!(room_case(5, 4, Some(7), 0, arms), (arms, None));
    }

    #[test]
    fn flr_set_turns_a_floor_zone_on_and_off() {
        // Room 109's (`ROOM1090.RDT`) first two zones: the floor, and the
        // puddle (sound 0x1a), which loads switched off; its event's
        // `flr_set(1, 1)` turns it on.
        let zone = |x: i16, z: i16, width, height, sound_data, flags| crate::state::FootstepZone {
            base_x: x as u16,
            base_z: z as u16,
            width,
            height,
            sound_data,
            flags,
        };
        let mut zones = [
            zone(-29300, -27600, 31130, 29410, 0x1d, 0),
            zone(-13430, -14000, 12900, 3290, 0x1a, 0x80),
        ];
        let (x, z) = (-3079, -12450);
        assert_eq!(floor_sound(&zones, x, z, 0), 0x1d);
        flr_set(&mut zones, 1, 1);
        assert_eq!(zones[1].flags, 0);
        assert_eq!(floor_sound(&zones, x, z, 0), 0x1a);
        flr_set(&mut zones, 1, 0);
        assert_eq!(zones[1].flags, 0x80);
        assert_eq!(floor_sound(&zones, x, z, 0), 0x1d);
        // Past the room's zones, nothing changes.
        flr_set(&mut zones, 2, 1);
        assert_eq!(zones[1].flags, 0x80);
    }

    #[test]
    fn a_floor_answers_its_last_zone_holding_the_point() {
        let zone = |base_x: u16, sound_data, flags| crate::state::FootstepZone {
            base_x,
            base_z: 0,
            width: 1000,
            height: 1000,
            sound_data,
            flags,
        };
        let zones = [
            zone(0, 0x17, 0),
            zone(0, 0x1a, 0),
            zone(0, 0x20, 1),
            zone(0, 0x23, 0x80),
        ];
        assert_eq!(floor_sound(&zones, 500, 500, 0), 0x1a);
        assert_eq!(floor_sound(&zones, 500, 500, 1), 0x20);
        assert_eq!(floor_sound(&zones, 5000, 500, 0), 0x1d);
        // A base is signed: -1000 reads from the 16-bit word.
        assert_eq!(floor_sound(&[zone(0xfc18, 0x17, 0)], -500, 500, 0), 0x17);
    }
    use crate::pack::PackWriter;

    /// A VAB header whose program 1, tone 2 has volume `volume`.
    fn vh(volume: u8) -> Vec<u8> {
        let mut out = vec![0; VH_HEADER + VH_PROGRAMS + 32 * VH_TONE];
        out[..4].copy_from_slice(b"pBAV");
        out[VH_HEADER + VH_PROGRAMS + 18 * VH_TONE + TONE_VOLUME] = volume;
        out
    }

    #[test]
    fn source_names_map_to_hex_bank_folders() {
        assert_eq!(sap_bank("door54"), Some(("door", "36".into())));
        assert_eq!(sap_bank("WEAPON19"), Some(("arms", "13".into())));
        assert_eq!(sap_bank("enemy37"), Some(("enemy", "25".into())));
        assert_eq!(sap_bank("core22"), Some(("core", "16".into())));
        assert_eq!(sap_bank("fs53"), Some(("step", "35".into())));
        assert_eq!(sap_bank("room10a"), Some(("room", "10a".into())));
        assert_eq!(sap_bank("room000"), Some(("room", "000".into())));
        assert_eq!(sap_bank("room1"), None);
        assert_eq!(sap_bank("door0a"), None);
        assert_eq!(sap_bank("main00"), None);
        assert_eq!(edh_bank("ENEM3A"), Some(("enemy", "3a".into())));
        assert_eq!(edh_bank("arms13"), Some(("arms", "13".into())));
        assert_eq!(edh_bank("CORE0B"), Some(("core", "0b".into())));
        assert_eq!(edh_bank("enemy00"), None);
        assert_eq!(sap_bank("room1+a"), None);
        assert_eq!(edh_bank("ARMS+1"), None);
    }

    #[test]
    fn an_edh_round_trips_and_gives_tone_volumes() {
        let mut table = vec![0xff; 12];
        table[4..8].copy_from_slice(&[0, 0x81, 0x23, 2]);
        let edh = Edh::new(&table, &vh(100)).unwrap();
        let bytes = edh.to_bytes();
        assert_eq!(bytes.len() - 8, 12 + vh(100).len());
        assert_eq!(&bytes[bytes.len() - 8..][..4], &12u32.to_le_bytes());
        let back = Edh::parse(&bytes).unwrap();
        assert_eq!(back, edh);
        assert_eq!(back.entry(0), None);
        assert_eq!(back.entry(1), Some([0, 0x81, 0x23, 2]));
        assert_eq!(back.volume(1), Some(100));
        assert_eq!(back.volume(2), None);
        assert_eq!(back.volume(9), None);
        assert!(Edh::parse(&bytes[..bytes.len() - 1]).is_err());
        assert!(Edh::new(&table, b"pBAV").is_err());
    }

    #[test]
    fn volumes_follow_the_directsound_curve() {
        assert_eq!(volume_millibels(127), 0);
        assert_eq!(volume_millibels(0), -10000);
        assert_eq!(volume_millibels(31), 31 * 0x103 - 10000);
        assert_eq!(volume_millibels(64), (64 * 9 - 0x477) * 2);
        assert_eq!(volume_millibels(200), 0);
        assert_eq!(volume_gain(127), 1.0);
        assert!(volume_gain(100) < 1.0);
    }

    #[test]
    fn sound_ids_split_into_kind_slot_and_flag() {
        assert_eq!(
            SoundId::decode(0x0214_0001),
            Some(SoundId {
                kind: Kind::Room,
                slot: 0x14,
                positional: true,
                muffled: true
            })
        );
        assert_eq!(SoundId::decode(0x0403_0000).unwrap().kind, Kind::Core);
        assert!(!SoundId::decode(0x0403_0000).unwrap().positional);
        assert_eq!(SoundId::decode(0x0500_0000), None);
    }

    #[test]
    fn footstep_sets_come_from_the_executable_table() {
        assert_eq!(footsteps(0, 0), [Some(0), Some(1), Some(2)]);
        assert_eq!(footsteps(0, 1), [None, None, Some(3)]);
        assert_eq!(footsteps(6, 1), [Some(12), Some(42), Some(28)]);
        assert_eq!(footsteps(6, 28), [None; 3]);
        assert_eq!(footsteps(0, 29), [None; 3]);
        assert_eq!(footsteps(9, 0), [None; 3]);
        assert!(shares_room000(0, 0x0f));
        assert!(!shares_room000(0, 0));
    }

    fn wav() -> Vec<u8> {
        b"RIFF\x04\0\0\0WAVE".to_vec()
    }

    /// A pack whose enemy bank 0x2E has slot 1 alone, at volume 64.
    pub(crate) fn one_slot_enemy_bank() -> Pack {
        let mut writer = PackWriter::new();
        let mut table = vec![0xff; 48 * 4];
        table[4..8].copy_from_slice(&[0, 1, 0x20, 0]);
        writer.add("sound/enemy/2e/01.wav", wav()).unwrap();
        writer
            .add(
                &format!("sound/enemy/2e/{EDH_NAME}"),
                Edh::new(&table, &vh(64)).unwrap().to_bytes(),
            )
            .unwrap();
        Pack::from_bytes(writer.to_bytes().unwrap()).unwrap()
    }

    /// Room 112's zombies have no bank: the last room's sounds are gone, and
    /// its table still says which slots are asked for (`route_200_club`'s
    /// risers on 88856, whose moan 0xB the ivies' bank before them leaves
    /// out).
    #[test]
    fn a_room_without_an_enemy_bank_keeps_the_last_ones_table() {
        let pack = one_slot_enemy_bank();
        let mut banks = Banks::new();
        banks.load_enemy(&pack, 0x2E, 0);
        assert_eq!(banks.stem(Kind::Enemy, 1), Some("sound/enemy/2e/01"));
        banks.release_enemy();
        assert_eq!(banks.stem(Kind::Enemy, 1), None);
        assert_eq!(banks.volume(Kind::Enemy, 1), Some(64));
        assert_eq!(banks.volume(Kind::Enemy, 0xB), None);
    }

    #[test]
    fn a_room_bank_layers_its_footsteps_and_room000() {
        let mut writer = PackWriter::new();
        // Stage 1 room 0x0f (stage index 0): footstep sets [-1, -1, 16].
        for slot in [0u8, 23, 29, 30] {
            writer
                .add(&format!("sound/room/10f/{slot:02x}.wav"), wav())
                .unwrap();
        }
        writer.add("sound/step/10/00.wav", wav()).unwrap();
        writer.add("sound/step/10/02.wav", wav()).unwrap();
        writer.add("sound/room/000/00.wav", wav()).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();

        let mut banks = Banks::new();
        let mut table = vec![0xff; 48 * 4];
        table[29 * 4..30 * 4].copy_from_slice(&[0, 1, 0x20, 0]);
        banks.load_room(&pack, 0, 0x0f, Some(Edh::new(&table, &vh(64)).unwrap()));
        assert_eq!(banks.stem(Kind::Room, 0), Some("sound/room/000/00"));
        assert_eq!(banks.stem(Kind::Room, 23), Some("sound/room/10f/17"));
        assert_eq!(banks.stem(Kind::Room, 29), Some("sound/step/10/00"));
        assert_eq!(banks.stem(Kind::Room, 30), Some("sound/room/10f/1e"));
        assert_eq!(banks.stem(Kind::Room, 31), Some("sound/step/10/02"));
        assert_eq!(banks.stem(Kind::Room, 1), None);

        let play = banks.play(SoundId::decode(0x021d_0000).unwrap()).unwrap();
        assert_eq!(play.stem, "sound/step/10/00");
        assert_eq!(play.gain, volume_gain(64));
        let play = banks.play(SoundId::decode(0x0200_0000).unwrap()).unwrap();
        assert_eq!(play.gain, 1.0);
        assert_eq!(banks.play(SoundId::decode(0x0201_0000).unwrap()), None);

        banks.unload(Kind::Room);
        assert_eq!(banks.stem(Kind::Room, 0), None);
        // An out-of-range stage loads nothing rather than overflowing.
        banks.load_room(&pack, u8::MAX, 0, None);
        assert_eq!(banks.stem(Kind::Room, 0), None);
        // A default bank set is as usable as a new one.
        Banks::default().load_core(&pack, 0);
    }

    #[test]
    fn core_enemy_and_door_banks_load_their_folders() {
        let mut writer = PackWriter::new();
        writer.add("sound/core/0b/00.wav", wav()).unwrap();
        writer.add("sound/core/0b/01.wav", wav()).unwrap();
        writer.add("sound/core/16/01.wav", wav()).unwrap();
        writer.add("sound/core/15/02.wav", wav()).unwrap();
        writer.add("sound/core/20/05.wav", wav()).unwrap();
        writer.add("sound/enemy/25/03.wav", wav()).unwrap();
        writer.add("sound/enemy/62/04.wav", wav()).unwrap();
        writer
            .add(
                "sound/enemy/25/bank.edh",
                Edh::new(&[0, 1, 0x20, 0], &vh(1)).unwrap().to_bytes(),
            )
            .unwrap();
        writer.add("sound/door/36/01.wav", wav()).unwrap();
        writer.add("sound/door/36/05.wav", wav()).unwrap();
        writer.add("sound/arms/13/1f.wav", wav()).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();

        let mut banks = Banks::new();
        banks.load_core(&pack, 0x0b);
        assert_eq!(banks.stem(Kind::Core, 0), Some("sound/core/0b/00"));
        assert_eq!(banks.stem(Kind::Core, 1), Some("sound/core/16/01"));
        banks.load_core(&pack, 0x18);
        assert_eq!(banks.stem(Kind::Core, 5), Some("sound/core/20/05"));
        banks.load_core(&pack, 0x15);
        assert_eq!(banks.stem(Kind::Core, 0), None);
        assert_eq!(banks.stem(Kind::Core, 2), Some("sound/core/15/02"));

        banks.load_enemy(&pack, 0x25, 0);
        assert_eq!(banks.stem(Kind::Enemy, 3), Some("sound/enemy/25/03"));
        banks.load_enemy(&pack, 0x25, 1);
        assert_eq!(banks.stem(Kind::Enemy, 3), None);
        assert_eq!(banks.stem(Kind::Enemy, 4), Some("sound/enemy/62/04"));
        // The table stays the enemy's own.
        assert!(banks.tables[Kind::Enemy.index()].is_some());

        banks.load_door(&pack, 0x36);
        assert_eq!(banks.stem(Kind::Door, 1), Some("sound/door/36/01"));
        // The door array holds four slots.
        assert_eq!(banks.stem(Kind::Door, 5), None);

        banks.load_arms(&pack, 0x13);
        assert_eq!(banks.stem(Kind::Arms, 0x1f), Some("sound/arms/13/1f"));
    }
}
