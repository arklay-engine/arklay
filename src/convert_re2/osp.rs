//! `Common/bin/osp.bin`: what the original adds to the depths of the masks'
//! sprites in the rooms' RDTs.
//!
//! `Osp_cache` (`0x4DD360`) reads a room's [`ROOM_SIZE`] bytes at its load.
//! Each of 16 cuts has a `u32` count of its sprites, which nothing reads, a
//! `u32` that is 0 for a cut without offsets, and 256 signed bytes.
//! `Psp_trans` (`0x4DD3B0`) adds a sprite's byte to its depth word on every
//! draw. The packed room has the sums, so the engine reads one depth.

use super::*;

/// One room's part of the file, and one cut's part of that.
const ROOM_SIZE: usize = 0x1080;
const CUT_SIZE: usize = 0x108;
const CUTS: usize = 16;

/// The room and cut `Psp_trans` adds the bytes to twice, by its room pointer
/// slot ([`Re2Room::pointer_offset`]): 40E's cut 11.
const TWICE: (usize, usize) = (3 * ROOMS_PER_STAGE + 0xE, 0xB);

/// RDT `bytes` of the room in pointer slot `slot`, with `osp`'s bytes added
/// to its mask sprites' depths. A sum below 0 is 0: `AddMask` draws both at
/// the nearest depth it has. No room of the game has two cuts with one mask
/// table where either has offsets; there each would get the other's too.
pub(super) fn with_offsets(bytes: &[u8], osp: &[u8], slot: usize) -> Vec<u8> {
    let mut out = bytes.to_vec();
    // A read that comes up short turns the offsets off for the whole room.
    let room = osp.get(slot * ROOM_SIZE..(slot + 1) * ROOM_SIZE);
    let (room, _) = room.unwrap_or_default().as_chunks::<CUT_SIZE>();
    let cuts = usize::from(bytes.get(1).copied().unwrap_or(0)).min(CUTS);
    for (cut, record) in room.iter().take(cuts).enumerate() {
        let (header, offsets) = record.split_at(8);
        if header[4..] == [0; 4] {
            continue;
        }
        let Some(depths) = depth_words(bytes, cut) else {
            continue;
        };
        // `Psp_set` fills the slots the bytes go by from the last one down.
        for (&at, &offset) in depths.iter().rev().zip(offsets) {
            let times = if (slot, cut) == TWICE { 2 } else { 1 };
            let depth = i32::from(u16::from_le_bytes([out[at], out[at + 1]]));
            let depth = depth + i32::from(offset as i8) * times;
            let depth = depth.clamp(0, i32::from(u16::MAX)) as u16;
            out[at..at + 2].copy_from_slice(&depth.to_le_bytes());
        }
    }
    out
}

