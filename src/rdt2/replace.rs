//! `Replace_rdt` (`0x4DEFF0`), the work of a room script's `rbj_reset`
//! (`Rbj_reset`, `0x4E4BD0`), on the bytes of the room's RDT.
//!
//! The RDT ends its animation banks (RBJ, `rdt + 0x60`) with the room's
//! sound table (EDT, `rdt + 8`), its VAB header (VH, `rdt + 0xC`) and the
//! PlayStation's samples (VB, `rdt + 0x10`, unused on the PC), in that
//! order. `Replace_rdt` drops the banks whose bit is up in `fg_rbj_set`
//! (bank 0 on bit 31) by moving the others down over them, puts the banks'
//! table after the last one kept, and then means to move the EDT and the VH
//! down after the table and give the samples' memory back (`Mem_top`).
//!
//! It gets the last move wrong. The copy goes to `rbj + 4 * end` (`LEA
//! EDX,[EDX + EDI*4]` at `0x4DF128`, `end` the banks' new length), while the
//! two pointers and `Mem_top` are moved to `rbj + end`. `0x4EC990`, which it
//! ends in, then gives the sound code those pointers (`pEdt_adr[2]`,
//! `pEdt_adr[5]` and the VH's `0x6934A8`). So from the room's `rbj_reset` to
//! its next load, `Snd_se_on` and `Snd_se_walk` read the room bank's table
//! and tones from what the compaction left after the kept banks: the bytes
//! of a dropped bank, mostly. What they read below `Mem_top` is the RDT's
//! own bytes and is the same on every run; from `Mem_top` on it is whatever
//! the room's later allocations put there.

/// `rdt + 8`, `rdt + 0xC`, `rdt + 0x10` and `rdt + 0x60`: the EDT's, the VH's,
/// the VB's and the RBJ's pointers.
const EDT: usize = 8;
const VH: usize = 0xC;
const VB: usize = 0x10;
const RBJ: usize = 0x60;

/// Where `Replace_rdt` left things, as offsets in the RDT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Replaced {
    /// `rdt + 8` as it leaves it: where the room bank's table is read from.
    pub edt: usize,
    /// `rdt + 0xC` as it leaves it: where the room bank's tones are read from.
    pub vh: usize,
    /// `Mem_top`: the room's later allocations start here.
    pub top: usize,
    /// `fg_rbj_set` as its loop leaves it, shifted left once for each bank.
    pub flags: u32,
}

fn word(image: &[u8], at: usize) -> Option<usize> {
    let bytes = image.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?) as usize)
}

fn set_word(image: &mut [u8], at: usize, value: usize) -> Option<()> {
    let bytes = image.get_mut(at..at.checked_add(4)?)?;
    bytes.copy_from_slice(&(value as u32).to_le_bytes());
    Some(())
}

/// `Memcpy` (`0x502D50`): `rep movsd`, then `rep movsb` for the last bytes,
/// both ascending, so a copy to a place inside its own source repeats what
/// it has written. What would land past the image isn't kept: it is memory
/// this doesn't hold, and nothing below `Mem_top` is read from there.
fn memcpy(image: &mut [u8], to: usize, from: usize, len: usize) -> Option<()> {
    let end = from.checked_add(len)?;
    if end > image.len() {
        return None;
    }
    let mut done = 0;
    while done < len {
        let step = if done < len & !3 { 4 } else { 1 };
        let mut chunk = [0; 4];
        chunk[..step].copy_from_slice(&image[from + done..from + done + step]);
        for (index, byte) in chunk[..step].iter().enumerate() {
            if let Some(slot) = image.get_mut(to.checked_add(done + index)?) {
                *slot = *byte;
            }
        }
        done += step;
    }
    Some(())
}

