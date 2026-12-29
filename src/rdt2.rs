//! RE2 RDT room reader.
//!
//! Reads an RE2 RDT into the engine's [`RoomSource`], so the rest of the
//! engine builds and draws the room without caring which game it came from.
//! This covers what a room needs to be shown: the camera cuts (RID), the
//! camera switch zones (RVD), the collision records (SCA), each camera's
//! lights (LIT) and mask table ([`crate::mask::MaskTable::parse_re2`]), and
//! the footstep zones (FLR). The scripts, models and everything else stay
//! unread for now.
//!
//! The FLR section (`Floor_check`, `Flr_set`) is a `u16` count and that many
//! 12-byte records: `x`, `z`, width and depth, the sound word and a flags
//! word whose low 7 bits are the floor level the zone answers and whose bit
//! 7 switches it off. A walker on no zone gets sound `0x1D`.
//!
//! An RE2 room lights each camera on its own: the LIT section holds one
//! 40-byte record per camera (`Set_light`): a `u8` gain on the light vectors,
//! three `u8` light kinds (0 a point light, else directional), three `r, g, b`
//! light colours, the `r, g, b` ambient, three `i16` light positions and three
//! `u16` falloff radii. The 8-bit colours are rescaled to the RE1 room's light
//! model (a 12-bit ambient, and light colours where `0x80` is full), whose
//! lighting the renderer does.
//!
//! The header is eight `u8` counts (byte 1 is the camera count) followed by
//! 23 `u32` section offsets; the section order follows biohazard-utils'
//! `Rdt2` and openre's `RdtOffsetKind`.

use anyhow::{Context, Result, bail};

use crate::budget;
use crate::format::Dialect;
use crate::mask::MaskTable;
use crate::room::source::{Camera, RoomSource, mask_groups};
use crate::state::{CameraLight, FootstepZone, Light, Sca, ScaRect, Zone, ZoneGate};

/// Offset of the section offset table.
pub(crate) const OFFSETS: usize = 0x08;
/// Number of section offsets.
const OFFSET_COUNT: usize = 23;
/// Section slot of the collision records (SCA).
const SCA_SLOT: usize = 6;
/// Section slot of the camera records (RID).
pub(crate) const RID_SLOT: usize = 7;
/// Section slot of the camera switch zones (RVD).
const RVD_SLOT: usize = 8;
/// Section slot of the per-camera lights (LIT).
const LIT_SLOT: usize = 9;
/// Section slot of the footstep zones (FLR, `rdt + 0x34`).
const FLR_SLOT: usize = 11;
/// The script objects' models: `rdt + 0x30`, pairs of a TIM and an MD1.
const MODELS_SLOT: usize = 10;
/// The guide areas `Guide_check` reads: `rdt + 0x38`.
const GUIDE_SLOT: usize = 12;
const GUIDE_SIZE: usize = 12;
/// Size of one footstep zone record.
const FLR_RECORD_SIZE: usize = 12;
/// Size of one camera's light record.
const LIGHT_SIZE: usize = 0x28;
/// Size of one camera record: flags, perspective, position, target and the
/// mask table offset.
pub(crate) const CAMERA_SIZE: usize = 0x20;
/// Size of one camera switch zone record (`VCut`).
const ZONE_SIZE: usize = 0x14;
/// Size of the collision header and of one collision record.
const SCA_RECORD_SIZE: usize = 0x10;
/// The camera's perspective word is the focal length in 1/128 units: the
/// executable sets the projection to `perspective >> 7` on every cut change
/// (`set_geom_screen`, called from 0x4C4989 among others).
const PERSPECTIVE_SHIFT: u32 = 7;

fn bytes(data: &[u8], offset: usize, len: usize) -> Result<&[u8]> {
    offset
        .checked_add(len)
        .and_then(|end| data.get(offset..end))
        .with_context(|| {
            format!(
                "RDT is truncated: need {len} bytes at 0x{offset:x}, the file is {} bytes",
                data.len()
            )
        })
}

fn u16_at(data: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(bytes(data, offset, 2)?.try_into()?))
}

fn i16_at(data: &[u8], offset: usize) -> Result<i16> {
    u16_at(data, offset).map(|value| value as i16)
}

fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(bytes(data, offset, 4)?.try_into()?))
}

fn i32_at(data: &[u8], offset: usize) -> Result<i32> {
    u32_at(data, offset).map(|value| value as i32)
}

