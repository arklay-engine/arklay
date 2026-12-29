use super::*;
use std::collections::HashMap;

/// Files held in memory.
struct Fake(HashMap<String, Arc<[u8]>>);

impl Source for Fake {
    fn read(&self, entry: &str) -> Option<Arc<[u8]>> {
        self.0.get(entry).cloned()
    }
}

/// An RDT of `len` bytes (a counting pattern) whose section 2 is at `vb`, 0 for none, and whose
/// other header bytes are 0.
fn rdt(len: usize, vb: u32) -> Vec<u8> {
    let mut bytes: Vec<u8> = (0..len).map(|at| (at * 7) as u8).collect();
    bytes[..RDT_HEADER.min(len)].fill(0);
    bytes[16..20].copy_from_slice(&vb.to_le_bytes());
    bytes
}

/// An EMD of `len` bytes whose TMD is at `tmd`, `tmd_size` long, with `parts` parts, and whose first
/// sub-animation is at `sub0`; the rest is a pattern seeded by `seed`.
fn emd(len: usize, sub0: u32, tmd: u32, tmd_size: u32, parts: u32, seed: u8) -> Vec<u8> {
    let mut bytes: Vec<u8> = (0..len)
        .map(|at| (at as u8).wrapping_mul(3) ^ seed)
        .collect();
    let footer = len - 32;
    bytes[0..4].copy_from_slice(&(footer as u32).to_le_bytes());
    let sections = [8, 0xC, 0x20, sub0, 0x40, 0x50, 0x60, tmd];
    for (k, section) in sections.iter().enumerate() {
        bytes[footer + k * 4..footer + k * 4 + 4].copy_from_slice(&section.to_le_bytes());
    }
    let tmd = tmd as usize;
    bytes[tmd..tmd + 4].copy_from_slice(&tmd_size.to_le_bytes());
    bytes[tmd + 8..tmd + 12].copy_from_slice(&(parts * 2).to_le_bytes());
    bytes
}

fn files(entries: Vec<(String, Vec<u8>)>) -> Files {
    Files(Some(Arc::new(Fake(
        entries
            .into_iter()
            .map(|(entry, bytes)| (entry, Arc::from(bytes)))
            .collect(),
    ))))
}

fn word_at(bytes: &[u8], at: usize) -> [i16; 2] {
    [
        i16::from_le_bytes([bytes[at], bytes[at + 1]]),
        i16::from_le_bytes([bytes[at + 2], bytes[at + 3]]),
    ]
}

/// The music word of a room with no banks.
const NO_MUSIC: u16 = 0xFFFF;
/// A zombie's id.
const ZOMBIE: u8 = 0x1F;

/// The zombie's model: 0x4000 bytes, the TMD at 0x3000 (0x800 long), two parts. A work and its parts
/// take `WORK_SIZE + 2 * PART_SIZE` after the first; the first takes the model's 0x3800 too.
fn zombie_model() -> Vec<u8> {
    emd(0x4000, 0x1000, 0x3000, 0x800, 2, 0x5A)
}

/// The first work's model ends at `vb + WORK_SIZE + 0x3800`, then come its parts: the next work's
/// address.
fn second_work(vb: usize) -> usize {
    vb + WORK_SIZE + 0x3800 + 2 * PART_SIZE
}

/// What a work leaves that ends its room with this `Dest`.
fn left(dest: [i16; 2]) -> Option<Held> {
    Some(Held {
        dest: Some(dest),
        ..Held::default()
    })
}

#[test]
fn a_work_starts_with_the_rdt_bytes_under_it() {
    let room = rdt(0x2000, 0x100);
    let files = files(vec![
        (rdt_entry("1000"), room.clone()),
        (emd_entry(ZOMBIE, 0), zombie_model()),
    ]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    let held = heap
        .em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true)
        .dest;
    assert_eq!(held, Some(word_at(&room, 0x100 + DEST)));
    // The next work of the same id shares the model: it sits on the model's bytes.
    let model = zombie_model();
    let held = heap
        .em_set(&files, 1, ZOMBIE, ZOMBIE, 0, 0, false, true)
        .dest;
    let at = second_work(0x100) - (0x100 + WORK_SIZE);
    assert_eq!(held, Some(word_at(&model, at + DEST)));
}

