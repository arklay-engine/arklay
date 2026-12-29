//! RE2's change of player character: a room script's `save(32, N)` writes
//! `scd_var_next_pld`, and the next room's `Set_room` (`0x4DE7B0`, case 10)
//! makes the player that character when it differs from `pPl.Id`. Leon A's
//! sewer hands the player to Ada (0xE) this way and back.
//!
//! What's here is the block's state: the costume remap, `St_chenge_pl`'s
//! inventory swap (`0x502190`), `Player_set`'s `Max_life` and the life and
//! poison stash. The engine reloads the model, the weapon's clips and the
//! core sound bank from [`crate::scd2::host::Re2State::pl_id`].

use super::{GameState, InventoryItem};

/// `scd_variables[32]`, `scd_var_next_pld` (`0x98EB24`): the character the
/// next room's load makes the player.
pub const VAR_NEXT_PLD: usize = 32;
/// Ada's and Sherry's ids.
pub const ADA: u8 = 0xE;
pub const SHERRY: u8 = 0xF;
/// `fg_common`'s `0x7F` (flag 4:127): the scenario's character is stashed.
const FG_COMMON: u8 = 4;
const FG_COMMON_STASHED: u8 = 0x7F;
/// Annette has shot Leon (room 404).
const FG_COMMON_SHOT: u8 = 0x3E;
/// `fg_zapping` (`0x98ED24`) is `Flg_addr[29]`; its bits 5, 6 and 0xF pick
/// the costumes.
const FG_ZAPPING: u8 = 29;
/// No slot equipped (`St+8`).
pub const NO_SLOT: u8 = 0x80;
/// `poison_status` while poisoned: every writer sets 0x1518.
pub const POISON_STATUS: u16 = 0x1518;
/// The personal items `St_chenge_pl` gives back: the lighter (Leon's ids)
/// and the lockpick (Claire's).
const LIGHTER: u8 = 0x2F;
const LOCKPICK: u8 = 0x30;

/// The table at `0x540328`, row 0: Ada's handgun (item 3) with 13 rounds,
/// 45 handgun bullets, a first aid spray, and her photo as the personal item.
pub const ADA_ITEMS: [[u8; 3]; 11] = [
    [0x03, 0x0D, 0],
    [0x14, 0x2D, 0],
    [0x23, 0x01, 0],
    [0; 3],
    [0; 3],
    [0; 3],
    [0; 3],
    [0; 3],
    [0; 3],
    [0; 3],
    [0x57, 0x0F, 0],
];
/// The same table's next row: a first aid spray and Sherry's photo.
pub const SHERRY_ITEMS: [[u8; 3]; 11] = [
    [0x23, 0x01, 0],
    [0; 3],
    [0; 3],
    [0; 3],
    [0; 3],
    [0; 3],
    [0; 3],
    [0; 3],
    [0; 3],
    [0; 3],
    [0x31, 0x01, 0],
];

/// The 4th Survivor's and To-fu's players: HUNK and TOFU.
pub const HUNK: u8 = 0xC;
pub const TOFU: u8 = 0xD;

/// `Stage_init_item`'s table (`0x5401B8`), row 0x16, HUNK's: the handgun
/// (item 2) with 18 rounds, the shotgun (7) with 5, the Magnum (5) with 8,
/// 150 handgun bullets, 15 shells, 8 Magnum rounds, two of item 0x2B, and
/// item 0x52 as the personal item.
pub const HUNK_ITEMS: [[u8; 3]; 11] = [
    [0x02, 0x12, 0],
    [0x07, 0x05, 0],
    [0x05, 0x08, 0],
    [0x14, 0x96, 0],
    [0x15, 0x0F, 0],
    [0x16, 0x08, 0],
    [0x2B, 0x01, 0],
    [0x2B, 0x01, 0],
    [0; 3],
    [0; 3],
    [0x52, 0x01, 0],
];
/// The same table's row 0x21, TOFU's: the knife, two green herbs (0x26),
/// item 0x28, and item 0x52 as the personal item.
pub const TOFU_ITEMS: [[u8; 3]; 11] = [
    [0x01, 0x01, 0],
    [0x26, 0x01, 0],
    [0x26, 0x01, 0],
    [0x28, 0x01, 0],
    [0; 3],
    [0; 3],
    [0; 3],
    [0; 3],
    [0; 3],
    [0; 3],
    [0x52, 0x01, 0],
];