/// `Replace_rdt` on `image`, an RDT as the file has it (its section offsets
/// not yet made pointers; the arithmetic is the same), with `fg_rbj_set` as
/// `flags`. `None` for an RDT with no RBJ section, which it leaves alone, or
/// one whose offsets lead outside it.
pub fn replace_rdt(image: &mut [u8], mut flags: u32) -> Option<Replaced> {
    let rbj = word(image, RBJ).filter(|&rbj| rbj != 0)?;
    // A word of the RBJ section, by its offset in it.
    let at = |image: &[u8], offset: usize| word(image, rbj.checked_add(offset)?);
    let table = at(image, 0)?;
    // `EDI`: the kept banks' end, starting at the first bank's.
    let mut end = at(image, table)?;
    // `JLE`: a count that isn't positive runs no pass.
    let count = at(image, 4).filter(|&count| count as u32 as i32 > 0);
    let count = count.unwrap_or(0);
    let mut kept = 0;
    for bank in 0..count {
        let last = bank == count - 1;
        let table = at(image, 0)?;
        let entry = table.checked_add(bank.checked_mul(8)?)?;
        let start = at(image, entry)?;
        if flags & 0x8000_0000 == 0 {
            if end != start {
                // It copies up to the next bank's second word (its EDD), not
                // its first: more than the bank, over what the next copy
                // writes again.
                let stop = if last { table } else { at(image, entry + 0xC)? };
                memcpy(image, rbj + end, rbj + start, stop.checked_sub(start)?)?;
                let by = start.wrapping_sub(end);
                for field in [0, 4] {
                    let table = at(image, 0)?;
                    let value = at(image, table + bank * 8 + field)?.wrapping_sub(by);
                    set_word(image, rbj + table + kept * 8 + field, value)?;
                }
            }
            let table = at(image, 0)?;
            let next = if last {
                table
            } else {
                at(image, table + bank * 8 + 8)?
            };
            end = end.checked_add(next.checked_sub(start)?)?;
            kept += 1;
        }
        flags <<= 1;
    }
    let table = at(image, 0)?;
    memcpy(image, rbj + end, rbj + table, kept * 8)?;
    set_word(image, rbj, end)?;
    end += kept * 8;
    set_word(image, rbj + 4, kept)?;
    let edt = word(image, EDT)?;
    let size = word(image, VB)?.checked_sub(edt)?;
    // The pointers move by the distance to `rbj + end`...
    let by = edt.checked_sub(rbj.checked_add(end)?)?;
    // ...and the bytes go to `rbj + 4 * end`.
    memcpy(image, rbj.checked_add(end.checked_mul(4)?)?, edt, size)?;
    let edt = edt - by;
    let vh = word(image, VH)?.checked_sub(by)?;
    set_word(image, EDT, edt)?;
    set_word(image, VH, vh)?;
    let top = word(image, VB)? - by;
    Some(Replaced {
        edt,
        vh,
        top,
        flags,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The synthetic RDT's RBJ section starts after its header.
    pub(crate) const RBJ_AT: usize = 0x64;

    /// An RDT of a header, an RBJ section of `banks` (each bank's second
    /// word, its "EDD", halfway in), the sound table `edt`, the VAB header
    /// `vh` and a VB of `vb` bytes. Returns it with the EDT's offset.
    pub(crate) fn rdt_of(banks: &[Vec<u8>], edt: &[u8], vh: &[u8], vb: usize) -> (Vec<u8>, usize) {
        let rbj = RBJ_AT;
        let mut image = vec![0; rbj + 8];
        let mut entries = Vec::new();
        for bank in banks {
            let start = image.len() - rbj;
            image.extend(bank);
            entries.push((start, start + bank.len() / 2));
        }
        let table = image.len() - rbj;
        for (start, edd) in entries {
            image.extend((start as u32).to_le_bytes());
            image.extend((edd as u32).to_le_bytes());
        }
        let edt_at = image.len();
        image.extend(edt);
        let vh_at = image.len();
        image.extend(vh);
        let vb_at = image.len();
        image.extend(std::iter::repeat_n(0xCC, vb));
        set_word(&mut image, rbj, table).unwrap();
        set_word(&mut image, rbj + 4, banks.len()).unwrap();
        set_word(&mut image, RBJ, rbj).unwrap();
        set_word(&mut image, EDT, edt_at).unwrap();
        set_word(&mut image, VH, vh_at).unwrap();
        set_word(&mut image, VB, vb_at).unwrap();
        (image, edt_at)
    }

    /// [`rdt_of`] with banks of these lengths, each filled with a byte that
    /// names it (0x10 and up) so that a move shows, an EDT of `0xAA` and a
    /// VH of `0xBB`.
    fn rdt(banks: &[usize]) -> (Vec<u8>, usize) {
        let banks: Vec<_> = banks
            .iter()
            .enumerate()
            .map(|(index, &len)| vec![0x10 + index as u8; len])
            .collect();
        rdt_of(&banks, &[0xAA; 0x10], &[0xBB; 0x20], 0x400)
    }

    #[test]
    fn memcpy_copies_ascending_by_words() {
        // Down over itself: a move.
        let mut bytes: Vec<u8> = (0..12).collect();
        memcpy(&mut bytes, 0, 2, 10).unwrap();
        assert_eq!(bytes, [2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 10, 11]);
        // Up into its own source: the first word repeats.
        let mut bytes: Vec<u8> = (0..12).collect();
        memcpy(&mut bytes, 4, 0, 8).unwrap();
        assert_eq!(bytes, [0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3]);
        // One byte up: `movsd` takes its four bytes before it writes, and
        // `movsb` then reads what it wrote.
        let mut bytes: Vec<u8> = (0..8).collect();
        memcpy(&mut bytes, 1, 0, 6).unwrap();
        assert_eq!(bytes, [0, 0, 1, 2, 3, 3, 3, 7]);
        // Past the end isn't kept, and a source past the end is refused.
        let mut bytes: Vec<u8> = (0..8).collect();
        memcpy(&mut bytes, 6, 0, 4).unwrap();
        assert_eq!(bytes, [0, 1, 2, 3, 4, 5, 0, 1]);
        assert!(memcpy(&mut bytes, 0, 6, 4).is_none());
    }

    /// With no bank dropped nothing moves but the misplaced copy, and the
    /// pointers stay where they were.
    #[test]
    fn no_drop_leaves_the_pointers() {
        let (mut image, edt) = rdt(&[0x40, 0x40]);
        let before = image.clone();
        let replaced = replace_rdt(&mut image, 0).unwrap();
        assert_eq!(replaced.edt, edt);
        assert_eq!(replaced.vh, edt + 0x10);
        assert_eq!(replaced.top, edt + 0x30);
        // The RBJ section is `8 + 0x80 + 0x10` long, and the copy goes four
        // times that far from its start, inside the VB.
        let to = 0x64 + 4 * 0x98;
        assert_eq!(image[..to], before[..to]);
        assert_eq!(image[to..to + 0x10], [0xAA; 0x10]);
        assert_eq!(image[to + 0x10..to + 0x30], [0xBB; 0x20]);
        assert_eq!(image[to + 0x30..], before[to + 0x30..]);
    }

    /// Dropping the last bank moves no bank: the table goes over the start
    /// of the dropped one, and the pointers are left on the rest of it, not
    /// on the sound sections, which are copied elsewhere.
    #[test]
    fn dropping_the_last_bank_points_the_sound_at_its_bytes() {
        let (mut image, edt) = rdt(&[0x40, 0x40, 0x100]);
        let replaced = replace_rdt(&mut image, 0x8000_0000 >> 2).unwrap();
        let rbj = 0x64;
        // Two banks of 0x40 after the section's two words, then their table.
        let end = 8 + 0x80 + 0x10;
        assert_eq!(word(&image, rbj), Some(8 + 0x80));
        assert_eq!(word(&image, rbj + 4), Some(2));
        assert_eq!(replaced.edt, rbj + end);
        assert_eq!(replaced.vh, rbj + end + 0x10);
        assert_eq!(replaced.top, rbj + end + 0x30);
        assert_eq!(edt - replaced.edt, 0x100 + 8);
        // The bank's bit is shifted out.
        assert_eq!(replaced.flags, 0);
        // What the sound code reads there is the dropped bank, from 0x10 in.
        assert_eq!(image[replaced.edt..replaced.top], [0x12; 0x30]);
        // The sound sections' bytes went to `rbj + 4 * end`.
        let to = rbj + 4 * end;
        assert_eq!(image[to..to + 0x10], [0xAA; 0x10]);
        assert_eq!(image[to + 0x10..to + 0x30], [0xBB; 0x20]);
    }

    /// Dropping the first bank moves the others down over it, each copy
    /// running on to the next bank's second word, and rewrites their
    /// entries.
    #[test]
    fn dropping_the_first_bank_moves_the_others_down() {
        let (mut image, _) = rdt(&[0x40, 0x20, 0x20]);
        let replaced = replace_rdt(&mut image, 0x8000_0000).unwrap();
        let rbj = 0x64;
        assert_eq!(image[rbj + 8..rbj + 0x28], [0x11; 0x20]);
        assert_eq!(image[rbj + 0x28..rbj + 0x48], [0x12; 0x20]);
        let table = 8 + 0x40;
        assert_eq!(word(&image, rbj), Some(table));
        assert_eq!(word(&image, rbj + 4), Some(2));
        let entries: Vec<_> = (0..4).map(|n| word(&image, rbj + table + n * 4)).collect();
        assert_eq!(
            entries,
            [Some(8), Some(8 + 0x10), Some(0x28), Some(0x28 + 0x10)]
        );
        assert_eq!(replaced.edt, rbj + table + 0x10);
        assert_eq!(replaced.flags, 0);
    }

    /// A kept bank between two dropped ones: its copy runs to the next
    /// bank's second word (`[ESI + 0xC]` at `0x4DF04C`), not to its first, so
    /// half of the dropped bank after it comes down too, and that is what
    /// the pointers are left on.
    #[test]
    fn a_banks_copy_runs_on_to_the_next_banks_second_word() {
        let (mut image, _) = rdt(&[0x40, 0x20, 0x40]);
        let replaced = replace_rdt(&mut image, 0xA000_0000).unwrap();
        let rbj = RBJ_AT;
        // The kept bank, then the first half of the third, the table over
        // that half's first 8 bytes.
        assert_eq!(image[rbj + 8..rbj + 0x28], [0x11; 0x20]);
        assert_eq!(word(&image, rbj), Some(0x28));
        assert_eq!(word(&image, rbj + 4), Some(1));
        assert_eq!(word(&image, rbj + 0x28), Some(8));
        assert_eq!(word(&image, rbj + 0x2C), Some(8 + 0x10));
        assert_eq!(replaced.edt, rbj + 0x30);
        assert_eq!(image[rbj + 0x30..rbj + 0x48], [0x12; 0x18]);
        // Past the copy, the banks' bytes are where they were.
        assert_eq!(image[rbj + 0x48..rbj + 0x68], [0x11; 0x20]);
        assert_eq!(image[rbj + 0x68..rbj + 0xA8], [0x12; 0x40]);
    }

    /// A second `rbj_reset` works on what the first left: the table it
    /// wrote, and `rdt + 8` and `rdt + 0xC` where it put them, but
    /// `rdt + 0x10`, which it never moves, so its copy is longer and the
    /// pointers move again.
    #[test]
    fn a_second_pass_starts_from_what_the_first_left() {
        let (mut image, edt) = rdt(&[0x40, 0x40, 0x100]);
        let first = replace_rdt(&mut image, 0x8000_0000 >> 2).unwrap();
        let rbj = RBJ_AT;
        // Two banks are left; the second pass drops the first of them.
        let second = replace_rdt(&mut image, 0x8000_0000).unwrap();
        assert_eq!(word(&image, rbj + 4), Some(1));
        assert_eq!(image[rbj + 8..rbj + 0x48], [0x11; 0x40]);
        // One bank and its entry: the pointers are 0x48 further down.
        assert_eq!(second.edt, rbj + 8 + 0x40 + 8);
        assert_eq!(first.edt - second.edt, 0x48);
        assert_eq!(second.vh - second.edt, first.vh - first.edt);
        // `Mem_top` is `rdt + 0x10` less the second pass's move alone.
        assert_eq!(second.top, edt + 0x30 - 0x48);
    }

    #[test]
    fn an_rdt_without_banks_is_left_alone() {
        let (mut image, _) = rdt(&[0x40]);
        set_word(&mut image, RBJ, 0).unwrap();
        let before = image.clone();
        assert_eq!(replace_rdt(&mut image, 0x8000_0000), None);
        assert_eq!(image, before);
        // Offsets that lead outside the file.
        let (mut image, _) = rdt(&[0x40]);
        set_word(&mut image, RBJ, 0x10_0000).unwrap();
        assert_eq!(replace_rdt(&mut image, 0), None);
    }
}