/// Room 617's G4 is put in play by a scene, after the load and the room's sprites' works, on its
/// RDT's section 2: `FUN_0049b920` sets neither `+0x236` nor `+0x23b`, nor the
/// spurt's `+0x220` to `+0x223`, so they are the bytes there.
#[test]
fn g4s_counts_are_the_rdt_bytes_under_them() {
    let mut room = rdt(0x2000, 0x100);
    room[7] = 3;
    let files = files(vec![(rdt_entry("1000"), room.clone())]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.after_load();
    let at = 0x100 + 3 * (PSP_POINTER_SIZE + PSP_PACKETS_SIZE);
    let held = heap.em_set(&files, 0, 0x34, 0x34, 0, 0, false, false);
    assert_eq!(
        held.g4_counts,
        [Some(room[at + 0x236]), Some(room[at + 0x23B])]
    );
    assert_eq!(
        held.g4_spurt,
        Some(std::array::from_fn(|i| room[at + 0x220 + i]))
    );
    // A byte nothing known wrote isn't given.
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.after_load();
    Arc::make_mut(&mut heap.image).forget(at + 0x23B, 1);
    let held = heap.em_set(&files, 0, 0x34, 0x34, 0, 0, false, false);
    assert_eq!(held.g4_counts, [Some(room[at + 0x236]), None]);
    // Nor is anything from a memory nobody knows.
    assert_eq!(
        Heap::default()
            .em_set(&files, 0, 0x34, 0x34, 0, 0, false, false)
            .g4_counts,
        [None, None]
    );
}

/// The partner is the first work of most rooms that have her, on the RDT's section 2, and nothing
/// writes her follow point, its kind or her distance before `_Spl` first reads them.
#[test]
fn a_partners_follow_words_are_the_rdt_bytes_under_them() {
    let room = rdt(0x2000, 0x100);
    let files = files(vec![(rdt_entry("1000"), room.clone())]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    let held = heap.em_set(&files, 32, 0x41, 0x41, 0, 0, false, true);
    let [x, z] = word_at(&room, 0x100 + 0x218);
    let [state, dist] = word_at(&room, 0x100 + 0x21C);
    assert_eq!(held.follow, Some([x, z, state, dist]));
    let held = Heap::default().em_set(&files, 32, 0x41, 0x41, 0, 0, false, true);
    assert_eq!(held.follow, None);
}

/// Three props' inits leave `Life`, and G5's five fields of its own; `Set_enemy_work` leaves
/// `L_spl` and `Dir_spl`.
#[test]
fn a_work_holds_what_the_props_g5_and_a_grown_one_leave() {
    let room = rdt(0x2000, 0x100);
    let files = files(vec![(rdt_entry("1000"), room.clone())]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    let held = heap
        .clone()
        .em_set(&files, 0, 0x36, 0x36, 0, 0, false, true);
    let [life, _] = word_at(&room, 0x100 + 0x156);
    assert_eq!(held.life, Some(life));
    assert_eq!(held.g5, std::array::from_fn(|i| Some(room[0x31E + i])));
    let held = heap.grow(3, 0x27, 1, false);
    let long = |at: usize| u32::from_le_bytes(room[at..at + 4].try_into().unwrap());
    assert_eq!(held.l_spl, Some(long(0x100 + 0x1F4)));
    let [dir, _] = word_at(&room, 0x100 + 0x1F8);
    assert_eq!(held.dir_spl, Some(dir as u16));
}

/// What went to `Mem_top` unfollowed in one room isn't known in the next, where nothing lies over
/// it.
#[test]
fn what_a_lost_top_covered_is_unknown_in_the_next_room() {
    let entries = [("1000", 0x4000), ("1010", 0x400)];
    let files = files(
        entries
            .map(|(code, len)| (rdt_entry(code), rdt(len, 0x100)))
            .to_vec(),
    );
    let life = |lost: Option<usize>| {
        let mut heap = Heap::default();
        heap.enter_room(&files, "1000", NO_MUSIC, false);
        if let Some(from) = lost {
            heap.lose_top(from);
        }
        heap.enter_room(&files, "1010", NO_MUSIC, false);
        heap.top = Some(0x1000);
        heap.em_set(&files, 0, 0x2C, 0x2C, 0, 0, false, true).life
    };
    assert!(life(None).is_some());
    assert!(life(Some(0x2000)).is_some(), "under what was lost");
    assert_eq!(life(Some(0x800)), None);
}

/// Room 20E's licker (neither `Sce_em_set` nor `Em22_Init` writes `Spd`) sits on its RDT's
/// section 2: its speed is the bytes there.
#[test]
fn a_work_holds_the_rdt_bytes_at_spd() {
    let room = rdt(0x2000, 0x100);
    let files = files(vec![(rdt_entry("1000"), room.clone())]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    let held = heap.em_set(&files, 0, 0x22, 0x22, 0, 0, false, true);
    let [x, y] = word_at(&room, 0x100 + SPD);
    let z = i16::from_le_bytes([room[0x100 + SPD + 4], room[0x100 + SPD + 5]]);
    assert_eq!(held.spd, [Some(x), Some(y), Some(z)]);
    // A word with a byte nothing known wrote isn't given, and the others are: `Em_Zombie` tests
    // `Spd_x` alone.
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    Arc::make_mut(&mut heap.image).forget(0x100 + SPD + 4, 1);
    let held = heap.em_set(&files, 0, 0x22, 0x22, 0, 0, false, true);
    assert_eq!(held.spd, [Some(x), Some(y), None]);
    assert_eq!(held.speed_over([7, 8, 9]), [x, y, 9]);
    assert!(held.dest.is_some());
}

#[test]
fn a_slots_dest_survives_a_load_into_a_room_whose_zombie_does_not_set_it() {
    let vb = 0x100;
    let second = second_work(vb);
    // Room 1000 has two zombies; room 1010's RDT ends where 1000's second work was and has no
    // section 2, so its first work goes there.
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x2000, vb as u32)),
        (rdt_entry("1010"), rdt(second, 0)),
        (emd_entry(ZOMBIE, 0), zombie_model()),
        (emd_entry(0x13, 0), emd(0x400, 0x100, 0x200, 0x100, 1, 0x11)),
    ]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
    heap.em_set(&files, 1, ZOMBIE, ZOMBIE, 0, 0, false, true);
    heap.after_load();
    heap.leave_room(|slot| {
        Some(Held {
            dest: Some([slot as i16 * 100 + 7, -300]),
            spd: [slot as i16 * 25, 0, -19].map(Some),
            motion: Some([14, 9]),
            spit_wait: Some(slot as u8 * 71),
            ..Held::default()
        })
    });
    heap.enter_room(&files, "1010", NO_MUSIC, false);
    let held = heap.em_set(&files, 3, 0x13, 0x13, 0, 0, false, true);
    assert_eq!(held.dest, Some([107, -300]), "slot 1's last `Dest`");
    assert_eq!(held.spd, [Some(25), Some(0), Some(-19)], "and speeds");
    assert_eq!((held.motion, held.spit_wait), (Some([14, 9]), Some(71)));
    // A field the room didn't tell of is unknown.
    assert_eq!(held.d_life_u, None);
}

#[test]
fn a_work_whose_slot_went_to_another_leaves_nothing_known() {
    let vb = 0x100;
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x2000, vb as u32)),
        (rdt_entry("1010"), rdt(vb, 0)),
        (emd_entry(ZOMBIE, 0), zombie_model()),
    ]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
    heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
    heap.leave_room(|_| left([5, 6]));
    heap.enter_room(&files, "1010", NO_MUSIC, false);
    let held = heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
    assert_eq!(held.dest, None);
}

/// A door leaves the room a tick before the next one's load does, which
/// finds the works gone and takes nothing back.
#[test]
fn a_room_left_twice_keeps_what_it_held_the_first_time() {
    for again in [None, left([7, 8])] {
        let vb = 0x100;
        let files = files(vec![
            (rdt_entry("1000"), rdt(0x2000, vb as u32)),
            (rdt_entry("1010"), rdt(vb, 0)),
            (emd_entry(ZOMBIE, 0), zombie_model()),
        ]);
        let mut heap = Heap::default();
        heap.enter_room(&files, "1000", NO_MUSIC, false);
        heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
        heap.leave_room(|_| left([5, 6]));
        heap.leave_room(|_| again);
        heap.enter_room(&files, "1010", NO_MUSIC, false);
        let held = heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
        assert_eq!(held.dest, Some([5, 6]));
    }
}