/// `Stage_init_item`'s rows for Extreme Battle (`0x5401B8`, by
/// `WORD_0098EB20`): Leon's (0x2C), Claire's (0x37), Ada's (0x42) and
/// Chris's (0x4D). The first slot is equipped; a third byte of 1 and 2
/// marks the two slots of one large weapon.
pub const EXBATTLE_ITEMS: [[[u8; 3]; 11]; 4] = [
    [
        [0x02, 0x12, 0],
        [0x07, 0x05, 0],
        [0x05, 0x08, 0],
        [0x1E, 0xFF, 0],
        [0x23, 0x01, 0],
        [0x28, 0x01, 0],
        [0; 3],
        [0; 3],
        [0; 3],
        [0; 3],
        [0x2F, 0x01, 0],
    ],
    [
        [0x09, 0x06, 0],
        [0x19, 0x06, 0],
        [0x1A, 0x06, 0],
        [0x1E, 0xFF, 0],
        [0x23, 0x01, 0],
        [0x28, 0x01, 0],
        [0; 3],
        [0; 3],
        [0; 3],
        [0; 3],
        [0x30, 0x01, 0],
    ],
    [
        [0x0F, 0x64, 1],
        [0x0F, 0x64, 2],
        [0x0D, 0x06, 0],
        [0x1E, 0xFF, 0],
        [0x0C, 0x12, 0],
        [0x2E, 0x01, 0],
        [0; 3],
        [0; 3],
        [0; 3],
        [0; 3],
        [0x57, 0x01, 0],
    ],
    [
        [0x11, 0x05, 1],
        [0x11, 0x05, 2],
        [0x08, 0x07, 0],
        [0x1E, 0xFF, 0],
        [0x13, 0x0F, 0],
        [0x23, 0x01, 0],
        [0; 3],
        [0; 3],
        [0; 3],
        [0; 3],
        [0x2F, 0x01, 0],
    ],
];

/// Extreme Battle's characters by `0x540780[Id]` (`WORD_0098EB20`): Leon,
/// Claire, Ada and Chris.
pub fn exbattle_character(id: u8) -> u16 {
    match id {
        0xE => 2,
        0xB => 3,
        id => u16::from(id & 1),
    }
}

impl GameState {
    /// The start `Title_game_init`'s Extreme Battle branch (`0x506750`,
    /// `fg_system`'s `0x1000000`) and `Stage_init_item` give player `id`
    /// (0 Leon, 1 Claire, 0xE Ada, 0xB Chris): `pPl.Id`, its row of
    /// [`EXBATTLE_ITEMS`] with the first slot equipped (the third for Ada
    /// and Chris, whose first two are one large weapon), the ink ribbons
    /// by `level` (5, 3 or 1), eight slots and `Player_set`'s `Max_life`,
    /// which is its life.
    pub fn set_re2_exbattle_start(&mut self, id: u8, level: u8) {
        let character = exbattle_character(id);
        let mut table = EXBATTLE_ITEMS[usize::from(character)];
        table[3][1] = match level {
            2 => 3,
            3 => 1,
            _ => 5,
        };
        self.set_re2_player_id(id);
        self.set_re2_item_work(&table);
        self.re2.personal_item = [table[10][0], table[10][1]];
        self.re2.inventory_size = 8;
        let slot = if character > 1 { 2 } else { 0 };
        self.set_equipped(Some(table[slot][0]));
        self.equipped_slot = Some(slot);
        self.max_health = max_life(id);
        self.entities[0].health = self.max_health;
        self.set_health_copy(self.max_health);
        // And a knife in the item box's third slot, whoever the character.
        self.re2.item_box[2] = [0x01, 0x01, 0];
    }