/// Where the depth word of each of the mask sprites of `cut` is in the RDT,
/// or `None` for a cut without any ([`MaskTable::parse_re2`]).
fn depth_words(bytes: &[u8], cut: usize) -> Option<Vec<usize>> {
    let table = mask_table_offset(bytes, cut)?;
    let masks = MaskTable::parse_re2(bytes, table).ok()?;
    let mut at = table as usize + 4 + masks.groups.len() * 8;
    let depths = masks.sprites.iter().map(|sprite| {
        let depth = at + 4;
        at += if sprite.flags == 0 { 12 } else { 8 };
        depth
    });
    Some(depths.collect())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A two-cut RDT whose cuts share a mask table: two groups, the first of
    /// two sprites, one with its size after it, and the depths 100, 200, 300.
    pub(in crate::convert_re2) fn masked_rdt() -> Vec<u8> {
        let mut data = super::super::tests::rdt(2);
        let table = data.len() as u32;
        for cut in 0..2 {
            let camera = 0x64 + cut * rdt2::CAMERA_SIZE;
            // A place, without which it might be an RE 1 room's header.
            data[camera + 4..camera + 8].copy_from_slice(&1000i32.to_le_bytes());
            let at = camera + 0x1C;
            data[at..at + 4].copy_from_slice(&table.to_le_bytes());
        }
        let words: [u16; 24] = [
            2, 3, // two groups, three sprites
            2, 0x7800, 0, 0, 1, 0x7800, 0, 0, // the groups
            0, 0, 100, 0, 24, 16, // sized by the words after it
            0, 0, 200, 8, // square
            0, 0, 300, 8,
        ];
        data.extend(words.iter().flat_map(|word| word.to_le_bytes()));
        data
    }

    fn depths(bytes: &[u8], cut: usize) -> Vec<u16> {
        let table = mask_table_offset(bytes, cut).unwrap();
        let masks = MaskTable::parse_re2(bytes, table).unwrap();
        masks.sprites.iter().map(|sprite| sprite.pos_data).collect()
    }

    /// An `osp.bin` with `offsets` for cut `cut` of the room in `slot`, which
    /// count if `on` is set.
    pub(in crate::convert_re2) fn osp(
        slot: usize,
        cut: usize,
        on: bool,
        offsets: &[i8],
    ) -> Vec<u8> {
        let mut data = vec![0; (slot + 1) * ROOM_SIZE];
        let at = slot * ROOM_SIZE + cut * CUT_SIZE;
        data[at] = 3;
        data[at + 4..at + 8].fill(if on { 0xFF } else { 0 });
        for (byte, &offset) in data[at + 8..].iter_mut().zip(offsets) {
            *byte = offset as u8;
        }
        data
    }

    /// The first byte is for the last sprite in the RDT.
    #[test]
    fn a_cuts_offsets_go_on_its_sprites_from_the_last_back() {
        let mut rdt = masked_rdt();
        // The second cut has a table of its own.
        let own = rdt.len() as u32;
        let table = mask_table_offset(&rdt, 0).unwrap() as usize;
        rdt.extend_from_within(table..);
        let at = 0x64 + rdt2::CAMERA_SIZE + 0x1C;
        rdt[at..at + 4].copy_from_slice(&own.to_le_bytes());
        let moved = with_offsets(&rdt, &osp(33, 1, true, &[1, -2, 100]), 33);
        assert_eq!(depths(&moved, 0), [100, 200, 300]);
        assert_eq!(depths(&moved, 1), [200, 198, 301]);
        assert_eq!(moved.len(), rdt.len());
        let changed = moved.iter().zip(&rdt).filter(|(a, b)| a != b).count();
        assert_eq!(changed, 3, "nothing but the depths' low bytes");
        assert_eq!(with_offsets(&rdt, &osp(33, 1, true, &[1]), 32), rdt);
    }

    #[test]
    fn a_cut_whose_offsets_are_off_or_past_the_file_keeps_its_depths() {
        let rdt = masked_rdt();
        assert_eq!(with_offsets(&rdt, &osp(0, 0, false, &[5, 5, 5]), 0), rdt);
        assert_eq!(with_offsets(&rdt, &osp(0, 0, true, &[5, 5, 5]), 1), rdt);
        assert_eq!(with_offsets(&rdt, &[], 0), rdt);
        let whole = osp(0, 0, true, &[5, 5, 5]);
        assert_ne!(with_offsets(&rdt, &whole, 0), rdt);
        assert_eq!(with_offsets(&rdt, &whole[..ROOM_SIZE - 1], 0), rdt);
        assert_eq!(with_offsets(&[0, 4], &osp(0, 0, true, &[5]), 0), [0, 4]);
        let bare = super::super::tests::rdt(2);
        assert_eq!(with_offsets(&bare, &osp(0, 0, true, &[5]), 0), bare);
    }

    /// A sum below 0 is the nearest depth, and room 40E's cut 11 has its
    /// offsets twice.
    #[test]
    fn a_depth_stays_in_its_word_and_40es_cut_11_counts_twice() {
        let rdt = masked_rdt();
        let near = with_offsets(&rdt, &osp(0, 0, true, &[0, 0, -101]), 0);
        assert_eq!(depths(&near, 0), [0, 200, 300]);
        let mut far = rdt.clone();
        let last = far.len() - 4;
        far[last..last + 2].fill(0xFF);
        let far = with_offsets(&far, &osp(0, 0, true, &[100, 0, 0]), 0);
        assert_eq!(depths(&far, 0), [100, 200, 0xFFFF]);
        let mut rdt = rdt;
        // Cut 11 is read where the 12th camera record would be.
        let table = mask_table_offset(&rdt, 0).unwrap() as usize;
        let masks = rdt.split_off(table);
        rdt.resize(0x64 + 12 * rdt2::CAMERA_SIZE, 0xFF);
        rdt[1] = 12;
        let table = rdt.len() as u32;
        let at = table as usize - 4;
        rdt[at..at + 4].copy_from_slice(&table.to_le_bytes());
        rdt.extend(masks);
        let twice = with_offsets(&rdt, &osp(TWICE.0, 11, true, &[7, 0, 100]), TWICE.0);
        assert_eq!(depths(&twice, 11), [300, 200, 314]);
        let once = with_offsets(&rdt, &osp(TWICE.0 + 1, 11, true, &[7, 0, 100]), TWICE.0 + 1);
        assert_eq!(depths(&once, 11), [200, 200, 307]);
    }
}