#[test]
fn a_new_occupant_overwrites_what_its_load_writes() {
    let vb = 0x100;
    let second = second_work(vb);
    // Room 1010's first work goes 0x100 before 1000's second, so its model covers that work.
    let first = second - 0x100;
    let other = emd(0x400, 0x100, 0x200, 0x100, 1, 0x11);
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x2000, vb as u32)),
        (rdt_entry("1010"), rdt(first, 0)),
        (emd_entry(ZOMBIE, 0), zombie_model()),
        (emd_entry(0x13, 0), other.clone()),
    ]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
    heap.em_set(&files, 1, ZOMBIE, ZOMBIE, 0, 0, false, true);
    heap.leave_room(|_| left([1, 2]));
    heap.enter_room(&files, "1010", NO_MUSIC, false);
    heap.em_set(&files, 0, 0x13, 0x13, 0, 0, false, true);
    // 1000's second work's `Dest` now holds the model's bytes.
    let image = &heap.image;
    let at = second + DEST;
    let model_at = at - (first + WORK_SIZE);
    assert_eq!(word_at(&image.bytes, at), word_at(&other, model_at));
    // The new work's own bytes are left unknown.
    assert!(
        !image.known[first..first + WORK_SIZE]
            .iter()
            .any(|&known| known)
    );
}

#[test]
fn a_dest_never_given_stays_unknown() {
    let vb = 0x100;
    let second = second_work(vb);
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x2000, vb as u32)),
        (rdt_entry("1010"), rdt(second, 0)),
        (emd_entry(ZOMBIE, 0), zombie_model()),
    ]);
    let mut heap = Heap::default();
    // Room 1000's second work sits past what this boot wrote: its `Dest` is unknown.
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
    Arc::make_mut(&mut heap.image).forget(second, WORK_SIZE);
    assert_eq!(
        heap.em_set(&files, 1, ZOMBIE, ZOMBIE, 0, 0, false, true)
            .dest,
        None
    );
    // `Root_ck` never gave it one: still 0 when the room ends.
    heap.leave_room(|_| left([0, 0]));
    heap.enter_room(&files, "1010", NO_MUSIC, false);
    assert_eq!(
        heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true)
            .dest,
        None
    );
}

#[test]
fn the_first_model_of_a_room_keeps_its_tmd_where_the_file_has_it() {
    // `Em_kind_search` gives 0x80 for anything but id 0x10, so a room's first model (the last kind
    // is 0xFF) has its type's 0x80 cleared, and the next model of another id keeps it.
    let model = zombie_model();
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x2000, 0x100)),
        (emd_entry(ZOMBIE, 0), model.clone()),
        (emd_entry(0x13, 0), model.clone()),
    ]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0x80, 0, false, true);
    let moved = second_work(0x100);
    assert_eq!(heap.top, Some(moved), "not moved");
    heap.em_set(&files, 1, 0x13, 0x13, 0x80, 0, false, true);
    // Moved: the TMD goes to 0x1000, so the model ends at 0x1800.
    assert_eq!(heap.top, Some(moved + WORK_SIZE + 0x1800 + 2 * PART_SIZE));
    let buffer = moved + WORK_SIZE;
    assert_eq!(
        &heap.image.bytes[buffer + 0x1000..buffer + 0x1004],
        &model[0x3000..0x3004]
    );
}

#[test]
fn a_parts_colour_is_known() {
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x2000, 0x100)),
        (emd_entry(ZOMBIE, 0), zombie_model()),
    ]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
    let parts = 0x100 + WORK_SIZE + 0x3800;
    assert_eq!(heap.image.word(parts + PART_POLY_RGB), Some(0x80_8080));
    assert_eq!(
        heap.image.word(parts + PART_SIZE + PART_POLY_RGB),
        Some(0x80_8080)
    );
    assert_eq!(heap.image.word(parts), None, "the parts' live fields");
}

#[test]
fn an_init_of_unknown_length_ends_what_is_known_after_the_load() {
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x2000, 0x100)),
        (emd_entry(0x36, 0), zombie_model()),
        (emd_entry(ZOMBIE, 0), zombie_model()),
    ]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.em_set(&files, 0, 0x36, 0x36, 0, 0, false, true);
    // G5's joints come at its first move, after the load's sets.
    assert!(
        heap.em_set(&files, 1, ZOMBIE, ZOMBIE, 0, 0, false, true)
            .dest
            .is_some()
    );
    heap.after_load();
    assert_eq!(
        heap.em_set(&files, 2, ZOMBIE, ZOMBIE, 0, 0, false, false)
            .dest,
        None
    );
}

/// `Psp_init0` and `Psp_init1` write over what was there all the same, for the next room's works: the
/// least they and the init write, so the byte past it is still known.
#[test]
fn an_init_of_unknown_length_leaves_the_sprites_memory_forgotten() {
    let mut room = rdt(0x2000, 0x100);
    room[7] = 8;
    let files = files(vec![
        (rdt_entry("1000"), room),
        (emd_entry(0x36, 0), zombie_model()),
    ]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.em_set(&files, 0, 0x36, 0x36, 0, 0, false, true);
    let top = heap.top.unwrap();
    let end = top + 8 * (PSP_POINTER_SIZE + PSP_PACKETS_SIZE);
    let known = |heap: &Heap| heap.image.known[top..end + 1].to_vec();
    assert_eq!(known(&heap), vec![true; end + 1 - top]);
    heap.after_load();
    heap.after_inits();
    assert_eq!(heap.top, None);
    let mut left = vec![false; end - top];
    left.push(true);
    assert_eq!(known(&heap), left);
}

#[test]
fn an_init_run_again_starts_from_the_loads_image() {
    let vb = 0x100;
    let second = second_work(vb);
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x2000, vb as u32)),
        (rdt_entry("1010"), rdt(second, 0)),
        (emd_entry(ZOMBIE, 0), zombie_model()),
        (emd_entry(0x13, 0), emd(0x400, 0x100, 0x200, 0x100, 1, 0x11)),
    ]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
    heap.em_set(&files, 1, ZOMBIE, ZOMBIE, 0, 0, false, true);
    heap.leave_room(|_| left([5, 6]));
    heap.enter_room(&files, "1010", NO_MUSIC, false);
    let first = heap.em_set(&files, 0, 0x13, 0x13, 0, 0, false, true).dest;
    heap.after_load();
    heap.enter_room(&files, "1010", NO_MUSIC, true);
    assert_eq!(
        heap.em_set(&files, 0, 0x13, 0x13, 0, 0, false, true).dest,
        first
    );
    assert_eq!(first, Some([5, 6]));
}

