//! RE2's locked doors: `Sce_Door`'s sounds and key use, and `Key_lost`,
//! the per-tick hook (`pG + 0x82B0`) a key turn arms to take the key once
//! its message closes.

use super::GameState;

/// `Sce_Door`'s room-bank sounds (`Snd_se_on`): a door that stays locked,
/// a key turned in it, and a door unlocked from this side.
pub const SOUND_DOOR_LOCKED: u32 = 0x0216_0000;
pub const SOUND_KEY_USED: u32 = 0x0225_0000;
pub const SOUND_UNLOCKED: u32 = 0x0226_0000;

/// Door message 8, "I can't leave Sherry alone."
pub const DOOR_PARTNER: u8 = 8;
/// Door message 9, "This key is useless now. Discard?" (yes/no).
pub const DOOR_DISCARD_KEY: u8 = 9;

/// `Key_lost`'s state while the hook holds it: the slot it works on
/// (`0x98E541` - 1, kept at `0x689CA0`) and whether it is in its first
/// phase (`0x98E541` non-zero: wait for the key's message, then take one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyLost {
    pub slot: u8,
    pub first: bool,
}

impl GameState {
    /// `Search_item_id` (`0x502660`): the first slot below the inventory's
    /// size that holds `key`.
    pub(super) fn re2_key_slot(&self, key: u8) -> Option<usize> {
        let size = self.inventory_capacity();
        self.inventory
            .iter()
            .take(size)
            .position(|stack| stack.id == key)
    }

    /// `Sce_Door`'s partner test (`0x4E946F`): Claire (`fg_status`'s top
    /// bit) with the partner present, and the partner's `Be_flg & 1` and her
    /// `+0x21D & 0x20`: she is lost, too far behind. `DAT_0098a0d4`, which
    /// `Sce_Door` tests first, is the player on an object (`pOn_om`).
    pub(super) fn re2_partner_blocks_door(&self) -> bool {
        use crate::scd2::host::{SPLAYER_SLOT, STATUS_BANK, STATUS_PLAYER};
        if !self.re2.flag(STATUS_BANK, STATUS_PLAYER) || !self.re2.partner_bit() {
            return false;
        }
        self.re2
            .characters
            .0
            .get(SPLAYER_SLOT)
            .and_then(|character| character.as_deref())
            .filter(|character| character.be_flg & 1 != 0)
            .and_then(|character| character.partner.as_deref())
            .is_some_and(|partner| partner.state & crate::partner2::STATE_LOST != 0)
    }