    /// The start `Title_game_init`'s extras branch (`0x506750`, `fg_system`'s
    /// 8) and `Stage_init_item` give player `id`, [`HUNK`] or [`TOFU`]:
    /// `pPl.Id`, the row's items with the first one equipped (`St+8` slot
    /// 0), eight slots, `Player_set`'s `Max_life` and the life the branch
    /// sets, 200 for HUNK and 400 for TOFU.
    pub fn set_re2_extra_start(&mut self, id: u8) {
        let table = if id == TOFU { &TOFU_ITEMS } else { &HUNK_ITEMS };
        self.set_re2_player_id(id);
        self.set_re2_item_work(table);
        self.re2.personal_item = [table[10][0], table[10][1]];
        self.re2.inventory_size = 8;
        self.set_equipped(Some(table[0][0]));
        self.equipped_slot = Some(0);
        self.max_health = max_life(id);
        self.entities[0].health = self.max_health;
        self.set_health_copy(self.max_health);
    }

    /// `St+8`'s low byte: the slot of the equipped item, 0x80 for none.
    pub fn re2_equip_slot(&self) -> u8 {
        self.equipped
            .and_then(|item| self.weapon_slot(item))
            .map_or(NO_SLOT, |slot| slot as u8)
    }

    /// `Item_work`'s eleven entries, `[id, count, mark]`.
    fn re2_item_work(&self) -> [[u8; 3]; 11] {
        let mut work = [[0; 3]; 11];
        for (slot, stack) in work.iter_mut().zip(self.inventory.iter().take(10)) {
            *slot = [stack.id, stack.quantity, 0];
        }
        let [id, count] = self.re2.personal_item;
        work[10] = [id, count, 0];
        work
    }

    /// Fill `Item_work`'s first ten entries.
    fn set_re2_item_work(&mut self, slots: &[[u8; 3]]) {
        self.inventory = slots
            .iter()
            .take(10)
            .map(|&[id, quantity, _]| InventoryItem { id, quantity })
            .collect();
        self.rebuild_slots();
    }

    /// An attract reel's `Item_work` and equipped slot
    /// (`Title_game_init`'s demo branch, `0x506750`), with the eight slots
    /// it plays with.
    pub fn set_re2_demo_items(&mut self, reel: &crate::demo2::Reel) {
        let slots = reel.items.map(|[id, count, mark, _]| [id, count, mark]);
        self.set_re2_item_work(&slots);
        self.re2.personal_item = [slots[10][0], slots[10][1]];
        self.re2.inventory_size = 8;
        let slot = usize::from(reel.equipped_slot);
        let equipped = slots[..10]
            .get(slot)
            .is_some_and(|held| held[0] != 0 && held[0] == reel.equipped);
        self.set_equipped(equipped.then_some(reel.equipped));
        if equipped {
            // The slots are kept compact: the equipped one is up by the
            // empty ones the reel has before it.
            let holes = slots[..slot].iter().filter(|held| held[0] == 0).count();
            self.equipped_slot = Some(slot - holes);
        }
    }

    /// The trace's `pl` field: `pPl.Id`, `scd_var_next_pld`, `Max_life`,
    /// `St+8` and `St+0xA`, the stash's slot and size, the stashed life,
    /// `poison_status` and `poison_timer`.
    pub fn re2_player_trace(&self) -> String {
        let re2 = &self.re2;
        let stash = &re2.pl_stash;
        format!(
            "{},{},{},{},{},{},{},{},{},{}",
            re2.pl_id,
            re2.vars[VAR_NEXT_PLD],
            self.max_health,
            self.re2_equip_slot(),
            self.equipped_weapon_id,
            stash.equip_slot,
            stash.size,
            stash.life,
            if re2.player.poisoned {
                POISON_STATUS
            } else {
                0
            },
            re2.player.poison_timer,
        )
    }

    /// `Player_set`'s `scd_var_next_pld = Id`: at a new game, a load, and
    /// after a setup that names the player.
    pub fn set_re2_player_id(&mut self, id: u8) {
        self.re2.pl_id = id;
        self.re2.vars[VAR_NEXT_PLD] = u16::from(id);
    }
}

/// `Player_set`'s `Max_life` (`0x4D93A0`) for the player `id`: 200, and 400
/// for player 0xD.
pub fn max_life(id: u8) -> i16 {
    if id == 0xD {
        400
    } else {
        super::RE2_MAX_HEALTH
    }
}