#[test]
fn the_music_banks_load_when_their_ids_change() {
    let main: Vec<u8> = vec![0xAB; 0x3000];
    let sub: Vec<u8> = vec![0xCD; 0x2800];
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x2000, 0)),
        (bgm_entry(false, 3), main),
        (bgm_entry(true, 5), sub),
    ]);
    let mut heap = Heap::default();
    // The first load can't tell whether the banks load: past the RDT nothing is known.
    heap.enter_room(&files, "1000", 0x0503, false);
    assert_eq!(heap.image.word(0x2000), None);
    heap.enter_room(&files, "1000", 0xFF04, false);
    heap.enter_room(&files, "1000", 0x0503, false);
    // The main loaded at 0x10 and the sub over it.
    assert_eq!(heap.image.word(0x2000), Some(0xCDCD_CDCD));
    assert_eq!(heap.image.word(0x2800), Some(0xCDCD_CDCD));
    assert_eq!(heap.image.word(0x2810), Some(0xABAB_ABAB));
    assert_eq!(heap.image.word(0x3010), None);
}

/// Without a sound device `Snd_bgm_set` returns before it loads a bank, so a work comes back to what
/// a bank would have gone over.
#[test]
fn a_silent_session_loads_no_bank_over_the_works() {
    let vb = 0x100;
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x2000, vb as u32)),
        (rdt_entry("1010"), rdt(vb, 0)),
        (bgm_entry(false, 4), vec![0xAB; 0x3000]),
        (emd_entry(ZOMBIE, 0), zombie_model()),
    ]);
    let back = |silent: bool| {
        let mut heap = Heap {
            silent,
            ..Heap::default()
        };
        heap.enter_room(&files, "1000", 0xFF03, false);
        heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
        heap.leave_room(|_| left([5, 6]));
        heap.enter_room(&files, "1010", 0xFF04, false);
        let held = heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
        held.dest
    };
    assert_eq!(back(true), Some([5, 6]));
    assert_eq!(back(false), Some([0xABABu16 as i16; 2]));
}

/// A slot given a work whose place isn't known leaves nothing in the place of the work it had.
#[test]
fn a_work_put_where_mem_top_is_lost_leaves_nothing_at_its_slots_last() {
    let vb = 0x100;
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x2000, vb as u32)),
        (rdt_entry("1010"), rdt(vb, 0)),
        (emd_entry(ZOMBIE, 0), zombie_model()),
    ]);
    for grown in [false, true] {
        let mut heap = Heap::default();
        heap.enter_room(&files, "1000", NO_MUSIC, false);
        heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
        heap.top = None;
        if grown {
            heap.grow(0, ZOMBIE, 0, false);
        } else {
            heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, false);
        }
        heap.leave_room(|_| left([5, 6]));
        heap.enter_room(&files, "1010", NO_MUSIC, false);
        let held = heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
        assert_eq!(held.dest, None, "grown: {grown}");
    }
}

/// The original's numbers, stated as the decompilation has them rather than through the constants:
/// the work's 0x248 bytes (`Mem_top + 0x248` is the model's buffer), the part's 0xAC, `Dest` at
/// 0x1C4, the part's `Poly_rgb` at 0x70, the banks at 0x10 and the 100-byte header.
#[test]
fn the_originals_numbers() {
    let mut room = rdt(0x2000, 0x100);
    room[0x2C4..0x2C8].copy_from_slice(&[0x34, 0x12, 0x78, 0x56]);
    let model = zombie_model();
    let files = files(vec![
        (rdt_entry("1000"), room),
        (emd_entry(ZOMBIE, 0), model.clone()),
        (bgm_entry(false, 1), vec![0xEE; 0x40]),
        (rdt_entry("1010"), rdt(0x20, 0)),
    ]);
    let mut heap = Heap::default();
    // The first work at section 2 (0x100): its `Dest` at 0x2C4.
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    assert_eq!(
        heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true)
            .dest,
        Some([0x1234, 0x5678])
    );
    // The model at 0x348; its TMD (0x3000, 0x800 long) ends at 0x3B48, then two parts of 0xAC, the
    // first's `Poly_rgb` at 0x3BB8; the next work at 0x3CA0 reads the model's byte 0x3B1C.
    assert_eq!(heap.image.word(0x3BB8), Some(0x80_8080));
    assert_eq!(heap.image.word(0x3BB8 + 0xAC), Some(0x80_8080));
    assert_eq!(heap.top, Some(0x3CA0));
    assert_eq!(
        heap.em_set(&files, 1, ZOMBIE, ZOMBIE, 0, 0, false, true)
            .dest,
        Some(word_at(&model, 0x3B1C))
    );
    // The header's section 2 offset is relocated to `Work_buffer`'s 0x8FF8A0.
    assert_eq!(heap.image.word(16), Some(0x8F_F8A0 + 0x100));
    // A main bank loads at 0x10; a 0x20-byte RDT goes over its start.
    heap.enter_room(&files, "1010", 0xFF00, false);
    heap.enter_room(&files, "1010", 0xFF01, false);
    assert_eq!(heap.image.word(0x20), Some(0xEEEE_EEEE));
    assert_eq!(heap.image.word(0x4C), Some(0xEEEE_EEEE));
    assert_eq!(heap.image.word(0x50), None);
}

#[test]
fn model_type_0x40_moves_what_follows_the_sub_animations_down() {
    let model = zombie_model();
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x2000, 0x100)),
        (emd_entry(ZOMBIE, 0), model.clone()),
    ]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0x40, 0, false, true);
    // From the first sub-animation (0x1000) on, down to the main ones (0xC): the TMD is at 0x200C.
    let buffer = 0x100 + WORK_SIZE;
    assert_eq!(
        &heap.image.bytes[buffer + 0x200C..buffer + 0x2010],
        &model[0x3000..0x3004]
    );
    assert_eq!(heap.top, Some(buffer + 0x200C + 0x800 + 2 * PART_SIZE));
}

