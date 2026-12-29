//! An RE2 pack's language file: RE2's item names and the messages its
//! executable draws, read from the executable ([`super::exe`]), the interface
//! strings shared with RE1, and each room's own text decoded from its English
//! message section.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use crate::rdt2;
use crate::state::RoomId;

/// The system messages the language file carries as `MESSAGE_00..=10`; the
/// rest are the item descriptions, `0x10 + id`.
const SYSTEM_MESSAGES: usize = 0x11;

/// The strings no RE2 file carries.
pub(super) const SHARED: &str = include_str!("../../games/re2/language/en-US.txt");

/// The characters of RE2's message bytes, `BioString`'s table; `_` is a byte
/// with no spelling.
const TABLE: &str =
    " .___()__“”_0123456789:_,\"!?_ABCDEFGHIJKLMNOPQRSTUVWXYZ[/]'-·abcdefghijklmnopqrstuvwxyz";

/// The period a plain `S`, `T`, `A` or `R` is followed by: the fullwidth one,
/// which prints as the period does. The Latin script spells those letters
/// with an ASCII period as the `S.T.A.R.S.` cells (RE2's own two-byte ones
/// below), where RE2 prints the letter and then the period (`S. Machine
/// Gun`).
const PLAIN_PERIOD: char = '．';

/// The pairs that print the `S.`, `T.`, `A.` and `R.` of `S.T.A.R.S.` in a
/// stage's messages. They are cells of the second page, which is another sheet
/// in each stage (`Set_room` loads `Common/Data/font<stage>.adt`), so another
/// stage's pairs are other glyphs. No other stage's messages have the letters.
fn stars(stage: u8) -> Option<[(u8, u8); 4]> {
    match stage {
        1 => Some([(0xEF, 0xE6), (0xF0, 0x09), (0xF0, 0x0A), (0xF0, 0x0B)]),
        2 => Some([(0xEF, 0xEB), (0xF0, 0x12), (0xF0, 0x13), (0xF0, 0x14)]),
        _ => None,
    }
}

/// A message stream of the executable's: [`decode_room_message`] with the
/// second page a new game starts with.
pub(super) fn decode_message(stream: &[u8]) -> String {
    decode_room_message(stream, 1)
}

/// A message stream as a language value, in the terms of `Mess_disp`: the
/// printing bytes, the line and page breaks, the character delay and how the
/// message ends. A delay of zero skips to the next `0xFA`, which holds the
/// delay instead; the delays are halved as `Mess_disp` halves them. `stage` is
/// the stage it is shown in ([`stars`]).
fn decode_room_message(stream: &[u8], stage: u8) -> String {
    let table: Vec<char> = TABLE.chars().collect();
    let mut value = String::new();
    let mut bytes = stream.iter().copied();
    while let Some(byte) = bytes.next() {
        let mut operand = || bytes.next().unwrap_or(0);
        match byte {
            // An item name's end.
            0xF7 => break,
            // The yes/no line's spacing, which the choice's own place covers.
            0xF5 => {}
            0xFE => {
                let ticks = operand();
                if ticks != 0 {
                    let _ = write!(value, "{{timed {ticks}}}");
                }
                break;
            }
            0xFC => value.push_str("\\n"),
            0xFD => {
                let _ = write!(value, "{{clear {}}}", operand());
            }
            0xF9 => {
                let on = operand() == 1;
                let _ = write!(value, "{{color {}}}", u8::from(on));
            }
            0xF8 => {
                let _ = write!(value, "{{string {}}}", operand());
            }
            0xFA => {
                let delay = operand();
                let delay = if delay == 0 { 0 } else { (delay / 2).max(1) };
                let _ = write!(value, "{{scroll {delay}}}");
            }
            // A question: the rest of the bytes are the next message's. Its
            // argument (the cue flags, `& 0x60` and `& 0x20`) is the tag's
            // third byte, behind a branch that runs nothing.
            0xFB => {
                let _ = write!(value, "{{branch 0 0 {}}}", operand());
                break;
            }
            0xEE => match operand() {
                0x12 => value.push('&'),
                0x13 => value.push('…'),
                _ => {}
            },
            0xEF | 0xF0 => {
                let pair = (byte, operand());
                let letter =
                    stars(stage).and_then(|pairs| pairs.iter().position(|&letter| letter == pair));
                if let Some(letter) = letter {
                    value.push_str(["S.", "T.", "A.", "R."][letter]);
                }
            }
            _ => match table.get(usize::from(byte)) {
                Some('_') | None => {}
                Some('"') => value.push_str("\\\""),
                Some('.') if value.ends_with(['S', 'T', 'A', 'R']) => value.push(PLAIN_PERIOD),
                Some(ch) => value.push(*ch),
            },
        }
    }
    value
}