/// `Player_set`'s `Tama_ck_i` (`0x502890`) of the weapon in hand: one that
/// never runs out raises `fg_status`'s `0x800000`, the results' 50 points
/// off, unfired. `Player_set` runs at a game's start and load and when the
/// player becomes another character, not at each door.
pub fn player_set_rounds(game: &mut GameState) {
    use crate::scd2::host::{STATUS_BANK, STATUS_ENDLESS};
    if game.re2_weapon().endless_flag() {
        game.re2.set_flag(STATUS_BANK, STATUS_ENDLESS, 1);
    }
}

/// `St_chenge_pl` (`0x502190`): into Ada or Sherry, stash the scenario's
/// character's items and give the table's; back, restore ten slots, the
/// slot count and the equipped slot, with the lighter or the lockpick as the
/// personal item.
pub fn st_chenge_pl(game: &mut GameState, next: u8) {
    if matches!(next, ADA | SHERRY) {
        game.re2.pl_stash.equip_slot = game.re2_equip_slot();
        game.re2.pl_stash.size = game.re2.inventory_size;
        game.re2.set_flag(FG_COMMON, FG_COMMON_STASHED, 1);
        let (table, equipped) = if next == ADA {
            (&ADA_ITEMS, Some(ADA_ITEMS[0][0]))
        } else {
            (&SHERRY_ITEMS, None)
        };
        game.re2.inventory_size = 8;
        game.re2.pl_stash.slots = game.re2_item_work();
        game.set_re2_item_work(table);
        game.re2.personal_item = [table[10][0], table[10][1]];
        game.set_equipped(equipped);
        return;
    }
    if game.re2.flag(FG_COMMON, FG_COMMON_STASHED) {
        let stash = game.re2.pl_stash;
        game.set_re2_item_work(&stash.slots[..10]);
        game.re2.inventory_size = stash.size;
        // `St+0xA` is what the restored slot holds.
        let equipped = (stash.equip_slot != NO_SLOT)
            .then(|| stash.slots.get(usize::from(stash.equip_slot)))
            .flatten()
            .map(|slot| slot[0])
            .filter(|&id| id != 0);
        game.set_equipped(equipped);
        if equipped.is_some() {
            // The restored slots are compact: the equipped one is up by
            // the empty ones the stash had before it.
            let slot = usize::from(stash.equip_slot);
            let holes = stash.slots[..slot]
                .iter()
                .filter(|slot| slot[0] == 0)
                .count();
            game.equipped_slot = Some(slot - holes);
        }
        game.re2.personal_item = [if next & 1 == 0 { LIGHTER } else { LOCKPICK }, 1];
    }
    game.re2.set_flag(FG_COMMON, FG_COMMON_STASHED, 0);
}

/// `Player_set` (`0x4D96C0`), for a start, a load and a change of player:
/// Leon in his uniform (ids 0 and 2) has blood on his shirt once Annette has
/// shot him in room 404 (`fg_common`'s 0x3E). A flag that goes up later waits
/// for the next one.
pub fn dress(game: &mut GameState) {
    game.re2.bloodied = matches!(game.re2.pl_id, 0 | 2) && game.re2.flag(FG_COMMON, FG_COMMON_SHOT);
}

/// `Player_set`'s `Texture_Move` of [`dress`]: part 0 of Leon's `emd` on the
/// third page of the texture. A pack's Leon without one keeps the shirt he has.
pub fn bloody(emd: &mut crate::model::Emd) {
    if let Some(body) = emd.mesh.objects.first_mut()
        && let Err(err) = body.texture_move(2, &emd.texture)
    {
        crate::warning!("warning: Leon's bloodied shirt: {err}");
    }
}