#[test]
fn the_tmds_pointers_are_mapped() {
    let model = zombie_model();
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x2000, 0x100)),
        (emd_entry(ZOMBIE, 0), model.clone()),
    ]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
    let tmd = 0x100 + WORK_SIZE + 0x3000;
    assert_eq!(heap.image.word(tmd + 4), Some(1));
    let table = tmd + 0xC;
    let by = 0x8F_F8A0 + table as u32;
    let file = |at: usize| u32::from_le_bytes(model[at..at + 4].try_into().unwrap());
    // Four objects (two parts); dwords 0, 2, 4 and 6 of each, and not 1.
    for object in 0..4 {
        let at = table + object * 0x1C;
        let in_file = 0x3000 + 0xC + object * 0x1C;
        assert_eq!(heap.image.word(at), Some(file(in_file).wrapping_add(by)));
        assert_eq!(
            heap.image.word(at + 24),
            Some(file(in_file + 24).wrapping_add(by))
        );
        assert_eq!(heap.image.word(at + 4), Some(file(in_file + 4)));
    }
}

#[test]
fn the_rdts_relocated_entries_are_addresses() {
    let mut room = rdt(0x2000, 0x100);
    // Two camera entries (section 7 at 0x400) and one model pair (section 10 at 0x600).
    room[1] = 2;
    room[2] = 1;
    room[8 + 7 * 4..8 + 7 * 4 + 4].copy_from_slice(&0x400u32.to_le_bytes());
    room[8 + 10 * 4..8 + 10 * 4 + 4].copy_from_slice(&0x600u32.to_le_bytes());
    let word = |at: usize| u32::from_le_bytes(room[at..at + 4].try_into().unwrap());
    let expected = [0x41C, 0x43C, 0x600, 0x604].map(|at| (at, word(at).wrapping_add(0x8F_F8A0)));
    let files = files(vec![(rdt_entry("1000"), room.clone())]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    for (at, value) in expected {
        assert_eq!(heap.image.word(at), Some(value), "{at:#x}");
    }
    assert_eq!(heap.image.word(0x420), Some(word(0x420)), "not relocated");
}

/// `Emd_load` reads 0x50 to 0x5A's model and texture from the file the zapping flags pick, and the
/// next work goes after that one.
#[test]
fn a_zapping_model_is_the_file_its_flags_pick() {
    let raised = |up: &'static [u8]| move |flag: u8| up.contains(&flag);
    for (id, up, file) in [
        (0x50, &[][..], 0x50),
        (0x50, &[5], 0x58),
        (0x5A, &[5], 0x58),
        (0x54, &[0xF], 0x5A),
        (0x54, &[5, 0xF], 0x5A),
        (0x54, &[6], 0x54),
        (0x51, &[], 0x51),
        (0x55, &[6], 0x59),
        (0x55, &[5, 0xF], 0x55),
        (0x4F, &[5, 6, 0xF], 0x4F),
        (0x5B, &[5, 6, 0xF], 0x5B),
        (ZOMBIE, &[5, 6, 0xF], ZOMBIE),
    ] {
        assert_eq!(model_file(id, raised(up)), file, "{id:#x} {up:?}");
    }
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x2000, 0x100)),
        (emd_entry(0x50, 0), zombie_model()),
        (emd_entry(0x58, 0), emd(0x400, 0x100, 0x200, 0x100, 3, 0x11)),
    ]);
    let next = |file: u8| {
        let mut heap = Heap::default();
        heap.enter_room(&files, "1000", NO_MUSIC, false);
        heap.em_set(&files, 0, 0x50, file, 0, 0, false, true);
        // One more of its id takes no other model.
        heap.em_set(&files, 1, 0x50, file, 0, 0, false, true);
        (heap.works[1].at, heap.works[1].parts, heap.top)
    };
    let (at, parts, top) = next(0x50);
    assert_eq!((at, parts), (second_work(0x100), 2));
    assert_eq!(top, Some(at + WORK_SIZE + 2 * PART_SIZE));
    let (at, parts, top) = next(0x58);
    assert_eq!((at, parts), (0x100 + WORK_SIZE + 0x300 + 3 * PART_SIZE, 3));
    assert_eq!(top, Some(at + WORK_SIZE + 3 * PART_SIZE));
}