/// Section `slot`'s offset; a null offset is an absent section. Only the
/// sections read are checked, so a bad offset elsewhere leaves the room
/// loadable.
fn offset(data: &[u8], slot: usize) -> Result<u32> {
    let offset = u32_at(data, OFFSETS + slot * 4)?;
    if offset as usize > data.len() {
        bail!(
            "section {slot} offset 0x{offset:x} is past the end of the {}-byte RDT",
            data.len()
        );
    }
    Ok(offset)
}

/// Section slot of the English message list (`MSG_EN`).
const MESSAGE_SLOT: usize = 14;

/// The room's message streams: a `u16` offset table, whose first entry is its
/// own length, and the streams it points at. An absent section has none.
pub fn messages(data: &[u8]) -> Result<Vec<&[u8]>> {
    let start = offset(data, MESSAGE_SLOT)? as usize;
    if start == 0 {
        return Ok(Vec::new());
    }
    message_table(&data[start..])
}

/// The messages of a table alone: the section's, or a file of Classic
/// REbirth's that stands in for one.
pub fn message_table(list: &[u8]) -> Result<Vec<&[u8]>> {
    let first = usize::from(u16_at(list, 0)? as u16);
    if first % 2 != 0 || first > list.len() {
        bail!("message table length {first} does not fit the section");
    }
    (0..first / 2)
        .map(|index| {
            let at = usize::from(u16_at(list, index * 2)? as u16);
            list.get(at..)
                .with_context(|| format!("message {index} at {at} is past the section"))
        })
        .collect()
}

/// Section slot of the room's animation banks (`Rbj_set`).
const RBJ_SLOT: usize = 22;

/// The bit of a bank's mask that gives it to the player.
const RBJ_PLAYER: u32 = 1;

/// The room's own player animations (`Rbj_set`), as `(EMR, EDD)`: a table
/// offset and count, then per bank the offsets of its mask, which the EMR
/// follows, and of its EDD, all from the section's start. As in `Rbj_set`, the
/// last bank for the player wins.
pub fn room_anim(data: &[u8]) -> Option<(&[u8], &[u8])> {
    room_anim_of(data, RBJ_PLAYER)
}

/// The bit of a bank's mask that gives it to the player of an extra mode's
/// game (`fg_status`'s `0x2000000`), in place of [`RBJ_PLAYER`].
const RBJ_EXTRA_PLAYER: u32 = 0x8000_0000;

/// The room's player animations in the 4th Survivor's and To-fu's games:
/// `Rbj_set` takes the bank whose mask has bit 31 instead of bit 0.
pub fn extra_room_anim(data: &[u8]) -> Option<(&[u8], &[u8])> {
    room_anim_of(data, RBJ_EXTRA_PLAYER)
}

/// The room animations of enemy slot `slot`, which `Rbj_set` looks for two
/// bits above the player's. Its mask is 32 bits, so slots 30 and 31 have none.
pub fn character_anim(data: &[u8], slot: u8) -> Option<(&[u8], &[u8])> {
    room_anim_of(data, RBJ_PLAYER.checked_shl(u32::from(slot) + 2)?)
}

/// The room animations of `splayer_work`, the bit above the player's.
pub fn splayer_anim(data: &[u8]) -> Option<(&[u8], &[u8])> {
    room_anim_of(data, RBJ_PLAYER << 1)
}

/// The enemy slots a room's animations are kept for, as its `room.xml`'s
/// `anim/` files number them.
pub const ANIM_SLOTS: u8 = 16;

/// The parsed room animations of the first [`ANIM_SLOTS`] enemy slots and
/// then `splayer_work`, as `RoomState::character_anims` holds them.
pub fn character_anims(data: &[u8]) -> Vec<(u8, crate::model::RoomAnim)> {
    (0..ANIM_SLOTS)
        .map(|slot| (slot, character_anim(data, slot)))
        .chain([(crate::scd2::host::SPLAYER_SLOT as u8, splayer_anim(data))])
        .filter_map(|(slot, pair)| {
            let (emr, edd) = pair?;
            Some((slot, crate::emd2::parse_room_anim(emr, edd).ok()?))
        })
        .collect()
}

fn room_anim_of(data: &[u8], wanted: u32) -> Option<(&[u8], &[u8])> {
    rbj_banks(data)
        .into_iter()
        .rfind(|&(_, mask, ..)| mask & wanted != 0)
        .map(|(_, _, emr, edd)| (emr, edd))
}