/// The item definitions, which replace RE1's for the ids they share: what the
/// ids are, and how the menu may use them. The amounts are RE2's, measured in
/// the original: a green herb heals 50, two 100, green with blue 50 and two
/// greens with blue 100. Three greens and the first aid spray heal to the
/// maximum (200). The red-herb mixes are taken to heal to the maximum too,
/// and the blue herb's cure is assumed.
pub(super) fn item_definitions() -> Vec<(u8, String)> {
    const HEAL: [(u8, &str); 9] = [
        (0x23, r#"<effect kind="heal" amount="full" />"#),
        (0x26, r#"<effect kind="heal" amount="50" />"#),
        (0x28, r#"<effect kind="cure_poison" />"#),
        (0x29, r#"<effect kind="heal" amount="100" />"#),
        (0x2A, r#"<effect kind="heal" amount="full" />"#),
        (
            0x2B,
            r#"<effect kind="heal" amount="50" /><effect kind="cure_poison" />"#,
        ),
        (0x2C, r#"<effect kind="heal" amount="full" />"#),
        (
            0x2D,
            r#"<effect kind="heal" amount="100" /><effect kind="cure_poison" />"#,
        ),
        (
            0x2E,
            r#"<effect kind="heal" amount="full" /><effect kind="cure_poison" />"#,
        ),
    ];
    (1..=0x67)
        .map(|item| {
            let xml = if let Some((_, effect)) = HEAL.iter().find(|(id, _)| *id == item) {
                format!(r#"<item kind="heal" stack="1"><effects>{effect}</effects></item>"#)
            } else {
                // The stacks are the item table's maximum (`0x53DE28`), and
                // the keys the ids its byte 1 gives a door key to, with the
                // small key.
                let max = crate::scd2::host::item_max(item);
                match item {
                    0x01 => r#"<item kind="weapon" />"#.to_string(),
                    0x02..=0x13 => format!(r#"<item kind="weapon" stack="{max}" />"#),
                    0x14..=0x1D => format!(r#"<item kind="ammo" stack="{max}" merge="true" />"#),
                    0x1E => format!(r#"<item kind="other" stack="{max}" merge="true" />"#),
                    0x1F => format!(r#"<item kind="key" stack="{max}" merge="true" />"#),
                    0x2F | 0x30 => r#"<item kind="special" />"#.to_string(),
                    0x33 | 0x43 | 0x53 | 0x59..=0x5E => r#"<item kind="key" />"#.to_string(),
                    _ => r#"<item kind="other" />"#.to_string(),
                }
            };
            (item, xml)
        })
        .collect()
}

/// The lines of RE1's language file an RE2 pack takes: the interface's.
/// The typewriter's messages are the executable's door messages 0 and 1
/// (`MESSAGE_21`, `MESSAGE_22`), not RE1's.
pub(super) fn interface_lines() -> impl Iterator<Item = &'static str> {
    crate::language::LANGUAGE_FILES
        .iter()
        .find(|(entry, _)| entry.eq_ignore_ascii_case("language/en-US.txt"))
        .map_or("", |(_, source)| source)
        .lines()
        .filter(|line| line.starts_with("UI_") && !line.starts_with("UI_SAVE_CHARACTER_"))
}

/// `text` with the period after each `S`, `T`, `A` and `R` the plain one
/// ([`PLAIN_PERIOD`]): none of RE1's interface lines (`INPUT...`) means the
/// `S.T.A.R.S.` cells.
fn plain_periods(text: &str) -> String {
    ['S', 'T', 'A', 'R']
        .iter()
        .fold(text.to_owned(), |text, letter| {
            text.replace(&format!("{letter}."), &format!("{letter}{PLAIN_PERIOD}"))
        })
}

/// The language file: `shared` is its checked-in lines ([`SHARED`]),
/// `rooms` lists each room's id and RDT, `exe` holds the executable's English
/// strings, `places` the save screen's name of each room with a typewriter
/// and `extreme` the message tables Classic REbirth has for Extreme Battle's
/// rooms ([`extreme_room`]), which it shows in place of the room's own: some
/// of those rooms have only Japanese text.
pub(super) fn language_file(
    shared: &str,
    rooms: &[(RoomId, &[u8])],
    exe: Option<&super::exe::ExeText>,
    places: &HashMap<RoomId, String>,
    extreme: &HashMap<String, Vec<u8>>,
) -> String {
    let mut text = shared.to_owned();
    if let Some(exe) = exe {
        exe_lines(exe, &mut text);
    }
    for line in interface_lines() {
        text.push_str(&plain_periods(line));
        text.push('\n');
    }
    let mut lines = BTreeMap::new();
    for (id, rdt) in rooms {
        let tag = crate::room::xml::string_variants(*id).remove(0);
        let own = || rdt2::messages(rdt).unwrap_or_default();
        let messages = match extreme.get(&format!("{:X}{:02X}", id.stage, id.room)) {
            Some(table) => rdt2::message_table(table).unwrap_or_else(|_| own()),
            None => own(),
        };
        for (index, stream) in messages.iter().enumerate() {
            let key = format!("ROOM_{:X}{:02X}_{tag}_TEXT_{index:02X}", id.stage, id.room);
            lines.insert(key, decode_room_message(stream, id.stage));
        }
        // The save screen's label: the place a room's typewriter names, or
        // the room's number where it has none.
        let room = format!("{:X}{:02X}", id.stage, id.room);
        let label = places
            .get(id)
            .cloned()
            .unwrap_or_else(|| format!("Room {room}"));
        lines.insert(format!("ROOM_{room}_NAME_SAVE"), label);
    }
    for (key, value) in lines {
        let _ = writeln!(text, "{key} = \"{value}\"");
    }
    text
}

/// The room (`F0E`) whose messages a file of `ddraw.dll`'s archive holds
/// (`extreme/ROOMF0E0.tex`), for either player.
pub(super) fn extreme_room(name: &str) -> Option<String> {
    let name = name.to_ascii_uppercase();
    let room = name.strip_prefix("EXTREME/ROOM")?.strip_suffix("0.TEX")?;
    (room.len() == 3).then(|| room.to_owned())
}

/// Where `sys.tex`, Classic REbirth's save-screen strings, keeps its table of
/// `u16` string offsets.
const SYS_TEX_OFFSETS: usize = 0x3B8;
/// The `sys.tex` string of save place 0, "Waiting Room"; place `n` is
/// `SYS_TEX_PLACES + n`.
const SYS_TEX_PLACES: usize = 0x2B;
/// The save places that are a typewriter's.
const PLACE_COUNT: usize = 15;
/// The places of a scenario's start, "Scenario A" and "Scenario B", which the
/// save between two scenarios has (`FUN_004b73c0`).
const START_PLACES: [usize; 2] = [0xF, 0x10];

/// The name `sys.tex` gives save place `index`, in Classic REbirth's save list
/// (`ddraw.dll`'s `0x10080FC0`): string `0x2B + place`.
fn place_name(sys_tex: &[u8], index: usize) -> Option<String> {
    let at = SYS_TEX_OFFSETS + 2 * (SYS_TEX_PLACES + index);
    let offset = usize::from(u16::from_le_bytes(
        sys_tex.get(at..at + 2)?.try_into().ok()?,
    ));
    let tail = sys_tex.get(offset..SYS_TEX_OFFSETS)?;
    let end = tail.iter().position(|&byte| byte == 0xFE)?;
    Some(decode_message(&tail[..end]))
}

/// The language lines of the scenarios' starts, `UI_SAVE_PLACE_0F` and
/// `UI_SAVE_PLACE_10`, for a `sys.tex` whose table is where it should be.
pub(super) fn start_place_lines(sys_tex: &[u8]) -> String {
    if place_name(sys_tex, 0).as_deref() != Some("Waiting Room") {
        return String::new();
    }
    START_PLACES
        .into_iter()
        .filter_map(|index| Some((index, place_name(sys_tex, index)?)))
        .map(|(index, name)| format!("UI_SAVE_PLACE_{index:02X} = \"{name}\"\n"))
        .collect()
}

/// The save screen's place names by room ([`place_name`]), where the place is
/// the first data byte of the room's typewriter (`aot_set`, kind `Sce_Save`)
/// as the save records it. `rooms` lists each room's id and RDT; rooms with no
/// typewriter are left out.
pub(super) fn save_places(sys_tex: &[u8], rooms: &[(RoomId, &[u8])]) -> HashMap<RoomId, String> {
    let names: Vec<String> = (0..PLACE_COUNT)
        .map_while(|index| place_name(sys_tex, index))
        .collect();
    if names.first().map(String::as_str) != Some("Waiting Room") {
        return HashMap::new();
    }
    rooms
        .iter()
        .filter_map(|(id, rdt)| {
            let scripts = crate::scd2::reader::parse(rdt).ok()?;
            let place = [&scripts.init, &scripts.main]
                .into_iter()
                .flat_map(|list| &list.procs)
                .flat_map(|procedure| &procedure.insns)
                .find_map(|insn| {
                    let ops = insn.operands();
                    let data = match insn.op().mnemonic {
                        "aot_set" => 9,
                        "aot_set_4p" => 13,
                        _ => return None,
                    };
                    (ops.get(1) == Some(&i64::from(crate::scd2::host::SCE_SAVE)))
                        .then(|| ops.get(data).copied())
                        .flatten()
                })?;
            let name = names.get(usize::try_from(place).ok()?)?;
            Some((*id, name.clone()))
        })
        .collect()
}

/// The item names and descriptions and the system and door messages of
/// `exe`, as language lines.
fn exe_lines(exe: &super::exe::ExeText, text: &mut String) {
    for (item, name) in exe.names.iter().enumerate().skip(1) {
        let name = decode_message(name);
        // An item with two names (`re2_name_class`): the one CHECK gives it
        // is its name, and the one by its id its unchecked name.
        let class = usize::from(exe.name_classes.get(item).copied().unwrap_or(0));
        if let Some(checked) = exe.checked_names.get(class).filter(|_| class != 0) {
            let checked = decode_message(checked);
            let _ = writeln!(text, "ITEM_{item:02X}_NAME = \"{checked}\"");
            let _ = writeln!(text, "ITEM_{item:02X}_NAME_UNCHECKED = \"{name}\"");
        } else if !name.is_empty() {
            let _ = writeln!(text, "ITEM_{item:02X}_NAME = \"{name}\"");
        }
    }
    for (index, message) in exe.system.iter().enumerate() {
        let value = decode_message(message);
        if index < SYSTEM_MESSAGES {
            let _ = writeln!(text, "MESSAGE_{index:02X} = \"{value}\"");
        } else {
            let item = index - 0x10;
            let _ = writeln!(text, "ITEM_{item:02X}_DESCRIPTION = \"{value}\"");
        }
    }
    for (index, message) in exe.door.iter().enumerate() {
        let id = usize::from(crate::scd2::host::DOOR_MESSAGES) + index;
        let _ = writeln!(text, "MESSAGE_{id:02X} = \"{}\"", decode_message(message));
    }
    for (form, choices) in exe.choices.iter().enumerate() {
        for (index, choice) in choices.iter().enumerate() {
            let key = crate::message::re2_choice_key(form, index);
            let _ = writeln!(text, "{key} = \"{}\"", decode_message(choice));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_item_definitions_parse_and_give_re2_kinds() {
        let defs = item_definitions();
        for (item, xml) in &defs {
            crate::item_catalog::ItemDef::parse(xml)
                .unwrap_or_else(|error| panic!("{item:#x}: {error:#}"));
        }
        let kind = |item: u8| {
            crate::item_catalog::ItemDef::parse(&defs[usize::from(item) - 1].1)
                .unwrap()
                .kind
        };
        use crate::item_catalog::ItemKind;
        assert_eq!(kind(0x02), ItemKind::Weapon);
        assert_eq!(kind(0x14), ItemKind::Ammo);
        assert_eq!(kind(0x23), ItemKind::Heal);
        // The lighter, whose id is RE1's ink ribbon.
        assert_eq!(kind(0x2F), ItemKind::Special);
        assert_eq!(kind(0x59), ItemKind::Key);
        assert_eq!(kind(0x1F), ItemKind::Key);
        assert_eq!(kind(0x1E), ItemKind::Other);
        let def =
            |item: u8| crate::item_catalog::ItemDef::parse(&defs[usize::from(item) - 1].1).unwrap();
        assert_eq!(def(0x14).stack, 250);
        assert_eq!(def(0x17).stack, 100);
        assert_eq!(def(0x02).stack, 18);
        assert!(def(0x1E).merge && def(0x1F).merge);
    }

    #[test]
    fn the_item_definitions_heal_re2_amounts() {
        use crate::item_catalog::{HealAmount, ItemDef};
        let defs = item_definitions();
        let amount = |item: u8| {
            ItemDef::parse(&defs[usize::from(item) - 1].1)
                .unwrap()
                .heal
                .amount
        };
        assert_eq!(amount(0x26), HealAmount::Points(50));
        assert_eq!(amount(0x29), HealAmount::Points(100));
        assert_eq!(amount(0x2B), HealAmount::Points(50));
        assert_eq!(amount(0x2D), HealAmount::Points(100));
        for full in [0x23, 0x2A, 0x2C, 0x2E] {
            assert_eq!(amount(full), HealAmount::Full, "{full:#x}");
        }
        assert_eq!(amount(0x28), HealAmount::None);
        // Full means the RE2 maximum.
        assert_eq!(HealAmount::Full.apply(1, crate::game::RE2_MAX_HEALTH), 200);
    }

    #[test]
    fn using_a_herb_in_re2_heals_its_points_and_stops_at_200() {
        use crate::game::{GameState, UseResult};
        let mut writer = crate::pack::PackWriter::new();
        for (item, xml) in item_definitions() {
            writer
                .add(&crate::item_catalog::entry(item), xml.into_bytes())
                .unwrap();
        }
        let pack = crate::pack::Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let catalog = std::sync::Arc::new(crate::item_catalog::ItemCatalog::load(&pack));
        // (item, life before, life after), as measured in the original.
        for (item, before, after) in [
            (0x26, 100, 150),
            (0x26, 190, 200),
            (0x29, 50, 150),
            (0x2B, 1, 51),
            (0x2D, 1, 101),
            (0x2C, 1, 200),
            (0x2A, 50, 200),
            (0x23, 1, 200),
        ] {
            let mut state = GameState::default();
            state.item_defs = catalog.clone();
            state.is_re2_room = true;
            state.max_health = crate::game::RE2_MAX_HEALTH;
            state.entities[0].health = before;
            assert!(
                matches!(state.use_item(item), UseResult::Used { healed: true, .. }),
                "{item:#x} at {before}"
            );
            assert_eq!(state.entities[0].health, after, "{item:#x} at {before}");
        }
        // At the maximum a herb changes nothing.
        let mut state = GameState::default();
        state.item_defs = catalog;
        state.is_re2_room = true;
        state.max_health = crate::game::RE2_MAX_HEALTH;
        state.entities[0].health = 200;
        state.use_item(0x26);
        assert_eq!(state.entities[0].health, 200);
    }

    /// A plain letter and period are not the `S.T.A.R.S.` cells: `S.
    /// Machine Gun` (`2F 01 00 ..`) keeps its letter and its period apart
    /// through the Latin script's greedy pairs, where RE2's own two-byte
    /// `S.` is the one cell.
    #[test]
    fn a_plain_letter_and_period_stay_two_glyphs() {
        use crate::charset::{Script, encode};
        let latin = |text: &str| {
            let mut bytes = Vec::new();
            encode(text, Script::Latin, &mut bytes);
            bytes
        };
        let period = latin(".");
        assert_eq!(period.len(), 1);
        let name = decode_message(&[0x2F, 0x01, 0x00, 0x29, 0xF7]);
        assert_eq!(name, "S． M");
        assert_eq!(latin(&name), [0x2F, period[0], 0x00, 0x29]);
        for (byte, letter) in [(0x30, 'T'), (0x1D, 'A'), (0x2E, 'R')] {
            let pair = decode_message(&[byte, 0x01]);
            assert_eq!(pair, format!("{letter}．"));
            assert_eq!(latin(&pair), [byte, period[0]]);
        }
        // Another letter's period is the ASCII one, and so is RE2's cell's.
        assert_eq!(decode_message(&[0x24, 0x01, 0x00, 0x23]), "H. G");
        let stars = decode_message(&[0xEF, 0xE6, 0xF0, 0x09, 0x01]);
        assert_eq!(stars, "S.T..");
        assert_eq!(latin("S.").len(), 1, "the cell");
    }

    #[test]
    fn a_message_decodes_its_letters_and_breaks() {
        // "Hi" over two lines, a page, then "?" and the end.
        let stream = [
            0xFA, 2, 0x24, 0x45, 0xFC, 0x24, 0xFD, 0, 0x1B, 0xFE, 0, 0x24,
        ];
        assert_eq!(decode_message(&stream), "{scroll 1}Hi\\nH{clear 0}?");
    }

    #[test]
    fn a_message_keeps_how_it_ends() {
        // A voiced line's subtitle: skipped text, a delay, a timed end.
        let stream = [0xFA, 0, 0x24, 0xFA, 1, 0xFE, 0x14, 0x24];
        assert_eq!(decode_message(&stream), "{scroll 0}H{scroll 1}{timed 20}");
        // A page held for a while.
        assert_eq!(decode_message(&[0xFD, 0x49, 0xFE, 0]), "{clear 73}");
        // A question stops where the next message begins.
        assert_eq!(
            decode_message(&[0x24, 0xFB, 0x44, 0x24]),
            "H{branch 0 0 68}"
        );
    }

    #[test]
    fn a_message_spells_the_stars_ligature() {
        let stream = [0xEF, 0xE6, 0xF0, 0x09, 0xF0, 0x0A, 0xF0, 0x0B, 0xEF, 0xE6];
        assert_eq!(decode_message(&stream), "S.T.A.R.S.");
        // Stage 2's sheet has them in other cells, and each stage's pairs
        // are other glyphs in the other.
        let second = [0xEF, 0xEB, 0xF0, 0x12, 0xF0, 0x13, 0xF0, 0x14, 0xEF, 0xEB];
        assert_eq!(decode_room_message(&second, 2), "S.T.A.R.S.");
        for (stream, stage) in [(stream, 2), (second, 1), (stream, 6)] {
            assert_eq!(decode_room_message(&stream, stage), "", "stage {stage}");
        }
    }

    /// Room 604's "Sherry is not here" ends in three centred dots, and room
    /// 615's "It's tightly locked" in the one cell of three.
    #[test]
    fn a_message_keeps_its_centred_dots() {
        assert_eq!(decode_message(&[0x41, 0x3C, 0x3C, 0x3C]), "e···");
        assert_eq!(decode_message(&[0x40, 0xEE, 0x13, 0x01]), "d….");
    }

    /// The lines RE2's files don't have keep their letters and periods apart.
    #[test]
    fn the_shared_strings_have_no_stars_cells() {
        let file = language_file(SHARED, &[], None, &HashMap::new(), &HashMap::new());
        assert!(file.contains("\"Leon S． Kennedy\""));
        for line in file.lines().filter(|line| !line.starts_with('#')) {
            for pair in ["S.", "T.", "A.", "R."] {
                assert!(!line.contains(pair), "{line}");
            }
        }
    }

    #[test]
    fn the_shared_strings_parse() {
        let rooms: [(RoomId, &[u8]); 0] = [];
        crate::language::Language::parse(&language_file(
            SHARED,
            &rooms,
            None,
            &HashMap::new(),
            &HashMap::new(),
        ))
        .unwrap();
    }

    /// A room's text is its own but where Classic REbirth's archive has a
    /// table for it: room F0E's own is Japanese alone, so without the table
    /// its ladder's question goes unasked.
    #[test]
    fn an_extreme_battle_rooms_messages_are_classic_rebirths() {
        assert_eq!(extreme_room("extreme/ROOMF0E0.tex").as_deref(), Some("F0E"));
        for other in ["exe/sys.tex", "extreme/ROOMF0E1.tex", "extreme/"] {
            assert_eq!(extreme_room(other), None);
        }
        // Two streams, `Hi` and `Up?` with its choice.
        let table = [
            4, 0, 10, 0, 0xFA, 2, 0x24, 0x45, 0xFE, 0, 0xFA, 2, 0x31, 0x4C, 0x1B, 0xFB, 0x64,
        ];
        let mut own = vec![0; 100];
        let at = own.len() as u32;
        own[8 + 4 * 14..12 + 4 * 14].copy_from_slice(&at.to_le_bytes());
        own.extend([2, 0, 0xFA, 2, 0x29, 0x4B, 0xFE, 0]);
        let id = |text: &str| RoomId::parse(text).unwrap();
        let rooms = [
            (id("F0E0"), own.as_slice()),
            (id("F0E1"), &own),
            (id("F0F0"), &own),
        ];
        let extreme = HashMap::from([("F0E".to_owned(), table.to_vec())]);
        let file = language_file(SHARED, &rooms, None, &HashMap::new(), &extreme);
        let texts: Vec<&str> = file
            .lines()
            .filter(|line| line.contains("_TEXT_"))
            .map(|line| line.split_once(" = ").unwrap().1)
            .collect();
        let shown = |stream: &[u8]| format!("\"{}\"", decode_message(stream));
        let (hi, up, no) = (
            shown(&table[4..10]),
            shown(&table[10..]),
            shown(&own[102..]),
        );
        assert_eq!(texts, [&hi, &up, &hi, &up, &no]);
        // A table that isn't one leaves the room its own.
        let broken = HashMap::from([("F0E".to_owned(), vec![3, 0])]);
        let file = language_file(SHARED, &rooms, None, &HashMap::new(), &broken);
        assert_eq!(file.matches("_TEXT_00").count(), 3);
        assert_eq!(file.matches("_TEXT_01").count(), 0);
    }

    /// A room's messages read by its stage's second page: rooms 114 and 207
    /// both name S.T.A.R.S., each in its own stage's cells.
    #[test]
    fn a_rooms_messages_are_read_by_its_stage() {
        let rdt = |pairs: [u8; 4]| {
            let mut rdt = vec![0; 100];
            let at = rdt.len() as u32;
            rdt[8 + 4 * 14..12 + 4 * 14].copy_from_slice(&at.to_le_bytes());
            rdt.extend([2, 0]);
            rdt.extend(pairs);
            rdt.extend([0xFE, 0]);
            rdt
        };
        let first = rdt([0xEF, 0xE6, 0xF0, 0x09]);
        let second = rdt([0xEF, 0xEB, 0xF0, 0x12]);
        let id = |text: &str| RoomId::parse(text).unwrap();
        let rooms = [(id("1140"), first.as_slice()), (id("2070"), &second)];
        let file = language_file(SHARED, &rooms, None, &HashMap::new(), &HashMap::new());
        for room in ["114", "207"] {
            let line = file
                .lines()
                .find(|line| line.starts_with(&format!("ROOM_{room}_")) && line.contains("_TEXT_"))
                .unwrap();
            assert!(line.ends_with("= \"S.T.\""), "{line}");
        }
    }

    #[test]
    fn a_save_place_is_the_typewriters_place_in_sys_tex() {
        let Some(root) = std::env::var_os("ARKLAY_RE2_ROOT").map(std::path::PathBuf::from) else {
            return;
        };
        let ddraw = std::fs::read(root.join("ddraw.dll")).unwrap();
        let archive = crate::sevenz::find(&ddraw).unwrap();
        let sys_tex = crate::sevenz::extract(archive, |name| {
            name.eq_ignore_ascii_case(super::super::SYS_TEX_7Z)
        })
        .unwrap()
        .remove(0)
        .1;
        let rdt = |name: &str| std::fs::read(root.join("data/Pl0/Rdt").join(name)).unwrap();
        let (hall, cabin, street) = (
            rdt("ROOM2000.RDT"),
            rdt("ROOM1060.RDT"),
            rdt("ROOM1000.RDT"),
        );
        let id = |text: &str| RoomId::parse(text).unwrap();
        let rooms = [
            (id("2000"), hall.as_slice()),
            (id("1060"), cabin.as_slice()),
            (id("1000"), street.as_slice()),
        ];
        let places = save_places(&sys_tex, &rooms);
        assert_eq!(places.get(&id("2000")).map(String::as_str), Some("Hall"));
        assert_eq!(places.get(&id("1060")).map(String::as_str), Some("Cabin"));
        // The street has no typewriter.
        assert_eq!(places.get(&id("1000")), None);
        assert_eq!(
            start_place_lines(&sys_tex),
            "UI_SAVE_PLACE_0F = \"Scenario A\"\nUI_SAVE_PLACE_10 = \"Scenario B\"\n"
        );
    }

    #[test]
    fn a_name_ends_at_its_terminator_and_spells_the_ampersand() {
        // `B&D`, the end, then the next name.
        assert_eq!(decode_message(&[0x1E, 0xEE, 0x12, 0x20, 0xF7, 0x1D]), "B&D");
        // The yes/no line's spacing draws nothing.
        assert_eq!(
            decode_message(&[0xFC, 0xF5, 0xF5, 0xFB, 0x80]),
            "\\n{branch 0 0 128}"
        );
    }

    /// RE 2 has no loading narration: the session's request for RE 1's
    /// narration finds no text in the pack (a global message, looked up by
    /// its low six bits) and closes on its first tick.
    #[test]
    fn the_language_file_has_no_loading_narration() {
        let exe = super::super::exe::ExeText::read(&super::super::exe::readable_image()).unwrap();
        let file = language_file(SHARED, &[], Some(&exe), &HashMap::new(), &HashMap::new());
        let mut writer = crate::pack::PackWriter::new();
        let manifest = crate::manifest::Manifest::base(crate::convert_re2::BASE_PACK_ID);
        writer
            .add(crate::manifest::ENTRY, manifest.render().into_bytes())
            .unwrap();
        writer.add("language/en-US.txt", file.into_bytes()).unwrap();
        let pack = crate::pack::Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let text = crate::text::Text::load(&pack, Some("en-US"));
        let room = crate::state::RoomState::default();
        // The same lookup finds the executable's first system message.
        assert!(text.message(&room, 0x40).is_some());
        for id in [
            crate::game::MESSAGE_BOOT_NEW_GAME,
            crate::game::MESSAGE_BOOT_CONTINUE,
        ] {
            let found = text.message(&room, u16::from(id)).map(|b| text.decode(b));
            assert!(found.is_none(), "{id:#x}: {found:?}");
        }
    }

    /// The executable of the install `ARKLAY_RE2_ROOT` names, when it is set.
    fn installed_exe() -> Option<super::super::exe::ExeText> {
        let root = std::path::PathBuf::from(std::env::var_os("ARKLAY_RE2_ROOT")?);
        let exe = std::fs::read(root.join("bio2 1.10.exe")).ok()?;
        Some(super::super::exe::ExeText::read(&exe).expect("the English tables read"))
    }

    #[test]
    fn the_executables_names_and_messages_are_the_originals() {
        let Some(exe) = installed_exe() else {
            return;
        };
        let name = |item: usize| decode_message(&exe.names[item]);
        assert_eq!(name(0x02), "Hand Gun");
        assert_eq!(name(0x14), "H. Gun Bullets");
        assert_eq!(name(0x15), "Shotgun Shells");
        assert_eq!(name(0x23), "F. Aid Spray");
        assert_eq!(name(0x26), "Green Herb");
        assert_eq!(name(0x29), "Mixed Herb");
        assert_eq!(name(0x42), "Bomb & Det.");
        // The items CHECK names: the table's classes are the engine's, and
        // each has its second name.
        assert_eq!(exe.checked_error, None);
        for (item, &class) in exe.name_classes.iter().enumerate() {
            assert_eq!(
                class,
                crate::message::re2_name_class(item as u8),
                "item {item:#x}"
            );
        }
        let checked =
            |item: usize| decode_message(&exe.checked_names[usize::from(exe.name_classes[item])]);
        assert_eq!(
            (name(0x59), checked(0x59)),
            ("Precinct Key".into(), "Spade Key".into())
        );
        assert_eq!(
            (name(0x5C), checked(0x5C)),
            ("Precinct Key".into(), "Club Key".into())
        );
        assert_eq!(
            (name(0x33), checked(0x33)),
            ("Red Jewel".into(), "Virgin Heart".into())
        );
        assert_eq!(checked(0x43), "Square Crank");
        assert_eq!(checked(0x53), "Locker Key");
        assert_eq!(
            (checked(0x5D), checked(0x5E)),
            ("Down Key".into(), "Up Key".into())
        );
        let mut lines = String::new();
        exe_lines(&exe, &mut lines);
        assert!(lines.contains("ITEM_59_NAME = \"Spade Key\"\n"));
        assert!(lines.contains("ITEM_59_NAME_UNCHECKED = \"Precinct Key\"\n"));
        assert!(!lines.contains("ITEM_26_NAME_UNCHECKED"));
        let system = |id: usize| decode_message(&exe.system[id]);
        assert_eq!(
            system(0),
            "Will you take the\\n{color 1}{string 0}{color 0}?\\n{branch 0 0 128}"
        );
        assert_eq!(
            system(6),
            "You've taken the\\n{color 1}{string 0}{color 0}."
        );
        assert_eq!(system(7), "You don't need to\\nuse this right now.");
        assert_eq!(system(0xB), "Will you mix \\nthe herb?\\n{branch 0 0 128}");
        assert_eq!(
            system(0x11),
            "A combat knife.\\nIt could come in\\nhandy..."
        );
        let door = |id: usize| decode_message(&exe.door[id]);
        assert_eq!(door(0xA), "\\nYou unlocked it.");
        assert_eq!(door(0xC), "\\nIt's locked.");
        // The selections' choices, by form (`choice_data_e`).
        assert_eq!(exe.choice_error, None);
        let choices: Vec<Vec<String>> = exe
            .choices
            .iter()
            .map(|form| form.iter().map(|choice| decode_message(choice)).collect())
            .collect();
        assert_eq!(
            choices,
            [
                &["Yes", "No"][..],
                &["Left", "Right", "No"],
                &["1", "2", "3", "4", "5", "6"],
                &["Up", "Down"],
                &["Left", "Right", "Cancel"],
                &["Yes", "No", "Original"],
                &["Machine Gun", "Side Pack"],
            ]
        );
        assert!(lines.contains("UI_CHOICE_1_0 = \"Left\"\n"));
        let mut text = String::new();
        exe_lines(&exe, &mut text);
        crate::language::Language::parse(&text).unwrap();
    }
}