/// A PLD whose third section is a TMD of 19 objects.
fn player_model() -> Vec<u8> {
    let mut pld = vec![0u8; 0x80];
    for (at, word) in [(0, 0x60u32), (4, 4), (0x60 + 8, 0x20), (0x28, 38)] {
        pld[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
    pld
}

/// Room 100 with `Mem_top` at 0x100, a model of 2 parts for 0x2A and 0x50 and one of 3 for 0x58, and
/// player 0's of 19, for the tests of what calls the image.
pub(crate) fn models_room() -> Files {
    let mut entries = vec![
        (rdt_entry("1000"), rdt(0x8000, 0x100)),
        ("player/00/model_0.pld".to_string(), player_model()),
    ];
    for (id, model) in [
        (0x2A, zombie_model()),
        (0x50, zombie_model()),
        (0x58, emd(0x400, 0x100, 0x200, 0x100, 3, 0x11)),
    ] {
        entries.push((emd_entry(id, 0), model));
        entries.push((tim_entry(id, 0), vec![0; 0x100]));
    }
    files(entries)
}

/// Where `Mem_top` is, for the tests of what calls the image.
pub(crate) fn top(heap: &Heap) -> Option<usize> {
    heap.top
}

/// `Sce_mirror_init` puts a copy of the player's parts and room for its weapon's at `Mem_top`, ahead
/// of the sprites' pointers.
#[test]
fn a_mirrors_copy_of_the_player_is_as_long_as_its_parts() {
    let mut room = rdt(0x4000, 0x100);
    room[7] = 8;
    let files = files(vec![
        (rdt_entry("1000"), room),
        ("player/01/model_0.pld".to_string(), player_model()),
        ("player/02/model_0.pld".to_string(), vec![0xFF; 0x10]),
    ]);
    // Of either disc's file, whichever there is.
    assert_eq!(player_parts(&files, 1, 0), Some(19));
    assert_eq!(player_parts(&files, 1, 1), Some(19));
    // No file, and one that isn't a PLD.
    assert_eq!(player_parts(&files, 0, 0), None);
    assert_eq!(player_parts(&files, 2, 0), None);

    let entered = || {
        let mut heap = Heap::default();
        heap.enter_room(&files, "1000", NO_MUSIC, false);
        heap
    };
    let mut heap = entered();
    heap.mirror_player(Some(19));
    let end = 0x100 + 19 * 0xAC + 0xD70;
    assert_eq!(heap.top, Some(end));
    assert_eq!((heap.byte(0x100), heap.byte(end - 1)), (None, None));
    assert!(heap.byte(end).is_some());
    heap.after_load();
    assert_eq!(heap.top, Some(end + 8 * 4));
    // How much of it there is isn't known.
    let mut heap = entered();
    heap.mirror_player(None);
    assert_eq!((heap.top, heap.lost), (None, Some(0x100)));
    heap.mirror_player(None);
    assert_eq!((heap.top, heap.lost), (None, Some(0x100)));
}

/// The inits that call `Jh_set` take 56 bytes for each point of their joints: with the load's other
/// inits, in the slots' order, or at a work's first move once it's placed in play.
#[test]
fn an_inits_joints_are_followed_by_what_comes_next() {
    let mut room = rdt(0x8000, 0x100);
    room[7] = 8;
    let ids = [
        (0x2A, 0x18F0),
        (0x28, 0xB60),
        (0x34, 0xD58),
        (0x41, 0x21E8),
        (0x43, 0x21E8),
    ];
    let mut entries = vec![
        (rdt_entry("1000"), room),
        (emd_entry(ZOMBIE, 0), zombie_model()),
    ];
    entries.extend(ids.map(|(id, _)| (emd_entry(id, 0), zombie_model())));
    // With no texture's file, all it could reach would be unknown.
    entries.push((tim_entry(ZOMBIE, 0), vec![0; 0x100]));
    entries.extend(ids.map(|(id, _)| (tim_entry(id, 0), vec![0; 0x100])));
    let files = files(entries);
    for (id, size) in ids {
        let entered = |loading: bool| {
            let mut heap = Heap::default();
            heap.enter_room(&files, "1000", NO_MUSIC, false);
            if !loading {
                heap.after_load();
                heap.after_inits();
            }
            let at = heap.top.unwrap();
            heap.em_set(&files, 3, id, id, 0, 0, false, loading);
            assert_eq!(
                heap.top,
                Some(second_work(at)),
                "{id:#x}: not before it moves"
            );
            (heap, second_work(at))
        };
        // The load's pass: the sprites' pointers, the joints and the sprites' packets.
        let (mut heap, end) = entered(true);
        heap.after_load();
        heap.after_inits();
        let joints = end + 8 * 4;
        assert_eq!(heap.top, Some(joints + size + 8 * 0x40), "{id:#x}");
        assert_eq!(heap.byte(joints), None);
        // Ada's with her `Type`'s 0x80 takes nothing.
        let (mut heap, _) = entered(true);
        heap.no_joints(3);
        heap.after_load();
        heap.after_inits();
        assert_eq!(heap.top, Some(joints + 8 * 0x40), "{id:#x}");
        assert!(heap.byte(joints + size + 8 * 0x40).is_some());
        // In play: at its own first move, and only then.
        let (mut heap, end) = entered(false);
        heap.moves(2);
        assert_eq!(heap.top, Some(end));
        heap.moves(3);
        heap.moves(3);
        assert_eq!(heap.top, Some(end + size), "{id:#x}");
        assert_eq!((heap.byte(end), heap.byte(end + size - 1)), (None, None));
        let next = heap.em_set(&files, 4, ZOMBIE, ZOMBIE, 0, 0, false, false);
        assert_eq!(heap.works[1].at, end + size);
        assert!(next.dest.is_some());
        // Placed again before it has moved: the first one's init never runs.
        let (mut heap, end) = entered(false);
        heap.em_set(&files, 3, id, id, 0, 0, false, false);
        let end = end + WORK_SIZE + 2 * PART_SIZE;
        assert_eq!(heap.top, Some(end));
        heap.moves(3);
        assert_eq!(heap.top, Some(end + size), "{id:#x}");
    }
}

/// With the mirror flag up, `Sce_em_set` runs `Mirror_model_cp` on each work it places: the next
/// work goes after the mirror's copy of the parts, not on it.
#[test]
fn a_mirrored_work_is_followed_by_a_copy_of_its_parts() {
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x2000, 0x100)),
        (emd_entry(ZOMBIE, 0), zombie_model()),
    ]);
    let second = |mirror: bool| {
        let mut heap = Heap::default();
        heap.enter_room(&files, "1000", NO_MUSIC, false);
        heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, mirror, true);
        heap.em_set(&files, 1, ZOMBIE, ZOMBIE, 0, 0, mirror, true);
        (heap.works[1].at, heap)
    };
    let (plain, _) = second(false);
    assert_eq!(plain, second_work(0x100));
    let (mirrored, heap) = second(true);
    assert_eq!(mirrored, plain + 2 * PART_SIZE);
    // The copy holds what the parts did: `PartsWork_link`'s colour, and the rest unknown.
    let copy = plain;
    for part in 0..2 {
        let at = copy + part * PART_SIZE;
        assert_eq!(heap.image.word(at + PART_POLY_RGB), Some(0x80_8080));
        assert_eq!(heap.image.word(at), None);
    }
}