    /// `Key_lost` (`0x4E95F0`), run every play tick while a key turn armed
    /// it. First phase: once the key's message has closed, one use comes
    /// off the key; at none left it asks whether to discard it. Second
    /// phase: once that question is answered, Yes removes the slot
    /// (`Sort_item`) and No leaves one use.
    pub fn tick_re2_key_lost(&mut self) {
        let Some(state) = self.re2_key_lost else {
            return;
        };
        let slot = usize::from(state.slot);
        let message = self.message.menu_choice_id();
        if message & 0x80 != 0 {
            return;
        }
        if state.first {
            // `DEC CL`: a key already at 0 wraps and asks nothing.
            let count = self.inventory.get_mut(slot).map(|stack| {
                stack.quantity = stack.quantity.wrapping_sub(1);
                stack.quantity
            });
            if count == Some(0) {
                use crate::scd2::host::door_message;
                self.show_re2_door_message(door_message(DOOR_DISCARD_KEY));
                // `fg_stop |= 0xFF000000` (`0x4E964F`), after `Mess_set` kept
                // `fg_stop` for the dismissal: the hook runs before the
                // moves, so the stop holds this tick's, where the message's
                // own stop would only go up after them.
                *self.re2.fg_stop_mut() |= 0xFF00_0000;
                self.re2_key_lost = Some(KeyLost {
                    slot: state.slot,
                    first: false,
                });
            } else {
                self.re2_key_lost = None;
            }
            return;
        }
        if message & 1 != 0 {
            // No: the key stays, with one use.
            if let Some(stack) = self.inventory.get_mut(slot) {
                stack.quantity = 1;
            }
        } else if slot < self.inventory.len() {
            // Yes: the slot empties and `Sort_item` moves the later ones up,
            // the equipped slot with its item.
            self.inventory[slot] = super::InventoryItem::default();
            self.sort_re2_items();
            self.sync_slot_bytes();
        }
        self.re2_key_lost = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{Door, InventoryItem, STATE_BYTE_SELECTED_ITEM};
    use crate::scd2::host::Re2Door;
    use crate::scd2::host::door_message;
    use crate::se2::SoundId;

    fn game_with(items: &[(u8, u8)]) -> GameState {
        let mut game = GameState {
            is_re2_room: true,
            ..GameState::default()
        };
        for &(id, quantity) in items {
            game.inventory.push(InventoryItem { id, quantity });
        }
        game.rebuild_slots();
        game
    }

    fn door(lock: u8, key: u8) -> Door {
        Door {
            lock,
            key,
            re2: Some(Re2Door::default()),
            ..Door::default()
        }
    }

    fn sounds(game: &GameState) -> Vec<SoundId> {
        game.re2.sounds.iter().map(|request| request.id).collect()
    }

    fn sound(id: u32) -> SoundId {
        SoundId::decode(id).unwrap()
    }

    fn shown(door: u8) -> Option<u8> {
        Some(door_message(door) | 0x40)
    }

    fn close_message(game: &mut GameState, answer: u8) {
        game.message.active = false;
        game.message.set_menu_choice_id(answer);
    }

    #[test]
    fn an_unlock_door_plays_0x226_after_its_message_and_raises_the_bit() {
        let mut game = game_with(&[]);
        assert!(!game.try_re2_door_for_test(&door(0x91, 0xFE)));
        assert!(game.message.active);
        assert_eq!(game.message.id, shown(0x0A));
        assert_eq!(sounds(&game), [sound(SOUND_UNLOCKED)]);
        assert_eq!(game.re2.door_locks, [0x0000_4000, 0]);
    }

    /// `Sce_Door`'s first test: a player on a room object (`pOn_om`) gets
    /// no message and no sound.
    #[test]
    fn a_door_does_nothing_for_a_player_on_an_object() {
        let mut game = game_with(&[]);
        game.re2.player.on_object = Some(0);
        assert!(!game.try_re2_door_for_test(&door(0x91, 0xFE)));
        assert!(!game.message.active);
        assert!(sounds(&game).is_empty());
        assert_eq!(game.re2.door_locks, [0, 0]);
    }

    #[test]
    fn a_door_locked_from_inside_plays_0x216_and_keeps_its_bit_down() {
        let mut game = game_with(&[]);
        assert!(!game.try_re2_door_for_test(&door(0x90, 0xFF)));
        assert_eq!(game.message.id, shown(0x0B));
        assert_eq!(sounds(&game), [sound(SOUND_DOOR_LOCKED)]);
        assert_eq!(game.re2.door_locks, [0, 0]);
    }

    #[test]
    fn a_locked_door_without_its_key_names_its_lock() {
        let mut game = game_with(&[(0x14, 30)]);
        assert!(!game.try_re2_door_for_test(&door(0x85, 0x59)));
        assert_eq!(game.message.id, shown(0x0D));
        assert_eq!(sounds(&game), [sound(SOUND_DOOR_LOCKED)]);
        assert_eq!(game.re2.door_locks, [0, 0]);
        assert_eq!(game.re2_key_lost, None);
        // A key past the inventory's size is not found.
        let mut game = game_with(&[(0x14, 30), (0x59, 1)]);
        game.set_inventory_size(Some(1));
        game.inventory.push(InventoryItem {
            id: 0x59,
            quantity: 1,
        });
        assert_eq!(game.re2_key_slot(0x59), None);
    }

    #[test]
    fn a_key_turn_plays_0x225_and_arms_key_lost_on_the_first_slot() {
        let mut game = game_with(&[(1, 0), (2, 15), (0x5A, 2), (0x14, 30), (0x5A, 1)]);
        assert!(!game.try_re2_door_for_test(&door(0x88, 0x5A)));
        assert_eq!(game.message.id, shown(5));
        assert_eq!(
            game.state_bytes[usize::from(STATE_BYTE_SELECTED_ITEM)],
            0x5A
        );
        assert_eq!(sounds(&game), [sound(SOUND_KEY_USED)]);
        assert_eq!(game.re2.door_locks, [0x0080_0000, 0]);
        assert_eq!(
            game.re2_key_lost,
            Some(KeyLost {
                slot: 2,
                first: true
            })
        );
    }

    #[test]
    fn key_lost_waits_for_the_message_then_takes_one() {
        let mut game = game_with(&[(1, 0), (2, 15), (0x5A, 2)]);
        game.try_re2_door_for_test(&door(0x88, 0x5A));
        assert_ne!(game.message.menu_choice_id() & 0x80, 0);
        game.tick_re2_key_lost();
        assert_eq!(game.inventory[2].quantity, 2);
        close_message(&mut game, 0);
        game.tick_re2_key_lost();
        assert_eq!(game.inventory[2].quantity, 1);
        assert_eq!(game.re2_key_lost, None);
        assert!(!game.message.active);
    }

    fn discard(answer: u8) -> GameState {
        let mut game = game_with(&[(1, 0), (2, 15), (0x59, 1), (0x14, 30)]);
        game.try_re2_door_for_test(&door(0x85, 0x59));
        close_message(&mut game, 0);
        game.tick_re2_key_lost();
        assert_eq!(
            game.inventory[2],
            InventoryItem {
                id: 0x59,
                quantity: 0
            }
        );
        assert!(game.message.active);
        assert_eq!(game.message.id, shown(DOOR_DISCARD_KEY));
        // `Key_lost` raises the stop itself, before this tick's moves.
        assert_eq!(*game.re2.fg_stop_mut() & 0xFF00_0000, 0xFF00_0000);
        assert_eq!(
            game.re2_key_lost,
            Some(KeyLost {
                slot: 2,
                first: false
            })
        );
        // Unanswered: nothing moves.
        game.tick_re2_key_lost();
        assert_eq!(game.inventory[2].quantity, 0);
        close_message(&mut game, answer);
        game.tick_re2_key_lost();
        assert_eq!(game.re2_key_lost, None);
        game
    }

    /// `Sort_item` lowers the equipped slot past the key's: the weapon after
    /// it stays the one in hand by its slot, which EQUIP compares.
    #[test]
    fn a_discarded_key_moves_the_equipped_slot_with_its_weapon() {
        let mut game = game_with(&[(1, 0), (0x59, 1), (7, 5), (2, 15)]);
        game.set_equipped(Some(7));
        assert_eq!(game.equipped_slot, Some(2));
        game.try_re2_door_for_test(&door(0x85, 0x59));
        for _ in 0..2 {
            close_message(&mut game, 0);
            game.tick_re2_key_lost();
        }
        assert_eq!(game.inventory[1].id, 7);
        assert_eq!((game.equipped, game.equipped_slot), (Some(7), Some(1)));
    }

    #[test]
    fn the_last_use_asks_to_discard_and_yes_sorts_the_slots() {
        let game = discard(0);
        assert_eq!(game.inventory.len(), 3);
        assert_eq!(
            game.inventory[2],
            InventoryItem {
                id: 0x14,
                quantity: 30
            }
        );
    }

    #[test]
    fn no_keeps_the_key_with_one() {
        let game = discard(1);
        assert_eq!(
            game.inventory[2],
            InventoryItem {
                id: 0x59,
                quantity: 1
            }
        );
        assert_eq!(
            game.inventory[3],
            InventoryItem {
                id: 0x14,
                quantity: 30
            }
        );
    }

    /// Sherry as the partner in `splayer_work`, lost or not, with Claire
    /// (`claire`) or Leon.
    fn with_sherry(claire: bool, lost: bool) -> GameState {
        let mut game = GameState::default();
        game.re2.set_flag(
            crate::scd2::host::STATUS_BANK,
            crate::scd2::host::STATUS_PLAYER,
            u8::from(claire),
        );
        game.re2.set_partner_bit(true);
        let mut partner = crate::partner2::Partner::placed(0, 0, [0; 4]);
        if lost {
            partner.state = crate::partner2::STATE_LOST;
        }
        let mut body = crate::player::spawn(
            crate::state::RoomId::parse("21B1").unwrap(),
            &Default::default(),
        );
        body.pos = [0; 3];
        let characters = &mut game.re2.characters.0;
        characters.resize_with(crate::scd2::host::SPLAYER_SLOT + 1, || None);
        characters[crate::scd2::host::SPLAYER_SLOT] =
            Some(Box::new(crate::scd2::host::Character {
                id: 0x45,
                model: 0x45,
                em_set: (0, 0, 0xFF),
                arms: Default::default(),
                be_flg: 1,
                work: Default::default(),
                body,
                kind: 0x400,
                kage: None,
                l_spl: 0,
                dir_spl: 0,
                start: (0, 0),
                sound_type: 0,
                distance: 0,
                area: crate::scd2::host::NO_AREA,
                with_room: false,
                held_bank: None,
                partner: Some(Box::new(partner)),
                zombie: None,
            }));
        game
    }

    #[test]
    fn a_lost_sherry_keeps_claires_door_shut() {
        assert!(with_sherry(true, true).re2_partner_blocks_door());
        assert!(
            !with_sherry(true, false).re2_partner_blocks_door(),
            "she is near"
        );
        assert!(
            !with_sherry(false, true).re2_partner_blocks_door(),
            "Leon's door opens"
        );
    }
}