/// The room's animation banks in `Rbj_set`'s order, as `(index, mask, EMR,
/// EDD)`: a bank that can't be read is left out, and the others keep their
/// index in the RDT's table.
pub fn rbj_banks(data: &[u8]) -> Vec<(usize, u32, &[u8], &[u8])> {
    let Some(start) = offset(data, RBJ_SLOT).ok().filter(|&start| start != 0) else {
        return Vec::new();
    };
    let Some(section) = data.get(start as usize..) else {
        return Vec::new();
    };
    let (Ok(table), Ok(count)) = (u32_at(section, 0), u32_at(section, 4)) else {
        return Vec::new();
    };
    let table = table as usize;
    let bank = |index: usize| {
        let at = table + index * 8;
        Some((
            u32_at(section, at).ok()? as usize,
            u32_at(section, at + 4).ok()? as usize,
        ))
    };
    let banks: Vec<_> = (0..count as usize)
        .filter_map(|index| Some((index, bank(index)?)))
        .collect();
    banks
        .iter()
        .filter_map(|&(index, (mask, edd))| {
            // A bank runs up to whatever comes next: another bank, or the table.
            let end = banks
                .iter()
                .map(|&(_, (mask, _))| mask)
                .chain([table])
                .filter(|&at| at > edd)
                .min()?;
            Some((
                index,
                u32_at(section, mask).ok()?,
                section.get(mask + 4..edd)?,
                section.get(edd..end)?,
            ))
        })
        .collect()
}

/// [`rbj_banks`] parsed, when two of them share a mask bit: what
/// `Replace_rdt` (`rbj_reset`) can choose between. Room 404's player has two.
pub fn shared_rbj_banks(data: &[u8]) -> Vec<(usize, u32, crate::model::RoomAnim)> {
    let banks = rbj_banks(data);
    let shared = banks.iter().enumerate().any(|(at, &(_, mask, ..))| {
        banks[at + 1..]
            .iter()
            .any(|&(_, other, ..)| other & mask != 0)
    });
    if !shared {
        return Vec::new();
    }
    banks
        .into_iter()
        .filter_map(|(index, mask, emr, edd)| {
            Some((index, mask, crate::emd2::parse_room_anim(emr, edd).ok()?))
        })
        .collect()
}

/// Section slot of the room's sound table (EDT); slot 1 is its VAB header.
const EDT_SLOT: usize = 0;

/// The room's sound table (EDT) and VAB header (VH), sections 0 and 1, each
/// running to the next section; none when the room has no sound sections.
pub fn sound_sections(data: &[u8]) -> Result<Option<(&[u8], &[u8])>> {
    bytes(data, OFFSETS, OFFSET_COUNT * 4).context("section offset table")?;
    // Only the two sound sections are checked; another section's bad offset
    // just cannot end one.
    let ends: Vec<usize> = (0..OFFSET_COUNT)
        .filter_map(|slot| u32_at(data, OFFSETS + slot * 4).ok())
        .map(|offset| offset as usize)
        .filter(|&offset| offset <= data.len())
        .collect();
    let section = |slot: usize| -> Result<Option<&[u8]>> {
        let start = offset(data, slot)? as usize;
        let end = ends
            .iter()
            .copied()
            .filter(|&offset| offset > start)
            .min()
            .unwrap_or(data.len());
        Ok((start != 0).then(|| &data[start..end]))
    };
    Ok(section(EDT_SLOT)?.zip(section(EDT_SLOT + 1)?))
}

/// The VB of an RDT's sound section, the PlayStation's samples: a VAB's header
/// gives its whole size. The PC game plays a `.sap` instead.
pub fn sound_body(data: &[u8]) -> Result<Option<&[u8]>> {
    let Some((_, header)) = sound_sections(data)? else {
        return Ok(None);
    };
    let start = offset(data, EDT_SLOT + 2)? as usize;
    let Some(size) = header.get(0x0c..0x10) else {
        return Ok(None);
    };
    let size = u32::from_le_bytes(size.try_into().unwrap()) as usize;
    if start == 0 {
        return Ok(None);
    }
    Ok(data.get(start..start + size.saturating_sub(header.len())))
}