/// Once something that isn't followed is at `Mem_top`, the RDT's bytes from there on aren't what is
/// there, though the image still has them.
#[test]
fn nothing_is_known_past_a_lost_mem_top_until_the_next_room() {
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x8000, 0x1000)),
        (emd_entry(0x36, 0), zombie_model()),
    ]);
    let entered = || {
        let mut heap = Heap::default();
        heap.enter_room(&files, "1000", NO_MUSIC, false);
        assert!(heap.byte(0x7FFF).is_some());
        heap
    };
    let lost_from = |heap: &mut Heap, from: usize| {
        assert_eq!((heap.top, heap.lost), (None, Some(from)));
        assert_eq!(heap.byte(from), None);
        assert_eq!(heap.byte(0x7FFF), None);
        assert!(heap.byte(0xFFF).is_some());
        heap.enter_room(&files, "1000", NO_MUSIC, false);
        assert!(heap.byte(0x7FFF).is_some());
    };
    // A model no file has.
    let mut heap = entered();
    heap.em_set(&files, 0, 0x11, 0x11, 0, 0, false, true);
    lost_from(&mut heap, 0x1000 + WORK_SIZE);
    // What an init whose length isn't followed takes, after its parts: at its first move in play, or in the load's
    // pass of the inits, after the sprites' pointers.
    for loading in [false, true] {
        let mut heap = entered();
        heap.em_set(&files, 0, 0x36, 0x36, 0, 0, false, loading);
        let end = second_work(0x1000);
        if loading {
            assert_eq!(heap.top, Some(end));
            heap.after_load();
        }
        lost_from(&mut heap, end);
    }
    // The mirror's copy of a player whose model isn't there.
    let mut heap = entered();
    heap.mirror_player(None);
    lost_from(&mut heap, 0x1000);
    // A grown work whose model isn't known.
    let mut heap = entered();
    heap.grow(1, 0x39, 0, false);
    lost_from(&mut heap, 0x1000 + WORK_SIZE);
}