/// `Set_room`'s case 10: the player becomes `scd_var_next_pld` when it isn't
/// `pPl.Id`, through the costume remap, `St_chenge_pl`, `Player_set`'s
/// `Max_life` and the life and poison stash. Returns whether the player
/// changed; the caller loads the new model, clips and core bank.
pub fn set_room_change(game: &mut GameState) -> bool {
    let mut next = game.re2.vars[VAR_NEXT_PLD];
    if u16::from(game.re2.pl_id) == next {
        return false;
    }
    if (next as i16) < 0xC {
        if next & 1 == 0 {
            if game.re2.flag(FG_ZAPPING, 5) {
                next = 8;
            }
            if game.re2.flag(FG_ZAPPING, 0xF) {
                next = 10;
            }
        } else if game.re2.flag(FG_ZAPPING, 6) {
            next = 9;
        }
        game.re2.vars[VAR_NEXT_PLD] = next;
    }
    let previous = game.re2.pl_id;
    let next = next as u8;
    game.re2.pl_id = next;
    st_chenge_pl(game, next);
    // `Player_set`: `Rnd`'s seed (`0xD2706CA4`), `Max_life` and
    // `scd_var_next_pld = Id`.
    game.re2.rnd = crate::zombie2::Rnd::default();
    game.max_health = max_life(next);
    dress(game);
    game.re2.vars[VAR_NEXT_PLD] = u16::from(next);
    player_set_rounds(game);
    // The new body's parts start zeroed, its hair's too: the neck joint's world position
    // (what a partner's `Root_ck` aims at) reads 0 until the player's
    // routine first moves the joints.
    game.re2.player.neck.position = Some([0, 0, 0]);
    game.re2.player.kage_at = [0; 3];
    game.re2.player.part_rgb = [crate::player2::DEFAULT_PART_RGB; 32];
    game.re2.player.tofu_poison = 0;
    game.re2.player.hair = Default::default();
    let loaded = game.re2_weapon().loaded;
    game.re2.player.player_set(loaded);
    let life = if matches!(next, ADA | SHERRY) {
        let player = &mut game.re2.player;
        let stash = &mut game.re2.pl_stash;
        stash.life = game.entities[0].health;
        stash.poison_timer = player.poison_timer;
        stash.poison_status = if player.poisoned { POISON_STATUS } else { 0 };
        player.poison_timer = 0;
        player.poisoned = false;
        Some(game.max_health)
    } else if previous > 0xB {
        let stash = game.re2.pl_stash;
        let player = &mut game.re2.player;
        player.poison_timer = stash.poison_timer;
        player.poisoned = stash.poison_status != 0;
        Some(stash.life)
    } else {
        None
    };
    if let Some(life) = life {
        game.entities[0].health = life;
        game.set_health_copy(life);
    }
    true
}