/// The room's effects, as `pack convert game` writes them ([`crate::esp2`]).
pub fn effect_container(data: &[u8]) -> Result<Option<Vec<u8>>> {
    const ESP_SLOT: usize = 18;
    crate::esp2::room_container(
        data,
        [
            offset(data, ESP_SLOT)?,
            offset(data, ESP_SLOT + 1)?,
            offset(data, ESP_SLOT + 2)?,
            offset(data, ESP_SLOT + 3)?,
        ],
    )
}

/// Read an RE2 RDT into a room definition.
pub fn read(data: &[u8]) -> Result<RoomSource> {
    let Some(&camera_count) = data.get(1) else {
        bail!("RDT is too short for a camera count");
    };
    // The whole offset table must be there even though only a few slots
    // are read.
    bytes(data, OFFSETS, OFFSET_COUNT * 4).context("section offset table")?;
    let mut cameras = parse_cameras(data, offset(data, RID_SLOT)?, camera_count)?;
    let lit = offset(data, LIT_SLOT)?;
    if lit != 0 {
        for (index, camera) in cameras.iter_mut().enumerate() {
            camera.light = Some(
                parse_light(data, lit as usize + index * LIGHT_SIZE)
                    .with_context(|| format!("camera {index}'s lights"))?,
            );
        }
    }
    let (zones, zone_gates) = parse_zones(data, offset(data, RVD_SLOT)?)?;
    let sca = parse_sca(data, offset(data, SCA_SLOT)?)?;
    let footstep_zones =
        parse_footsteps(data, offset(data, FLR_SLOT)?).context("footstep zones")?;
    let guide_table = offset(data, GUIDE_SLOT)?;
    let guides = parse_guides(data, guide_table).context("guide areas")?;
    let guides_past = guides_past(data, guide_table, &guides);
    // `rdt[2]` counts the trailing slots with no model too, which the
    // object folder's files cannot show.
    let object_count = usize::from(data.get(2).copied().unwrap_or(0));
    let modelled = object_models(data).last().map_or(0, |&(slot, ..)| slot + 1);
    Ok(RoomSource {
        cameras,
        zones,
        zone_gates,
        sca,
        footstep_count: footstep_zones.len() as u16,
        footstep_zones,
        guides,
        guides_past,
        object_slots: (object_count > modelled).then_some(object_count),
        dialect: Dialect::Re2,
        ..RoomSource::default()
    })
}

/// The room's object models, what `Obj_model_set` binds: `rdt[2]` pairs of a
/// TIM and an MD1 by slot, of which one with no MD1 is a slot left empty.
pub fn object_models(data: &[u8]) -> Vec<(usize, &[u8], &[u8])> {
    let spans = ObjectSpans::new(data);
    (0..spans.count)
        .filter_map(|slot| {
            let (tim, md1) = spans.pair(slot)?;
            if tim == 0 || md1 == 0 {
                return None;
            }
            Some((slot, spans.span(tim)?, spans.span(md1)?))
        })
        .collect()
}

/// The TIM of object slot `slot`, even when the slot has no MD1: room 200's
/// slot 0 is the computer console's page, which `Sce_model_init` uploads
/// alone.
pub fn object_texture(data: &[u8], slot: usize) -> Option<&[u8]> {
    let spans = ObjectSpans::new(data);
    if slot >= spans.count {
        return None;
    }
    let (tim, _) = spans.pair(slot)?;
    if tim == 0 {
        return None;
    }
    spans.span(tim)
}

/// The object table's offsets. A model or TIM has no length of its own: it
/// ends where the next thing starts.
struct ObjectSpans<'a> {
    data: &'a [u8],
    count: usize,
    base: Option<u32>,
    starts: Vec<u32>,
}

impl<'a> ObjectSpans<'a> {
    fn new(data: &'a [u8]) -> Self {
        let count = usize::from(data.get(2).copied().unwrap_or(0));
        let base = offset(data, MODELS_SLOT).ok();
        let mut spans = Self {
            data,
            count,
            base,
            starts: Vec::new(),
        };
        let mut starts: Vec<u32> = (0..OFFSET_COUNT)
            .filter_map(|slot| offset(data, slot).ok())
            .chain(
                (0..count)
                    .filter_map(|slot| spans.pair(slot))
                    .flat_map(|(tim, md1)| [tim, md1]),
            )
            .collect();
        starts.sort_unstable();
        spans.starts = starts;
        spans
    }

    fn pair(&self, slot: usize) -> Option<(u32, u32)> {
        let at = self.base? as usize + slot * 8;
        Some((u32_at(self.data, at).ok()?, u32_at(self.data, at + 4).ok()?))
    }