/// A `rbj_reset` after `Mem_top` was lost makes it known again, but not what was put past it: losing
/// it further on doesn't bring those bytes back.
#[test]
fn a_mem_top_lost_twice_keeps_the_lower_place() {
    let files = files(vec![
        (rdt_entry("1000"), rbj_room()),
        (emd_entry(ZOMBIE, 0), zombie_model()),
    ]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.em_set(&files, 0, 0x50, 0x50, 0, 0, false, true);
    let lost = 0x900 + WORK_SIZE;
    assert_eq!(heap.lost, Some(lost));
    heap.rbj_reset(0);
    assert!(heap.top.is_some());
    heap.em_set(&files, 1, ZOMBIE, ZOMBIE, 0, 0, false, true);
    assert!(heap.top.unwrap() > lost);
    heap.em_set(&files, 2, 0x50, 0x50, 0, 0, false, true);
    assert_eq!((heap.top, heap.lost), (None, Some(lost)));
}

/// A room whose RBJ section at 0x800 has two banks (0x20 and 0x40 bytes) and its table, with section 0
/// after it and section 2 at 0x900.
fn rbj_room() -> Vec<u8> {
    let mut room = rdt(0x2000, 0x900);
    let mut put = |at: usize, word: u32| room[at..at + 4].copy_from_slice(&word.to_le_bytes());
    put(8, 0x880);
    put(12, 0x8C0);
    put(8 + 22 * 4, 0x800);
    // The table's place and its count; each bank's two offsets.
    for (at, word) in [
        (0, 0x68),
        (4, 2),
        (0x68, 8),
        (0x6C, 0x18),
        (0x70, 0x28),
        (0x74, 0x58),
    ] {
        put(0x800 + at, word);
    }
    for at in (8..0x68).step_by(4) {
        put(0x800 + at, 0xAA00_0000 + at as u32);
    }
    for at in (0x880..0x900).step_by(4) {
        put(at, 0xBB00_0000 + at as u32);
    }
    room
}

#[test]
fn rbj_reset_moves_the_kept_banks_down() {
    let files = files(vec![(rdt_entry("1000"), rbj_room())]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    // Bank 0 goes: bank 1 moves over it, and the table after it.
    heap.rbj_reset(0x8000_0000);
    let word = |at| heap.image.word(at);
    assert_eq!(word(0x800), Some(0x48));
    assert_eq!(word(0x804), Some(1));
    assert_eq!(word(0x808), Some(0xAA00_0028));
    assert_eq!(word(0x844), Some(0xAA00_0064));
    assert_eq!((word(0x848), word(0x84C)), (Some(8), Some(0x38)));
    // Sections 0 and 1 end up at four times the new end, their pointers at the new end itself.
    assert_eq!(word(0x800 + 0x50 * 4), Some(0xBB00_0880));
    assert_eq!(word(0x800 + 0x50 * 4 + 0x7C), Some(0xBB00_08FC));
    assert_eq!(word(8), Some(BASE + 0x850));
    assert_eq!(word(12), Some(BASE + 0x890));
    assert_eq!(heap.top, Some(0x8D0));
}

#[test]
fn rbj_reset_drops_the_last_bank_where_it_lies() {
    let files = files(vec![(rdt_entry("1000"), rbj_room())]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.rbj_reset(0x4000_0000);
    // Bank 0 stays, the table lies over bank 1's start, and the rest of bank 1 is as it was.
    assert_eq!(heap.image.word(0x824), Some(0xAA00_0024));
    assert_eq!(heap.image.word(0x828), Some(8));
    assert_eq!(heap.image.word(0x830), Some(0xAA00_0030));
    assert_eq!(heap.top, Some(0x8B0));
}

#[test]
fn a_new_work_after_rbj_reset_holds_the_rooms_bytes() {
    let mut room = rbj_room();
    let at = 0x8B0 + DEST;
    room[at..at + 4].copy_from_slice(&[0x34, 0x12, 0x78, 0x56]);
    let files = files(vec![
        (rdt_entry("1000"), room),
        (emd_entry(ZOMBIE, 0), zombie_model()),
    ]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.rbj_reset(0x4000_0000);
    let held = heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
    assert_eq!(held.dest, Some([0x1234, 0x5678]));
}

#[test]
fn rbj_reset_forgets_a_table_it_cannot_walk() {
    let mut room = rbj_room();
    room[0x804..0x808].copy_from_slice(&0x1000u32.to_le_bytes());
    let files = files(vec![(rdt_entry("1000"), room)]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    heap.rbj_reset(0);
    assert_eq!(heap.image.word(0x800), None);
    assert_eq!(heap.image.word(0x8FC), None);
    assert!(heap.image.word(0x7FC).is_some());
    assert_eq!(heap.top, None);
}

/// The original walks an RDT whose sections lie in another order too and moves `Mem_top`, so where
/// the next work goes isn't known; a room with no RBJ section keeps its own.
#[test]
fn rbj_reset_forgets_mem_top_when_the_sections_are_out_of_order() {
    for (effects, top) in [(0x700u32, None), (0x880, Some(0x900))] {
        let mut room = rbj_room();
        room[8..12].copy_from_slice(&effects.to_le_bytes());
        if top.is_some() {
            room[8 + 22 * 4..12 + 22 * 4].fill(0);
        }
        let files = files(vec![(rdt_entry("1000"), room)]);
        let mut heap = Heap::default();
        heap.enter_room(&files, "1000", NO_MUSIC, false);
        assert_eq!(heap.top, Some(0x900));
        heap.rbj_reset(0x8000_0000);
        assert_eq!(heap.top, top);
        assert_eq!(heap.image.word(0x900).is_some(), top.is_some());
    }
}

#[test]
fn the_computers_work_is_unknown() {
    let files = files(vec![(rdt_entry("2000"), rdt(0x8000, 0x100))]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "2000", NO_MUSIC, false);
    heap.after_load();
    heap.scratch(COMPUTER_SIZE);
    assert_eq!(heap.image.word(0x100), None);
    assert_eq!(heap.image.word(0x100 + 0x53DC), None);
    assert!(heap.image.word(0x100 + 0x53E0).is_some());
    // `Computer_exit` gives the memory back: the next work goes where the computer's was.
    assert_eq!(heap.top, Some(0x100));
}

#[test]
fn nothing_past_the_cap_is_kept() {
    let files = files(vec![
        (rdt_entry("1000"), rdt(0x100, 0x7FFF_FFF0)),
        (rdt_entry("1010"), rdt(0x2000, (CAP - 0x10) as u32)),
        (emd_entry(ZOMBIE, 0), zombie_model()),
    ]);
    let mut heap = Heap::default();
    heap.enter_room(&files, "1000", NO_MUSIC, false);
    assert_eq!(
        heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true)
            .dest,
        None
    );
    heap.enter_room(&files, "1010", NO_MUSIC, false);
    heap.em_set(&files, 0, ZOMBIE, ZOMBIE, 0, 0, false, true);
    assert!(heap.image.bytes.len() <= CAP);
    assert_eq!(heap.top, None);
}

/// A plant's id and its vines'.
const IVY: u8 = 0x2E;
const VINE: u8 = 0x2F;

/// A room of 8 sprites with a vine's model, for the tests of what calls the image.
pub(crate) fn vine_room() -> Files {
    let mut room = rdt(0x2000, 0x100);
    room[7] = 8;
    let tim: Vec<u8> = (0..0x4000usize).map(|at| (at / 2 * 5) as u8).collect();
    files(vec![
        (rdt_entry("1000"), room),
        (emd_entry(VINE, 0), emd(0x400, 0x100, 0x200, 0x100, 3, 0x11)),
        (tim_entry(VINE, 0), tim),
    ])
}

/// Room 60E: a vine whose init takes memory in slot 0, the plant in slot 1 and the vine it copies in
/// slot 2. The plant's init grows two more, on what the vine's file left past its model.
#[test]
fn a_grown_vine_turns_as_the_memory_under_it() {
    let vb = 0x100;
    let mut room = rdt(0x2000, vb as u32);
    room[7] = 8;
    let vine = emd(0x400, 0x100, 0x200, 0x100, 3, 0x11);
    let tim: Vec<u8> = (0..0x4000usize).map(|at| (at / 2 * 5) as u8).collect();
    let files = files(vec![
        (rdt_entry("1000"), room),
        (emd_entry(IVY, 0), zombie_model()),
        (emd_entry(VINE, 0), vine),
        (tim_entry(VINE, 0), tim.clone()),
    ]);
    let grown = || {
        let mut heap = Heap::default();
        heap.enter_room(&files, "1000", NO_MUSIC, false);
        heap.em_set(&files, 0, VINE, VINE, 0, 0, false, true);
        heap.vine_joints(0);
        heap.em_set(&files, 1, IVY, IVY, 0, 0, false, true);
        heap.em_set(&files, 2, VINE, VINE, 0, 0, false, true);
        heap.vine_joints(2);
        let model = heap.works[2].at + WORK_SIZE;
        heap.after_load();
        (heap, model)
    };
    let (mut heap, model) = grown();
    // Past the vine's TMD and parts, the sprites' pointers and slot 0's joints; not slot 2's, whose
    // init is after the plant's, nor the sprites' packets.
    let first = model + 0x300 + 3 * PART_SIZE + 8 * 4 + 56 * 23;
    let turn = |at: usize| Some(word_at(&tim, at - model + VINE_TURN)[0]);
    let held = heap.grow(3, VINE, 1, true);
    assert_eq!(held.vine_turn, turn(first));
    let second = first + WORK_SIZE + 3 * PART_SIZE;
    assert_eq!(heap.grow(4, VINE, 1, true).vine_turn, turn(second));
    assert_ne!(turn(first), turn(second));
    let end = second + WORK_SIZE + 3 * PART_SIZE;
    assert_eq!(heap.top, Some(end));
    // Slot 2's joints and the packets, once.
    heap.after_inits();
    heap.after_inits();
    let end = end + 56 * 23 + 8 * 0x40;
    assert_eq!(heap.top, Some(end));
    // One grown in play goes after them all.
    assert_eq!(heap.grow(5, VINE, 1, false).vine_turn, turn(end));

    // A copy of nothing known has no end.
    let (mut heap, _) = grown();
    heap.grow(3, 0x25, 1, true);
    assert_eq!(heap.top, None);
    // A vine put in play takes its joints at its first move: one grown before that is ahead of them.
    let (mut heap, _) = grown();
    heap.after_inits();
    heap.vine_joints(6);
    let top = heap.top.unwrap();
    heap.grow(3, VINE, 1, false);
    let next = top + WORK_SIZE + 3 * PART_SIZE;
    assert_eq!(heap.top, Some(next));
    heap.moves(6);
    assert_eq!(heap.top, Some(next + 56 * 23));
    // The partner's init is ahead of every enemy's, though the partner's slot is past them all.
    let (mut heap, _) = grown();
    heap.inits.push((SPLAYER_SLOT, 0x100));
    let top = heap.top.unwrap();
    heap.grow(3, VINE, 1, true);
    assert_eq!(heap.works[3].at, top + 56 * 23 + 0x100);
}