/// A setup's change to `id` at once (`game:re2_change_player`): `save(32,
/// id)` and `Set_room`'s block.
pub fn change_player(game: &mut GameState, id: u8) -> bool {
    game.re2.vars[VAR_NEXT_PLD] = u16::from(id);
    set_room_change(game)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extreme_battles_start_gives_the_characters_row_and_ribbons_by_level() {
        let mut game = GameState {
            is_re2_room: true,
            ..GameState::default()
        };
        game.set_re2_exbattle_start(0, 2);
        let items: Vec<_> = game
            .inventory
            .iter()
            .map(|item| (item.id, item.quantity))
            .collect();
        assert_eq!(
            items[..6],
            [(2, 18), (7, 5), (5, 8), (0x1E, 3), (0x23, 1), (0x28, 1)]
        );
        assert_eq!(game.re2.personal_item, [0x2F, 1]);
        assert_eq!(game.equipped_slot, Some(0));
        assert_eq!(game.re2.pl_id, 0);
        for (level, ribbons) in [(1, 5), (2, 3), (3, 1)] {
            game.set_re2_exbattle_start(1, level);
            assert_eq!(game.inventory[3].quantity, ribbons, "level {level}");
        }
        // Ada and Chris hold the third slot: their first two are one gun.
        game.set_re2_exbattle_start(0xB, 1);
        assert_eq!(game.equipped_slot, Some(2));
        assert_eq!(game.inventory[2].id, 0x08);
        assert_eq!(game.re2.personal_item, [0x2F, 1]);
        assert_eq!(game.max_health, 200);
        assert_eq!(exbattle_character(0xE), 2);
        assert_eq!(exbattle_character(0xB), 3);
        assert_eq!(exbattle_character(1), 1);
        assert_eq!(game.re2.item_box[2], [0x01, 0x01, 0], "the knife");
    }

    fn leon() -> GameState {
        let mut game = GameState {
            is_re2_room: true,
            ..GameState::default()
        };
        game.max_health = super::super::RE2_MAX_HEALTH;
        for (id, quantity) in [(2, 15), (0x14, 30), (0x5A, 1)] {
            game.inventory.push(InventoryItem { id, quantity });
        }
        game.rebuild_slots();
        game.re2.personal_item = [LIGHTER, 1];
        game.set_equipped(Some(2));
        game.set_re2_player_id(0);
        game.entities[0].health = 90;
        game
    }

    #[test]
    fn the_extras_start_with_their_own_player_items_and_life() {
        // HUNK (`special_4th_play`'s `pl` and `inv` from its first tick).
        let mut game = GameState {
            is_re2_room: true,
            ..GameState::default()
        };
        game.set_re2_extra_start(HUNK);
        assert_eq!(game.re2.pl_id, HUNK);
        assert_eq!(game.re2.vars[VAR_NEXT_PLD], u16::from(HUNK));
        assert_eq!(game.re2_item_work(), HUNK_ITEMS);
        assert_eq!(game.re2.inventory_size, 8);
        assert_eq!((game.re2_equip_slot(), game.equipped_weapon_id), (0, 2));
        assert_eq!((game.max_health, game.entities[0].health), (200, 200));
        // TOFU: the knife equipped and 400 life.
        let mut game = GameState {
            is_re2_room: true,
            ..GameState::default()
        };
        game.set_re2_extra_start(TOFU);
        assert_eq!(game.re2.pl_id, TOFU);
        assert_eq!(game.re2_item_work(), TOFU_ITEMS);
        assert_eq!(game.re2.personal_item, [0x52, 1]);
        assert_eq!((game.re2_equip_slot(), game.equipped_weapon_id), (0, 1));
        assert_eq!((game.max_health, game.entities[0].health), (400, 400));
    }

    #[test]
    fn st_chenge_pl_into_ada_loads_her_table() {
        let mut game = leon();
        game.re2.inventory_size = 10;
        st_chenge_pl(&mut game, ADA);
        assert_eq!(game.re2_item_work(), ADA_ITEMS);
        assert_eq!(game.re2.personal_item, [0x57, 15]);
        assert_eq!(game.equipped_weapon_id, 3);
        assert_eq!(game.re2_equip_slot(), 0);
        assert_eq!(game.inventory_capacity(), 8);
        assert!(game.re2.flag(4, 127));
        let stash = game.re2.pl_stash;
        assert_eq!(stash.slots[..3], [[2, 15, 0], [0x14, 30, 0], [0x5A, 1, 0]]);
        assert_eq!(stash.slots[10], [LIGHTER, 1, 0]);
        assert_eq!((stash.equip_slot, stash.size), (0, 10));
        assert_eq!(
            game.re2_inventory_trace(),
            "3:13,14:45,23:1,0:0,0:0,0:0,0:0,0:0,0:0,0:0,57:15/8"
        );
    }

    /// The way back keeps the equipped slot on its item: a two-slot
    /// weapon's right half, and over an empty slot the stash had before it.
    #[test]
    fn st_chenge_pl_back_keeps_the_equipped_slot() {
        let mut game = leon();
        game.inventory = [(0, 0), (0x0F, 50), (0x0F, 50), (2, 15)]
            .iter()
            .map(|&(id, quantity)| InventoryItem { id, quantity })
            .collect();
        game.set_equipped(Some(0x0F));
        game.equipped_slot = Some(2);
        st_chenge_pl(&mut game, ADA);
        assert_eq!(game.re2.pl_stash.equip_slot, 2);
        st_chenge_pl(&mut game, 0);
        assert_eq!(
            game.inventory[..2],
            [InventoryItem {
                id: 0x0F,
                quantity: 50
            }; 2]
        );
        assert_eq!(game.equipped, Some(0x0F));
        assert_eq!(game.equipped_slot, Some(1));
        assert_eq!(game.re2_equip_slot(), 1);
    }

    #[test]
    fn st_chenge_pl_into_sherry_equips_nothing() {
        let mut game = leon();
        st_chenge_pl(&mut game, SHERRY);
        assert_eq!(game.re2_item_work(), SHERRY_ITEMS);
        assert_eq!(game.re2_equip_slot(), NO_SLOT);
        assert_eq!(game.equipped_weapon_id, 0);
    }

    #[test]
    fn st_chenge_pl_back_restores_ten_slots_and_the_lighter() {
        for (id, personal) in [(0, LIGHTER), (1, LOCKPICK)] {
            let mut game = leon();
            game.set_equipped(Some(0x14));
            st_chenge_pl(&mut game, ADA);
            // The stash's eleventh entry is not what comes back.
            game.re2.pl_stash.slots[10] = [0x99, 9, 0];
            st_chenge_pl(&mut game, id);
            assert_eq!(game.inventory.len(), 3);
            assert_eq!(game.re2.personal_item, [personal, 1]);
            assert_eq!(game.re2_equip_slot(), 1);
            assert_eq!(game.equipped_weapon_id, 0x14);
            assert_eq!(game.inventory_capacity(), 8);
            assert!(!game.re2.flag(4, 127));
        }
        // An unequipped stash comes back with no weapon.
        let mut game = leon();
        game.set_equipped(None);
        st_chenge_pl(&mut game, ADA);
        st_chenge_pl(&mut game, 0);
        assert_eq!(game.re2_equip_slot(), NO_SLOT);
        assert_eq!(game.equipped_weapon_id, 0);
        // Without the stash flag nothing is restored.
        let mut game = leon();
        st_chenge_pl(&mut game, 0);
        assert_eq!(game.re2.personal_item, [LIGHTER, 1]);
        assert_eq!(game.inventory.len(), 3);
    }

    #[test]
    fn set_room_change_stashes_life_and_poison() {
        let mut game = leon();
        game.re2.player.poisoned = true;
        game.re2.player.poison_timer = 12;
        game.re2.vars[VAR_NEXT_PLD] = u16::from(ADA);
        game.re2.rnd = crate::zombie2::Rnd(6114);
        game.re2.player.neck.position = Some([-24756, -7802, -26045]);
        game.re2.player.kage_at = [-24756, -7000, -26045];
        game.re2.player.part_rgb[0] = 0x20_2080;
        game.re2.player.tofu_poison = 0x10;
        game.re2.player.near_death = true;
        game.re2.player.status_flg = 0x8002;
        assert!(set_room_change(&mut game));
        // `Status_flg` starts over, with a magazine in Ada's loaded gun.
        assert!(!game.re2.player.near_death);
        assert_eq!(game.re2.player.status_flg, 1);
        // Nor has it the last one's colour.
        assert_eq!(
            game.re2.player.part_rgb[0],
            crate::player2::DEFAULT_PART_RGB
        );
        assert_eq!(game.re2.player.tofu_poison, 0);
        assert_eq!(game.re2.pl_id, ADA);
        // The new body's neck reads 0 until its routine runs (30B: 517 to 717).
        assert_eq!(game.re2.player.neck.position, Some([0, 0, 0]));
        assert_eq!(game.re2.player.kage_at, [0; 3]);
        assert_eq!(game.entities[0].health, 200);
        // `Player_set` seeds `Rnd` again (room 30B's switch: 6114 to 27812).
        assert_eq!(game.re2.rnd.0, crate::zombie2::RND_SEED);
        assert!(!game.re2.player.poisoned);
        assert_eq!(game.re2.player.poison_timer, 0);
        let stash = game.re2.pl_stash;
        assert_eq!(
            (stash.life, stash.poison_timer, stash.poison_status),
            (90, 12, POISON_STATUS)
        );
        // Ada is hurt; her damage is thrown away on the way back.
        game.entities[0].health = 40;
        game.re2.vars[VAR_NEXT_PLD] = 0;
        assert!(set_room_change(&mut game));
        assert_eq!(game.re2.pl_id, 0);
        assert_eq!(game.entities[0].health, 90);
        assert!(game.re2.player.poisoned);
        assert_eq!(game.re2.player.poison_timer, 12);
        assert_eq!(game.re2.vars[VAR_NEXT_PLD], 0);
    }

    /// `Tama_ck_i` in `Player_set`: back in Leon's hands, a weapon that
    /// never runs out costs the results' 50 points though it isn't fired;
    /// one with rounds to spend doesn't.
    #[test]
    fn set_room_change_raises_the_endless_flag_for_the_weapon_in_hand() {
        use crate::scd2::host::{STATUS_BANK, STATUS_ENDLESS};
        for (id, quantity, raised) in [
            (0x0F, 0xFF, true),
            (0x11, 0xFF, true),
            (0x12, 100, true),
            (0x0F, 100, false),
            (0x02, 0xFF, false),
        ] {
            let mut game = leon();
            game.inventory[0] = InventoryItem { id, quantity };
            game.rebuild_slots();
            game.set_equipped(Some(id));
            game.re2.vars[VAR_NEXT_PLD] = u16::from(ADA);
            assert!(set_room_change(&mut game));
            // Ada holds her own handgun.
            assert!(!game.re2.flag(STATUS_BANK, STATUS_ENDLESS));
            game.re2.vars[VAR_NEXT_PLD] = 0;
            assert!(set_room_change(&mut game));
            assert_eq!(
                game.re2.flag(STATUS_BANK, STATUS_ENDLESS),
                raised,
                "item {id:#x}, {quantity} rounds"
            );
        }
    }

    /// `Player_set` starts the new body's parts at 0, its hair's too: a
    /// Claire's isn't the last Claire's.
    #[test]
    fn set_room_change_starts_the_hair_anew() {
        let mut game = leon();
        game.re2.pl_id = 1;
        let body = crate::player2::Matrix {
            m: crate::player2::rot_matrix([0; 3]),
            t: [100, 200, 300],
        };
        let ponytail = Some(crate::hair2::Hair::Ponytail);
        game.re2.player.hair.swing(ponytail, Some(body), 0);
        game.re2.vars[VAR_NEXT_PLD] = 9;
        assert!(set_room_change(&mut game));
        assert_eq!(game.re2.pl_id, 9);
        assert_eq!(game.re2.player.hair, Default::default());
    }

    /// Leon has the bloodied shirt from the first `Player_set` after room 404
    /// raises the flag, in his uniform alone.
    #[test]
    fn leon_comes_back_in_the_shirt_he_was_shot_in() {
        let mut game = leon();
        game.re2.set_flag(FG_COMMON, FG_COMMON_SHOT, 1);
        assert!(!game.re2.bloodied, "not as the flag goes up");
        assert!(change_player(&mut game, ADA));
        assert!(!game.re2.bloodied, "nor on Ada");
        for (id, bloodied) in [(0, true), (4, false), (2, true), (10, false), (1, false)] {
            assert!(change_player(&mut game, id));
            assert_eq!(game.re2.bloodied, bloodied, "{id}");
        }
        game.re2.set_flag(FG_COMMON, FG_COMMON_SHOT, 0);
        assert!(change_player(&mut game, 0));
        assert!(!game.re2.bloodied);
    }

    #[test]
    fn set_room_no_change_when_var32_matches() {
        // Claire: id 1 with var 32 at 1. With var 32 left at 0 she'd become
        // Leon on her first door.
        let mut game = leon();
        game.set_re2_player_id(1);
        let before = (
            game.inventory.clone(),
            game.re2.personal_item,
            game.entities[0].health,
        );
        assert!(!set_room_change(&mut game));
        assert_eq!(game.re2.pl_id, 1);
        assert_eq!(
            (
                game.inventory.clone(),
                game.re2.personal_item,
                game.entities[0].health
            ),
            before
        );
        assert!(!game.re2.flag(4, 127));
    }

    #[test]
    fn costume_remap_by_zapping_flags() {
        for (next, flag, remapped) in [(0, 5, 8), (0, 0xF, 10), (1, 6, 9), (2, 6, 2), (1, 5, 1)] {
            let mut game = leon();
            game.set_re2_player_id(ADA);
            game.re2.set_flag(29, flag, 1);
            game.re2.vars[VAR_NEXT_PLD] = next;
            assert!(set_room_change(&mut game));
            assert_eq!(game.re2.pl_id, remapped, "{next} with zapping {flag}");
            assert_eq!(game.re2.vars[VAR_NEXT_PLD], u16::from(remapped));
        }
        // Ada isn't remapped.
        let mut game = leon();
        game.re2.set_flag(29, 5, 1);
        assert!(change_player(&mut game, ADA));
        assert_eq!(game.re2.pl_id, ADA);
    }

    #[test]
    fn player_trace_names_the_id_the_stash_and_the_poison() {
        let mut game = leon();
        assert_eq!(game.re2_player_trace(), "0,0,200,0,2,0,0,200,0,0");
        game.re2.inventory_size = 8;
        game.re2.player.poisoned = true;
        assert!(change_player(&mut game, ADA));
        assert_eq!(game.re2_player_trace(), "14,14,200,0,3,0,8,90,0,0");
    }
}