    fn span(&self, start: u32) -> Option<&'a [u8]> {
        let next = self.starts.iter().find(|next| **next > start);
        let end = next.map_or(self.data.len(), |next| *next as usize);
        self.data.get(start as usize..end.min(self.data.len()))
    }
}

/// The guide areas at `offset`: a count, then rectangles and their links.
fn parse_guides(data: &[u8], offset: u32) -> Result<Vec<crate::state::Guide>> {
    if offset == 0 {
        return Ok(Vec::new());
    }
    let base = offset as usize;
    (0..usize::from(u16_at(data, base)?))
        .map(|index| guide_row(data, base, index))
        .collect()
}

fn guide_row(data: &[u8], base: usize, index: usize) -> Result<crate::state::Guide> {
    let at = base + 4 + index * GUIDE_SIZE;
    Ok(crate::state::Guide {
        x0: i16_at(data, at)?,
        z0: i16_at(data, at + 2)?,
        x1: i16_at(data, at + 4)?,
        z1: i16_at(data, at + 6)?,
        links: u16_at(data, at + 10)?,
    })
}

/// The rows past the table that `kara_rootck2` reads: 0xFF, where the search
/// of a body off every area starts, and those a link leads to from there or
/// from an area. A row 0xFF with no links isn't kept: it leads nowhere.
fn guides_past(
    data: &[u8],
    offset: u32,
    guides: &[crate::state::Guide],
) -> Vec<(u8, crate::state::Guide)> {
    if guides.is_empty() {
        return Vec::new();
    }
    let read = |row: u8| guide_row(data, offset as usize, usize::from(row)).ok();
    let mut past = Vec::new();
    let mut links: u16 = guides.iter().fold(0, |links, guide| links | guide.links);
    if let Some(start) = read(0xFF).filter(|row| row.links != 0) {
        links |= start.links;
        past.push((0xFF, start));
    }
    let count = guides.len().min(16) as u8;
    let mut row = count;
    while row < 16 {
        let known = past.iter().any(|(at, _)| *at == row);
        if links >> row & 1 != 0
            && !known
            && let Some(guide) = read(row)
        {
            past.push((row, guide));
            links |= guide.links;
            // Its links may lead back to a row already passed over.
            row = count;
        } else {
            row += 1;
        }
    }
    past.sort_by_key(|(row, _)| *row);
    past
}

/// The footstep zones at `offset` (none when it is 0). The table is read by
/// its count as the game reads it: in six small rooms (`ROOM6111` among
/// them) the last record's flags word is the next section's first word.
fn parse_footsteps(data: &[u8], offset: u32) -> Result<Vec<FootstepZone>> {
    if offset == 0 {
        return Ok(Vec::new());
    }
    let base = offset as usize;
    let count = usize::from(u16_at(data, base)?);
    budget::check_len(count, budget::MAX_RECORDS, "footstep zone count")?;
    (0..count)
        .map(|index| {
            let at = base + 2 + index * FLR_RECORD_SIZE;
            Ok(FootstepZone {
                base_x: u16_at(data, at)?,
                base_z: u16_at(data, at + 2)?,
                width: u16_at(data, at + 4)?,
                height: u16_at(data, at + 6)?,
                sound_data: u16_at(data, at + 8)?,
                flags: u16_at(data, at + 10)?,
            })
        })
        .collect()
}

/// The camera records: `u16` flags, the `u16` perspective, the position, the
/// target and the mask table's file offset (`u32::MAX` for none).
fn parse_cameras(data: &[u8], offset: u32, count: u8) -> Result<Vec<Camera>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if offset == 0 {
        bail!("RDT declares {count} camera(s) but has no camera section");
    }
    (0..usize::from(count))
        .map(|index| {
            let at = offset as usize + index * CAMERA_SIZE;
            bytes(data, at, CAMERA_SIZE).with_context(|| format!("camera {index}"))?;
            let perspective = u16_at(data, at + 2)?;
            let field = |n: usize| i32_at(data, at + 4 + n * 4);
            let masks = MaskTable::parse_re2(data, u32_at(data, at + 0x1C)?)
                .with_context(|| format!("camera {index}'s mask table"))?;
            Ok(Camera {
                pos: [field(0)?, field(1)?, field(2)?],
                look_at: [field(3)?, field(4)?, field(5)?],
                roll: 0,
                fov: i32::from(perspective >> PERSPECTIVE_SHIFT),
                mask_groups: mask_groups(&masks, Dialect::Re2),
                light: None,
            })
        })
        .collect()
}

/// One camera's LIT record (see the module docs), on the RE1 scales.
/// A LIT colour byte on the RE1 room's scale, where `0x80` is full.
pub(crate) fn light_colour(value: u8) -> u8 {
    (u32::from(value) * 0x80).div_ceil(255) as u8
}

fn parse_light(data: &[u8], at: usize) -> Result<CameraLight> {
    let record = bytes(data, at, LIGHT_SIZE)?;
    let colour = |index: usize| -> [u8; 3] {
        std::array::from_fn(|channel| light_colour(record[4 + index * 3 + channel]))
    };
    let ambient = std::array::from_fn(|channel| {
        let value = u32::from(record[13 + channel]);
        (value * 0x1000).div_ceil(255) as i16
    });
    let lights = std::array::from_fn(|index| Light {
        pos: std::array::from_fn(|axis| {
            i32::from(i16::from_le_bytes([
                record[16 + index * 6 + axis * 2],
                record[17 + index * 6 + axis * 2],
            ]))
        }),
        color: colour(index),
        kind: u16::from(record[1 + index]),
        radius: u16::from_le_bytes([record[34 + index * 2], record[35 + index * 2]]),
        re2_gain: Some(record[0]),
    });
    Ok(CameraLight { ambient, lights })
}

/// The camera switch zones: `u8` enabled flag, `u8` floor (`0xFF` any),
/// `u8` from-camera, `u8` to-camera and four `(x, z)` corners, up to the
/// all-`0xFF` terminator. Like RE1's, each from-camera's first record is its
/// group's header.
fn parse_zones(data: &[u8], offset: u32) -> Result<(Vec<Zone>, Vec<ZoneGate>)> {
    if offset == 0 {
        return Ok((Vec::new(), Vec::new()));
    }
    let mut zones = Vec::new();
    let mut gates = Vec::new();
    let mut at = offset as usize;
    loop {
        if bytes(data, at, 4)? == [0xFF; 4] {
            break;
        }
        let record = bytes(data, at, ZONE_SIZE).context("camera switch zone table")?;
        budget::check_len(
            zones.len() + 1,
            budget::MAX_RECORDS,
            "camera switch zone count",
        )?;
        let mut corners = [[0i16; 2]; 4];
        for (index, corner) in corners.iter_mut().enumerate() {
            *corner = [
                i16_at(data, at + 4 + index * 4)?,
                i16_at(data, at + 6 + index * 4)?,
            ];
        }
        zones.push(Zone {
            cam_from: i16::from(record[2]),
            cam_to: i16::from(record[3]),
            corners,
        });
        gates.push(ZoneGate {
            flag: record[0],
            floor: record[1],
        });
        at += ZONE_SIZE;
    }
    Ok((zones, gates))
}

/// The collision section: a 16-byte header (`i16` centre, `u32` count that
/// includes the header, `i32` ceiling, a tail word) then the records.
fn parse_sca(data: &[u8], offset: u32) -> Result<Option<Sca>> {
    if offset == 0 {
        return Ok(None);
    }
    let base = offset as usize;
    let count = u32_at(data, base + 4).context("collision header")? as usize;
    let records = count.saturating_sub(1);
    budget::check_len(records, budget::MAX_RECORDS, "collision record count")?;
    let start = base + SCA_RECORD_SIZE;
    bytes(data, start, records * SCA_RECORD_SIZE)
        .with_context(|| format!("collision table at 0x{base:x} with {records} record(s)"))?;
    let records = (0..records)
        .map(|index| {
            let at = start + index * SCA_RECORD_SIZE;
            Ok(ScaRect {
                x: i16_at(data, at)?,
                z: i16_at(data, at + 2)?,
                width: u16_at(data, at + 4)?,
                depth: u16_at(data, at + 6)?,
                id: u16_at(data, at + 8)?,
                kind: u16_at(data, at + 10)?,
                floor: u32_at(data, at + 12)?,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Some(Sca {
        cell_x: i16_at(data, base)?,
        cell_z: i16_at(data, base + 2)?,
        ceiling: i32_at(data, base + 8)?,
        tail: u32_at(data, base + 12)?,
        records,
    }))
}

pub mod replace;

#[cfg(test)]
pub(crate) mod tests;
