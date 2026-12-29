//! Game state driven by the room's SCD scripts.
//!
//! The command and event VMs dispatch every observable effect to
//! [`ScdGameHost`], which owns this milestone's state: the flag banks and
//! BioCard-like state block that conditions read, the camera cut and lock, the
//! active message, the per-room BGM state and its three channel banks, the
//! voice-line wait, the inventory and the room action table (doors, item
//! pickups, item boxes, events and typewriters).
//!
//! The room action table is the interaction layer: scripts register zones with
//! `door_aot_set`, `aot_set` and `item_aot_set`, and each tick the engine hands
//! the player position and facing to [`GameState::interact`]. Entries are probed
//! with the original's masks: walk-in zones fire every frame, action-key zones
//! only while the key is held, at a point 600 units in front of the player.
//! Items and doors act for real; the menu-driven kinds record a placeholder
//! interaction. The scripted characters (`0x20..=0x2E`) allocate entities,
//! render and run their native driver; monsters still allocate nothing. The
//! six effect opcodes spawn into [`crate::effects::EffectPool`], resolving
//! their sprite metadata from the room's RDT tables and the global weapon
//! metadata.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use crate::effects;
use crate::item_catalog::{ItemKind, StatusCure};
use crate::items;
use crate::message::{MessageAction, MessageInput, MessageWindow};
use crate::movie;
use crate::objects::{self, CameraEdit, CollisionEdit, ObjectTable};
use crate::player::PlayerState;
use crate::scd::host::{EventRequest, ScdHost, StepResult};
use crate::scd::ir::Operand;
use crate::scd::opcode::Op;
use crate::stairs::{self, StairEntryState, StairZones};
use crate::state::{RoomId, RoomState};
use crate::text::Text;
use crate::voice;

/// Number of flag banks the scripts can address.
pub const FLAG_BANK_COUNT: usize = 10;
/// Bytes per flag bank.
pub const FLAG_BANK_BYTES: usize = 32;
/// Bytes in the BioCard-like state block.
pub const STATE_BYTES: usize = 64;
/// Words in the fading-state block.
pub const STATE_WORDS: usize = 32;
/// State byte holding the current room camera id (BioCard 0x202).
pub const STATE_BYTE_ROOM_CAMERA: u8 = 2;
/// State byte holding the cut saved by `cutnext` (BioCard 0x204).
pub const STATE_BYTE_CUT: u8 = 4;
/// State byte holding the message-window menu choice (BioCard 0x205).
pub const STATE_BYTE_MENU_CHOICE: u8 = 5;
/// State byte holding the selected inventory item (BioCard 0x206).
pub const STATE_BYTE_SELECTED_ITEM: u8 = 6;
/// State byte holding the number of held inventory slots (BioCard 0x207).
pub const STATE_BYTE_TOTAL_HELD: u8 = 7;
/// State byte holding the character's model id (BioCard 0x209). `InitializeGame`
/// writes the selected character here on a new game; the alternate outfit is
/// model id + 8.
pub const STATE_BYTE_CHARACTER_MODEL: u8 = 9;
/// State byte holding the action hit by the forward position probe.
pub const STATE_BYTE_FWD_ACTION: u8 = 16;
/// State byte holding the action hit by the entity position probe.
pub const STATE_BYTE_ENT_ACTION: u8 = 17;
/// State byte holding the last used item (BioCard 0x212).
pub const STATE_BYTE_USED_ITEM: u8 = 18;
/// State byte holding the last picked item (BioCard 0x213).
pub const STATE_BYTE_PICKED_ITEM: u8 = 19;
/// Arklay-only state byte: the action slot plus one of the item AOT whose
/// pickup set [`STATE_BYTE_PICKED_ITEM`] this frame, 0 for none. The original
/// leaves the byte (BioCard 0x214, a fade word no script reads) alone. The
/// forward probe byte does not do: it lasts one frame and the pickup runs
/// frames later, after the prompt. `picked()` tests it. Cleared with the
/// picked item.
pub const STATE_BYTE_PICKED_AOT: u8 = 20;
/// First byte of the 32-bit play-timer snapshot (BioCard 0x224), the
/// original's `g_gameTimerSnapshot`. It ticks at 30 Hz and is read by the
/// RESULT screen and the next-cycle grant.
pub const STATE_BYTE_PLAY_TIMER: u8 = 0x24;
/// `WinMain`'s count to RE 2's next second (`FrameCurrent`, `0x68058C`) makes
/// one at this: after each `Psx_main` the count goes up by the frame's length
/// in sixtieths (`bVSyncRate`: 2 in play, 1 under a screen or a door that
/// runs 60 frames a second), and what is over is kept, as the recordings of
/// the patched executable count it ([`GameState::step_re2_play_clock`]). The
/// play timer holds `GameSeconds` (`0x680588`) and half the count, its 30 Hz
/// as any game's, and [`GameState::re2_play_clock_half`] the count's odd
/// sixtieth.
pub const RE2_PLAY_CLOCK_SECOND: u32 = 60;
/// The play timer's ticks in a second.
const PLAY_TIMER_SECOND: u32 = 30;
/// State byte holding the save counter (BioCard 0x228).
pub const STATE_BYTE_SAVES: u8 = 40;
/// State byte holding the equipped item (BioCard 0x229).
pub const STATE_BYTE_EQUIPPED: u8 = 41;
/// State byte holding the selected character (BioCard 0x22B).
pub const STATE_BYTE_CHARACTER: u8 = 43;
/// First state byte of the player's health copy (BioCard 0x21E, a short).
pub const STATE_BYTE_HEALTH_COPY: u8 = 0x1E;
/// State byte holding the health status flags (BioCard 0x232).
pub const STATE_BYTE_HEALTH_STATUS: u8 = 50;
/// State byte holding the room-item backup (BioCard 0x22A, `g_RoomItemBackup`):
/// the equipped item Chris had when Rebecca took his place.
pub const STATE_BYTE_ROOM_ITEM_BACKUP: u8 = 0x2A;
/// Inventory slots Chris can use (the first half of the 12 slot bytes).
pub const INVENTORY_SLOTS_CHRIS: usize = 6;
/// Inventory slots Jill can use (Chris's six plus two more).
pub const INVENTORY_SLOTS_JILL: usize = 8;
/// Item box slots stored in the save block.
pub const ITEM_BOX_SLOTS: usize = 48;
/// First document item id; ids here are the FILE tab's list entries.
pub const FILE_ITEM_MIN: u8 = 0x5F;
/// Last document item id.
pub const FILE_ITEM_MAX: u8 = 0x6E;
/// Number of collectable documents (the FILE-collected bit block).
pub const FILE_COUNT: usize = 16;
/// Flag bank holding the visited-room, map and file bit blocks
/// (`g_RoomFlags` in the original).
pub const BANK_ROOM_FLAGS: u8 = 8;
/// First file-collected bit in the room-flags bank: `0x82 + (item - 0x5F)`.
pub const ROOM_FLAG_FILE_BASE: u8 = 0x82;
/// Number of room action slots the game state tracks: the original's table is
/// cleared over 288 bytes of 12-byte entries.
pub const ROOM_ACTION_SLOTS: usize = 32;
/// Entity slots: 0 is the player, 1.. are enemies and scripted objects.
pub const ENTITY_COUNT: usize = 32;
/// `selected_entity` value when the event pointed at something this slice does
/// not model as an entity (object models and item models).
pub const ENTITY_NONE: u8 = u8::MAX;
/// `status_flags` bit 0: the entity is active/visible.
pub const ENTITY_STATUS_ACTIVE: u8 = 0x01;
/// Flag bank holding the `enemy` guard bits (`g_EnemiesFlags`).
pub const BANK_ENEMIES: u8 = 3;
/// Flag bank holding the system flags (`g_SysFlags`). The state-8 handlers
/// raise their completion bits here for the event scripts' `bit_test`s.
pub const BANK_SYSTEM: u8 = 4;
/// Collision radius the `enemy` spawn gives an entity before its own init
/// overrides it.
pub const DEFAULT_ENEMY_RADIUS: i16 = 422;
/// Half-height of the default collision record the `enemy` spawn installs.
pub const DEFAULT_ENEMY_HALF_HEIGHT: i16 = 0x05FA;
/// Local centre of the default collision record the `enemy` spawn installs.
pub const DEFAULT_ENEMY_SCA_OFFSET: [i16; 3] = [0, -0x05FA, 0];
/// First entity id that is a scripted character.
pub const CHARACTER_ID_MIN: u8 = 0x20;
/// Last entity id that is a scripted character.
pub const CHARACTER_ID_MAX: u8 = 0x2E;
/// Default per-tick yaw step of an `act_motion` instruction.
const MOTION_DEFAULT_STEP: u8 = 0xC0;
/// Default per-tick pitch step of an `act_motion` instruction.
const MOTION_DEFAULT_PITCH_STEP: u8 = 0x40;
/// Monster animation remap pairs used by `act_action_a`: `(action_state base,
/// animation id)` indexed by the incoming animation id. Characters never take
/// this path; monster entities stay inert this milestone, but the table is
/// kept for the opcode's byte-for-byte behaviour.
const SCD_ANIM_REMAP: [u8; 32] = [
    0, 0, 0, 1, 0, 2, 0, 3, 0, 4, 1, 0, 1, 1, 1, 2, 1, 3, 1, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
/// Placeholder message id displayed by a door that refuses to open.
pub const LOCKED_MESSAGE: u8 = 200;
/// Message shown while a key turns in a lock.
const MESSAGE_KEY_TURN: u8 = 0xC3;
/// Message shown when the masked character id 3 (Rebecca) examines a desk.
const MESSAGE_DESK_CHARACTER: u8 = 0xD7;
/// Message shown by a locked desk without the desk key or Jill's lockpick.
const MESSAGE_DESK_LOCKED: u8 = 0xD8;
/// Prompt shown by a locked desk when the key or lockpick is held.
const MESSAGE_DESK_PROMPT: u8 = 0xD9;
/// Message shown by a `0xFE` door (only opens from the far side).
const MESSAGE_OTHER_SIDE: u8 = 0xD4;
/// Message shown by a door locked for good (`0xFF` key).
const MESSAGE_LOCKED_KEY: u8 = 0xD3;
/// Message shown when Jill has no lockpick for a sword-key lock.
const MESSAGE_NO_LOCKPICK: u8 = 0xD5;
/// Message shown by a door restricted to the other character.
const MESSAGE_WRONG_CHARACTER: u8 = 0xD6;
/// Bank-2 cue the locked-door messages play.
const DOOR_CUE_LOCKED: u16 = 0x14;
/// Bank-2 cue a 0xFE door plays (opens from the other side).
const DOOR_CUE_OTHER_SIDE: u16 = 0x21;
/// Bank-2 cue an ordinary key turn plays.
const DOOR_CUE_KEY_TURN: u16 = 0x22;
/// First bank-2 cue the lab B3 passage adds before the key-turn cue.
const DOOR_CUE_LAB_B3_A: u16 = 0x17;
/// Second bank-2 cue the lab B3 passage adds.
const DOOR_CUE_LAB_B3_B: u16 = 0x18;
/// The lab B3 passage's own key-turn cue.
const DOOR_CUE_LAB_B3_C: u16 = 0x19;
/// 1-based stage id of the laboratory.
const LABORATORY_STAGE: u8 = 5;
/// Room id of the lab B3 central passage (0x05).
const ROOM_LAB_B3_PASSAGE: u8 = 0x05;
/// Item id of the sword key, which Jill may replace with her lockpick.
const ITEM_SWORD_KEY: u8 = 0x33;
/// Item id of the lockpick, which the use action never consumes.
const ITEM_LOCK_PICK: u8 = 0x31;
/// Global SE the unlocked desk lid plays.
const SE_DESK_OPEN: u16 = 0x24;
/// Global SE a confirmed key turn plays.
const SE_DESK_UNLOCK: u16 = 0x26;
/// First ammunition item id; anything below it is a weapon.
const ITEM_CLIP: u8 = 0x0B;
/// First door-key item id for the depletion rule.
const ITEM_OIL: u8 = 0x32;
/// Last door-key item id for the depletion rule.
const ITEM_DESK_KEY: u8 = 0x3D;

/// A door key: the ids between the oil and the desk key, the range
/// `use_room_action_item` keeps as an empty stack at zero and main-menu mode 1
/// turns into mode 6's discard prompt for.
const fn is_door_key(item: u8) -> bool {
    item > ITEM_OIL && item < ITEM_DESK_KEY
}

/// The radio is not an inventory item; taking it raises a scenario flag.
const ITEM_COMM_RADIO: u8 = 0x4D;
/// First map item id; ids through [`ITEM_MAP_LAST`] use the map pick-up.
const ITEM_MAP_FIRST: u8 = 0x4E;
/// Last map item id.
const ITEM_MAP_LAST: u8 = 0x53;
/// Item id of the courtyard map, one of the two darkened pairs.
const ITEM_MAP_COURTYARD: u8 = 0x50;
/// Item id of the guardhouse map, the other darkened pair.
const ITEM_MAP_GUARDHOUSE: u8 = 0x52;
/// First map-owned bit in the room-flags bank: `0x7C + (item - 0x4E)`.
pub const ROOM_FLAG_MAP_BASE: u8 = 0x7C;
/// Per map group base of the visited-room bits in the room-flags bank,
/// indexed by the zero-based stage (`(stage - 1) % 5`): mansion 1F, mansion
/// 2F, courtyard + underground, guardhouse and laboratory. The bases are the
/// running sum of the per-group room counts.
pub const STAGE_ROOM_FLAG_OFFSETS: [u8; 6] = [0, 32, 63, 82, 100, 0];
/// Global 0xC1: the "you got the item" line, shared by the include-key
/// prompt and the scripted got-item viewer.
pub const MESSAGE_GOT_ITEM: u8 = 0xC1;
/// Prompt message the include-key handler shows before the pickup.
const MESSAGE_INCLUDE_KEY: u8 = MESSAGE_GOT_ITEM;
/// Global 0xC0: the ground pick-up prompt's yes/no stream ("Will you take
/// the item?"). The yes branch carries the take action.
pub const MESSAGE_TAKE_PROMPT: u8 = 0xC0;
/// Global 0xC2: the ground pick-up refusal when the inventory cannot hold
/// the item.
pub const MESSAGE_INVENTORY_FULL: u8 = 0xC2;
/// Global 0xC6: the document pick-up "has been filed" line.
pub const MESSAGE_FILE_FILED: u8 = 0xC6;
/// Global 0xC4: "Will you put down the {item}?". The yes branch carries the
/// use action (post-action 1, `use_room_action_item`).
pub const MESSAGE_PUT_DOWN: u8 = 0xC4;
/// Global 0xC7: "This key is useless now. Discard?". The yes branch carries
/// the discard action (post-action 2).
pub const MESSAGE_DISCARD_KEY: u8 = 0xC7;
/// Global 0x5B: the new-game loading narration shown on a black screen once
/// the intro film ends and before the first room tick.
pub const MESSAGE_BOOT_NEW_GAME: u8 = 0x5B;
/// Global 0x5C: the continue loading narration shown the same way.
pub const MESSAGE_BOOT_CONTINUE: u8 = 0x5C;
/// Global 0x5D: the attract-mode loading narration. The port has no attract
/// mode yet, so nothing requests it (documented deviation).
pub const MESSAGE_BOOT_ATTRACT: u8 = 0x5D;
/// Effect sprite the item build's `0x8000` flag spawns.
const EFFECT_ITEM_SPARKLE: u8 = 0x0B;
/// Scenario flag raised when the radio is taken.
pub const SCENARIO_FLAG_HAS_RADIO: u8 = 0x7F;
/// Scenario flag raised when Jill has the lockpick.
const SCENARIO_FLAG_HAS_LOCKPICK: u8 = 0x7C;
/// Scenario flag `0x7D`: the menu fade latch. The original slows the
/// room-entry fade from the normal six-frame `0xE800` counter to `0xFF5D`
/// while this flag is set.
pub const SCENARIO_FLAG_MENU_FADE_LATCH: u8 = 0x7D;
/// `main_state_flags` bit `0x2000`: the selected key was used up.
const MSF_MENU_KEY_DEPLETED: u8 = 18;
/// `g_message_flags` bit 8: the interactive-screen d-pad gate. While the bit
/// is clear (and the player is not inside a stairs zone) the original blanks
/// the direction word its position pass reads. It is NOT the message freeze:
/// that is [`MESSAGE_FLAG_PLAYER_STATE`].
pub const MESSAGE_FLAG_CONTROLS: u16 = 0x100;
/// `g_message_flags` bit 9: the attract-demo playback gate. While the bit is
/// set the recorded counter advances and the recorded pad is injected; a room
/// script clearing it pauses the reel.
pub const MESSAGE_FLAG_DEMO_PLAYBACK: u16 = 0x200;
/// `g_message_flags` bit 0: the player state-machine gate. The original only
/// dispatches the player's animation state while this bit is set, and a
/// message's pause word masks it out, so the whole player state machine (pad
/// mapping, movement, footsteps, idle) is skipped until the message is
/// dismissed. The inspect/locked-door messages pass pause word `0x00FF`.
pub const MESSAGE_FLAG_PLAYER_STATE: u16 = 0x0001;
/// `g_message_flags` bit 1: entities may think. This is a different bit from
/// [`MESSAGE_FLAG_CONTROLS`]: a pause word can freeze the characters without
/// locking the player (and vice versa), so the entity tick gates on this one.
pub const MESSAGE_FLAG_ENTITIES: u16 = 0x002;
/// `g_message_flags` bit 2: monsters may think. The monster update functions
/// gate their own state dispatch on this bit (the spider web is the documented
/// exception: its update has no gate at all), so it is separate from the
/// character bit [`MESSAGE_FLAG_ENTITIES`].
pub const MESSAGE_FLAG_MONSTERS: u16 = 0x004;
/// `g_message_flags` bit 3: effects update. The per-slot behaviour dispatch,
/// velocity integration and sprite animation all pause while a message's pause
/// word masks this bit; the billboards themselves stay on screen at their last
/// pose.
pub const MESSAGE_FLAG_EFFECTS: u16 = 0x008;
/// The original's gameplay seed for `g_message_flags` (`game_loop` writes
/// `0xFD3F` when it (re)enters the play state).
pub const MESSAGE_FLAGS_INITIAL: u16 = 0xFD3F;

/// Decode a bank-6 selector the way the original's `cmd_bit_test`/`cmd_bit_op`
/// do: bank 6 is the address of `g_message_flags`, cast to a dword, so the
/// selector's high three bits step the dword pointer and its low five bits
/// index the mask MSB-first. With the pointer at its base, selectors 16..=31
/// address `message_flags` bits 15..=0 and 0..=15 the adjacent
/// `g_short_message_flags` word. Selectors past the first dword would step
/// past the two words; the port refuses them instead of reading whatever
/// global follows.
///
/// Returns `(main_word, mask)`: `true` when the selector addresses
/// `GameState::message_flags`, `false` for `short_message_flags`.
fn message_bank_selector(sel: u8) -> Option<(bool, u16)> {
    if sel & 0xE0 != 0 {
        return None;
    }
    Some((sel >= 16, 0x8000 >> (sel & 0x0F)))
}
/// Scenario flag marking the second mansion visit: a door into stage 1 or 2
/// while it is set leads to the room's second visit
/// ([`GameState::door_destination`]), and a mansion room's scripts test it
/// for the visit ([`GameState::sync_variant_flags`]).
pub const SCENARIO_FLAG_MANSION2: u8 = crate::scd::opcode::variant::FLAG_MANSION2;
/// Scenario/state flag bank index.
pub const BANK_SCENARIO: u8 = 0;
/// Second scenario flag bank index (`g_ScenarioFlags2`).
pub const BANK_SCENARIO2: u8 = 1;
/// Door lock flag bank index.
pub const BANK_LOCKS: u8 = 2;
/// `room_check_actions` index of the item pickup handler.
const HANDLER_ITEM: u8 = 4;
/// `room_check_actions` index of the include-key prompt handler.
const HANDLER_INCLUDE_KEY: u8 = 3;
/// `room_check_actions` index of the flag-bank set/clear handler.
const HANDLER_FLAG_BANK_SET: u8 = 7;
/// `room_check_actions` index of the key-pickup handler.
const HANDLER_PICKUP_KEY: u8 = 15;
/// `room_check_actions` index of the door handler.
const HANDLER_DOOR: u8 = 1;
/// `room_check_actions` index of the X-splitting door approach latch.
const HANDLER_DOOR_CHECK: u8 = 5;
/// `room_check_actions` index of the Z-splitting door approach latch.
const HANDLER_DOOR_CHECK_SIDE: u8 = 6;
/// `room_check_actions` index of the message handler.
const HANDLER_MESSAGE: u8 = 2;
/// `room_check_actions` index of the item-box handler.
const HANDLER_ITEMBOX: u8 = 8;
/// `room_check_actions` index of the room-event handler.
const HANDLER_EVENT: u8 = 9;
/// `room_check_actions` index of the typewriter handler.
const HANDLER_TYPEWRITER: u8 = 16;
/// `room_check_actions` index of the room effect-zone handler, which raises
/// `MSF2_EFFECT_ZONE` while the player is inside its zone.
pub(crate) const HANDLER_EFFECT_ZONE: u8 = 0x0B;
/// `room_check_actions` index of the stair/ladder entry handler.
const HANDLER_STAIRS_ZONE: u8 = 0x0C;
/// `room_check_actions` index of the stair height ramp handler.
const HANDLER_STAIRS_HEIGHT: u8 = 0x11;
/// `room_check_actions` index of the document (set_room_event_flag) handler.
const HANDLER_DOCUMENT: u8 = 0x0D;
/// `room_check_actions` index of the desk interaction handler.
const HANDLER_DESK: u8 = 0x0E;
/// `main_state_flags` bit 0x4000: a script-only bit outside the menu-mode
/// ladder (the original's `MSF_SCRIPT_ONLY_14`), still part of the pending
/// menu field the desk gate tests. Selector 17 is mask bit 14 of the first
/// dword because the bank stores bits MSB-first.
const MSF_SCRIPT_ONLY_14: u8 = 17;
/// `main_state_flags` bit 0x20000 (`MSF_VOICE_PLAYING`): a voice line is
/// playing and an event script's F7 wait must hold. The mask is bit 17 of the
/// first dword, i.e. selector 14 in the MSB-first flag bank.
pub const MSF_VOICE_PLAYING: u8 = 14;
/// `main_state_flags` bit 0x40000 (`MSF_FMV_REQUEST`): a `movie_on` request
/// is pending and the engine's gameplay tick must take it. The mask is bit 18
/// of the first dword, i.e. selector 13 in the MSB-first flag bank.
pub const MSF_FMV_REQUEST: u8 = 13;
/// `main_state_flags` bit 0x10000 (`MSF_SCREEN_INTENSITY`): the cutscene
/// screen-intensity ramp. While the bit is set the letterbox intensity climbs
/// 16 a frame to its `0xF0` ceiling; while it is clear the intensity falls 16
/// a frame back to zero. The mask is bit 16 of the first dword, i.e. selector
/// `0x0F` in the MSB-first flag bank.
pub const MSF_SCREEN_INTENSITY: u8 = 0x0F;
/// `main_state_flags` bit 0x04 (`MSF_CAMERA_DEFER`): a camera-zone switch
/// raises the redraw bit instead of redisplaying immediately. Mask bit 2 of
/// the first dword, i.e. selector 29 in the MSB-first flag bank.
pub const MSF_CAMERA_DEFER: u8 = 29;
/// `main_state_flags` bit 0x00800000 (`MSF_CHAR_VARIANT`): the room loads the
/// Jill RDT variant and the scripts' `ck FG_STATUS, 8` tests select the
/// character's spawns. Set by the character-select hand-off (and the test
/// hook) when Jill is chosen. Mask bit 23 of the first dword, i.e. selector
/// 8 in the MSB-first flag bank.
pub const MSF_CHAR_VARIANT: u8 = crate::scd::opcode::variant::FLAG_JILL;
/// `main_state_flags` bit 0x08000000, which the original never uses: the
/// port raises it when the base pack is the Japanese release, for the room
/// scripts' release tests ([`GameState::sync_variant_flags`]).
pub const MSF_REGION_JPN: u8 = crate::scd::opcode::variant::FLAG_REGION_JPN;
/// `main_state_flags` bit 0x00200000, which the original never uses: the
/// port raises it when the base pack is a French or German release.
pub const MSF_REGION_EUR: u8 = crate::scd::opcode::variant::FLAG_REGION_EUR;
/// `main_state_flags` bit 0x20 (`MSF_CAMERA_REDRAW`): a deferred camera
/// redisplay is pending and `game_loop` consumes it once, drawing the cut
/// chosen by the previous frame's zone walk. Mask bit 5 of the first dword,
/// i.e. selector 26 in the MSB-first flag bank.
pub const MSF_CAMERA_REDRAW: u8 = 26;
/// `main_state_flags` bit 0x100: the pick-up screen is pending.
const MSF_PICKUP_SCREEN: u8 = 23;
/// `main_state_flags` bit 0x400, raised when `give_item` runs.
const MSF_MENU_GOT_ITEM: u8 = 21;
/// `main_state_flags` bit 0x800, toggled by `give_item` (item viewer).
const MSF_MENU_ITEM_VIEW: u8 = 20;
/// `main_state_flags` bit 0x200 (`F_STATUS_16`), in the menu byte; by its
/// place there main-menu mode 5 (inferred, the screen is not identified).
/// The scripts of rooms 204, 20D and 408 raise it and then wait for it to
/// clear. The port opens no screen for it and consumes it (see
/// [`GameState::take_unhandled_menu_mode`]).
const MSF_MENU_MODE_5: u8 = 22;
/// `main_state_flags` bit 0x1000: the item-box menu may open (the lid settled).
const MSF_MENU_MODE_ITEMBOX: u8 = 19;
/// `main_state_flags` bit 0x80: the climb/vault transition is latched.
const MSF_DOOR_TRANSITION: u8 = 24;
/// `main_state_flags` bit 0x01000000: the player is dead and the game-over
/// machine runs. Selector `31 - 24 = 7` in flag bank 5.
pub const MSF_PLAYER_DEAD: u8 = 7;
/// `main_state_flags` bit 0x40: `update_room_objects` is pushing an object.
const MSF_OBJECT_PUSH: u8 = 25;
/// `main_state_flags` bit 0x10: `set_stairs_zone` saw a ladder entry, so the
/// action press selects the climb behaviour instead of the stairs/door one.
const MSF_LADDER_DOWN: u8 = 27;
/// `main_state_flags` bit 1: the mirror plane is `X = k` (else `Z = k`).
const MSF_MIRROR_PLANE_X: u8 = 30;
/// `main_state_flags` bit 0: the mirror pass is enabled.
const MSF_MIRROR_ENABLE: u8 = 31;
/// `main_state_flags2` bit 0 (`MSF2_EFFECT_ZONE`): a room effect zone is
/// active, so footsteps shift their room-table column by -3. The second dword
/// of flag bank 5 selects it at selector `0x3F`.
pub const MSF2_EFFECT_ZONE: u8 = 0x3F;
/// `main_state_flags2` bit 1 (`MSF2_SCREEN_SHAKE`): the boulder-tunnel event
/// scripts enable the per-frame +/-1 screen shake. The second dword of flag
/// bank 5 selects it at selector `0x3E`.
pub const MSF2_SCREEN_SHAKE: u8 = 0x3E;
/// `main_state_flags2` bit 2 (`MSF2_SCREEN_BORDER`): the room's backgrounds
/// are stored 316x236 instead of 320x240 and displayed inset by two pixels.
/// The caves' room scripts set it; the second dword of flag bank 5 selects it
/// at selector `0x20 + (31 - 2) = 0x3D`.
pub const MSF2_SCREEN_BORDER: u8 = 0x3D;
/// `main_state_flags2` bit `0x400000` (`MSF2_DOOR_TURN_PENDING`): a
/// `check_door` handler latched the approach side this frame. Selector
/// `0x20 + (31 - 22) = 0x29` in flag bank 5.
pub const MSF2_DOOR_TURN_PENDING: u8 = 0x29;
/// `main_state_flags2` bit 0x10000000 (`MSF2_ATTRACT_DEMO`): attract-mode
/// demo playback. The second dword of flag bank 5, i.e. selector
/// `0x20 + 3 = 0x23` in the MSB-first flag bank.
pub const MSF2_ATTRACT_DEMO: u8 = 0x23;
/// `main_state_flags2` bit 0x08000000 (`MSF2_COUNTDOWN_ACTIVE`): the lab's
/// self-destruct countdown is running. The escape-sequence scripts raise it
/// with the generic flag op (and seed BioCard 0x21C, the elapsed seconds,
/// through `state_word_set` index 4); `game_loop` draws the timer and fires
/// the explosion film while it is set. Selector `0x20 + 4 = 0x24`.
pub const MSF2_COUNTDOWN_ACTIVE: u8 = 0x24;
/// The `state_words` index of BioCard 0x21C, the seconds the clock has run.
pub const STATE_WORD_COUNTDOWN: u8 = 4;
/// The elapsed seconds at which the lab blows up: three minutes.
pub const COUNTDOWN_EXPIRED: u16 = 180;
/// The film the expired clock plays (the lab's explosion).
const COUNTDOWN_FILM: u8 = 2;
/// `main_state_flags2` bit 0x04000000 (`MSF2_COSTUME_VARIANT`): the player
/// wears an alternate outfit, picked by [`GameState::costume_variant`]. The
/// original's `RoomInit` raises it when the wardrobe stores model id `8`, and
/// `LoadEntityEMD` then loads `em1030 + character + 2 * variant`. Selector
/// `0x20 + 5 = 0x25` in the MSB-first flag bank.
pub const MSF2_COSTUME_VARIANT: u8 = 0x25;
/// `main_state_flags2` bit 0x80000000 (`MSF2_DEATH_VARIANT`): the scripted
/// death variant that skips the DIED screen. The second dword of flag bank 5,
/// i.e. selector `0x20 + 0 = 0x20`.
pub const MSF2_DEATH_VARIANT: u8 = 0x20;
/// The four D-pad direction bits of the held/pressed pad word the scripts read
/// with `ck_bits` (0x38) and that a message dismissal blanks. `up` is bit 0
/// because the original's walk behaviour tests `dpadHeld & 1` for forward.
pub const DPAD_DIRECTIONS: u16 = 0x000F;
/// The action button's bit in the remapped held-pad word ([`dpad_word`]): the
/// port's closest analogue of the original's masked face-button half.
pub const PAD_ACTION_HELD: u16 = 0x0080;
/// The cancel/run button's bit in the remapped held-pad word ([`dpad_word`]).
/// The original's raw pad carries it at `0x0040`, inside the same face-button
/// quartet the mash masks read.
pub const PAD_RUN_HELD: u16 = 0x0010;
/// The remapped word's bits that stand for the original's raw face-button
/// quartet (`0x00F0`): the confirm/action and cancel/run buttons. The other
/// two raw bits (`0x0010`/`0x0020`) are shoulder buttons the port does not
/// model.
pub const PAD_BUTTONS_HELD: u16 = PAD_ACTION_HELD | PAD_RUN_HELD;
/// State word index of `g_PlayerDpadHeld` (BioCard 0x220).
pub const STATE_WORD_DPAD_HELD: u8 = 6;
/// State word index of `g_PlayerDpadPressed` (BioCard 0x222).
pub const STATE_WORD_DPAD_PRESSED: u8 = 7;
/// State byte index of `g_SpecialRoomLightR` (BioCard 0x208).
pub const STATE_BYTE_SPECIAL_LIGHT_R: u8 = 8;
/// BioCard bytes before the scenarioFlags2 bank; indices at or past it alias
/// the flag banks instead of the state block.
const BIO_BLOCK_BYTES: usize = 52;
/// Flag bank holding the per-frame item-use flags (`g_itemUseFlags`).
pub const BANK_ITEM_USE: u8 = 9;
/// Scenario flag raised by the chemical combine effect.
pub const SCENARIO_FLAG_CHEMICAL_COMBINE: u8 = 0x16;

/// `SCENARIO_FLAG_PLANT42_DEAD` (0x29): Plant 42 defeated; the award raises it
/// when the last vine falls.
pub const SCENARIO_FLAG_PLANT42_DEAD: u8 = 0x29;
/// Scenario flag marking a second (hard) playthrough. While it is clear, a
/// typewriter may be used without an ink ribbon and the save prompt asks
/// "Will you save your progress?" instead of naming the ribbon.
pub const SCENARIO_FLAG_SECOND_PLAYTHROUGH: u8 = 0x7B;
/// Global message shown by a typewriter when no ink ribbon is held.
pub const MESSAGE_TYPEWRITER_NO_RIBBON: u8 = 0xDE;
/// Global prompt shown when a save will consume an ink ribbon.
pub const MESSAGE_TYPEWRITER_RIBBON_PROMPT: u8 = 0xDF;
/// Global prompt shown when saving is free: the character needs no ink
/// ribbons.
pub const MESSAGE_TYPEWRITER_SAVE_PROMPT: u8 = 0xE0;
/// Scenario-2 flag cleared when a `0x10` cure removes the poison bit `0x20`.
pub const SCENARIO2_FLAG_YAWN_POISONED: u8 = 0x43;
/// Scenario flag BioRand's ink option raises (`BR_INK_FLAG`): ink is needed
/// to save for both characters when it is up.
pub const BR_INK_SCENARIO_FLAG: u8 = 122;

/// Whether saving needs an ink ribbon: scenario flag 122 under `BR_INK_FLAG`,
/// else the per-character rule.
pub fn ink_ribbons_needed(br_ink_flag: bool, scenario_flag_122: bool, per_character: bool) -> bool {
    if br_ink_flag {
        scenario_flag_122
    } else {
        per_character
    }
}

/// What Yawn's bite does to the player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YawnPoison {
    /// The original's: status `0x20`, cured by the serum, with the rescue.
    Original,
    /// Ordinary poison a blue herb cures.
    Ordinary,
}

/// The first Yawn's poison under `BR_YAWN_POISON`: ordinary under door
/// randomization; otherwise the original's once room 100 has been visited,
/// ordinary before. Without the flag it is always the original's.
pub fn yawn_bite_poison(
    br_yawn_poison: bool,
    door_rando: bool,
    room_100_visited: bool,
) -> YawnPoison {
    if !br_yawn_poison || (!door_rando && room_100_visited) {
        YawnPoison::Original
    } else {
        YawnPoison::Ordinary
    }
}
/// Scenario-2 flag marking Jill's first playthrough (with the main hall's
/// ink-ribbon room-items bit). `InitializeGame` raises both on a new Jill game.
pub const SCENARIO2_FLAG_JILL_FIRST_RUN: u8 = 0x0B;
/// The main hall's ink-ribbon room-items bit, which `InitializeGame` raises
/// (marks present) for Jill's first playthrough.
pub const ROOM_ITEM_FLAG_MAIN_HALL_RIBBON: u8 = 0x34;
/// Item-use flag bit of the red book.
pub const ITEM_RED_BOOK_FLAG: u8 = 0x23;
/// Item id of the red book.
pub const ITEM_RED_BOOK: u8 = 0x3E;
/// First herb id (`red herb`); the herb range is `0x43..=0x4B`.
pub const HERB_MIN: u8 = 0x43;
/// Last herb id (`mixed herbs`).
pub const HERB_MAX: u8 = 0x4B;
/// First chemical id (`empty bottle`).
pub const CHEMICAL_MIN: u8 = 0x13;
/// Last chemical id.
pub const CHEMICAL_MAX: u8 = 0x1A;
/// 1-based stage digit of the guardhouse ([`RoomId::stage`]; the original's
/// 0-indexed `STAGE_GUARDHOUSE` is 3).
pub const STAGE_GUARDHOUSE: u8 = 4;
/// Room id of the drug storehouse in the guardhouse.
pub const ROOM_DRUG_STOREHOUSE: u8 = 9;
/// The scrapped heliport (`ROOM3110.RDT`), which the game never enters but whose
/// backgrounds room 303's death replay shows.
pub const ROOM_SCRAPPED_HELIPORT: u8 = 0x11;

/// The guardhouse save room (the original's `ROOM_003`, 0x0A), where Jill's
/// first playthrough resets the desk flow.
const ROOM_GUARDHOUSE_SAVE: u8 = 0x0A;

/// The character's maximum health: Chris (0) 140, Jill (1) 96. The original
/// derives it as `140 - 44 * (id & 1)` on both the new-game and continue paths.
pub fn character_max_health(character: u8) -> i16 {
    140 - 44 * i16::from(character & 1)
}

/// What Extreme Battle (`fg_system`'s `0x1000000`) adds to a room's stage
/// for its file (`DWORD_0098E798`'s 9): stage 6's room 0x12 is `F12`. The
/// reverse is [`RoomId::re2_stage`].
pub const RE2_EXTREME_STAGES: u8 = 9;
/// RE 2's maximum health for every player but TO-FU
/// ([`pl_change2::max_life`]).
pub const RE2_MAX_HEALTH: i16 = 200;

/// A decoded door lock byte ([`GameState::door_lock`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DoorLock {
    /// The door is locked until its flag is raised.
    locked: bool,
    /// The door turns Rebecca away.
    refuses_rebecca: bool,
    /// The flag index in [`BANK_LOCKS`].
    flag: u8,
}

/// One MSB-first flag bank.
///
/// A selector byte chooses a little-endian dword by its high three bits and a
/// bit inside that dword by its low five bits, where bit 0 is the dword's most
/// significant bit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FlagBank([u8; FLAG_BANK_BYTES]);

impl FlagBank {
    /// A cleared bank.
    pub const fn new() -> Self {
        Self([0; FLAG_BANK_BYTES])
    }

    /// One raw byte of the bank.
    pub fn byte(&self, offset: usize) -> u8 {
        self.0.get(offset).copied().unwrap_or(0)
    }

    /// The bank's raw bytes, for save/load.
    pub fn bytes(&self) -> &[u8; FLAG_BANK_BYTES] {
        &self.0
    }

    /// The bank's raw bytes, mutably, for save/load.
    pub fn bytes_mut(&mut self) -> &mut [u8; FLAG_BANK_BYTES] {
        &mut self.0
    }

    /// Whether the bit selected by `sel` is set.
    pub fn bit(&self, sel: u8) -> bool {
        let (offset, mask) = Self::target(sel);
        let value = self.dword(offset);
        value & mask != 0
    }

    /// Clear the low nibble of both main-state dwords, the original's room
    /// reset (`g_main_state_flags &= ~MSF_ROOM_RESET_MASK` and the same mask
    /// on `g_main_state_flags2`). The first dword drops the mirror enable/axis
    /// bits and the two script-only bits; the second (bank 5 selector `0x20+`)
    /// drops the effect-zone, screen-shake, screen-border and fade-depth bits.
    /// The ladder, object-push and door-transition bits above them survive.
    pub fn clear_room_reset_bits(&mut self) {
        self.0[0] &= 0xF0;
        self.0[4] &= 0xF0;
    }

    /// Apply set (mode 0), clear (mode 1) or toggle (mode 2) to the bit
    /// selected by `sel`. Returns `false` for an unknown mode.
    pub fn apply(&mut self, sel: u8, mode: u8) -> bool {
        let (offset, mask) = Self::target(sel);
        self.modify(offset, mask, mode)
    }

    /// Apply set/clear/toggle to the bit selected by a full 16-bit selector,
    /// the width the room action's `flag_bank_set` reads. The dword offset is
    /// `(sel >> 3) & !3`, so a selector above the bank's last dword cannot be
    /// represented and is refused instead of aliasing the neighbouring bank.
    pub fn apply_wide(&mut self, sel: u16, mode: u8) -> bool {
        let Some((offset, mask)) = Self::wide_target(sel) else {
            return false;
        };
        self.modify(offset, mask, mode)
    }

    fn modify(&mut self, offset: usize, mask: u32, mode: u8) -> bool {
        let mut value = self.dword(offset);
        match mode {
            0 => value |= mask,
            1 => value &= !mask,
            2 => value ^= mask,
            _ => return false,
        }
        self.0[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        true
    }

    fn target(sel: u8) -> (usize, u32) {
        let offset = usize::from((sel & 0xE0) >> 3);
        let index = u32::from(sel & 0x1F);
        (offset, 0x8000_0000u32 >> index)
    }

    fn wide_target(sel: u16) -> Option<(usize, u32)> {
        let offset = (usize::from(sel) >> 3) & !3usize;
        if offset + 4 > FLAG_BANK_BYTES {
            return None;
        }
        let index = u32::from(sel & 0x1F);
        Some((offset, 0x8000_0000u32 >> index))
    }

    fn dword(&self, offset: usize) -> u32 {
        u32::from_le_bytes([
            self.0[offset],
            self.0[offset + 1],
            self.0[offset + 2],
            self.0[offset + 3],
        ])
    }
}

/// Camera cut state driven by `cutnext`/`cutcurr`/`cut_auto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CameraState {
    /// The cut the host last selected.
    pub current_cut: usize,
    /// The cut saved by `cutnext` for a later `cutcurr`.
    pub saved_cut: Option<usize>,
    /// Whether the scripts own the cut instead of the position zones.
    pub locked: bool,
}

/// The room mirror configured by `scene_setup` (0x0F).
///
/// The plane and extent live here; the enable and axis bits live in flag bank 5
/// (`main_state_flags`) because the original lets a plain `set` turn the pass
/// on after a mode-0 `scene_setup` has stored the geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MirrorState {
    /// Extent minimum along the plane's cross axis.
    pub extent_min: u16,
    /// Extent maximum along the plane's cross axis.
    pub extent_max: u16,
    /// The plane coordinate: `Z = plane` or `X = plane` by axis.
    pub plane: u16,
}

impl MirrorState {
    /// Whether the pass runs: flag bank 5 bit 0 (`MSF_MIRROR_ENABLE`).
    pub fn enabled(&self, flags: &[FlagBank; FLAG_BANK_COUNT]) -> bool {
        flags[5].bit(MSF_MIRROR_ENABLE)
    }

    /// Whether the plane is `X = plane` (bit 1) rather than `Z = plane`.
    pub fn axis_x(&self, flags: &[FlagBank; FLAG_BANK_COUNT]) -> bool {
        flags[5].bit(MSF_MIRROR_PLANE_X)
    }
}

/// The item-box lid flow (`g_itembox_state` and its scratch).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ItemBoxFlow {
    /// `0` idle, `1` armed, `2` opening, `3` settling, `4` restore.
    pub state: u8,
    /// Travel accumulator the lid step adds to.
    pub open_timer: u16,
    /// Accumulator growth (`1` opening, `-1` easing back).
    pub counter_increase: i16,
    /// Object slot of the latched lid.
    pub cover: Option<usize>,
    /// `MSF_MENU_MODE_ITEMBOX` was raised and the UI has not opened yet.
    pub menu_open: bool,
}

/// The desk flow (`g_desk_check_state` and its scratch).
///
/// States: `0` idle, `1`/`2` the locked key prompt, `3` the prompt's yes/no
/// answer, `4` the camera restore and model close, `5` the take-item step,
/// `6..=35` the camera-pan countdown (state 35 is its first tick).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DeskFlow {
    /// `g_desk_check_state`.
    pub state: u8,
    /// The latched desk action slot (`g_pRoomActionEntry`).
    pub action: Option<u8>,
    /// The camera cut the unlocked desk saved before cutting to its close-up
    /// (the original's `g_cutId`).
    pub saved_camera: Option<usize>,
}

/// One of the three BGM channel banks (`g_SndBank[i]`).
///
/// The game host owns the loaded-bank records; the engine's mixer is synced to
/// them after every script tick. `restart`, `stop` and `pending_load` are the
/// edges the engine consumes when it reconciles the mixer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BgmChannelState {
    /// Loaded track id (`bgm/<id:03x>`), `None` when no bank is loaded.
    pub track: Option<crate::music::TrackId>,
    /// Whole-buffer loop flag from the group preset.
    pub looping: bool,
    /// DirectSound millibel volume; the three muted seeds start at -9999 and
    /// a stopped channel resets to -1, matching the original.
    pub volume: i32,
    /// DirectSound pan (`(right - left) * 0x4E`), 0 centred.
    pub pan: i32,
    /// The raw `(pan, volume)` pair `snd_pan_vol_set` (0x2F) caches per channel
    /// (`g_SndPanVol`). The original never reads it back; kept for parity.
    pub pan_pair: (u8, u8),
    /// A script (`bgm_play`/`bgm_restore`) asked for a restart from sample 0.
    pub restart: bool,
    /// The engine has not loaded this bank into its mixer yet.
    pub pending_load: bool,
    /// The volume ramp reached silence (`UpdateSoundDecay`): stop this bank.
    /// The engine consumes the edge; the original leaves the state bit set.
    pub stop: bool,
}

/// The live volume ramp (`bgm_volume_ramp`, 0x43; the original's `g_SndRamp*`).
///
/// Only one ramp runs at a time. `frames_left == 0` means idle; every tick the
/// ramp recomputes the channel volume from its current value plus a hyperbolic
/// step towards `direction`, and stops the channel once it passes silence or
/// runs out of frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VolumeRamp {
    /// The channel bank the ramp drives.
    pub channel: u8,
    /// Millibel direction per step, `(delta / frames) * 0x4E`.
    pub direction: i32,
    /// Ticks remaining (`frames * 2` when armed).
    pub frames_left: i32,
}

impl VolumeRamp {
    /// Whether a ramp is running.
    pub fn active(&self) -> bool {
        self.frames_left != 0
    }
}

/// The joint motion of the Plant 42 eat (`player_anim_dispatch_4ba360`): the
/// original's per-joint velocity fields, and the legs' angles, which their
/// fall rebuilds the frozen world from while their own matrix keeps the swing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PlantEatJoints {
    /// Joint 0's `velX` while case 1 curls it: 8 more every step.
    pub curl_speed: i16,
    /// Joint 0's `velZ` while the fall curls it: 1 more every step.
    pub fall_curl_speed: i16,
    /// Joint 2's `velX`, `velY` and `velZ`: the swing's step, then bit 15 for
    /// falling and the low bits the bounce counter; the fall speed; the
    /// fall's curl step.
    pub legs_speed: [i16; 3],
    /// Joint 2's angles.
    pub legs_rotation: [i16; 3],
}

/// The scripted sound fade (`snd_fade_set`, 0x27; the original's `g_SndFade*`).
///
/// `build_snd_fade_tbl` computes how many `dist_steps`-sized millibel steps
/// each loaded channel needs to reach silence. Every tick each channel still
/// carrying a positive count is stepped down; once all counts run out the fade
/// enters the original's negative countdown, stopping and finally destroying
/// the banks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SoundFade {
    /// Per-tick millibel decrement (`steps * 0x4E`).
    pub dist_steps: i32,
    /// `g_SndFadeType`: 0 idle, positive fading, negative the teardown count.
    pub kind: i32,
    /// Per-channel remaining step counts (`g_SndFadeStepTbl`).
    pub steps: [i32; 3],
}

impl SoundFade {
    /// Whether a fade is running.
    pub fn active(&self) -> bool {
        self.kind != 0
    }
}

/// BGM state: the live state byte, the three channel banks and the scripted
/// ramp/fade counters.
///
/// The per-room target table lives in [`GameState::room_bgm`]; `state` is the
/// live `g_BGM_STATE` the original shifts with `0x4A`/`0x4B`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgmState {
    /// The live BGM state word: channel enable bits 3-5 and the load/restart
    /// type in bits 6-7. `0xFF` means nothing is playing. It is a word, not a
    /// byte, because `bgm_stop_all`/`bgm_restore` shift the saved mask through
    /// the high byte exactly like the original's 32-bit `g_BGM_STATE`.
    pub state: u16,
    /// The current room's target state byte (`g_targetBgmState`): set by
    /// [`crate::bgm::update_room_bgm`] with any type-2 bit-7 mask consumed.
    /// `0xFF` disables `bgm_restore`/`bgm_stop_all` exactly like the original.
    pub target: u8,
    /// The three loaded channel banks.
    pub channels: [BgmChannelState; 3],
    /// The live volume ramp (`bgm_volume_ramp`).
    pub ramp: VolumeRamp,
    /// The live sound fade (`snd_fade_set`).
    pub fade: SoundFade,
    /// Tear every mixer BGM bank down on the next `apply_live` (the
    /// `bgm_fade_out_all` edge; the original stops and destroys the banks).
    pub stop_all: bool,
}

impl Default for BgmState {
    /// The reset value: `g_BGM_STATE` starts `0xFF` (nothing playing) with
    /// every bank empty and no ramp or fade armed.
    fn default() -> Self {
        Self {
            state: 0xFF,
            target: 0xFF,
            channels: [BgmChannelState::default(); 3],
            ramp: VolumeRamp::default(),
            fade: SoundFade::default(),
            stop_all: false,
        }
    }
}

/// The position form of one `se_play_3d` request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Snd3dPos {
    /// A world point (position type 0's scratch `(x, 0, z)`, position type 1's
    /// player position, or a player cue's own position).
    Point([i32; 3]),
    /// Position type 3 (`play_sfx`): no position is queued. The bank-4 path
    /// falls back to the player.
    None,
}

/// One `se_play_3d` (0x17) request queued for the engine's one-shot mixer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snd3dRequest {
    /// Sound bank: 0 room SFX pair, 1 weapon/menu, 2 room table, 3 character,
    /// 4 BGM pan.
    pub bank: u8,
    /// Sound id within the bank.
    pub id: u8,
    /// Signed volume operand (unused by the original's 3D dispatch, carried
    /// for parity).
    pub volume: i8,
    /// Where the sound plays.
    pub pos: Snd3dPos,
}

/// Bytes of the per-stage/room BGM state table (7 stages x 32 rooms).
pub const ROOM_BGM_LEN: usize = 224;

/// A voice line queued by `voice_play` (0x1E) for the engine's voice cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceRequest {
    /// Pack entry resolved from the stage's table row, e.g. `voice/01_09.wav`.
    pub path: String,
    /// DirectSound millibel volume (0 full, -300 for the stage-1 id `0x33`
    /// quirk).
    pub volume: i32,
    /// DirectSound pan, 0 centred (the original's default for a line).
    pub pan: i32,
}

/// Voice-line state: the pending request and the miss audit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VoiceState {
    /// The most recent line the script asked for; the engine takes it on the
    /// next tick and holds it until the voice channel frees up.
    pub request: Option<VoiceRequest>,
    /// The script (`voice_play` type 2) or `bgm_stop_all` asked the engine to stop
    /// the active line.
    pub stop_requested: bool,
    /// Lines the engine could not load (an empty record, an out-of-range id
    /// or a file absent from the package), kept so the corpus audit can
    /// report the hardening path.
    pub misses: u64,
}

/// Film state behind the `movie_on` request handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FmvState {
    /// The most recent film the script asked for; the engine's gameplay tick
    /// takes it on the next tick and installs the session.
    pub request: Option<u8>,
    /// Ids rejected by the 0-28 range and null-id check, kept so the corpus
    /// audit can report the hardening path.
    pub misses: u64,
    /// Requests the engine (or a headless capture drain) has taken.
    pub taken: u64,
}

/// The oracle's `--no-enemies` (`remove_enemies`, run at its stop in
/// `Pad_set`, before it writes the tick before it): at the top of every tick
/// and before a tick's trace line, bit 0 of each enemy slot's `be_flg` is
/// cleared, so nothing runs, draws or touches it, but for the slots kept.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Re2NoEnemies {
    /// `--keep-enemy-in ROOM:SLOT` (room as `0xSRR`, stage digit and room),
    /// or `--keep-enemy SLOT` in every room with `None`.
    pub keep: Vec<(Option<u16>, usize)>,
    /// `--no-enemies-room`: only in the rooms of this number (`ROOM`, the
    /// room within its stage, whatever the stage).
    pub room: Option<u8>,
}

/// RE2's get-item window (`0x4FD560`, game mode 2 from `Sce_Item`). The
/// world holds from the tick after the pick-up until the window closes; only
/// the window and its message run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Re2ItemGet {
    /// The item's area, whose parameters are `[item, count, flag, model, action]`.
    pub action: RoomAction,
    pub phase: Re2ItemGetPhase,
    /// Ticks in the phase.
    pub ticks: u8,
    /// The item's picture on its way to the slot.
    pub fly: item_get2::Fly,
    /// Where the check (`0x4FD5C0`) put the item when the window opened:
    /// `BYTE_00691f63` and `BYTE_00691f77`. `None` until the check runs, and
    /// when the inventory is full.
    pub slot: Option<crate::scd2::host::ItemGetSlot>,
    /// A file's pick-up (`St_get_file`) once the window has branched to it
    /// on its sixth tick.
    pub file: Option<status2::file_get::FileGet>,
}

/// The get-item window's steps: its routines (`0x691F61`) and routine 3's
/// sub-steps (`0x691F62`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Re2ItemGetPhase {
    /// Routines 0-2: the screen's fade in, then the check (`0x4FD5C0`).
    Open,
    /// Sub 1: the question waits for its answer.
    Ask,
    /// Subs 0x13 and 0x14: the personal slot's item is taken unasked, once
    /// its count has run out.
    Wait,
    /// Sub 2: the item flies to the inventory, then sub 3 takes it.
    Fly,
    /// Subs 4-0x11: a "no" counts out.
    Refuse,
    /// Sub 0: the "taken" or "full" message waits to be closed.
    Shown,
    /// Routines 0 and 1 again: the fade back to the room.
    Close,
    /// A file: `St_init02`'s sub 3 draws the page until the fade is done.
    FileFade,
    /// A file: `St_get_file`, from the page's slide in to message 10.
    FileRead,
}

/// The get-item window's ticks, from the oracle's room 102 pick-ups.
const ITEM_GET_ASK_TICK: u8 = 7;
/// The Blue Card Key, which room 200's computer takes.
const BLUE_CARD_KEY: u8 = 0x35;
/// The door table's "Will you use the {item}?", which the computer asks.
const DOOR_MESSAGE_USE: u8 = 7;
const ITEM_GET_TAKE_TICK: u8 = 19;
/// Sub 0x13 counts `0x691F63` past 0x32 from the tick after the check, a
/// tick each, and sub 0x14 starts the fly on the tick after that.
const ITEM_GET_WAIT_TICKS: u8 = 0x35;
/// The items `St_get_check` gives the personal slot: Claire's Vaccine and
/// Leon's G-Virus (`(St_is_leon() & 4) + 0x4E`).
const PERSONAL_PICKUPS: [u8; 2] = [0x52, 0x4E];
const ITEM_GET_REFUSE_TICKS: u8 = 15;
const ITEM_GET_CLOSE_TICKS: u8 = 10;
/// The open's first ticks, before its fade hands the frame to the window.
const ITEM_GET_FADE_TICKS: u8 = 3;
/// The window's screen saves `Cut_no` and sets it to 0 on this tick of the
/// open (`0x501CD9`), and puts it back on this tick of the close
/// (`0x502027`).
const ITEM_GET_CUT_TICK: u8 = 6;
const ITEM_GET_UNCUT_TICK: u8 = 8;
/// A file's fade (`St_init02`'s sub 3) ends, and its page cue plays, this
/// many ticks after the window's sixth.
const ITEM_GET_FILE_FADE_TICKS: u8 = 5;
/// `St_main02`'s routines in the page's byte (`0x691F61`): `St_get_check`,
/// then `St_get_item`, or a file's `St_get_file`.
const ITEM_GET_ROUTINE_CHECK: u8 = 2;
const ITEM_GET_ROUTINE_ITEM: u8 = 3;
const ITEM_GET_ROUTINE_FILE: u8 = 4;
/// `St_get_item`'s subs in `0x691F62`: the question, the fly, the take, a
/// no's count out (from 4, a tick each), and the personal slot's wait and
/// its last tick.
const ITEM_GET_SUB_ASK: u8 = 1;
const ITEM_GET_SUB_FLY: u8 = 2;
const ITEM_GET_SUB_TAKE: u8 = 3;
const ITEM_GET_SUB_REFUSE: u8 = 4;
const ITEM_GET_SUB_PERSONAL: u8 = 0x13;
const ITEM_GET_SUB_PERSONAL_FLY: u8 = 0x14;

/// What `room_set` (0x00477904) backs up when the model byte makes the
/// player Rebecca in Chris's game, and puts back when it makes him Chris
/// again: his health, its maximum, the equipped item and the inventory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartnerTurnBackup {
    pub inventory: Vec<InventoryItem>,
    pub health: i16,
    pub max_health: i16,
    pub equipped: Option<u8>,
}

/// Rebecca's health on each of her turns.
pub const REBECCA_TURN_HEALTH: i16 = 88;

/// One inventory stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InventoryItem {
    /// Item id.
    pub id: u8,
    /// How many are held.
    pub quantity: u8,
}

impl Default for InventoryItem {
    /// The empty slot: item id 0, quantity 0.
    fn default() -> Self {
        Self { id: 0, quantity: 0 }
    }
}

/// The FILE-tab list index of a document item id (`0x5F..=0x6E`), or `None`
/// for anything that is not a document. The index addresses the room-flags
/// file bits at [`ROOM_FLAG_FILE_BASE`].
pub fn file_index(item: u8) -> Option<u8> {
    (FILE_ITEM_MIN..=FILE_ITEM_MAX)
        .contains(&item)
        .then(|| item - FILE_ITEM_MIN)
}

/// Result of a menu USE action on an inventory item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UseResult {
    /// The item was used. A heal reports what the EKG flush should show.
    Used {
        /// Health was restored.
        healed: bool,
        /// A poison status was cured.
        cured: bool,
    },
    /// The use is refused: the item stays in the inventory and the menu shows
    /// the category's refusal message. Authentic mode refuses every use with
    /// no effect; outside it the listed full-health herbs and the blue herb
    /// while not poisoned are used up instead (see [`UseResult::Used`]).
    Unusable,
}

/// Result of a menu MOVE/combine attempt between two inventory slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CombineResult {
    /// The two items do not mix.
    NoRecipe,
    /// Two herbs (0x43..=0x4B) with no recipe between them: the original's
    /// distinct "cannot combine" result, which shows message `0xF6`.
    HerbNoRecipe,
    /// Chemicals can only be mixed in the guardhouse drug store.
    NeedsDrugStore,
    /// The recipe was applied.
    Applied {
        /// The recipe was a herb combination (needs the `0xF5` message).
        herb: bool,
        /// The recipe set the chemical-combine scenario flag.
        chemical: bool,
    },
}

/// The menu MOVE check's outcome (`menu_item_check_combine`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CombineCheck {
    /// The pair has no recipe and is not a herb pair: the confirm does nothing.
    NoRecipe,
    /// Two herbs with no recipe: message `0xF6`, then back to the move cursor.
    HerbNoRecipe,
    /// Chemicals outside the guardhouse drug store: message `0xF2`, then the
    /// submenu closes.
    NeedsDrugStore,
    /// A valid herb recipe, not applied yet: the menu shows the `0xF5` yes/no
    /// prompt and applies with [`GameState::combine_slots`] on Yes.
    Herb { chemical: bool },
    /// An ordinary recipe, applied immediately (the original's return 4).
    Applied,
}

/// What a menu MOVE/combine between two inventory slots would leave in
/// them, computed without writing anything (the bot reads it to see whether
/// a mix frees a slot). An emptied slot has id `0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CombineOutcome {
    /// What the cursor slot holds afterwards.
    pub cursor: InventoryItem,
    /// What the target slot holds afterwards.
    pub target: InventoryItem,
    /// A herb mix: the menu asks the `0xF5` yes/no prompt before it applies.
    pub herb: bool,
}

/// What a combine depends on besides the two slots.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CombineRules {
    /// The player stands in the guardhouse drug store (chemicals mix only
    /// there).
    pub drug_store: bool,
    /// BioRand's extra herb mixes (`BR_HERB_MIXES`).
    pub herb_mixes: bool,
    /// `--authentic`: the ammunition transfer keeps the original's 7 bits.
    pub authentic: bool,
}

/// The outcome of the menu MOVE/combine of `cursor_slot` onto `target_slot`
/// of `inventory`, or the refusal the menu would report, under `rules`. This
/// runs the same recipe and effect code the menu applies.
pub fn combine_outcome(
    item_defs: &crate::item_catalog::ItemCatalog,
    inventory: &[InventoryItem],
    cursor_slot: usize,
    target_slot: usize,
    rules: CombineRules,
) -> Result<CombineOutcome, CombineResult> {
    let (record, herb) = combine_recipe(inventory, cursor_slot, target_slot, rules)?;
    let (cursor, target) = combine_slots_after(
        item_defs,
        inventory[cursor_slot],
        inventory[target_slot],
        record,
        rules.authentic,
    );
    Ok(CombineOutcome {
        cursor,
        target,
        herb,
    })
}

/// The recipe between two inventory slots, or the refusal the reference
/// reports. `Ok` carries the record and whether the cursor item is a herb
/// (the deferred prompt case).
fn combine_recipe(
    inventory: &[InventoryItem],
    cursor_slot: usize,
    target_slot: usize,
    rules: CombineRules,
) -> Result<(items::CombineRecord, bool), CombineResult> {
    if cursor_slot == target_slot {
        return Err(CombineResult::NoRecipe);
    }
    let Some(cursor) = inventory.get(cursor_slot).copied() else {
        return Err(CombineResult::NoRecipe);
    };
    let Some(target) = inventory.get(target_slot).copied() else {
        return Err(CombineResult::NoRecipe);
    };
    if cursor.id == 0 || target.id == 0 {
        return Err(CombineResult::NoRecipe);
    }
    let Some(record) = items::combine_with_mixes(cursor.id, target.id, rules.herb_mixes) else {
        // No recipe: the original distinguishes two herbs (its result 3,
        // the `0xF6` "cannot combine" message) from every other pair.
        return Err(
            if (HERB_MIN..=HERB_MAX).contains(&cursor.id)
                && (HERB_MIN..=HERB_MAX).contains(&target.id)
            {
                CombineResult::HerbNoRecipe
            } else {
                CombineResult::NoRecipe
            },
        );
    };
    // The one-way ammo transfers need an empty destination: effect 6 fills
    // the cursor stack, effect 7 the target stack, and the original refuses
    // the recipe untouched when that slot already holds rounds.
    if (record.effect == 6 && cursor.quantity != 0) || (record.effect == 7 && target.quantity != 0)
    {
        return Err(CombineResult::NoRecipe);
    }
    if (CHEMICAL_MIN..=CHEMICAL_MAX).contains(&cursor.id) && !rules.drug_store {
        return Err(CombineResult::NeedsDrugStore);
    }
    let herb = (HERB_MIN..=HERB_MAX).contains(&cursor.id);
    Ok((record, herb))
}

/// A stack's count as the ammunition transfer adds it. The original keeps
/// 7 bits, so a count of 128 or more (fuel, ammunition) is truncated; only
/// `--authentic` keeps that.
fn combine_count(quantity: u8, authentic: bool) -> u16 {
    if authentic {
        u16::from(quantity) & 0x7F
    } else {
        u16::from(quantity)
    }
}

/// The two slots after a recipe: `new_cursor` and `new_target` replace the
/// ids first (an emptied target loses its quantity), then the record's
/// effect byte rearranges the quantities: 1/2 ammo transfer with the cursor
/// / other slot winning, 3 quantity merge (cap `0xFA`), 6/7 one-way ammo
/// transfer. Effects 4 (the chemical flag, which the caller raises) and 5
/// (mode only) leave the quantities alone.
fn combine_slots_after(
    item_defs: &crate::item_catalog::ItemCatalog,
    cursor: InventoryItem,
    target: InventoryItem,
    record: items::CombineRecord,
    authentic: bool,
) -> (InventoryItem, InventoryItem) {
    let cursor = InventoryItem {
        id: record.new_cursor,
        quantity: cursor.quantity,
    };
    let target = InventoryItem {
        id: record.new_target,
        quantity: if record.new_target == 0 {
            0
        } else {
            target.quantity
        },
    };
    match record.effect {
        1 => {
            let sum = u16::from(target.quantity) + combine_count(cursor.quantity, authentic);
            let max = u16::from(item_defs.get(cursor.id).stack);
            if max < sum {
                (
                    InventoryItem {
                        quantity: max as u8,
                        ..cursor
                    },
                    InventoryItem {
                        quantity: (sum as u8).wrapping_sub(max as u8),
                        ..target
                    },
                )
            } else {
                (
                    InventoryItem {
                        quantity: sum as u8,
                        ..cursor
                    },
                    InventoryItem::default(),
                )
            }
        }
        2 => {
            let sum = u16::from(cursor.quantity) + combine_count(target.quantity, authentic);
            let max = u16::from(item_defs.get(target.id).stack);
            if max < sum {
                (
                    InventoryItem {
                        quantity: (sum as u8).wrapping_sub(max as u8),
                        ..cursor
                    },
                    InventoryItem {
                        quantity: max as u8,
                        ..target
                    },
                )
            } else {
                (
                    InventoryItem::default(),
                    InventoryItem {
                        quantity: sum as u8,
                        ..target
                    },
                )
            }
        }
        3 => {
            let sum = u16::from(cursor.quantity) + u16::from(target.quantity);
            if sum > u16::from(items::ITEM_QUANTITY_CAP) {
                (
                    InventoryItem {
                        quantity: items::ITEM_QUANTITY_CAP,
                        ..cursor
                    },
                    InventoryItem {
                        quantity: (sum as u8).wrapping_add(6),
                        ..target
                    },
                )
            } else {
                (
                    InventoryItem {
                        quantity: sum as u8,
                        ..cursor
                    },
                    InventoryItem::default(),
                )
            }
        }
        6 => {
            let other = target.quantity;
            let max = item_defs.get(cursor.id).stack;
            if max < other {
                (
                    InventoryItem {
                        quantity: max,
                        ..cursor
                    },
                    InventoryItem {
                        quantity: other - max,
                        ..target
                    },
                )
            } else {
                (
                    InventoryItem {
                        quantity: other,
                        ..cursor
                    },
                    InventoryItem::default(),
                )
            }
        }
        7 => {
            let other = cursor.quantity;
            let max = item_defs.get(target.id).stack;
            if max < other {
                (
                    InventoryItem {
                        quantity: other - max,
                        ..cursor
                    },
                    InventoryItem {
                        quantity: max,
                        ..target
                    },
                )
            } else {
                (
                    InventoryItem::default(),
                    InventoryItem {
                        quantity: other,
                        ..target
                    },
                )
            }
        }
        _ => (cursor, target),
    }
}

/// What a room action does when the player triggers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomActionKind {
    /// A door registered by `door_aot_set`.
    Door,
    /// A pickable item registered by `item_aot_set`.
    Item,
    /// An item box (`SCE_ITEMBOX`).
    ItemBox,
    /// A room event trigger (`SCE_EVENT`).
    Event,
    /// A message trigger (`SCE_MESSAGE`).
    Message,
    /// A typewriter (`SCE_TYPEWRITER`).
    Typewriter,
    /// A movement effect zone (`room_check_actions[0x0B]`): raises
    /// `MSF2_EFFECT_ZONE` while the player is inside it, which shifts the
    /// footstep sound column.
    EffectZone,
    /// A desk (`SCE_HIKIDASHI`).
    Desk,
    /// A stair/ladder entry registered by `set_stairs_zone` (handler `0x0C`).
    StairsZone,
    /// A Y ramp registered by `stairs_height_update` (handler `0x11`).
    StairsHeight,
    /// A door approach-side latch (`check_door`/`check_door_side`, handlers
    /// 5/6) that feeds the door animation instead of opening anything.
    DoorCheck,
    /// A flag-bank bit write (`flag_bank_set`, handler 7). Room scripts use it
    /// as a probed zone entry (room 11A's crest wall), so the probe must
    /// dispatch it like every other handler.
    FlagBankSet,
    /// Anything else; stores its parameters but does not act yet.
    Other,
}

impl RoomActionKind {
    /// Classify the SCE/handler byte of a generic `aot_set`.
    fn from_sce(sce: u8) -> Self {
        match sce {
            HANDLER_DOOR => Self::Door,
            HANDLER_DOOR_CHECK => Self::DoorCheck,
            HANDLER_DOOR_CHECK_SIDE => Self::DoorCheck,
            HANDLER_ITEM | HANDLER_PICKUP_KEY => Self::Item,
            HANDLER_ITEMBOX => Self::ItemBox,
            HANDLER_EVENT => Self::Event,
            HANDLER_MESSAGE => Self::Message,
            HANDLER_TYPEWRITER => Self::Typewriter,
            HANDLER_EFFECT_ZONE => Self::EffectZone,
            HANDLER_DESK => Self::Desk,
            HANDLER_STAIRS_ZONE => Self::StairsZone,
            HANDLER_STAIRS_HEIGHT => Self::StairsHeight,
            HANDLER_FLAG_BANK_SET => Self::FlagBankSet,
            _ => Self::Other,
        }
    }
}

/// An RE2 message stops everything until it is dismissed.
const RE2_MESSAGE_PAUSE: u16 = 0xFFFF;
/// The handguns' ammunition item.
const RE2_HANDGUN_BULLETS: u8 = 0x14;

/// `Mix_null`'s ammunition of a weapon and `Item_data_tbl`'s magazine for it.
fn re2_ammo(weapon: u8) -> (u8, u8) {
    match weapon {
        3 => (RE2_HANDGUN_BULLETS, 13),
        5 | 6 => (0x16, 8),
        7 => (0x15, 5),
        8 => (0x15, 7),
        crate::bow2::BOW => (0x1D, 18),
        // `Item_data_tbl`: the Colt holds six, the Beretta fifteen.
        crate::player2::COLT => (RE2_HANDGUN_BULLETS, 6),
        crate::player2::BERETTA => (RE2_HANDGUN_BULLETS, 15),
        // The spark shot's 0x1C, the machine gun bullets and the fuel, a
        // hundred a load.
        crate::player2::SPARK => (0x1C, 100),
        crate::player2::SMG => (0x1B, 100),
        crate::player2::FLAMETHROWER => (0x17, 100),
        _ => (RE2_HANDGUN_BULLETS, 18),
    }
}

/// The typewriter save flow, the part of the original's `g_typewriter_state`
/// the engine observes: idle, or a yes/no save prompt awaiting its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TypewriterFlow {
    /// No prompt is up.
    #[default]
    Idle,
    /// The save prompt is displayed; `ink_ribbon` records whether a confirmed
    /// save consumes one (a ribbon held by a character who needs them).
    Prompt { ink_ribbon: bool },
}

/// `Sce_at_check`'s caller masks of an area's `sat`: the player's, an
/// enemy's, an object's and the partner's.
const PLAYER_AREA_MASK: u8 = 1;
const ENEMY_AREA_MASK: u8 = 2;
const OBJECT_AREA_MASK: u8 = 4;
const PARTNER_AREA_MASK: u8 = 8;

/// Whose areas `Sce_at_check` walks ([`GameState::sce_at_check`]).
#[derive(Debug, Clone, Copy)]
enum AreaCaller {
    /// The player, at this tick's position and facing.
    Player { pos: [i32; 3], angle: u16 },
    /// A room object by index.
    Object(usize),
    /// An enemy or the partner by its slot in `Characters`.
    Character(usize),
}

/// One entry of the room action table.
///
/// `params` is opaque per kind:
/// - generic actions keep `[handler, flags, word0 (LE), word1, word2]`;
/// - doors keep `[lock, next_room, key, sub_type, direction, sfx, door_type,
///   camera]`;
/// - items keep `[item, quantity, model, sca_parent, x (LE), z (LE)]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoomAction {
    /// Room action slot.
    pub slot: u8,
    /// What triggering the action does.
    pub kind: RoomActionKind,
    /// Interaction box: `x`, `z`, `width`, `depth`.
    pub zone: [i16; 4],
    /// SCE byte the handler was derived from.
    pub sce: u8,
    /// Room action handler index; `0` is inert.
    pub handler: u8,
    /// Probe flags byte.
    pub flags: u8,
    /// Raw parameter bytes.
    pub params: [u8; 8],
    /// The retained `item_aot_set` operand block `[item, quantity, model,
    /// parent, x (LE), z (LE)]`, `None` for actions that never built an item.
    ///
    /// The original keeps the entry's operand-record pointer at +8 across
    /// `room_action_reset`, so an entry re-armed as an item handler still reads
    /// the original item id, model and room-items flag; this field is that
    /// pointer's content.
    pub item_data: Option<[u8; 8]>,
    /// Bank-7 (room items) selector the item action remembers as taken. Item
    /// handlers read it (every value is a real bit, `0xFF` included); actions
    /// that never built an item carry the `0xFF` default and no handler
    /// touches it.
    pub room_items_flag: u8,
    /// The reach gate: when set, the action-key press plays the 0x0c reach
    /// animation before the viewer opens. `item_aot_set` stores its flags
    /// word masked to bit 0 here (the original's entry `+2` word); every other
    /// action kind carries `false`.
    pub reach_animation: bool,
}

impl RoomAction {
    /// The original's unsigned box test: coordinates left of or above the box
    /// wrap to a huge value and fail, so the box only extends towards +X/+Z.
    pub fn contains(&self, x: i32, z: i32) -> bool {
        let [origin_x, origin_z, width, depth] = self.zone;
        (x as u32).wrapping_sub(u32::from(origin_x as u16)) <= u32::from(width as u16)
            && (z as u32).wrapping_sub(u32::from(origin_z as u16)) <= u32::from(depth as u16)
    }

    /// Parameter word `index` (0-2) of a generic action.
    pub fn param_word(&self, index: usize) -> u16 {
        let lo = self.params.get(2 + index * 2).copied().unwrap_or(0);
        let hi = self.params.get(3 + index * 2).copied().unwrap_or(0);
        u16::from_le_bytes([lo, hi])
    }

    /// The item operand block: the retained `item_aot_set` data when present,
    /// otherwise the current `params` (a hand-built item action).
    pub fn item_operands(&self) -> [u8; 8] {
        self.item_data.unwrap_or(self.params)
    }

    /// Item id of an item action.
    pub fn item_id(&self) -> u8 {
        self.item_operands()[0]
    }

    /// Quantity of an item action.
    pub fn item_quantity(&self) -> u8 {
        self.item_operands()[1]
    }

    /// Model slot of an item action.
    pub fn item_model(&self) -> u8 {
        self.item_operands()[2]
    }

    /// Item world position from the item operands. The action drops the
    /// record's Y; the built [`crate::objects::ItemRecord`] carries it.
    pub fn item_position(&self) -> [i16; 3] {
        let operands = self.item_operands();
        let x = i16::from_le_bytes([operands[4], operands[5]]);
        let z = i16::from_le_bytes([operands[6], operands[7]]);
        [x, 0, z]
    }
}

/// A door record built by `door_aot_set`.
///
/// Field order mirrors the 24-byte record the original stores from the
/// instruction operands: zone x/z/width/depth, door direction, sfx, door type,
/// camera byte, lock descriptor, destination, entry position, entry angle,
/// required item and probe flags.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Door {
    /// Room action slot.
    pub slot: u8,
    /// Interaction box: `x`, `z`, `width`, `depth`.
    pub zone: [i16; 4],
    /// Door direction byte; selects the opening animation arm.
    pub direction: u8,
    /// Door sound effect id.
    pub sfx: u8,
    /// Door type: indexes the animation data (stairs, elevators, doors...).
    pub door_type: u8,
    /// Entry camera byte: bit `0x80` camera-only, bit `0x40` silent, low six
    /// bits the animation's entry camera.
    pub camera: u8,
    /// Lock descriptor: bit `0x80` start locked, bit `0x40` one character,
    /// low six bits the lock flag index in bank 2. With `BR_LOCK_FULL_BYTE`
    /// raised the whole byte is the flag index and 0 is unlocked.
    pub lock: u8,
    /// Room number within the destination stage; values `>= 0x20` also change
    /// stage: bits 5-7 are the original's 0-based stage plus one (its
    /// per-room table row, so `0xC0` and `0xE0` name the second mansion
    /// visit) and bits 0-4 the room. `0xFF` leads nowhere. A generated
    /// game's door that leads further keeps this byte and names its room in
    /// [`Door::target`].
    pub next_room: u8,
    /// Spawn position in the target room: X and Z are zero-extended room
    /// coordinates, Y is a signed height.
    pub next_pos: [i32; 3],
    /// Spawn facing in the target room.
    pub next_angle: i16,
    /// Item needed to open the door.
    pub key: u8,
    /// Probe flag byte: bit `0x80` needs the action key, bit `0x40` probes the
    /// player position instead of the forward reach point, low bits select
    /// which per-frame probe masks can fire it.
    pub sub_type: u8,
    /// An RE2 door's destination; `next_room` then holds only the room.
    pub re2: Option<crate::scd2::host::Re2Door>,
    /// The destination the room's `<doors>` gives this door
    /// ([`crate::state::DoorTarget`]), which `next_room` cannot name; `None`
    /// for a door that goes where `next_room` points (every retail door).
    pub target: Option<RoomId>,
}

impl Door {
    /// The facing the door leaves the player at. RE 2's `Set_door`
    /// (`0x4C0840`) stores the record's word in `Cdir_y` as it is, and many
    /// records hold a negative one; RE 1's is twelve bits.
    pub fn facing(&self) -> u16 {
        if self.re2.is_some() {
            self.next_angle as u16
        } else {
            self.next_angle as u16 & 0x0FFF
        }
    }
}

/// A room change requested by a door.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoomTransition {
    /// Room to load.
    pub target: RoomId,
    /// Player spawn position in the target room.
    pub pos: [i32; 3],
    /// Player spawn facing in the target room.
    pub angle: u16,
}

/// A mask-group visibility change requested by `aot_switch` (SCD 0x25).
///
/// The engine applies pending toggles to the current camera cut's
/// [`MaskLayer`](crate::render::MaskLayer) bits after the scripts run. They
/// last until a camera next goes on screen, which rebuilds the table with
/// every group on (`cut_set`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaskToggle {
    /// One-based mask group id.
    pub group: u8,
    /// Whether the group should be visible.
    pub active: bool,
}

/// One frame's special-room-light overlay (`0x1C`): a saturated mask colour
/// blended over the frame at `alpha`, `draws` times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpecialLight {
    /// Saturated per-channel mask colour.
    pub color: [u8; 3],
    /// Blend alpha (the original's sprite alpha).
    pub alpha: u8,
    /// Times the original draws the rect (2 in the guardhouse control room).
    pub draws: u8,
}

/// Stage digit of the courtyard (1-based; the original's 0-indexed stage 2).
const COURTYARD_STAGE: u8 = 3;
/// Courtyard fountain room, whose camera 3 doubles the overlay channels.
const ROOM_FOUNTAIN: u8 = 0x05;
/// Guardhouse control room, which draws the overlay twice.
const ROOM_CONTROL_ROOM: u8 = 0x11;
/// Courtyard water gate.
const ROOM_WATER_GATE: u8 = 0x01;
/// Courtyard falls.
const ROOM_FALLS: u8 = 0x02;
/// Courtyard garden.
const ROOM_COURTYARD_GARDEN: u8 = 0x00;
/// Courtyard boulder 2 passage.
const ROOM_BOULDER_2_PASSAGE: u8 = 0x0F;
/// Courtyard elevator to the laboratory.
const ROOM_ELEVATOR_TO_LABORATORY: u8 = 0x10;
/// Laboratory entry hall.
const ROOM_LABORATORY_ENTRY: u8 = 0x00;

/// The original's suppressions of the special-room-light fade: (stage, room,
/// camera) triples whose scenes never draw it.
fn special_light_suppressed(id: RoomId, camera: usize) -> bool {
    if id.stage == COURTYARD_STAGE {
        if id.room == ROOM_COURTYARD_GARDEN || id.room == ROOM_WATER_GATE || id.room == ROOM_FALLS {
            return true;
        }
        if id.room == ROOM_FOUNTAIN && camera == 0 {
            return true;
        }
        if id.room == ROOM_BOULDER_2_PASSAGE && camera == 1 {
            return true;
        }
        if id.room == ROOM_ELEVATOR_TO_LABORATORY && camera == 0 {
            return true;
        }
    }
    id.stage == LABORATORY_STAGE && id.room == ROOM_LABORATORY_ENTRY
}

/// The sound an [`EntitySound`] plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SoundName {
    /// A named room/global sound, played from `se/{name}.wav`, or a pack stem
    /// when it holds a `/` (the player characters' own sounds).
    Room(&'static str),
    /// Enemy sound slot `slot` of entity id `id`. The engine resolves it
    /// through the enemy's own sound files (see
    /// [`crate::sfx::enemy_sound_stems`]) when the cue plays.
    Enemy { id: u8, slot: u8 },
}

impl SoundName {
    /// The room sound name, or `None` for an enemy sound slot.
    pub fn room(self) -> Option<&'static str> {
        match self {
            SoundName::Room(name) => Some(name),
            SoundName::Enemy { .. } => None,
        }
    }
}

impl From<&'static str> for SoundName {
    fn from(name: &'static str) -> Self {
        SoundName::Room(name)
    }
}

impl PartialEq<&str> for SoundName {
    fn eq(&self, other: &&str) -> bool {
        matches!(self, SoundName::Room(name) if name == other)
    }
}

/// One 3D entity sound cue queued by an NPC handler (the original's
/// `PlayEntitySnd`), already resolved to a sound and position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntitySound {
    /// The sound to play: a room sound name or an enemy sound slot.
    pub name: SoundName,
    /// The mixer bank the cue plays through: 0 room SFX, 1 weapon/menu,
    /// 2 enemy/room table, 3 character table.
    pub bank: u8,
    /// The entity bank slot (room sound column) the cue plays through.
    pub column: u8,
    /// `Snd_em` (0x0047fca0): only the pan is set, so the cue plays at its
    /// bank's held volume. `PlayEntitySnd`/`Play3DSnd` set the volume too.
    pub pan_only: bool,
    /// World position the sound plays at.
    pub pos: [i32; 3],
}

/// One interaction recorded by the room action layer for tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoomInteraction {
    /// Room action slot that fired.
    pub slot: u8,
    /// Action kind.
    pub kind: RoomActionKind,
    /// Message id when the interaction opens a message.
    pub message: Option<u16>,
}

/// Which item-viewer menu mode a pending main-state flag asks the engine to
/// open (the original's `main_menu` modes 3, 4, 6 and 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemViewKind {
    /// A ground pick-up (`set_key_flag`, `MSF_MENU_ITEM_VIEW`): the item
    /// model intro, then global 0xC0's yes/no prompt (or 0xC2 when the
    /// inventory has no room).
    Take,
    /// A scripted `give_item` (`MSF_MENU_GOT_ITEM`): the item model intro,
    /// then global 0xC1's "you got it" line, with the award when it closes.
    GotItem,
    /// A document (`set_room_event_flag`, `MSF_PICKUP_SCREEN`): the original
    /// runs its file-list screen; the port opens the FILE reader on the entry,
    /// then shows global 0xC6 and files it.
    Document,
    /// A door key used down to an empty stack (`use_room_action_item`'s
    /// `MSF_MENU_KEY_DEPLETED`): the selected key's model intro, then global
    /// 0xC7's discard prompt. The original's mode 1 becomes mode 6 for any
    /// selected id above `ITEM_OIL` (MainMenu.cpp:366) and drops into the
    /// status screen once the viewer closes (MainMenu.cpp:558).
    DiscardKey,
    /// The same flag raised by a room script over a selected weapon or other
    /// id up to `ITEM_OIL`, or with nothing selected (116's shotgun rack,
    /// 308's flamethrower hook, 30B and 30D): mode 1 stays mode 1, global
    /// 0xC4's put-down prompt with no model viewer (MainMenu.cpp:464), whose
    /// Yes runs post-action 1 ([`GameState::use_selected_item`]) and records
    /// the used item for the script's `testitem`. The menu closes back to the
    /// game once the prompt clears (MainMenu.cpp:523).
    PutDown,
}

/// A pending item-viewer request read from the main-state flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemViewRequest {
    /// The room action slot the viewer will award or file. The discard
    /// prompt works on the selected item instead and leaves it 0.
    pub slot: u8,
    /// Which viewer flow the flags selected.
    pub kind: ItemViewKind,
}

/// A reach animation queued by a gated action-key press.
///
/// The original's `set_key_flag`/`set_room_event_flag` return 1 when their
/// entry's gating word is nonzero, which routes the press into
/// `player_behavior_0c_interact`; the completion then re-raises the item
/// viewer flag for the recorded entry. The request carries the entry's slot
/// and handler byte so [`GameState::complete_reach`] can pick the right flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReachRequest {
    /// Room action slot the reach belongs to.
    pub slot: u8,
    /// The entry's handler byte: 0x0D selects the document screen.
    pub handler: u8,
}

/// One SCA collision volume record: the cylinder radius, half-height and the
/// entity-local centre offset. The first volume of an entity lives in its
/// `sca_radius`/`sca_half_height`/`sca_offset` fields; a second profile
/// volume is stored in [`Entity::sca2`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScaVolume {
    /// Cylinder radius.
    pub radius: i16,
    /// Cylinder half-height.
    pub half_height: i16,
    /// Entity-local centre offset.
    pub offset: [i16; 3],
}

pub mod clock2;
pub mod computer2;
pub mod door2;
mod entity;
pub mod ex_door2;
pub mod exb_opening2;
pub mod hikidashi2;
pub mod item_get2;
pub mod itembox2;
pub mod objects2;
pub mod pad_repeat;
pub mod pl_change2;
pub mod save2;
pub mod status2;
pub use entity::{Entity, JointBlood, JointTrail, JointsBeforeHit, LimbPool, LookTargetRecord};

impl Entity {
    /// `JointSetColorTint`: the joint then draws unlit in `colour`.
    pub fn tint_joint(&mut self, joint: usize, colour: [u8; 3]) {
        if let Some(entry) = self.joint_colours.get_mut(joint) {
            *entry = colour;
            self.black_joints &= !(1 << joint);
            self.black_joints |= u32::from(colour == [0; 3]) << joint;
        }
    }

    /// The per-joint colours as the renderer takes them.
    pub fn mesh_joint_colours(&self) -> [[u8; 3]; 32] {
        let mut colours = crate::render::NO_JOINT_COLOURS;
        for (joint, (entry, colour)) in colours.iter_mut().zip(&self.joint_colours).enumerate() {
            if *colour != [0; 3] || self.black_joints & (1 << joint) != 0 {
                *entry = *colour;
            }
        }
        colours
    }

    /// The four state bytes at offset 0x84 as one dword (little-endian:
    /// state, ignore, action_behavior, action_state).
    pub fn state_word(&self) -> u32 {
        u32::from_le_bytes([
            self.state(),
            self.ignore(),
            self.action_behavior,
            self.action_state,
        ])
    }

    /// Store the four state bytes at offset 0x84 from one dword.
    pub fn set_state_word(&mut self, value: u32) {
        let bytes = value.to_le_bytes();
        self.set_state(bytes[0]);
        self.set_ignore(bytes[1]);
        self.action_behavior = bytes[2];
        self.action_state = bytes[3];
    }

    /// The joint flag byte at the joint struct's offset 0: bit 0 is the live
    /// active bit (inverted into the hidden mask) and bits 1-7 come from the
    /// gore-state store.
    pub fn joint_flag(&self, joint: usize) -> u8 {
        let active = u8::from(self.joint_flags & (1u32 << (joint & 31)) == 0);
        active | self.joint_flags_hi[joint & 31]
    }

    /// Store the joint flag byte: bit 0 drives the hidden mask, bits 1-7 the
    /// gore-state store.
    pub fn set_joint_flag(&mut self, joint: usize, value: u8) {
        let bit = 1u32 << (joint & 31);
        if value & 1 == 0 {
            self.joint_flags |= bit;
        } else {
            self.joint_flags &= !bit;
        }
        self.joint_flags_hi[joint & 31] = value & 0xFE;
    }

    /// The hidden-joint mask this tick's frame draws with.
    pub fn drawn_joint_flags(&self) -> u32 {
        self.joints_before_hit
            .as_ref()
            .map_or(self.joint_flags, |before| before.joint_flags)
    }

    /// The signed 16-bit turn accumulator at entity +0x170
    /// (`angle_turn_delta` + `move_timer`).
    pub fn zombie_turn_delta(&self) -> i16 {
        i16::from_le_bytes([self.angle_turn_delta, self.move_timer])
    }

    /// Store the turn accumulator at entity +0x170.
    pub fn set_zombie_turn_delta(&mut self, value: i16) {
        [self.angle_turn_delta, self.move_timer] = value.to_le_bytes();
    }

    /// The 16-bit movement word at entity +0x172 (`is_moving` +
    /// `move_max_steps`), which the zombie tests and ORs as one word.
    pub fn zombie_move_word(&self) -> u16 {
        u16::from_le_bytes([self.is_moving, self.move_max_steps])
    }

    /// Store the movement word at entity +0x172.
    pub fn set_zombie_move_word(&mut self, value: u16) {
        [self.is_moving, self.move_max_steps] = value.to_le_bytes();
    }

    /// The 16-bit part word at entity +0x174 (`splatter_flag` +
    /// `bob_speed`), the zombie's blood-physics gate.
    pub fn zombie_part_word(&self) -> u16 {
        u16::from_le_bytes([self.splatter_flag, self.bob_speed])
    }

    /// Store the part word at entity +0x174.
    pub fn set_zombie_part_word(&mut self, value: u16) {
        [self.splatter_flag, self.bob_speed] = value.to_le_bytes();
    }

    /// The 16-bit wander word at entity +0x17A, the high half of the
    /// fixed-position dword; the zombie reads it as `entity_update_wander_turn`'s
    /// `movement_dist`.
    pub fn zombie_wander_word(&self) -> u16 {
        (self.subpixel_pos_x as u32 >> 16) as u16
    }

    /// Store the wander word at entity +0x17A, preserving the two bytes below.
    pub fn set_zombie_wander_word(&mut self, value: u16) {
        self.subpixel_pos_x = (self.subpixel_pos_x & 0xFFFF) | ((u32::from(value) << 16) as i32);
    }

    /// Byte 0x178 of the fixed-position dword, the zombie's `subpixel_pos_x[0]`.
    pub fn zombie_unk_178(&self) -> u8 {
        self.subpixel_pos_x as u8
    }

    /// Store byte 0x178.
    pub fn set_zombie_unk_178(&mut self, value: u8) {
        self.subpixel_pos_x = (self.subpixel_pos_x & !0xFF) | i32::from(value);
    }

    /// Byte 0x179 of the fixed-position dword, the zombie's wander turn
    /// counter (an out-parameter of `entity_update_wander_turn`).
    pub fn zombie_unk_179(&self) -> u8 {
        (self.subpixel_pos_x as u32 >> 8) as u8
    }

    /// Store byte 0x179.
    pub fn set_zombie_unk_179(&mut self, value: u8) {
        self.subpixel_pos_x = (self.subpixel_pos_x & !0xFF00) | (i32::from(value) << 8);
    }

    /// The 32-bit value four adjacent scratch bytes spell, the view the
    /// fixed-point monster scratch re-reads byte fields through.
    fn scratch_i32(bytes: [u8; 4]) -> i32 {
        i32::from_le_bytes(bytes)
    }

    /// Store a 32-bit value over four adjacent scratch bytes.
    fn store_scratch_i32(a: &mut u8, b: &mut u8, c: &mut u8, d: &mut u8, value: i32) {
        let bytes = value.to_le_bytes();
        *a = bytes[0];
        *b = bytes[1];
        *c = bytes[2];
        *d = bytes[3];
    }

    /// The monster plant's signed 32-bit Manhattan distance at entity +0x16C
    /// (`MP_DIST`), a full-dword view over `attacking_direction` onward.
    pub fn mp_dist(&self) -> i32 {
        Self::scratch_i32([
            self.attacking_direction,
            self.dir_control_flags,
            self.tex_bank,
            self.seq_counter,
        ])
    }

    /// Store the plant's distance dword at entity +0x16C.
    pub fn set_mp_dist(&mut self, value: i32) {
        Self::store_scratch_i32(
            &mut self.attacking_direction,
            &mut self.dir_control_flags,
            &mut self.tex_bank,
            &mut self.seq_counter,
            value,
        );
    }

    /// The plant's 16-bit re-engage lockout at entity +0x170 (`MP_HOLDOFF`).
    pub fn mp_holdoff(&self) -> i16 {
        i16::from_le_bytes([self.angle_turn_delta, self.move_timer])
    }

    /// Store the plant's holdoff word at entity +0x170.
    pub fn set_mp_holdoff(&mut self, value: i16) {
        [self.angle_turn_delta, self.move_timer] = value.to_le_bytes();
    }

    /// The plant's 16-bit animation-end latch at entity +0x172 (`MP_ANIM_END`).
    pub fn mp_anim_end(&self) -> i16 {
        i16::from_le_bytes([self.is_moving, self.move_max_steps])
    }

    /// Store the plant's animation-end latch at entity +0x172.
    pub fn set_mp_anim_end(&mut self, value: i16) {
        [self.is_moving, self.move_max_steps] = value.to_le_bytes();
    }

    /// The plant's signed 16-bit segment cursor at entity +0x174 (`MP_SEG`).
    pub fn mp_seg(&self) -> i16 {
        i16::from_le_bytes([self.splatter_flag, self.bob_speed])
    }

    /// Store the plant's segment cursor at entity +0x174.
    pub fn set_mp_seg(&mut self, value: i16) {
        [self.splatter_flag, self.bob_speed] = value.to_le_bytes();
    }

    /// The plant's signed 16-bit strike/drain timer at entity +0x176
    /// (`MP_TIMER_A`), the `reaction_timer` word.
    pub fn mp_timer_a(&self) -> i16 {
        self.reaction_timer
    }

    /// Store the plant's first timer at entity +0x176.
    pub fn set_mp_timer_a(&mut self, value: i16) {
        self.reaction_timer = value;
    }

    /// The plant's signed 16-bit tint timer at entity +0x178 (`MP_TIMER_B`),
    /// the low half of the fixed-position dword.
    pub fn mp_timer_b(&self) -> i16 {
        self.subpixel_pos_x as u16 as i16
    }

    /// Store the plant's second timer at entity +0x178.
    pub fn set_mp_timer_b(&mut self, value: i16) {
        self.subpixel_pos_x = (self.subpixel_pos_x & !0xFFFF) | (u32::from(value as u16) as i32);
    }

    /// The plant's signed 16-bit idle-sway countdown at entity +0x17A
    /// (`MP_FIDGET`), the high half of the fixed-position dword.
    pub fn mp_fidget(&self) -> i16 {
        (self.subpixel_pos_x >> 16) as u16 as i16
    }

    /// Store the plant's fidget countdown at entity +0x17A.
    pub fn set_mp_fidget(&mut self, value: i16) {
        self.subpixel_pos_x =
            (self.subpixel_pos_x & 0xFFFF) | ((u32::from(value as u16)) << 16) as i32;
    }

    /// The plant's signed 16-bit alerted latch at entity +0x17C (`MP_ALERTED`).
    pub fn mp_alerted(&self) -> i16 {
        i16::from_le_bytes([self.action_speed, self.hit_threshold])
    }

    /// Store the plant's alerted latch at entity +0x17C.
    pub fn set_mp_alerted(&mut self, value: i16) {
        [self.action_speed, self.hit_threshold] = value.to_le_bytes();
    }

    /// The plant's saved yaw / tint steps at entity +0x17E (`MP_ANGLE_BK`).
    pub fn mp_angle_bk(&self) -> i16 {
        i16::from_le_bytes([self.behavior_step, self.action_counter])
    }

    /// Store the plant's saved yaw at entity +0x17E.
    pub fn set_mp_angle_bk(&mut self, value: i16) {
        [self.behavior_step, self.action_counter] = value.to_le_bytes();
    }

    /// The plant's lunge side / green tint steps at entity +0x180
    /// (`MP_SWERVE`).
    pub fn mp_swerve(&self) -> i16 {
        i16::from_le_bytes([self.move_speed_byte, self.turn_speed])
    }

    /// Store the plant's lunge side at entity +0x180.
    pub fn set_mp_swerve(&mut self, value: i16) {
        [self.move_speed_byte, self.turn_speed] = value.to_le_bytes();
    }

    /// The plant's ground-shadow word at entity +0x182 (`MP_SHADOW`), bit 0
    /// gating the fade sprite.
    pub fn mp_shadow(&self) -> i16 {
        i16::from_le_bytes([self.internal_timer, self.scratch_183])
    }

    /// Store the plant's shadow word at entity +0x182.
    pub fn set_mp_shadow(&mut self, value: i16) {
        [self.internal_timer, self.scratch_183] = value.to_le_bytes();
    }

    /// The plant's signed 16-bit hit counter at entity +0x188 (`MP_HITS`).
    pub fn mp_hits(&self) -> i16 {
        i16::from_le_bytes([self.stagger_timer, self.scratch_189])
    }

    /// Store the plant's hit counter at entity +0x188.
    pub fn set_mp_hits(&mut self, value: i16) {
        [self.stagger_timer, self.scratch_189] = value.to_le_bytes();
    }

    /// The plant's behaviour/step word at entity +0x86 (`MP_STEP16`), written
    /// as one 16-bit store in three places.
    pub fn mp_step_word(&self) -> u16 {
        u16::from_le_bytes([self.action_behavior, self.action_state])
    }

    /// Store the plant's behaviour/step word at entity +0x86.
    pub fn set_mp_step_word(&mut self, value: u16) {
        [self.action_behavior, self.action_state] = value.to_le_bytes();
    }

    /// The computer arm's X velocity at entity +0x16C (16.16 fixed point).
    pub fn arm_vel_x(&self) -> i32 {
        Self::scratch_i32([
            self.attacking_direction,
            self.dir_control_flags,
            self.tex_bank,
            self.seq_counter,
        ])
    }

    /// Store the arm's X velocity at entity +0x16C.
    pub fn set_arm_vel_x(&mut self, value: i32) {
        Self::store_scratch_i32(
            &mut self.attacking_direction,
            &mut self.dir_control_flags,
            &mut self.tex_bank,
            &mut self.seq_counter,
            value,
        );
    }

    /// The computer arm's Z velocity at entity +0x170 (16.16 fixed point).
    pub fn arm_vel_z(&self) -> i32 {
        Self::scratch_i32([
            self.angle_turn_delta,
            self.move_timer,
            self.is_moving,
            self.move_max_steps,
        ])
    }

    /// Store the arm's Z velocity at entity +0x170.
    pub fn set_arm_vel_z(&mut self, value: i32) {
        Self::store_scratch_i32(
            &mut self.angle_turn_delta,
            &mut self.move_timer,
            &mut self.is_moving,
            &mut self.move_max_steps,
            value,
        );
    }

    /// The computer arm's X position at entity +0x174 (16.16 fixed point).
    pub fn arm_pos_x(&self) -> i32 {
        let timer = self.reaction_timer.to_le_bytes();
        Self::scratch_i32([self.splatter_flag, self.bob_speed, timer[0], timer[1]])
    }

    /// Store the arm's X position at entity +0x174.
    pub fn set_arm_pos_x(&mut self, value: i32) {
        let bytes = value.to_le_bytes();
        self.splatter_flag = bytes[0];
        self.bob_speed = bytes[1];
        self.reaction_timer = i16::from_le_bytes([bytes[2], bytes[3]]);
    }

    /// The computer arm's Z position at entity +0x178 (16.16 fixed point),
    /// the fixed-position dword.
    pub fn arm_pos_z(&self) -> i32 {
        self.subpixel_pos_x
    }

    /// Store the arm's Z position at entity +0x178.
    pub fn set_arm_pos_z(&mut self, value: i32) {
        self.subpixel_pos_x = value;
    }

    /// The left arm's Y position at entity +0x17C (16.16 fixed point, em1015
    /// command 7's floor drop).
    pub fn arm_y(&self) -> i32 {
        Self::scratch_i32([
            self.action_speed,
            self.hit_threshold,
            self.behavior_step,
            self.action_counter,
        ])
    }

    /// Store the arm's Y position at entity +0x17C.
    pub fn set_arm_y(&mut self, value: i32) {
        Self::store_scratch_i32(
            &mut self.action_speed,
            &mut self.hit_threshold,
            &mut self.behavior_step,
            &mut self.action_counter,
            value,
        );
    }

    /// The left arm's Y velocity at entity +0x180 (16.16 fixed point).
    pub fn arm_vel_y(&self) -> i32 {
        Self::scratch_i32([
            self.move_speed_byte,
            self.turn_speed,
            self.internal_timer,
            self.scratch_183,
        ])
    }

    /// Store the arm's Y velocity at entity +0x180.
    pub fn set_arm_vel_y(&mut self, value: i32) {
        Self::store_scratch_i32(
            &mut self.move_speed_byte,
            &mut self.turn_speed,
            &mut self.internal_timer,
            &mut self.scratch_183,
            value,
        );
    }

    /// The arm's signed frame-gate word at entity +0x184 (`ARM_GATE`), the low
    /// half of the state-mirror dword.
    pub fn arm_gate(&self) -> i16 {
        self.state_mirror as u16 as i16
    }

    /// Store the arm's frame-gate word at entity +0x184, preserving the two
    /// bytes above.
    pub fn set_arm_gate(&mut self, value: i16) {
        self.state_mirror = (self.state_mirror & !0xFFFF) | u32::from(value as u16);
    }
}

impl Entity {
    /// Plant 42's signed 8-bit idle yaw jitter at entity +0x16C
    /// (`attacking_direction` re-read at byte width).
    pub fn p42_yaw_jitter(&self) -> i8 {
        self.attacking_direction as i8
    }

    /// Store the idle yaw jitter at entity +0x16C.
    pub fn set_p42_yaw_jitter(&mut self, value: i8) {
        self.attacking_direction = value as u8;
    }

    /// Plant 42's signed 8-bit idle roll jitter at entity +0x16D.
    pub fn p42_roll_jitter(&self) -> i8 {
        self.dir_control_flags as i8
    }

    /// Store the idle roll jitter at entity +0x16D.
    pub fn set_p42_roll_jitter(&mut self, value: i8) {
        self.dir_control_flags = value as u8;
    }

    /// Plant 42's signed 16-bit suspend oscillator A at entity +0x16E.
    pub fn p42_osc_a(&self) -> i16 {
        i16::from_le_bytes([self.tex_bank, self.seq_counter])
    }

    /// Store the suspend oscillator A at entity +0x16E.
    pub fn set_p42_osc_a(&mut self, value: i16) {
        [self.tex_bank, self.seq_counter] = value.to_le_bytes();
    }

    /// Plant 42's signed 16-bit suspend oscillator B at entity +0x170.
    pub fn p42_osc_b(&self) -> i16 {
        i16::from_le_bytes([self.angle_turn_delta, self.move_timer])
    }

    /// Store the suspend oscillator B at entity +0x170.
    pub fn set_p42_osc_b(&mut self, value: i16) {
        [self.angle_turn_delta, self.move_timer] = value.to_le_bytes();
    }

    /// Plant 42's signed 16-bit sweep step at entity +0x172.
    pub fn p42_step(&self) -> i16 {
        i16::from_le_bytes([self.is_moving, self.move_max_steps])
    }

    /// Store the sweep step at entity +0x172.
    pub fn set_p42_step(&mut self, value: i16) {
        [self.is_moving, self.move_max_steps] = value.to_le_bytes();
    }

    /// Plant 42's sweep direction byte at entity +0x174.
    pub fn p42_sweep_dir(&self) -> u8 {
        self.splatter_flag
    }

    /// Store the sweep direction at entity +0x174.
    pub fn set_p42_sweep_dir(&mut self, value: u8) {
        self.splatter_flag = value;
    }

    /// Plant 42's active grab joint (a signed byte) at entity +0x175.
    pub fn p42_grab_joint(&self) -> i8 {
        self.bob_speed as i8
    }

    /// Store the active grab joint at entity +0x175.
    pub fn set_p42_grab_joint(&mut self, value: i8) {
        self.bob_speed = value as u8;
    }

    /// Plant 42's first effect timer at entity +0x176 (the low byte of the
    /// shared reaction word).
    pub fn p42_fx_timer_a(&self) -> u8 {
        self.reaction_timer as u8
    }

    /// Store the first effect timer at entity +0x176.
    pub fn set_p42_fx_timer_a(&mut self, value: u8) {
        self.reaction_timer = (self.reaction_timer & !0xFF) | i16::from(value);
    }

    /// Plant 42's second effect timer at entity +0x177.
    pub fn p42_fx_timer_b(&self) -> u8 {
        (self.reaction_timer >> 8) as u8
    }

    /// Store the second effect timer at entity +0x177.
    pub fn set_p42_fx_timer_b(&mut self, value: u8) {
        self.reaction_timer = (self.reaction_timer & 0x00FF) | ((u16::from(value) << 8) as i16);
    }

    /// Plant 42's 32-bit player distance at entity +0x17C (`p42_dist`, read as
    /// a full dword over the four scratch bytes).
    pub fn p42_dist(&self) -> u32 {
        u32::from_le_bytes([
            self.action_speed,
            self.hit_threshold,
            self.behavior_step,
            self.action_counter,
        ])
    }

    /// Store the player distance dword at entity +0x17C.
    pub fn set_p42_dist(&mut self, value: u32) {
        let bytes = value.to_le_bytes();
        self.action_speed = bytes[0];
        self.hit_threshold = bytes[1];
        self.behavior_step = bytes[2];
        self.action_counter = bytes[3];
    }

    /// Plant 42's signed 16-bit ambient life timer at entity +0x180.
    pub fn p42_life(&self) -> i16 {
        i16::from_le_bytes([self.move_speed_byte, self.turn_speed])
    }

    /// Store the ambient life timer at entity +0x180.
    pub fn set_p42_life(&mut self, value: i16) {
        [self.move_speed_byte, self.turn_speed] = value.to_le_bytes();
    }

    /// Plant 42's signed death-phase counter at entity +0x182.
    pub fn p42_death_counter(&self) -> i8 {
        self.internal_timer as i8
    }

    /// Store the death-phase counter at entity +0x182.
    pub fn set_p42_death_counter(&mut self, value: i8) {
        self.internal_timer = value as u8;
    }

    /// Plant 42's signed bounce counter at entity +0x183.
    pub fn p42_pod_counter(&self) -> i8 {
        self.scratch_183 as i8
    }

    /// Store the bounce counter at entity +0x183.
    pub fn set_p42_pod_counter(&mut self, value: i8) {
        self.scratch_183 = value as u8;
    }

    /// Plant 42's signed 16-bit frame timer at entity +0xC4 (`action_ticks`
    /// re-read at word width).
    pub fn p42_ticks(&self) -> i16 {
        self.action_ticks_counter as i16
    }

    /// Store the frame timer at entity +0xC4.
    pub fn set_p42_ticks(&mut self, value: i16) {
        self.action_ticks_counter = value as u16;
    }
}

impl Entity {
    /// Yawn's signed 8-bit turn accelerator at entity +0x16C.
    pub fn yawn_turn_accel(&self) -> i8 {
        self.attacking_direction as i8
    }

    /// Store the turn accelerator at entity +0x16C.
    pub fn set_yawn_turn_accel(&mut self, value: i8) {
        self.attacking_direction = value as u8;
    }

    /// Yawn's form byte at entity +0x16E (`0` juvenile, `1` grown).
    pub fn yawn_form(&self) -> u8 {
        self.tex_bank
    }

    /// Store the form byte at entity +0x16E.
    pub fn set_yawn_form(&mut self, value: u8) {
        self.tex_bank = value;
    }

    /// Yawn's consecutive-bite counter at entity +0x16F.
    pub fn yawn_bites(&self) -> u8 {
        self.seq_counter
    }

    /// Store the bite counter at entity +0x16F.
    pub fn set_yawn_bites(&mut self, value: u8) {
        self.seq_counter = value;
    }

    /// Yawn's signed 16-bit model scale ramp at entity +0x170 (the swallow
    /// grab and the death shrink).
    pub fn yawn_scale_ramp(&self) -> i16 {
        i16::from_le_bytes([self.angle_turn_delta, self.move_timer])
    }

    /// Store the scale ramp at entity +0x170.
    pub fn set_yawn_scale_ramp(&mut self, value: i16) {
        [self.angle_turn_delta, self.move_timer] = value.to_le_bytes();
    }

    /// Yawn's signed 16-bit XZ speed at entity +0x172, driven by the turn
    /// accelerator.
    pub fn yawn_speed(&self) -> i16 {
        i16::from_le_bytes([self.is_moving, self.move_max_steps])
    }

    /// Store the XZ speed at entity +0x172.
    pub fn set_yawn_speed(&mut self, value: i16) {
        [self.is_moving, self.move_max_steps] = value.to_le_bytes();
    }

    /// Yawn's signed 16-bit ground height at entity +0x174, captured from
    /// joint 7's world Y at init and re-read by the animator's anchor.
    pub fn yawn_ground_y(&self) -> i16 {
        i16::from_le_bytes([self.splatter_flag, self.bob_speed])
    }

    /// Store the ground height at entity +0x174.
    pub fn set_yawn_ground_y(&mut self, value: i16) {
        [self.splatter_flag, self.bob_speed] = value.to_le_bytes();
    }

    /// Yawn's signed 16-bit death shrink ramp at entity +0x176.
    pub fn yawn_shrink(&self) -> i16 {
        self.reaction_timer
    }

    /// Store the death shrink ramp at entity +0x176.
    pub fn set_yawn_shrink(&mut self, value: i16) {
        self.reaction_timer = value;
    }

    /// Yawn's saved state word at entity +0x178, restored when a hit reaction
    /// ends.
    pub fn yawn_state_bk(&self) -> u32 {
        self.subpixel_pos_x as u32
    }

    /// Store the saved state word at entity +0x178.
    pub fn set_yawn_state_bk(&mut self, value: u32) {
        self.subpixel_pos_x = value as i32;
    }

    /// Yawn's signed bite direction byte at entity +0x17C (`0xFF` right after
    /// a connect).
    pub fn yawn_bite_dir(&self) -> i8 {
        self.action_speed as i8
    }

    /// Store the bite direction at entity +0x17C.
    pub fn set_yawn_bite_dir(&mut self, value: i8) {
        self.action_speed = value as u8;
    }

    /// Yawn's post-bite recovery timer at entity +0x17D (bit 7 marks an
    /// interrupted bite).
    pub fn yawn_recovery(&self) -> u8 {
        self.hit_threshold
    }

    /// Store the recovery timer at entity +0x17D.
    pub fn set_yawn_recovery(&mut self, value: u8) {
        self.hit_threshold = value;
    }

    /// Yawn's waypoint index at entity +0x17E (the patrol/flee/retreat
    /// paths).
    pub fn yawn_path_index(&self) -> u8 {
        self.behavior_step
    }

    /// Store the waypoint index at entity +0x17E.
    pub fn set_yawn_path_index(&mut self, value: u8) {
        self.behavior_step = value;
    }

    /// Yawn's "player nearly dead" flag at entity +0x17F, forcing the
    /// rear-up.
    pub fn yawn_nearly_dead(&self) -> u8 {
        self.action_counter
    }

    /// Store the nearly-dead flag at entity +0x17F.
    pub fn set_yawn_nearly_dead(&mut self, value: u8) {
        self.action_counter = value;
    }

    /// Yawn's unsigned 16-bit death sparkle timer at entity +0x180.
    pub fn yawn_sparkle(&self) -> u16 {
        u16::from_le_bytes([self.move_speed_byte, self.turn_speed])
    }

    /// Store the sparkle timer at entity +0x180.
    pub fn set_yawn_sparkle(&mut self, value: u16) {
        [self.move_speed_byte, self.turn_speed] = value.to_le_bytes();
    }

    /// Yawn's signed wall-stuck counter at entity +0x182.
    pub fn yawn_stuck(&self) -> i8 {
        self.internal_timer as i8
    }

    /// Store the wall-stuck counter at entity +0x182.
    pub fn set_yawn_stuck(&mut self, value: i8) {
        self.internal_timer = value as u8;
    }

    /// Yawn's signed wall-stuck cooldown at entity +0x183.
    pub fn yawn_stuck_cool(&self) -> i8 {
        self.scratch_183 as i8
    }

    /// Store the wall-stuck cooldown at entity +0x183.
    pub fn set_yawn_stuck_cool(&mut self, value: i8) {
        self.scratch_183 = value as u8;
    }

    /// Yawn's signed hiss/dust timer at entity +0x184.
    pub fn yawn_hiss(&self) -> i8 {
        self.wasp_respawns as i8
    }

    /// Store the hiss/dust timer at entity +0x184.
    pub fn set_yawn_hiss(&mut self, value: i8) {
        self.wasp_respawns = value as u8;
    }

    /// Yawn's signed bite cooldown at entity +0x185, decremented by the
    /// gated head update.
    pub fn yawn_bite_cool(&self) -> i8 {
        self.scratch_185 as i8
    }

    /// Store the bite cooldown at entity +0x185.
    pub fn set_yawn_bite_cool(&mut self, value: i8) {
        self.scratch_185 = value as u8;
    }

    /// The Tyrant's pad phase counter at entity +0x16D, incremented and wrapped
    /// at `0x1D` every gated frame.
    pub fn ty_pad_counter(&self) -> u8 {
        self.dir_control_flags
    }

    /// Store the pad phase counter at entity +0x16D.
    pub fn set_ty_pad_counter(&mut self, value: u8) {
        self.dir_control_flags = value;
    }

    /// The Tyrant's hit mask at entity +0x16E: which attack has already
    /// connected this swing, plus the `0x80` "would have killed" latch.
    pub fn ty_hit_mask(&self) -> u8 {
        self.tex_bank
    }

    /// Store the hit mask at entity +0x16E.
    pub fn set_ty_hit_mask(&mut self, value: u8) {
        self.tex_bank = value;
    }

    /// The Tyrant's look-at mode / attack repause byte at entity +0x16F.
    pub fn ty_look_mode(&self) -> u8 {
        self.seq_counter
    }

    /// Store the look-at mode at entity +0x16F.
    pub fn set_ty_look_mode(&mut self, value: u8) {
        self.seq_counter = value;
    }

    /// The Tyrant's state-word backup at entity +0x174: the dword state 2
    /// restores. It re-views `splatter_flag`/`bob_speed`/`reaction_timer`, the
    /// zombie's stored position.
    pub fn ty_state_bk(&self) -> u32 {
        self.stored_pos_x() as u32
    }

    /// Store the state-word backup at entity +0x174.
    pub fn set_ty_state_bk(&mut self, value: u32) {
        self.set_stored_pos_x(value as i32);
    }

    /// The Tyrant's render/AI flags at entity +0x179 (bit 0 the ground shadow,
    /// bit 1 the live look-at, bit 2 the connected-sound latch, bit 3 hidden).
    pub fn ty_flags(&self) -> u8 {
        (self.subpixel_pos_x >> 8) as u8
    }

    /// Store the Tyrant's render/AI flags at entity +0x179.
    pub fn set_ty_flags(&mut self, value: u8) {
        self.subpixel_pos_x = (self.subpixel_pos_x & !0x0000_FF00) | (i32::from(value) << 8);
    }

    /// The Tyrant's attack repause at entity +0x17F (`0x5A` after init).
    pub fn ty_repause(&self) -> i8 {
        self.action_counter as i8
    }

    /// Store the attack repause at entity +0x17F.
    pub fn set_ty_repause(&mut self, value: i8) {
        self.action_counter = value as u8;
    }

    /// The Tyrant's rocket-launcher latch at entity +0x180 (`| 0x80` once the
    /// player equips item 10).
    pub fn ty_rocket_flag(&self) -> u8 {
        self.move_speed_byte
    }

    /// Store the rocket-launcher latch at entity +0x180.
    pub fn set_ty_rocket_flag(&mut self, value: u8) {
        self.move_speed_byte = value;
    }

    /// The Tyrant's combo cooldown at entity +0x181 (set to `0xD2` when an
    /// attack connects or repauses).
    pub fn ty_cooldown(&self) -> u8 {
        self.turn_speed
    }

    /// Store the combo cooldown at entity +0x181.
    pub fn set_ty_cooldown(&mut self, value: u8) {
        self.turn_speed = value;
    }

    /// The Tyrant's crowd counter at entity +0x182: a signed byte counting the
    /// frames the player has stayed inside 4000, wedging above `0x78`.
    pub fn ty_crowd(&self) -> i8 {
        self.internal_timer as i8
    }

    /// Store the crowd counter at entity +0x182.
    pub fn set_ty_crowd(&mut self, value: i8) {
        self.internal_timer = value as u8;
    }

    /// The Tyrant's close-range counter at entity +0x183 (`0x3C` once wedged;
    /// the double-turn and forced-slash gate).
    pub fn ty_close(&self) -> u8 {
        self.scratch_183
    }

    /// Store the close-range counter at entity +0x183.
    pub fn set_ty_close(&mut self, value: u8) {
        self.scratch_183 = value;
    }

    /// The Tyrant's movement-distance word at entity +0x17C: the room
    /// collision's travelled distance, read unsigned, and the SCD walk's
    /// heading store.
    pub fn ty_walk_dist(&self) -> u16 {
        self.groan_timer() as u16
    }

    /// Store the movement-distance word at entity +0x17C.
    pub fn set_ty_walk_dist(&mut self, value: u16) {
        self.set_groan_timer(value as i16);
    }
}

impl Entity {
    /// The hunter's signed speed view at entity +0xC2 (`H_SPEED_W`): the
    /// original reads the same word as a `short` in the ballistic calls.
    pub fn hunter_speed(&self) -> i16 {
        self.move_speed_current as i16
    }

    /// Store `H_SPEED_W`.
    pub fn set_hunter_speed(&mut self, value: i16) {
        self.move_speed_current = value as u16;
    }

    /// The hunter's signed tick word at entity +0xC4 (`H_TICKS`).
    pub fn hunter_ticks(&self) -> i16 {
        self.action_ticks_counter as i16
    }

    /// Store `H_TICKS`.
    pub fn set_hunter_ticks(&mut self, value: i16) {
        self.action_ticks_counter = value as u16;
    }

    /// The hunter's path latch at entity +0x170 (`H_PATH_LATCH`), a signed
    /// word over `angle_turn_delta`/`move_timer`; the behaviour driver latches
    /// the pathfinder result here and the variant code reads it.
    pub fn hunter_path_latch(&self) -> i16 {
        self.zombie_turn_delta()
    }

    /// Store `H_PATH_LATCH`.
    pub fn set_hunter_path_latch(&mut self, value: i16) {
        self.set_zombie_turn_delta(value);
    }

    /// The hunter's grab word at entity +0x172 (`H_GRAB_WORD`), a signed word
    /// over `is_moving`/`move_max_steps`.
    pub fn hunter_grab_word(&self) -> i16 {
        self.zombie_move_word() as i16
    }

    /// Store `H_GRAB_WORD`.
    pub fn set_hunter_grab_word(&mut self, value: i16) {
        self.set_zombie_move_word(value as u16);
    }

    /// The hunter's pounce target X at entity +0x178 (`H_TARGET_X`), the low
    /// signed half of the fixed-position dword.
    pub fn hunter_target_x(&self) -> i16 {
        self.subpixel_pos_x as u16 as i16
    }

    /// Store `H_TARGET_X`, preserving the target-Z half above it.
    pub fn set_hunter_target_x(&mut self, value: i16) {
        self.subpixel_pos_x = (self.subpixel_pos_x & !0xFFFF) | i32::from(value as u16);
    }

    /// The hunter's pounce target Z at entity +0x17A (`H_TARGET_Z`), the high
    /// signed half of the fixed-position dword.
    pub fn hunter_target_z(&self) -> i16 {
        (self.subpixel_pos_x as u32 >> 16) as u16 as i16
    }

    /// Store `H_TARGET_Z`, preserving the target-X half below it.
    pub fn set_hunter_target_z(&mut self, value: i16) {
        self.subpixel_pos_x = (self.subpixel_pos_x & 0xFFFF) | ((i32::from(value as u16)) << 16);
    }

    /// The hunter's mouth-joint selector at entity +0x17C (`H_JOINT_SEL`).
    pub fn hunter_joint_sel(&self) -> u16 {
        u16::from_le_bytes([self.action_speed, self.hit_threshold])
    }

    /// Store `H_JOINT_SEL`.
    pub fn set_hunter_joint_sel(&mut self, value: u16) {
        [self.action_speed, self.hit_threshold] = value.to_le_bytes();
    }

    /// The hunter's wander movement word at entity +0x17E (`H_STEP_WORD`),
    /// the room resolver's travel distance.
    pub fn hunter_step_word(&self) -> u16 {
        u16::from_le_bytes([self.behavior_step, self.action_counter])
    }

    /// Store `H_STEP_WORD`.
    pub fn set_hunter_step_word(&mut self, value: u16) {
        [self.behavior_step, self.action_counter] = value.to_le_bytes();
    }

    /// The hunter's room-hit latch at entity +0x180 (`H_ROOM_HIT`), which the
    /// chase also passes to the wander-turn steering as its control byte.
    pub fn hunter_room_hit(&self) -> u8 {
        self.move_speed_byte
    }

    /// Store `H_ROOM_HIT`.
    pub fn set_hunter_room_hit(&mut self, value: u8) {
        self.move_speed_byte = value;
    }

    /// The hunter's low-health pounce latch at entity +0x182.
    pub fn hunter_pounce_latch(&self) -> u8 {
        self.internal_timer
    }

    /// Store the pounce latch.
    pub fn set_hunter_pounce_latch(&mut self, value: u8) {
        self.internal_timer = value;
    }

    /// The hunter's damage-latch counter A at entity +0x183, decremented as a
    /// signed byte every frame.
    pub fn hunter_death_cnt_a(&self) -> u8 {
        self.scratch_183
    }

    /// Store the damage-latch counter A.
    pub fn set_hunter_death_cnt_a(&mut self, value: u8) {
        self.scratch_183 = value;
    }

    /// The hunter's damage-latch counter B at entity +0x184: two hits inside
    /// the A window break the swipe off into the sidestep.
    pub fn hunter_death_cnt_b(&self) -> u8 {
        self.wasp_respawns
    }

    /// Store the damage-latch counter B.
    pub fn set_hunter_death_cnt_b(&mut self, value: u8) {
        self.wasp_respawns = value;
    }

    /// The hunter's sidestep direction at entity +0x185, stored as the signed
    /// turn rolled `+ 2` and read back signed.
    pub fn hunter_strafe_dir(&self) -> u8 {
        self.scratch_185
    }

    /// Store the sidestep direction.
    pub fn set_hunter_strafe_dir(&mut self, value: u8) {
        self.scratch_185 = value;
    }

    /// The hunter's approach counter at entity +0x187, the 90-frame cap.
    pub fn hunter_approach_cnt(&self) -> u8 {
        self.scratch_187
    }

    /// Store the approach counter.
    pub fn set_hunter_approach_cnt(&mut self, value: u8) {
        self.scratch_187 = value;
    }

    /// The hunter's poise byte at entity +0x188, zeroed by the pouncer roll.
    pub fn hunter_poise(&self) -> u8 {
        self.stagger_timer
    }

    /// Store the poise byte.
    pub fn set_hunter_poise(&mut self, value: u8) {
        self.stagger_timer = value;
    }

    /// The hunter's re-pause latch at entity +0x189, 0x3C after a fresh path.
    pub fn hunter_repause(&self) -> u8 {
        self.scratch_189
    }

    /// Store the re-pause latch.
    pub fn set_hunter_repause(&mut self, value: u8) {
        self.scratch_189 = value;
    }

    /// The hunter's leap flag at entity +0x18A, the low byte of the shared
    /// word the crow uses as its altitude bias.
    pub fn hunter_leap_flag(&self) -> u8 {
        self.alt_bias as u16 as u8
    }

    /// Store the leap flag, preserving the byte above it.
    pub fn set_hunter_leap_flag(&mut self, value: u8) {
        self.alt_bias = ((self.alt_bias as u16 & 0xFF00) | u16::from(value)) as i16;
    }
}

impl Entity {
    /// The entity state byte (offset 0x84).
    pub fn state(&self) -> u8 {
        self.state_field as u8
    }

    /// Overwrite the entity state byte, keeping the ignore flag.
    pub fn set_state(&mut self, state: u8) {
        self.state_field = (self.state_field & 0xFF00) | u16::from(state);
    }

    /// Overwrite the byte at offset 0x8A: the player's `isBeingAttackedFlag`
    /// (slot 0, `player`) and every other entity's hit state. The port keeps
    /// the two in separate fields, so an SCD write to the byte picks by slot.
    pub fn set_byte_8a(&mut self, player: bool, value: u8) {
        if player {
            self.is_being_attacked = value;
        } else {
            self.hit_state = value;
        }
    }

    /// The player-ignore flag (offset 0x85).
    pub fn ignore(&self) -> u8 {
        (self.state_field >> 8) as u8
    }

    /// Overwrite the player-ignore flag, keeping the entity state.
    pub fn set_ignore(&mut self, ignore: u8) {
        self.state_field = (self.state_field & 0x00FF) | (u16::from(ignore) << 8);
    }

    /// Whether the entity's active/visible status bit is set.
    pub fn active(&self) -> bool {
        self.status_flags & ENTITY_STATUS_ACTIVE != 0
    }

    /// Raise or clear the active/visible status bit.
    pub fn set_active(&mut self, active: bool) {
        if active {
            self.status_flags |= ENTITY_STATUS_ACTIVE;
        } else {
            self.status_flags &= !ENTITY_STATUS_ACTIVE;
        }
    }

    /// The signed scratch word at entity +0x16C (low byte
    /// `attacking_direction`, high byte `dir_control_flags`). The original
    /// re-views the byte pair as one `short`; scripts use this accessor so the
    /// little-endian composition stays in Rust.
    pub fn writhe_velocity(&self) -> i16 {
        i16::from_le_bytes([self.attacking_direction, self.dir_control_flags])
    }

    /// Store the scratch word at entity +0x16C.
    pub fn set_writhe_velocity(&mut self, value: i16) {
        [self.attacking_direction, self.dir_control_flags] = value.to_le_bytes();
    }

    /// The signed scratch word at entity +0x16E (low byte `tex_bank`, high
    /// byte `seq_counter`).
    pub fn writhe_amplitude(&self) -> i16 {
        i16::from_le_bytes([self.tex_bank, self.seq_counter])
    }

    /// Store the scratch word at entity +0x16E.
    pub fn set_writhe_amplitude(&mut self, value: i16) {
        [self.tex_bank, self.seq_counter] = value.to_le_bytes();
    }

    /// The signed scratch word at entity +0x170 (low byte
    /// `angle_turn_delta`, high byte `move_timer`).
    pub fn tint_flashes(&self) -> i16 {
        i16::from_le_bytes([self.angle_turn_delta, self.move_timer])
    }

    /// Store the scratch word at entity +0x170.
    pub fn set_tint_flashes(&mut self, value: i16) {
        [self.angle_turn_delta, self.move_timer] = value.to_le_bytes();
    }

    /// The signed sound-cue timer word at entity +0x17C (low byte
    /// `action_speed`, high byte `hit_threshold`).
    pub fn groan_timer(&self) -> i16 {
        i16::from_le_bytes([self.action_speed, self.hit_threshold])
    }

    /// Store the sound-cue timer word at entity +0x17C.
    pub fn set_groan_timer(&mut self, value: i16) {
        [self.action_speed, self.hit_threshold] = value.to_le_bytes();
    }

    /// The signed wobble word at entity +0x17E (low byte `behavior_step`,
    /// high byte `action_counter`).
    pub fn sink_wobble(&self) -> i16 {
        i16::from_le_bytes([self.behavior_step, self.action_counter])
    }

    /// Store the wobble word at entity +0x17E.
    pub fn set_sink_wobble(&mut self, value: i16) {
        [self.behavior_step, self.action_counter] = value.to_le_bytes();
    }

    /// The 32-bit scratch dword at entity +0x174, little-endian over
    /// `splatter_flag`, `bob_speed` and `reaction_timer`. The original stores
    /// a frozen position here; scripts use this accessor so the three-field
    /// composition stays in Rust.
    pub fn stored_pos_x(&self) -> i32 {
        let timer = self.reaction_timer.to_le_bytes();
        i32::from_le_bytes([self.splatter_flag, self.bob_speed, timer[0], timer[1]])
    }

    /// Store the scratch dword at entity +0x174.
    pub fn set_stored_pos_x(&mut self, value: i32) {
        let bytes = value.to_le_bytes();
        self.splatter_flag = bytes[0];
        self.bob_speed = bytes[1];
        self.reaction_timer = i16::from_le_bytes([bytes[2], bytes[3]]);
    }

    /// The 32-bit scratch dword at entity +0x178.
    pub fn stored_pos_z(&self) -> i32 {
        self.subpixel_pos_x
    }

    /// Store the scratch dword at entity +0x178.
    pub fn set_stored_pos_z(&mut self, value: i32) {
        self.subpixel_pos_x = value;
    }

    /// The wasp's player-distance word at entity +0x178: the low half of the
    /// shared dword, written with a 16-bit store the way the original's
    /// `ADD SI,AX` sum lands.
    pub fn wasp_distance(&self) -> u16 {
        self.subpixel_pos_x as u16
    }

    /// Store the wasp's player-distance word at entity +0x178, preserving the
    /// room-collision word above it.
    pub fn set_wasp_distance(&mut self, value: u16) {
        self.subpixel_pos_x = (self.subpixel_pos_x & !0xFFFF) | i32::from(value);
    }

    /// The wasp's room-collision result word at entity +0x17A: the high half
    /// of the shared dword.
    pub fn wasp_collision(&self) -> u16 {
        (self.subpixel_pos_x as u32 >> 16) as u16
    }

    /// Store the wasp's room-collision result word at entity +0x17A,
    /// preserving the player-distance word below it.
    pub fn set_wasp_collision(&mut self, value: u16) {
        self.subpixel_pos_x = (self.subpixel_pos_x & 0xFFFF) | (i32::from(value) << 16);
    }

    /// The adder's collision/attack-enable word at entity +0x174 (low byte
    /// `splatter_flag`, high byte `bob_speed`). The original gates its whole
    /// SCA block on this word, so a hidden snake keeps it zero until it
    /// emerges.
    pub fn sca_active(&self) -> u16 {
        u16::from_le_bytes([self.splatter_flag, self.bob_speed])
    }

    /// Store the collision/attack-enable word at entity +0x174.
    pub fn set_sca_active(&mut self, value: u16) {
        [self.splatter_flag, self.bob_speed] = value.to_le_bytes();
    }

    /// The adder's SCA touch word at entity +0x16E (low byte `tex_bank`, high
    /// byte `seq_counter`): the previous frame's entity-vs-player volume hit.
    pub fn sca_touch(&self) -> i16 {
        i16::from_le_bytes([self.tex_bank, self.seq_counter])
    }

    /// Store the SCA touch word at entity +0x16E.
    pub fn set_sca_touch(&mut self, value: i16) {
        [self.tex_bank, self.seq_counter] = value.to_le_bytes();
    }

    /// The adder's room-collision result word at entity +0x172 (low byte
    /// `is_moving`, high byte `move_max_steps`): the code the previous frame's
    /// wall resolve returned.
    pub fn room_collision(&self) -> u16 {
        u16::from_le_bytes([self.is_moving, self.move_max_steps])
    }

    /// Store the room-collision result word at entity +0x172.
    pub fn set_room_collision(&mut self, value: u16) {
        [self.is_moving, self.move_max_steps] = value.to_le_bytes();
    }

    /// The hound's 32-bit Manhattan distance to the player at entity +0x16C,
    /// spanning `attacking_direction`, `dir_control_flags`, `tex_bank` and
    /// `seq_counter`.
    pub fn cb_dist(&self) -> i32 {
        i32::from_le_bytes([
            self.attacking_direction,
            self.dir_control_flags,
            self.tex_bank,
            self.seq_counter,
        ])
    }

    /// Store the hound's distance dword at entity +0x16C.
    pub fn set_cb_dist(&mut self, value: i32) {
        let bytes = value.to_le_bytes();
        self.attacking_direction = bytes[0];
        self.dir_control_flags = bytes[1];
        self.tex_bank = bytes[2];
        self.seq_counter = bytes[3];
    }

    /// The hound's signed turn step at entity +0x172 (the adder's
    /// `room_collision` word re-viewed as a `short`).
    pub fn cb_turn_step(&self) -> i16 {
        self.room_collision() as i16
    }

    /// Store the hound's turn step at entity +0x172.
    pub fn set_cb_turn_step(&mut self, value: i16) {
        self.set_room_collision(value as u16);
    }

    /// The hound's launch vertical velocity at entity +0x174 (the adder's
    /// `sca_active` word re-viewed as a `short`).
    pub fn cb_launch_vy(&self) -> i16 {
        self.sca_active() as i16
    }

    /// Store the hound's launch vertical velocity at entity +0x174.
    pub fn set_cb_launch_vy(&mut self, value: i16) {
        self.set_sca_active(value as u16);
    }

    /// The hound's collision-probe history at entity +0x178, the signed view
    /// of the wasp's player-distance half of the shared dword.
    pub fn cb_probe(&self) -> i16 {
        self.subpixel_pos_x as u16 as i16
    }

    /// Store the hound's probe history at entity +0x178, preserving the path
    /// byte above it.
    pub fn set_cb_probe(&mut self, value: i16) {
        self.set_wasp_distance(value as u16);
    }

    /// The hound's pathfinder result byte at entity +0x17A (the low byte of
    /// the wasp's room-collision half of the shared dword).
    pub fn cb_path(&self) -> u8 {
        (self.subpixel_pos_x as u32 >> 16) as u8
    }

    /// Store the hound's pathfinder result at entity +0x17A.
    pub fn set_cb_path(&mut self, value: u8) {
        self.subpixel_pos_x = (self.subpixel_pos_x & !0x00FF_0000) | (i32::from(value) << 16);
    }

    /// The hound's swerve/head-track angle at entity +0x180 (`move_speed_byte`
    /// + `turn_speed` as one signed word).
    pub fn cb_swerve(&self) -> i16 {
        i16::from_le_bytes([self.move_speed_byte, self.turn_speed])
    }

    /// Store the hound's swerve angle at entity +0x180.
    pub fn set_cb_swerve(&mut self, value: i16) {
        [self.move_speed_byte, self.turn_speed] = value.to_le_bytes();
    }

    /// The hound's owed blood-billboard count at entity +0x182
    /// (`internal_timer` + `scratch_183` as one signed word).
    pub fn cb_blood(&self) -> i16 {
        i16::from_le_bytes([self.internal_timer, self.scratch_183])
    }

    /// Store the hound's blood-billboard count at entity +0x182.
    pub fn set_cb_blood(&mut self, value: i16) {
        [self.internal_timer, self.scratch_183] = value.to_le_bytes();
    }

    /// The hound's alert latch byte at entity +0x184, shared with the wasp's
    /// respawn counter.
    pub fn cb_alert(&self) -> u8 {
        self.wasp_respawns
    }

    /// Store the hound's alert latch at entity +0x184.
    pub fn set_cb_alert(&mut self, value: u8) {
        self.wasp_respawns = value;
    }

    /// The hound's behaviour-flags word at entity +0x186 (run/hunting/gave-up
    /// bits).
    pub fn cb_behflags(&self) -> i16 {
        i16::from_le_bytes([self.scratch_186, self.scratch_187])
    }

    /// Store the hound's behaviour-flags word at entity +0x186.
    pub fn set_cb_behflags(&mut self, value: i16) {
        [self.scratch_186, self.scratch_187] = value.to_le_bytes();
    }

    /// The low byte of the hound's behaviour-flags word at entity +0x186.
    pub fn cb_behflags_byte(&self) -> u8 {
        self.scratch_186
    }

    /// Store the low byte of the hound's behaviour-flags word at entity
    /// +0x186, preserving the high byte.
    pub fn set_cb_behflags_byte(&mut self, value: u8) {
        self.scratch_186 = value;
    }

    /// The hound's AI flags word at entity +0x188 (`stagger_timer` +
    /// `scratch_189`).
    pub fn cb_aiflags(&self) -> i16 {
        i16::from_le_bytes([self.stagger_timer, self.scratch_189])
    }

    /// Store the hound's AI flags word at entity +0x188.
    pub fn set_cb_aiflags(&mut self, value: i16) {
        [self.stagger_timer, self.scratch_189] = value.to_le_bytes();
    }

    /// The hound's re-target pause at entity +0x18A, shared with the crow's
    /// altitude bias storage.
    pub fn cb_repause(&self) -> i16 {
        self.alt_bias
    }

    /// Store the hound's re-target pause at entity +0x18A.
    pub fn set_cb_repause(&mut self, value: i16) {
        self.alt_bias = value;
    }

    /// The chimera's re-target pause at entity +0x172 (the signed view of the
    /// adder's `room_collision` word).
    pub fn c_repause(&self) -> i16 {
        self.room_collision() as i16
    }

    /// Store the chimera's re-target pause at entity +0x172.
    pub fn set_c_repause(&mut self, value: i16) {
        self.set_room_collision(value as u16);
    }

    /// The chimera's fade-freeze word at entity +0x174 (the signed view of the
    /// adder's `sca_active` word).
    pub fn c_fade_freeze(&self) -> i16 {
        self.sca_active() as i16
    }

    /// Store the chimera's fade-freeze word at entity +0x174.
    pub fn set_c_fade_freeze(&mut self, value: i16) {
        self.set_sca_active(value as u16);
    }

    /// The chimera's wall-stuck frame count at entity +0x178 (the signed view
    /// of the wasp's player-distance half of the shared dword).
    pub fn c_wall_frames(&self) -> i16 {
        self.subpixel_pos_x as u16 as i16
    }

    /// Store the chimera's wall-stuck frame count at entity +0x178.
    pub fn set_c_wall_frames(&mut self, value: i16) {
        self.set_wasp_distance(value as u16);
    }

    /// The chimera's far-target latch at entity +0x17A (the signed view of the
    /// wasp's room-collision half of the shared dword).
    pub fn c_far_latch(&self) -> i16 {
        (self.subpixel_pos_x as u32 >> 16) as u16 as i16
    }

    /// Store the chimera's far-target latch at entity +0x17A.
    pub fn set_c_far_latch(&mut self, value: i16) {
        self.set_wasp_collision(value as u16);
    }

    /// The crow's lower altitude bound at entity +0x172 (`CR_FLOOR_LIMIT`): the
    /// signed view of the adder's `room_collision` word.
    pub fn crow_floor_limit(&self) -> i16 {
        self.room_collision() as i16
    }

    /// Store the crow's lower altitude bound at entity +0x172.
    pub fn set_crow_floor_limit(&mut self, value: i16) {
        self.set_room_collision(value as u16);
    }

    /// The crow's upper altitude bound at entity +0x174 (`CR_CEIL_LIMIT`): the
    /// signed view of the adder's `sca_active` word.
    pub fn crow_ceil_limit(&self) -> i16 {
        self.sca_active() as i16
    }

    /// Store the crow's upper altitude bound at entity +0x174.
    pub fn set_crow_ceil_limit(&mut self, value: i16) {
        self.set_sca_active(value as u16);
    }

    /// The adder's consecutive-blocked counter at entity +0x176, the shared
    /// `reaction_timer` word read unsigned.
    pub fn stuck_frames(&self) -> u16 {
        self.reaction_timer as u16
    }

    /// Store the consecutive-blocked counter at entity +0x176.
    pub fn set_stuck_frames(&mut self, value: u16) {
        self.reaction_timer = value as i16;
    }

    /// The adder's player-distance word at entity +0x170 (low byte
    /// `angle_turn_delta`, high byte `move_timer`): `|dx| + |dz|` truncated to
    /// 16 bits, or the flat 4999 when the player is on another floor.
    pub fn player_distance(&self) -> u16 {
        u16::from_le_bytes([self.angle_turn_delta, self.move_timer])
    }

    /// Store the player-distance word at entity +0x170.
    pub fn set_player_distance(&mut self, value: u16) {
        [self.angle_turn_delta, self.move_timer] = value.to_le_bytes();
    }

    /// Add one signed RGB delta through the shared additive model tint.
    ///
    /// The per-channel arithmetic mirrors the original's `TmdObjectTintAdd`
    /// on a single object: the red and green deltas are rebased so the
    /// brighter one moves by zero, the result accumulates on the stored
    /// multiplier and clamps into the `0..=1.0` window (31 steps), green is
    /// forced to zero unconditionally, and blue snaps to zero below 0.36
    /// (`11/31`, so the `31 + delta < 12` test). Each delta is an integer
    /// number of 1/31 steps; the original's float accumulation of exact
    /// multiples cannot cross those thresholds.
    pub fn add_model_tint(&mut self, r: i16, g: i16, b: i16) {
        let (r, g, b) = (i32::from(r), i32::from(g), i32::from(b));
        let brightest = r.max(g);
        for (channel, delta) in
            self.model_tint
                .iter_mut()
                .zip([r - brightest, g - brightest, b - brightest])
        {
            let level = (31 + i32::from(*channel) + delta).clamp(0, 31);
            *channel = (level - 31) as i8;
        }
        self.model_tint[1] = -31;
        if 31 + i32::from(self.model_tint[2]) < 12 {
            self.model_tint[2] = -31;
        }
    }

    /// The packed `0x00RRGGBB`-style tint the renderer multiplies the mesh
    /// by, derived from [`Entity::model_tint`] as the original packs the
    /// first object's multiplier: `trunc(level / 31 * 255)`.
    pub fn model_tint_rgb(&self) -> [u8; 3] {
        self.model_tint.map(|delta| {
            let level = 31 + i32::from(delta);
            (level * 255 / 31) as u8
        })
    }

    /// Accumulate one model tint queue update: the signed byte deltas (the
    /// low byte of each parameter, interpreted as a signed byte) are added
    /// with 8-bit wrap and clamped into `+/-31`, and the two parameter words
    /// are stored and the entry armed. The queue record's first parameter is
    /// what [`Entity::add_model_tint`] receives live; this only maintains the
    /// record a later texture reload would read.
    pub fn queue_model_tint(&mut self, r: i16, g: i16, b: i16, word_a: u16, word_b: u16) {
        for (queued, delta) in self.tint_queue.iter_mut().zip([r as i8, g as i8, b as i8]) {
            let wrapped = ((i32::from(*queued) + i32::from(delta)) & 0xFF) as u8 as i8;
            *queued = i32::from(wrapped).clamp(-31, 31) as i8;
        }
        self.tint_queue_word_a = word_a;
        self.tint_queue_word_b = word_b;
        self.tint_queue_armed = true;
    }

    /// Retarget the tint queue entry without touching the live model: the
    /// explicit bytes overwrite the accumulators and the parameter words are
    /// stored, arming the entry.
    pub fn retarget_model_tint(&mut self, r: i16, g: i16, b: i16, word_a: u16, word_b: u16) {
        self.tint_queue = [r as i8, g as i8, b as i8];
        self.tint_queue_word_a = word_a;
        self.tint_queue_word_b = word_b;
        self.tint_queue_armed = true;
    }
}

/// A room model record selected by `evt_work_set` type 2/3.
///
/// The object and item tables have no entity slots, so actor/tween ops aimed
/// at them cannot use [`Entity`]; the selection is recorded so a later op can
/// resolve the record's live transform (and the corpus audit can see that the
/// selection was understood rather than dropped).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelTarget {
    /// `g_omodel_table[index]`.
    Object(u8),
    /// `g_item_model_table[index]`.
    Item(u8),
}

/// One queued `0x3A` camera-switch-zone header rewrite.
///
/// The original writes the record's second word (the source camera group) from
/// operand byte 1 and its first word (the target camera) from operand byte 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoneEdit {
    /// Index into the room's `zones` table.
    pub index: u8,
    /// The record's `cam_from` word (`+2`).
    pub cam_from: i16,
    /// The record's `cam_to` word (`+0`).
    pub cam_to: i16,
}

/// One queued `0x46` room-light rewrite: all three records plus the ambient.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoomLightsEdit {
    /// The three rewritten light records.
    pub lights: [crate::state::Light; 3],
    /// The rewritten ambient colour words.
    pub ambient: [i16; 3],
}

impl RoomLightsEdit {
    /// Apply the rewrite to the room.
    pub fn apply(&self, room: &mut RoomState) {
        room.lights = self.lights;
        room.ambient = self.ambient;
    }
}

/// The player's damage/reaction animation bank, the original's
/// `emdScratchPtr1/2` pair: the second EDD chunk and keyframe table of the
/// enemy model the model loader most recently loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerDamageBank {
    /// The enemy model's file-base keyframe table (the EMD header at offset 0
    /// describes it), which the damage clips index. The original's
    /// `emdScratchPtr1` is the file base, not the model's main EMR.
    pub keyframes: std::sync::Arc<Vec<crate::model::Keyframe>>,
    /// The enemy model's second EDD chunk: the player's reaction clips.
    pub clips: std::sync::Arc<Vec<crate::model::Clip>>,
}

/// The state the oracle trace sees on the frame an RE 1 door fires.
///
/// The original's `door_begin_transition` draws its black rect and sleeps a
/// frame in the middle of the gameplay pass, so the rest of that pass (the
/// player's behaviour, the later RNG draws) runs on the next frame. The port
/// runs the whole tick at once and keeps this copy for the press frame's
/// trace line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoorYield {
    /// Every entity slot at the yield.
    pub entities: Box<[Entity; ENTITY_COUNT]>,
    /// [`GameState::rand_state`] at the yield.
    pub rand_state: u32,
    /// [`GameState::rand_seed`] at the yield.
    pub rand_seed: u16,
}

/// A player character and outfit: the debug menu's PLAYER selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlayerChoice {
    /// 0 Chris, 1 Jill, 2 Barry, 3 Rebecca. Barry plays Jill's scenario and
    /// Rebecca Chris's; only their body and clips change.
    pub character: u8,
    /// 0 the normal outfit, 1 and 2 the alternate outfits (costume variant
    /// byte 0 and 1).
    pub costume: u8,
}

/// The INFINITE AMMO cheat's mode.
///
/// `Reload` leaves the normal clip drain alone; the clip empties, and the
/// next trigger press runs the normal reload animation and fills it without
/// spending the reserve. `Infinite` pins the clip at capacity and never
/// spends a round.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InfiniteAmmo {
    /// Off: the clip drains and reloads from the reserve as usual.
    #[default]
    Off,
    /// Drain normally; the next trigger press reloads for free.
    Reload,
    /// Keep the clip full and never decrement it.
    Infinite,
}

impl InfiniteAmmo {
    /// Step through the modes in `delta` order, wrapping around:
    /// off -> reload -> infinite -> off.
    pub fn step(self, delta: i32) -> Self {
        let index = match self {
            Self::Off => 0,
            Self::Reload => 1,
            Self::Infinite => 2,
        };
        match (index + delta).rem_euclid(3) {
            0 => Self::Off,
            1 => Self::Reload,
            _ => Self::Infinite,
        }
    }
}

/// The port-only debug tools' state (the F1 menu's cheats and its pending
/// PLAYER selection). Session-only: it survives room loads but is never
/// written to a save.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DebugTools {
    /// Pin the player's health at the maximum and never die.
    pub invincible: bool,
    /// Hostile characters cannot see or path to the player.
    pub ghost: bool,
    /// The equipped weapon's ammo never runs out.
    pub infinite_ammo: InfiniteAmmo,
    /// The character/outfit the next room load switches to.
    pub pending_player: Option<PlayerChoice>,
    /// Barry (2) or Rebecca (3) standing in for the scenario's character:
    /// the player's model and clips load from that character block.
    pub body: Option<u8>,
    /// The inventory's slot count in place of the character's own.
    pub inventory_size: Option<u8>,
}

/// The scenario (RDT variant) a [`PlayerChoice::character`] plays: Rebecca
/// Chris's, Barry Jill's.
pub fn scenario_of(character: u8) -> u8 {
    match character & 3 {
        0 | 3 => 0,
        _ => 1,
    }
}

/// `Scr_quake`'s steps, x and y, for `fg_status`'s `0x8` (`0x52D838`) and
/// `0x4` (`0x52D858`).
const QUAKE: [[i32; 2]; 16] = [
    [0, 1],
    [0, 0],
    [0, 0],
    [0, 1],
    [1, 1],
    [0, 0],
    [0, 1],
    [0, 0],
    [0, 0],
    [0, 0],
    [0, 1],
    [0, 1],
    [0, 0],
    [0, 0],
    [1, 1],
    [0, 0],
];
const QUAKE_2: [[i32; 2]; 16] = [
    [0, 2],
    [0, 0],
    [0, 2],
    [0, 3],
    [1, 0],
    [0, 1],
    [0, 2],
    [0, 0],
    [0, 2],
    [0, 0],
    [2, 1],
    [0, 2],
    [0, 2],
    [0, 0],
    [1, 1],
    [0, 2],
];

/// The self-destruct clock as one tick draws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountdownHud {
    /// The original's `"%2d:%02d:%d%d"`: minutes, seconds and two digits
    /// that spin through the second's 30 ticks.
    pub text: String,
    /// The last minute's red; green until then.
    pub red: bool,
}

impl CountdownHud {
    /// The text in the bytes a message is drawn from, whose cells start two
    /// rows (36 cells) into the font's grid where `Prim14` counts from its
    /// top: RE 2's clock is drawn at the messages' own widths. Its `=`, the
    /// straight quote, is `quote` ([`crate::font::Font::clock_quote`]).
    pub fn message_text(&self, quote: u8) -> Vec<u8> {
        self.text
            .bytes()
            .map(|byte| match byte {
                b'=' => quote,
                byte => byte.saturating_sub(36),
            })
            .collect()
    }

    fn new(seconds: i16, frame: i32) -> Self {
        let seconds = i32::from(seconds);
        Self {
            text: format!(
                "{:2}:{:02}:{}{}",
                2 - seconds / 60,
                59 - seconds.rem_euclid(60),
                frame / -3 + 9,
                (frame + 1) % 10
            ),
            red: seconds > 0x77,
        }
    }
}

/// What Extreme Battle's door draws the player from and over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExDoorView {
    /// `FUN_004CBCA0`'s eye, the point it looks at, and its `SetGeomScreen`.
    pub camera: ([i32; 3], [i32; 3], i32),
    /// The last frame, as this pass's fades behind the player leave it
    /// (`Bg_set_mode(1, 0)` draws no background over it).
    pub kept: std::sync::Arc<crate::state::Image>,
    /// Whether this pass draws the player (`Joint_trans2`).
    pub player: bool,
}

/// The game state the SCD scripts read and write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameState {
    /// The room this state belongs to.
    pub id: RoomId,
    /// Where the pack's rooms were made from: [`GameState::origin`] and the
    /// visit of a door's destination read it.
    pub origins: crate::state::RoomOrigins,
    /// The current room's door targets beyond its doors' target bytes
    /// (`room.xml`'s `<doors>`), which arm [`Door::target`].
    pub door_targets: Vec<crate::state::DoorTarget>,
    /// The ten flag banks addressed by `ck`/`set`.
    pub flags: [FlagBank; FLAG_BANK_COUNT],
    /// BioCard-like state bytes, indexed by their offset from BioCard 0x200
    /// (`0` stage, `1` room, `2` room camera id, `5` menu choice, `6` selected
    /// item, `7` total held, `18`/`19` used/picked item, ...).
    pub state_bytes: [u8; STATE_BYTES],
    /// Fading-state words.
    pub state_words: [u16; STATE_WORDS],
    /// Camera cut state.
    pub camera: CameraState,
    /// The room action slot a confirmed message's post-action pickup refers
    /// to (the original's `g_pRoomActionEntry`).
    pub message_item_slot: Option<u8>,
    /// The window draws its text on the menu line while the pause menu is up.
    pub message_menu: bool,
    /// The original's `g_message_flags`: [`GameState::show_message`] masks the
    /// request's pause word into it and the dismissal restores the captured
    /// backup. [`MESSAGE_FLAG_PLAYER_STATE`] clear means the room tick must
    /// skip the player's whole animation state machine.
    pub message_flags: u16,
    /// The `message_flags` captured when the active message was requested.
    message_flags_backup: u16,
    /// The original's `g_short_message_flags`, the word adjacent to
    /// `g_message_flags` that the SCD bank-6 dword view addresses with
    /// selectors 0..=15 (see [`message_bank_selector`]). The port's menu flow
    /// does not back up and restore through it yet, so it only holds what the
    /// scripts' `set FG_RUN, 0, ..` sites write.
    short_message_flags: u16,
    /// Message state.
    pub message: MessageWindow,
    /// BGM state.
    pub bgm: BgmState,
    /// The per-stage/room BGM state table (BioCard 0x33C, `g_roomBgmState`).
    /// Seeded to "no music" and written by `game/initial_state.lua` on a new
    /// game, restored from a save, or changed by `room_bgm_state_set` at
    /// `stage0 * 32 + room`.
    pub room_bgm: [u8; ROOM_BGM_LEN],
    /// Static music groups and room rows loaded from `game/music.lua`.
    /// Runtime-only; the save block carries just [`GameState::room_bgm`].
    pub music: crate::music::MusicTables,
    /// The game banks' bit names a `game/flags.lua` chunk gives
    /// (`api:set_flag_name`), for the debug menu. Runtime-only.
    pub flag_names: crate::flag_names::FlagNames,
    /// Voice-line state behind the `voice_play` wait handshake.
    pub voice: VoiceState,
    /// The interactive screens' engine state and each screen script's state
    /// (the lab computer's statics persist across visits, like the
    /// original's).
    pub interactive: Box<crate::interactive::InteractiveState>,
    /// Film state behind the `movie_on` request handshake.
    pub fmv: FmvState,
    /// The player's inventory.
    pub inventory: Vec<InventoryItem>,
    /// Rebecca's six inventory slots (`g_RebeccaItemSlots`), parallel to the
    /// player's. `SetInitialItems` gives her a Beretta with 15 rounds in
    /// Chris's game and the original swaps `g_ItemSlotsPointer` to these while
    /// the player model is Rebecca. On her turns the port moves them into
    /// `inventory` (`apply_model_switch`) and these stay empty.
    pub rebecca_inventory: [InventoryItem; INVENTORY_SLOTS_CHRIS],
    /// Chris's state while Rebecca is played (`apply_model_switch`): her
    /// own slots are `inventory` then, and these are his.
    pub partner_backup: Option<PartnerTurnBackup>,
    /// Chris's and Jill's inventory slot counts from a generated pack's
    /// manifest (`chris_slots`, `jill_slots`), in place of their own six and
    /// eight in an RE 1 room. Not saved: every path into a session sets them
    /// from the pack.
    pub pack_inventory_slots: [Option<u8>; 2],
    /// The room's action table.
    pub room_actions: [Option<RoomAction>; ROOM_ACTION_SLOTS],
    /// Door records, one per door action slot.
    pub doors: [Option<Door>; ROOM_ACTION_SLOTS],
    /// RE2's script state: flag banks, variables and area gates.
    pub re2: crate::scd2::host::Re2State,
    /// The room is an RE2 room, which reads the areas through `re2`'s gates.
    pub is_re2_room: bool,
    /// RE2's get-item window while it is open: it owns the session tick.
    pub re2_item_get: Option<Re2ItemGet>,
    /// `Sce_Windows`'s request this tick (`0x989E74`): game mode 7 starts
    /// the computer on the next.
    pub re2_computer_request: Option<u8>,
    /// RE2's computer while game mode 7 runs it.
    pub re2_computer: Option<computer2::Computer>,
    /// RE2's results after a cleared game (`Result`), from the tick
    /// `Game_loop` chains them in place of the game.
    pub re2_result: Option<Box<crate::result2::Result>>,
    /// `printed` and `confirmed`, globals of each computer mode
    /// (`0x689B6C`/`0x689B68`, `0x689B78`/`0x689B74`) a work leaves.
    pub re2_computer_latches: [[bool; 2]; 2],
    /// The item a crouching pick-up is for, until its crouch opens the
    /// get-item window (`0x9888D0`, which `Sce_Item` set).
    pub re2_crouch_item: Option<RoomAction>,
    /// `Sce_Item` chose a crouching pick-up this tick. The original checks
    /// the areas after `Player_move`, so the routine changes after this
    /// tick's move.
    pub re2_crouch_start: bool,
    /// What `fg_stop` was before a message's stop word went up, until the
    /// message is dismissed ([`GameState::set_re2_message_stop`]).
    pub re2_message_stop: Option<u32>,
    /// A message's stop word, which `Mess_set` keeps and `Mess_disp`'s first
    /// pass raises ([`GameState::set_re2_message_stop`]).
    pub re2_message_stop_pending: Option<u16>,
    /// [`GameState::update_message`] raised a message's stop word: `Mess_disp`
    /// runs after `Esp_move`, so the tick's effects move without it.
    pub re2_message_stop_raised: bool,
    /// RE2's status screen's item page while the screen is up.
    pub re2_items: Option<status2::ItemPage>,
    /// The status task's work block, which every one of its screens writes
    /// and which stays after the screen closes.
    pub re2_status_work: status2::work::StatusWork,
    /// The FILE page's work bytes and the screen's shared blink, which
    /// persist across the screen's openings as the original's do.
    pub re2_file: status2::files::FileWork,
    /// RE2's `Pad_set` repeat counter (the trace's `prep`).
    pub pad_repeat: pad_repeat::PadRepeat,
    /// The page the item page's last tick started on, until the screen's
    /// draw state steps ([`GameState::animate_re2_items`]).
    pub re2_items_start: Option<u8>,
    /// START opened RE2's status screen this tick: `Game_loop` leaves for game
    /// mode 1 before the moves (`0x4C03A9`), so no one moves this tick.
    pub re2_status_start: bool,
    /// The scripts set `Game` on the tick a START was pressed
    /// (`Sce_Status`, `Sce_Windows`), so `Game_loop` didn't take it: the
    /// next tick drops the menu request.
    pub re2_status_start_dropped: bool,
    /// RE2's item box lid (`Item_box_entrance`), whose state byte and saved
    /// `fg_stop` the typewriter's back routine shares.
    pub re2_box_entrance: itembox2::Entrance,
    /// RE2's back routine slot 2 (`0x98E794`): the item box's lid or the
    /// typewriter's prompt.
    pub re2_back: save2::BackRoutine,
    /// The typewriter's prompt was answered Yes this tick (game mode 1,
    /// `fg_system | 0x40000`): the engine hands the room to the save screen.
    pub re2_save_requested: bool,
    /// The typewriter's area fired this tick with its save place. arklay's
    /// press scan runs before the player's move, the original's `Sce_at`
    /// after it, so `Sce_Save` waits for `Sce_at`'s place in the tick.
    pub re2_save_fired: Option<u8>,
    /// RE2's drawer hook (`Hikidashi_entrance`).
    pub re2_hikidashi: hikidashi2::Hikidashi,
    /// RE2's item box page while its screen is up.
    pub re2_box: Option<itembox2::BoxPage>,
    /// The lid's swing ended this tick: the box's screen opens on the next
    /// (game mode 1).
    pub re2_box_open: bool,
    /// A script raised `fg_status`'s `0x8000` itself: `Game_loop` opens the
    /// status screen for the bit, as for START's press, on the first tick
    /// its gate lets it.
    pub re2_status_raised: bool,
    /// What else `Game_loop`'s gate wants for that bit, as the session has
    /// it before the tick: task 1 is busy (`Die`, the save screen, a
    /// drawer's close-up) or the player's own `0x40` is up.
    pub re2_status_gate_held: bool,
    /// `Game_loop` took that bit this tick, with no START pressed: the
    /// message word as it was, for the session's request.
    pub re2_status_scripted: Option<u16>,
    /// `Sce_Status` (`0x4E9C80`, kind 12) fired this tick: `Game` 1 and
    /// `fg_status`'s `0x8000`, so the status screen opens on the next tick
    /// as START's does.
    pub re2_status_request: bool,
    /// The status screen in its script map mode (`Sce_84`), from the
    /// request until the screen closes.
    pub re2_script_map: Option<status2::script_map::ScriptMap>,
    /// The status screen in the map key's mode (`Game_loop`'s `Key_trg &
    /// 0x4000`), from the press until the screen closes.
    pub re2_key_map: Option<status2::key_map::KeyMap>,
    /// The option key opened RE2's option screen this tick (`Game_loop`'s
    /// `0x9885FE & 0x100`, under START's gate): START's request is the
    /// option screen's, from the press until the open starts.
    pub re2_config_request: bool,
    /// START came with the option key, so a refused option key leaves
    /// START's request standing.
    pub re2_config_start_too: bool,
    /// The `pG + 0x82B0` hook while a key turn armed `Key_lost`. It is not
    /// saved: it is only armed while a door message holds the game.
    pub re2_key_lost: Option<door2::KeyLost>,
    /// The oracle's `--no-enemies` for a setup script (`set_re2_no_enemies`).
    /// `None` leaves the enemies alone.
    pub re2_no_enemies: Option<Re2NoEnemies>,
    /// A setup script's `Dest` for the next zombie a room's `sce_em_set` puts
    /// in a slot (`set_re2_enemy_dest`), as `(room, slot, [x, z])` with the
    /// room as in `re2_no_enemies`. Neither `Sce_em_set` nor `Em10_Init` sets
    /// `Dest`, so the original's new work starts with whatever its memory
    /// held ([`crate::heap2`]), which a run that didn't load its rooms in
    /// order from a new game doesn't know; each entry is used once, and it
    /// wins over the heap's. Slot 255 is the partner's work, which
    /// `Spl_Init` leaves the same way. A new work of `Set_enemy_work`'s takes
    /// its slot's entry too; a dead one it takes back keeps its own `Dest`.
    pub re2_enemy_dest: Vec<(u16, usize, [i16; 2])>,
    /// `Work_buffer`, as far as the files the original loads into it tell
    /// ([`crate::heap2`]): what a new enemy work's memory holds.
    pub re2_heap: crate::heap2::Heap,
    /// The files [`GameState::re2_heap`] reads.
    pub re2_heap_files: crate::heap2::Files,
    /// A setup script's `Spd_x`, `Spd_y` and `Spd_z` for the next zombie a
    /// room's `sce_em_set` puts in a slot (`set_re2_enemy_speed`), as
    /// `re2_enemy_dest` gives `Dest`: `Sce_em_set` leaves the speeds as the
    /// work's memory held them, and so does `Set_enemy_work`. Each entry is
    /// used once.
    pub re2_enemy_speed: Vec<(u16, usize, [i16; 3])>,
    /// A setup script's `D_life_u` for the next character (an id of 0x40 or
    /// more) a room's `sce_em_set` puts in a slot (`set_re2_enemy_life_u`):
    /// `Sce_em_set` leaves the byte as the work's memory held it, and nothing
    /// of a character that isn't the partner writes it. Each entry is used
    /// once.
    pub re2_enemy_life_u: Vec<(u16, usize, u8)>,
    /// The `L_spl` and `Dir_spl` the next enemy another one makes in a slot
    /// starts with (`set_re2_enemy_spl`), as `re2_enemy_dest`.
    pub re2_enemy_spl: Vec<(u16, usize, (u32, u16))>,
    /// A setup script's script variables for the next zombie a room's
    /// `sce_em_set`, or an enemy's `Set_enemy_work`, puts in a slot
    /// (`set_re2_enemy_var`), as `(room, slot, index, value)`: a script keeps
    /// in its variables some of the work's bytes that both leave as its
    /// memory held them (`Em_27`'s history of `Cdir_y`, the turn of an ivy's
    /// vine until its first move). Each entry is used once: a second one for
    /// the same variable waits for the slot's next enemy.
    pub re2_enemy_vars: Vec<(u16, usize, usize, i32)>,
    /// Stair zones collected from the live room action table.
    pub stair_zones: StairZones,
    /// Height the last `stairs_height_update` probe applied to the player.
    pub stair_height: Option<i32>,
    /// Stair/ladder entry latched by `set_stairs_zone` or a stair door.
    pub stair_entry: Option<StairEntryState>,
    /// The stair/ladder climb behaviour is active: the player's collision pass
    /// is suspended and the facing is held towards the climb target. Stair
    /// doors use this latch; the eight-state ladder climb is a player locked
    /// behaviour and raises only `MSF_LADDER_DOWN`.
    pub stair_climb: bool,
    /// Scripted entities; slot 0 is the player. This and the other large
    /// tables (`entity_anims`, `combat`, `effects`) are boxed so a
    /// `GameState` stays small: the debug build keeps a stack copy of the
    /// state at every move, and an inline state overflowed the 1 MiB main
    /// thread stack on the `--room` boot.
    pub entities: Box<[Entity; ENTITY_COUNT]>,
    /// Per-joint gore strips `joint_setup_attack_effect` arms, parallel to
    /// [`GameState::entities`]: too large for the entity record itself, which
    /// the debug build copies around the stack. They survive a room load like
    /// the rest of a slot's record.
    pub joint_trails: Box<[[JointTrail; 32]; ENTITY_COUNT]>,
    /// Per-slot animation clocks for the scripted entities, parallel to
    /// [`GameState::entities`]. The entity words stay authoritative; the clock
    /// remembers which frame the pose shows for the renderer.
    pub entity_anims: Box<[crate::enemy::EntityAnim; ENTITY_COUNT]>,
    /// Per-slot joint world matrices of the posed monster skeletons, computed
    /// by the enemy drivers at the end of every update (the original's
    /// `EntityComputeJointWorldMatrices` runs in the render pass, which is the
    /// same point between two updates). The bite reach test, the ground-shadow
    /// heights and the joint-attached billboards read these. Empty for slots
    /// whose model or script has not run.
    pub joint_worlds: [Vec<crate::anim::Mat4x3>; ENTITY_COUNT],
    /// The web-thread clone arena shared by the WebSpinner and the Black
    /// Tiger: full entity copies allocated outside the 30-slot enemy list,
    /// walked by [`crate::enemy::web::update`] and drawn by the clone render
    /// pass. Cleared on every room load. A slice, as cloning a boxed array
    /// this size overflows a debug build's stack.
    pub web_clones: Box<[Option<crate::enemy::web::WebClone>]>,
    /// The per-type web-joint registries (WebSpinner, Black Tiger): the leg
    /// joints already carrying a web thread. Reset on every room load.
    pub web_joint_registry: [[u8; 8]; 2],
    /// The Plant 42 companion arena: the flower-body and root-ball clones
    /// allocated outside the enemy list, ticked by the plant script and drawn
    /// by the companion render pass. Cleared on every room load.
    pub companions:
        Box<[Option<crate::enemy::companion::Companion>; crate::enemy::companion::COMPANION_CAP]>,
    /// The shared Plant 42 body companion handle every split-vine record reads
    /// (the port's model of the original's `scd_target_ptr` distribution).
    pub plant42_shared_body: Option<u16>,
    /// The shared Plant 42 capture matrix (`g_plant42CaptureMatrix`): the hold
    /// transform built from a grabbing joint, whose `t[0]` also doubles as the
    /// knock-back facing the thrown player reads.
    pub plant42_capture: crate::anim::Mat4x3,
    /// `g_deathAnimationFlag`: the last state of the Plant 42 eat raises it
    /// every tick and only the plant's init clears it (the original's global
    /// sits outside the game-init wipe). With a Plant 42 (id 8) at the head of
    /// the enemy list the DIED screen draws the torn-apart corpse.
    pub death_animation_flag: bool,
    /// The joint motion of the Plant 42 eat.
    pub plant_eat: PlantEatJoints,
    /// Player joints frozen at a world matrix, with their children composed
    /// from it: the compose that sees joint flag bit 3 keeps the world it
    /// builds and raises bit 0x40 (`rotate_entity`). The Plant 42 eat leaves
    /// the legs (joint 2) hanging in the vine this way. Cleared on room load.
    pub player_frozen_joints: Vec<(usize, crate::anim::Mat4x3)>,
    /// The shared Yawn capture matrix: the swallow-attack transform built from
    /// the head joint, recomposed by the swallowed player's own state machine
    /// every frame.
    pub yawn_capture: crate::anim::Mat4x3,
    /// The Neptune capture matrix (`neptune_capture_matrix`, 0x004bc988): the
    /// devour transform built from the shark's mouth joint, dragged by the
    /// swallow's own step.
    pub neptune_capture: crate::anim::Mat4x3,
    /// The rotation a hold last wrote into the player's local matrix (the
    /// Plant 42 and Yawn holds and the Neptune devour write the whole
    /// matrix). It stands in place of the facing while the captured bit
    /// (`zone_flags & 0x80`) is up; see [`GameState::player_matrix`].
    pub player_held_rotation: [[i32; 3]; 3],
    /// The Tyrant's render-only scratch: the slash ribbon, the two claw
    /// ghosts and the five rocket-death limbs. One Tyrant is alive at a time,
    /// and the block resets with the room.
    pub tyrant: crate::enemy::tyrant::TyrantState,
    /// The entity slot the player latched as "who hit me" (the original's
    /// `g_playerEntity.unk_b8` pointer). The Tyrant stagger windows read the
    /// attacker's yaw; cleared on room entry.
    pub player_attacker: Option<u8>,
    /// The player's damage/reaction animation bank: the original's
    /// `emdScratchPtr1/2` pair, which the model loader repoints at the most
    /// recently loaded enemy model's second EDD chunk. The hit, bite and grab
    /// windows play their clips from here; `None` (no enemy model with a
    /// second bank has loaded yet) falls back to the body bank.
    pub player_damage: Option<std::sync::Arc<PlayerDamageBank>>,
    /// The monster slot that last wrote the player's hit/grab reaction
    /// (state, frame selector, hurt or attacker latch). While set, only that
    /// slot's model repoints [`Self::player_damage`], so a room mixing enemy
    /// types plays each attack's reaction clips from the attacker's own bank
    /// instead of the last model the loop touched. `None` (no attack yet this
    /// room) keeps the original's last-loaded-model rule; cleared on room
    /// entry.
    pub player_damage_owner: Option<u8>,
    /// A scripted death asked for the white death fade ahead of the 90-frame
    /// delay: the original's `player_anim_dispatch_4c2ac8` case 3 calls
    /// `fade_update` at `unk_bc == 0xA0`. The engine's game-over machine
    /// consumes it and arms the fade at once (a fade already running makes it
    /// a no-op, like the original's `g_fading_state` guard).
    pub death_fade_request: bool,
    /// The grab speed vector the plant's hold behaviours write onto the player
    /// (`g_playerEntity.speed.y/z/pad`), added to the player position by
    /// `add_player_speed`.
    pub player_speed: [i16; 3],
    /// Whether a spawn over the clone arena cap has been logged this session.
    pub web_cap_logged: bool,
    /// Number of character entity slots an `enemy` spawn has allocated.
    pub enemy_count: u8,
    /// The saved-enemy snapshots the door transition builds and
    /// [`GameState::spawn_enemy`] restores.
    pub saved_enemies: [crate::combat::SavedEnemyState; crate::combat::SAVED_ENEMY_SLOTS],
    /// The shared combat tables: weapon ranges, hit records, reactions and
    /// the per-type init data. The engine loads the pack's `data/combat.bin`;
    /// the built-in fallback carries the documented values.
    pub combat: Box<crate::combat::CombatTables>,
    /// The `behavior_flags` read by the last `get_eml_state`.
    pub last_enemy_flags: u8,
    /// Entity slot the current event operates on, or [`ENTITY_NONE`].
    pub selected_entity: u8,
    /// Object or item record the current event selected with
    /// `evt_work_set` type 2/3, if any.
    pub selected_model: Option<ModelTarget>,
    /// The room action slot a scripted `0x2D` armed for the got-item viewer.
    /// The award runs when that viewer closes, not when the script runs.
    pub got_item_slot: Option<u8>,
    /// The reach animation a gated action-key press queued. The engine hands
    /// it to the player's locked interact behaviour, whose completion calls
    /// [`GameState::complete_reach`]; cleared on room entry.
    pub pending_reach: Option<ReachRequest>,
    /// `g_eventItemUsedFlag`: a door consumed a key logically and the physical
    /// removal waits for the key-turn prompt's dismissal.
    pub event_item_used: bool,
    /// `g_SpecialRoomLightState` channel masks (B, G, R) armed by `0x1C`.
    pub special_light_masks: [u8; 3],
    /// The held D-pad word (`g_PlayerDpadHeld`), mirrored into
    /// [`STATE_WORD_DPAD_HELD`] every tick and blanked on a message dismissal.
    pub dpad_held: u16,
    /// The edge-detected pad word (`~prevRaw & raw`, the reference's
    /// `g_PlayerPadHeld`, which its input system overwrites with the pressed
    /// word every tick). The mash consumers read this one: a held button only
    /// counts on the tick it rises.
    pub dpad_pressed: u16,
    /// The tick count inside the clock's current second (`DAT_004d2294`).
    pub countdown_frame: i32,
    /// The self-destruct clock this tick draws, if it ran. Cleared at the top
    /// of the session tick: a menu or a door draws no clock.
    pub countdown_hud: Option<CountdownHud>,
    /// ARRANGE MODE's game over: `Spiral_move`'s eye and target, which the
    /// room's models draw from with no background (`Bg_set_mode(2, 0)`).
    pub re2_die_camera: Option<([i32; 3], [i32; 3])>,
    /// Extreme Battle's door (`Ex_door`), while its camera turns round the
    /// player, who alone is drawn, from it, over the frame it keeps.
    pub re2_ex_door_view: Option<ExDoorView>,
    /// Direction bits a state-5/6 message dismissal cleared from the original's
    /// previous-pad word: the next tick reads a still-held one as a new press.
    pub dpad_blanked: u16,
    /// Queued `0x3A` camera-switch-zone header rewrites.
    pub zone_edits: Vec<ZoneEdit>,
    /// Queued `0x46` full room-light rewrites.
    pub room_light_edits: Vec<RoomLightsEdit>,
    /// The last item picked up by any path.
    pub last_picked_item: Option<u8>,
    /// The last item used from a menu.
    pub last_used_item: Option<u8>,
    /// The item currently equipped.
    pub equipped: Option<u8>,
    /// The inventory slot the equipped item came from (the original's
    /// `DWORD_00691f68` low byte). EQUIP sets it to the cursor's slot, so a
    /// second copy of the weapon in hand fires from its own rounds; every
    /// other way of equipping takes the first stack holding the item.
    pub equipped_slot: Option<usize>,
    /// The reference's `g_playerEntity.equippedWeaponId`: the *weapon* the aim
    /// and fire machine uses. `SetupCharacterData` derives it from the
    /// equipped item (`g_itemboxSlots[item + 47].Id`), so it normally tracks
    /// `equipped`; the attract boot is the exception - the original loads the
    /// reel's item into `g_EquippedItemId` AFTER `SetupCharacterData` ran, so
    /// a demo keeps whatever weapon the boot left (the shipped card's
    /// Beretta) even though its inventory shows the knife.
    pub equipped_weapon_id: u8,
    /// The item id the weapon bank (`Play3DSnd` bank 1) was last loaded by.
    /// `LoadSoundBank(equippedWeaponId)` runs when the game starts or
    /// continues, on the attract boot and when the inventory equips a
    /// different weapon; unequipping never reloads it, so the last weapon's
    /// sounds stay loaded.
    pub weapon_bank: u8,
    /// How often each one-shot bank table (indexed like `play_sfx`: 0 room
    /// SFX pair, 1 weapon, 2 room/enemy, 3 character) has been reloaded. A
    /// reload resets the bank's volume, which `UpdateSoundFade` leaves held
    /// ([`crate::audio::Mixer::sync_sfx_bank_loads`]).
    pub sfx_bank_loads: [u32; 4],
    /// The player's `PlayerEntity` flags byte (offset 0x00): the aim
    /// direction (`0x20` up, `0x40` neutral, `0x80` down) and the animation
    /// state bits. Combat does not raise the aim bits yet, so this stays `0`;
    /// the effect flag-stage behaviours latch it for their follow-on phases.
    pub player_flags: u8,
    /// The hounds' shared "a dog has already barked its approach" latch. The
    /// original keeps one file-scope int for every hound in the room and
    /// `cerberus_init` clears it, so a second hound spawning resets the latch
    /// of the first; a room load never touches it.
    pub cerberus_barked: bool,
    /// The shared probe/position scratch vector (`g_playerPosScratch`): the
    /// hound's forward probe leaves its resolved probe point here and the
    /// leap recovery steers at the previous frame's value.
    pub scratch_vec: [i32; 3],
    /// `g_playerDisplacement`: the shared per-frame scratch the hunter stores
    /// its Manhattan distance to the player in before deciding. The value is
    /// only meaningful within one entity update.
    pub player_displacement: i32,
    /// `player_distance_z`: the shared scratch `check_line_of_sight` writes
    /// its result byte into. The hunter also stores the partner's Manhattan
    /// distance here before its line-of-sight call overwrites it mid-frame,
    /// a load-bearing original quirk the call order preserves.
    pub player_distance_z: i32,
    /// `g_scaled_down_dist`: generic shared scratch the hunter saves its
    /// current action byte in before overwriting the byte.
    pub scaled_down_dist: i32,
    /// `hunter_scream_latch`: one death-howl latch shared by every hunter in
    /// the room, so the fall and the scream behaviour each play the cue once.
    pub hunter_scream_latch: u8,
    /// `hunter_intro_jump_kind`: the stage/room-selected row of the scripted
    /// intro walk, written once when the intro behaviour starts.
    pub hunter_intro_jump_kind: u8,
    /// The pounce grab's one-shot flag (`DAT_004bd2b0`): the grab raises it
    /// and the player's death screen consumes it while hiding the head.
    pub hunter_grab_one_shot: bool,
    /// `s_mpLastSides`: the shared monster-plant shift register of the sides
    /// previously chosen, so two consecutive poison-plant lunges do not pick
    /// the same side three times running. Reset by the plant's init.
    pub monster_plant_sides: u32,
    /// `g_entity_bkp` (0x00be0df4): the shared pathfinder-result scratch. The
    /// zombie's walk behaviours store `entity_pathfind_update`'s result here
    /// and read it back on frames that skip the call, so the value is a room
    /// global, not per-entity state.
    pub entity_bkp: u32,
    /// The shared zone-path scratch (`g_zonePathIdx`/`g_zonePathDir`/
    /// `g_zonePathBest`/`g_zonePathStep`/`g_zonePathPrev`): one block every
    /// `zone_path_find` call reads and writes, so a walk's candidate cursors
    /// carry over between entities and ticks exactly like the original's.
    pub zone_path_walk: crate::enemy::walk::ZoneWalk,
    /// The alternate-outfit selector (`g_bCostumeVariant`): `costume_set`
    /// (0x4F) stores the operand's low bit and `costume_ck` (0x50) tests it.
    /// The original's `LoadEntityEMD` reads it to pick the alternate player
    /// model, and the session's room entry does the same through
    /// [`crate::convert::costume_entry`].
    pub costume_variant: u8,
    /// The release whose room scripts this run plays: the base pack's
    /// `region`. A room script's `if (USA)`-style variant jumps test it.
    pub region: crate::scd::akscr::Region,
    /// The F1 debug tools' session state; never saved.
    pub debug: DebugTools,
    /// The item the inventory cursor last selected.
    pub selected_item: Option<u8>,
    /// The player's maximum health (`max_health >> 2` drives the EKG colour).
    pub max_health: i16,
    /// Health status flags (bit `0x20`/`0x02` poison).
    pub health_status: u8,
    /// The player's poison countdown (`pad_174`), armed by
    /// [`GameState::poison_player`].
    pub poison_timer: u16,
    /// The typewriter save prompt state (`g_typewriter_state`).
    pub typewriter: TypewriterFlow,
    /// A cutscene skip is fast-forwarding: [`GameState::advance_frame`] still
    /// counts `frame` but holds the play timer, so skipped ticks do not add to
    /// the clear time (Classic REbirth's stage-timer patch).
    pub play_timer_frozen: bool,
    /// RE 2: the odd sixtieth of `WinMain`'s count to the next second, which
    /// the 30 Hz play timer has no place for ([`Self::re2_play_clock`]).
    pub re2_play_clock_half: bool,
    /// The 48 item-box slots.
    pub item_box: [InventoryItem; ITEM_BOX_SLOTS],
    /// A room change requested by a door.
    pub transition: Option<RoomTransition>,
    /// The record that requested the pending [`GameState::transition`], so the
    /// engine can play its animation without re-probing the action table.
    pub transition_door: Option<Door>,
    /// The trace-visible state when the pending transition fired; see
    /// [`DoorYield`].
    pub door_yield: Option<DoorYield>,
    /// Mask-group toggles requested by `aot_switch`, consumed by the engine.
    pub mask_toggles: Vec<MaskToggle>,
    /// A `cut_set` that keeps the camera (`cutnext` to the current cut, leaving
    /// the save screen) asked the engine to rebuild the mask table.
    pub mask_reload: bool,
    /// The pending room-sprite hide mask queued by `room_sprite_hide` (0x49):
    /// one bit per group id. Consumed by the engine's mask pass, which clears
    /// the matching groups and empties the mask.
    pub sprite_hide: u32,
    /// Item ids picked up this room, in order, for tests.
    pub item_events: Vec<u8>,
    /// The last placeholder interaction recorded by the action layer.
    pub last_interaction: Option<RoomInteraction>,
    /// Fixed ticks elapsed.
    pub frame: u64,
    /// Call counts of opcodes whose systems do not exist yet.
    pub placeholders: BTreeMap<u8, u64>,
    /// Call counts of state-8 handlers with no implementation: any
    /// out-of-range behaviour the original would have dispatched through a
    /// NULL table slot. Behaviour 8 (weapon fire) now dispatches for real.
    pub npc_placeholders: BTreeMap<u8, u64>,
    /// Ordered `evt_exec`/`task_kill` requests, consumed by the engine's event
    /// VM. The script host cannot reach the VM's event slots, so starts and
    /// kills share one queue and are applied in program order, exactly the
    /// original's immediate `ScdEventEntry_Create` / table writes.
    pub pending_event_requests: Vec<EventRequest>,
    /// 3D entity sound cues queued by the state-8/9 handlers, consumed by the
    /// engine's mixer.
    pub entity_sounds: Vec<EntitySound>,
    /// `se_play_3d` (0x17) requests queued by the scripts, consumed by the
    /// engine's bank dispatch.
    pub snd3d_requests: Vec<Snd3dRequest>,
    /// Position-type-2 requests whose enemy index is past the entity table
    /// (the original reads out of bounds), counted for the corpus audit.
    pub snd3d_enemy_drops: u64,
    /// `se_play_3d` requests whose bank/table combination resolved to a typed
    /// no-op, counted by `(bank, id)` for the corpus audit.
    pub snd3d_noops: BTreeMap<(u8, u8), u64>,
    /// Global one-shot SE ids queued by the script handlers (the item-box lid
    /// plays `0x20`, the desk lid `0x24` and its key turn `0x26`). The port
    /// has no pack mapping for the global SE bank in this slice; the engine
    /// drains the queue (documented).
    pub sfx_requests: Vec<u16>,
    /// The platform random stream's 32-bit state (the original's
    /// `g_randState`). Starts at 1, the CRT default, and is never reseeded in
    /// gameplay; [`GameState::tick_entities`] draws it once per gameplay tick.
    /// Inside [`crate::joint_trail::damage_after_compose`].
    pub effect_pass_hit: bool,
    /// `g_playerEntity.move_speed_current` for the room action pass: the
    /// effect zone (0x0B) only ripples under a player who is moving.
    pub player_move_speed: i16,
    /// `g_spriteAnimActive`, the half of the double buffer this frame draws
    /// to: the effect zone ripples only on the frames it is set.
    pub buffer_half: u8,
    /// `g_roomActionEffectIndex` (0x004b9308): the effect zone's next ripple
    /// offset, a process-wide counter no room resets.
    pub effect_zone_index: u8,
    pub rand_state: u32,
    /// This frame's platform-random draw (the original's `g_RandSeed`), written
    /// once per gameplay tick before entity thinking and read by the NPC and
    /// effect consumers; the same value lands in the BioCard word `cmpw 3`
    /// reads (`state_words[3]`).
    pub rand_seed: u16,
    /// This frame's screen-shake offset (the original's `g_ScreenShakeOffsetX/Y`),
    /// rolled at the top of the gameplay tick while `MSF2_SCREEN_SHAKE` is set
    /// and read by the renderer. See [`GameState::roll_screen_shake`].
    pub screen_shake: [i32; 2],
    /// The last rolled shake offset as the original's `g_ScreenOffsetX/Y` and
    /// `g_SubpixelOffsetX/Y` hold it, relative to the screen centre. A
    /// screen-border room (`MSF2_SCREEN_BORDER`) never re-centres them, so
    /// once its shake stops the projection keeps the final roll until the
    /// next room load. See [`GameState::screen_offset`].
    pub screen_offset: [i32; 2],
    /// The effect pool (64 slots).
    pub effects: Box<effects::EffectPool>,
    /// The room's runtime object-model records, one per declared omodel slot;
    /// rebuilt by the init script and cleared on room entry.
    pub objects: ObjectTable,
    /// The room's runtime item-model records, one per declared item pair;
    /// built by `item_aot_set` and cleared on room entry.
    pub items: crate::objects::ItemTable,
    /// Queued `item_aot_set` palette darkenings (the two map items), indexed by
    /// pair. The host has no room borrow, so the engine applies them with the
    /// other room edits.
    pub item_palette_edits: Vec<u8>,
    /// Queued `obj` palette fix-ups by object pair, applied like
    /// [`Self::item_palette_edits`].
    pub object_palette_edits: Vec<(u8, crate::objects::PaletteFixup)>,
    /// Queued `inst_cfg` collision-boundary rewrites, applied by the engine's
    /// room tick before physics and cleared with it.
    pub collision_edits: Vec<CollisionEdit>,
    /// Queued `cam_set` camera rewrites, applied by the engine's room tick
    /// before lighting is read.
    pub camera_edits: Vec<CameraEdit>,
    /// `main_state_flags` bit 6: `tick_objects` is pushing an object this
    /// frame. The push behaviour starts the tick after it is raised.
    pub object_push: bool,
    /// The room mirror's geometry (enable/axis live in flag bank 5).
    pub mirror: MirrorState,
    /// The item-box lid flow.
    pub itembox: ItemBoxFlow,
    /// The desk interaction flow.
    pub desk: DeskFlow,
    /// Per-joint colour multiplier of the player model (`objs_hide` sets it
    /// dark red; default white).
    pub player_tint: [u8; 3],
    /// The current room's effect sprite metadata, re-resolved and page-packed
    /// on room entry (the original's room effect init). Shared so
    /// [`ScdGameHost::on_effect`] can pass it to [`effects::create`] while the
    /// pool is borrowed mutably.
    pub room_effects: Rc<effects::RoomEffects>,
    /// The global weapon-FX sprite metadata (`core00`), loaded once from the
    /// pack.
    pub weapon_effects: effects::WeaponEffects,
    /// Effect types already logged as missing in the current room, so a script
    /// spawning an undeclared type warns once.
    pub effect_missing_logged: BTreeSet<u8>,
    /// The last `effect_tracked` (0x3D) spawn's type and attach target, which
    /// `effect_kill_a` (0x3E) clears.
    pub last_tracked_effect: Option<(u8, effects::Attach)>,
    /// Call counts of effect behaviour ids with no implementation yet, indexed
    /// by the behaviour table entry. The corpus audit asserts every count is
    /// zero for the ids the shipped data can reach.
    pub effect_placeholder_hits: [u32; effects::EFFECT_BEHAVIOR_COUNT],
    /// Pool slot spawned by the last `spawn_from_header` behaviour, or `None`
    /// when the spawn failed. The floor-splash behaviour reads it to merge its
    /// light factor into the child.
    pub last_effect_spawn: Option<u8>,
    /// The save/load screen a pack's scripts registered through the hook API
    /// (`api:register_save_screen`), or `None` for the ported original screen.
    /// It is pack-level UI state, not part of a save block.
    pub save_screen: Option<String>,
    /// The run options: the `[game]` gameplay options from `arklay.toml` with
    /// their command-line overrides, and the command-line-only `--authentic`
    /// mode. Runtime options, not part of a save block.
    pub player_options: crate::player::Options,
    /// The gamepad rumble this tick's events asked for, taken by the window.
    /// Runtime state, not part of a save block.
    pub rumble: Option<Rumble>,
    /// The pack's item definitions (`item/<id>/item.xml`): kinds, stacks and
    /// heal effects. Static pack data, not part of a save block.
    pub item_defs: std::sync::Arc<crate::item_catalog::ItemCatalog>,
    /// The model viewer's model, standing in the room with no AI. A
    /// runtime option, not part of a save block.
    pub model_viewer: Option<Box<crate::model_viewer::Viewer>>,
}

/// A gamepad rumble a game event asks for, at full strength: the low- and
/// high-frequency motors' levels (SDL's 0 to 0xFFFF) and how long it lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rumble {
    pub low: u16,
    pub high: u16,
    pub ms: u32,
}

impl Rumble {
    /// The player takes damage.
    pub const HURT: Self = Self {
        low: 0xCCCC,
        high: 0x8000,
        ms: 250,
    };
    /// The player fires a round.
    pub const SHOT: Self = Self {
        low: 0x4CCC,
        high: 0xB333,
        ms: 90,
    };

    /// The stronger of each part of `self` and `other`.
    fn max(self, other: Self) -> Self {
        Self {
            low: self.low.max(other.low),
            high: self.high.max(other.high),
            ms: self.ms.max(other.ms),
        }
    }
}

impl GameState {
    /// The room's enemies and scene characters are gone. Their works' memory
    /// keeps what each held ([`crate::heap2::Heap::leave_room`]).
    pub(crate) fn clear_re2_works(&mut self) {
        let re2 = &self.re2;
        self.re2_heap.leave_room(|slot| re2.work_held(slot));
        self.re2.characters = Default::default();
    }

    /// The player's local matrix at `pos`. The original's joint compose
    /// skips `RotMatrix` of the player's facing while the captured bit
    /// (`zone_flags & 0x80`) is up, so the rotation a hold wrote stands.
    pub fn player_matrix(&self, pos: [i32; 3], angle: u16) -> crate::anim::Mat4x3 {
        if self.entities[0].zone_flags & 0x80 != 0 {
            crate::anim::Mat4x3 {
                r: self.player_held_rotation,
                t: pos,
            }
        } else {
            let arithmetic = crate::anim::Arithmetic::of_room(self.is_re2_room);
            crate::anim::Mat4x3 {
                r: arithmetic.rotation([0, angle as i16, 0]),
                t: pos,
            }
        }
    }

    /// Write a hold's composed matrix into the player's: the translation
    /// moves both position mirrors, the rotation stands while captured.
    pub fn hold_player_matrix(&mut self, held: &crate::anim::Mat4x3) {
        self.entities[0].pos = held.t;
        self.entities[0].zone_flags |= 0x80;
        self.player_held_rotation = held.r;
    }

    /// Ask for `rumble`, merged with any already asked for this tick.
    pub fn rumble(&mut self, rumble: Rumble) {
        self.rumble = Some(self.rumble.map_or(rumble, |pending| pending.max(rumble)));
    }
}

/// The initial entity array: only the player slot is spawned.
fn initial_entities() -> Box<[Entity; ENTITY_COUNT]> {
    let mut entities: Box<[Entity; ENTITY_COUNT]> = vec![Entity::default(); ENTITY_COUNT]
        .into_boxed_slice()
        .try_into()
        .expect("the entity table is a fixed-size block");
    entities[0].set_active(true);
    entities
}

impl Default for GameState {
    fn default() -> Self {
        let mut state_bytes = [0u8; STATE_BYTES];
        // `g_AttractMode_RoomCameraId` starts at 0x1F (a fresh room/stage
        // init's value); the room scripts' `cmpb 3` tests depend on it.
        state_bytes[3] = 0x1F;
        Self {
            id: RoomId::default(),
            origins: crate::state::RoomOrigins::default(),
            door_targets: Vec::new(),
            region: crate::scd::akscr::Region::Usa,
            flags: [FlagBank::default(); FLAG_BANK_COUNT],
            state_bytes,
            state_words: [0; STATE_WORDS],
            camera: CameraState::default(),
            message_item_slot: None,
            message_menu: false,
            message_flags: MESSAGE_FLAGS_INITIAL,
            message_flags_backup: MESSAGE_FLAGS_INITIAL,
            short_message_flags: 0xFFFF,
            message: MessageWindow::default(),
            bgm: BgmState::default(),
            room_bgm: [0xFF; ROOM_BGM_LEN],
            music: crate::music::MusicTables::default(),
            flag_names: crate::flag_names::FlagNames::default(),
            voice: VoiceState::default(),
            interactive: Box::default(),
            fmv: FmvState::default(),
            inventory: Vec::new(),
            rebecca_inventory: [InventoryItem::default(); INVENTORY_SLOTS_CHRIS],
            partner_backup: None,
            pack_inventory_slots: [None; 2],
            room_actions: [None; ROOM_ACTION_SLOTS],
            doors: [None; ROOM_ACTION_SLOTS],
            re2: Default::default(),
            is_re2_room: false,
            re2_item_get: None,
            re2_computer_request: None,
            re2_computer: None,
            re2_result: None,
            re2_computer_latches: [[false; 2]; 2],
            re2_crouch_item: None,
            re2_crouch_start: false,
            re2_message_stop: None,
            re2_message_stop_pending: None,
            re2_message_stop_raised: false,
            re2_items: None,
            re2_status_work: status2::work::StatusWork::default(),
            re2_file: status2::files::FileWork::default(),
            pad_repeat: pad_repeat::PadRepeat::default(),
            re2_items_start: None,
            re2_status_start: false,
            re2_status_start_dropped: false,
            re2_box_entrance: itembox2::Entrance::default(),
            re2_back: save2::BackRoutine::None,
            re2_save_requested: false,
            re2_save_fired: None,
            re2_hikidashi: hikidashi2::Hikidashi::default(),
            re2_box: None,
            re2_box_open: false,
            re2_status_raised: false,
            re2_status_gate_held: false,
            re2_status_scripted: None,
            re2_status_request: false,
            re2_script_map: None,
            re2_key_map: None,
            re2_config_request: false,
            re2_config_start_too: false,
            re2_key_lost: None,
            re2_no_enemies: None,
            re2_enemy_dest: Vec::new(),
            re2_heap: Default::default(),
            re2_heap_files: Default::default(),
            re2_enemy_speed: Vec::new(),
            re2_enemy_life_u: Vec::new(),
            re2_enemy_spl: Vec::new(),
            re2_enemy_vars: Vec::new(),
            stair_zones: StairZones::default(),
            stair_height: None,
            stair_entry: None,
            stair_climb: false,
            entities: initial_entities(),
            joint_trails: vec![[JointTrail::default(); 32]; ENTITY_COUNT]
                .into_boxed_slice()
                .try_into()
                .expect("the trail table is a fixed-size block"),
            entity_anims: vec![crate::enemy::EntityAnim::default(); ENTITY_COUNT]
                .into_boxed_slice()
                .try_into()
                .expect("the entity animation table is a fixed-size block"),
            joint_worlds: std::array::from_fn(|_| Vec::new()),
            // Build these arenas through a heap `Vec` so the (large) `Option`
            // slots are never materialised as one stack temporary: the debug
            // build's `Box::new(array::from_fn(..))` costs a stack copy of the
            // whole arena, which is what overflows a 1 MiB thread stack.
            web_clones: vec![None; crate::enemy::web::CLONE_CAP].into_boxed_slice(),
            web_joint_registry: [[0; 8]; 2],
            companions: vec![None; crate::enemy::companion::COMPANION_CAP]
                .into_boxed_slice()
                .try_into()
                .expect("the companion arena is a fixed-size block"),
            plant42_shared_body: None,
            plant42_capture: crate::anim::Mat4x3::default(),
            death_animation_flag: false,
            plant_eat: PlantEatJoints::default(),
            player_frozen_joints: Vec::new(),
            yawn_capture: crate::anim::Mat4x3::default(),
            neptune_capture: crate::anim::Mat4x3::default(),
            player_held_rotation: crate::anim::Mat4x3::default().r,
            tyrant: crate::enemy::tyrant::TyrantState::default(),
            player_attacker: None,
            player_damage: None,
            player_damage_owner: None,
            death_fade_request: false,
            player_speed: [0; 3],
            web_cap_logged: false,
            enemy_count: 0,
            saved_enemies: [crate::combat::SavedEnemyState::default();
                crate::combat::SAVED_ENEMY_SLOTS],
            combat: Box::default(),
            last_enemy_flags: 0,
            selected_entity: 0,
            last_picked_item: None,
            last_used_item: None,
            equipped: None,
            equipped_slot: None,
            // The shipped bio card equips the Beretta (`g_EquippedItemId` 2),
            // so `SetupCharacterData` leaves weapon id 2 in place.
            equipped_weapon_id: 2,
            weapon_bank: 2,
            sfx_bank_loads: [0; 4],
            player_flags: 0,
            cerberus_barked: false,
            scratch_vec: [0; 3],
            player_displacement: 0,
            player_distance_z: 0,
            scaled_down_dist: 0,
            hunter_scream_latch: 0,
            hunter_intro_jump_kind: 0,
            hunter_grab_one_shot: false,
            monster_plant_sides: 0,

            entity_bkp: 0,
            zone_path_walk: crate::enemy::walk::ZoneWalk::default(),
            costume_variant: 0,
            debug: DebugTools::default(),
            selected_item: None,
            max_health: 0,
            health_status: 0,
            poison_timer: 0,
            typewriter: TypewriterFlow::Idle,
            play_timer_frozen: false,
            re2_play_clock_half: false,
            item_box: [InventoryItem::default(); ITEM_BOX_SLOTS],
            transition: None,
            transition_door: None,
            door_yield: None,
            mask_toggles: Vec::new(),
            mask_reload: false,
            sprite_hide: 0,
            item_events: Vec::new(),
            last_interaction: None,
            frame: 0,
            selected_model: None,
            got_item_slot: None,
            pending_reach: None,
            event_item_used: false,
            special_light_masks: [0; 3],
            dpad_held: 0,
            dpad_pressed: 0,
            countdown_frame: 0,
            countdown_hud: None,
            re2_die_camera: None,
            re2_ex_door_view: None,
            dpad_blanked: 0,
            zone_edits: Vec::new(),
            room_light_edits: Vec::new(),
            placeholders: BTreeMap::new(),
            npc_placeholders: BTreeMap::new(),
            pending_event_requests: Vec::new(),
            entity_sounds: Vec::new(),
            snd3d_requests: Vec::new(),
            snd3d_enemy_drops: 0,
            snd3d_noops: BTreeMap::new(),
            sfx_requests: Vec::new(),
            effect_pass_hit: false,
            player_move_speed: 0,
            buffer_half: 0,
            effect_zone_index: 0,
            rand_state: 1,
            rand_seed: 0,
            screen_shake: [0, 0],
            screen_offset: [0, 0],
            effects: Box::new(effects::EffectPool::new()),
            objects: ObjectTable::default(),
            items: crate::objects::ItemTable::default(),
            item_palette_edits: Vec::new(),
            object_palette_edits: Vec::new(),
            collision_edits: Vec::new(),
            camera_edits: Vec::new(),
            object_push: false,
            mirror: MirrorState::default(),
            itembox: ItemBoxFlow::default(),
            desk: DeskFlow::default(),
            player_tint: [255; 3],
            room_effects: Rc::new(effects::RoomEffects::default()),
            weapon_effects: effects::WeaponEffects::default(),
            effect_missing_logged: BTreeSet::new(),
            last_tracked_effect: None,
            effect_placeholder_hits: [0; effects::EFFECT_BEHAVIOR_COUNT],
            last_effect_spawn: None,
            save_screen: None,
            player_options: crate::player::Options::default(),
            rumble: None,
            item_defs: crate::item_catalog::ItemCatalog::embedded(),
            model_viewer: None,
        }
    }
}

/// One draw of the original's platform random stream: the MSVC 32-bit linear
/// congruential generator `state = state * 214013 + 2531011`, returning bits
/// 16..30.
///
/// The original seeds this stream once at boot with the CRT default 1 and
/// draws it once per gameplay frame into `g_RandSeed` (BioCard word 3, the
/// word scripts roll dice with via `cmpw 3`); the same stream feeds screen
/// shake and the NPC/effect consumers. The port starts at 1 and never
/// reseeds, not even across a room load.
pub fn platform_rand(state: &mut u32) -> u16 {
    *state = state.wrapping_mul(214013).wrapping_add(2531011);
    ((*state >> 16) & 0x7FFF) as u16
}

impl GameState {
    /// Create the state for `id`, seeding the identity bytes from the room id
    /// and resolving the room's effect sprite metadata.
    pub fn new(id: RoomId, room: &RoomState) -> Self {
        let mut state = Self {
            id,
            door_targets: room.door_targets.clone(),
            ..Self::default()
        };
        // The scripts' `B_STAGE` and `B_ROOM` are the origin's, the room the
        // scripts were written for.
        let origin = room.origin.map_or(id, |origin| id.as_origin(origin));
        state.state_bytes[0] = origin.stage;
        state.state_bytes[1] = origin.room;
        state.set_camera_cut(0);
        state.state_bytes[STATE_BYTE_CHARACTER as usize] = id.player_flag & 1;
        state.sync_variant_flags();
        // RE2's `pPl.Id` and `scd_var_next_pld`: the scenario's character.
        state.set_re2_player_id(id.player_flag & 1);
        // `GameInit` parks the special-room-light state at -1 so no overlay
        // draws until a script arms one.
        state.state_words[1] = 0xFFFF;
        // InitializeGame derives the maximum from the character on every path,
        // so a state built without `seed_new_game` still has a real maximum.
        state.max_health = character_max_health(id.player_flag);
        state.resolve_room_effects(room);
        state.objects.reset(usize::from(room.omodel_slot_count));
        state.objects.set_no_model(room);
        state.items.reset(usize::from(room.item_count));
        state
    }

    /// Set the release the base pack was converted from, which the room
    /// scripts test through [`MSF_REGION_JPN`] and [`MSF_REGION_EUR`].
    pub fn set_region(&mut self, region: crate::scd::akscr::Region) {
        self.region = region;
        self.sync_variant_flags();
    }

    /// Raise the flags the room scripts test the room's variant with, from
    /// the room being run: [`MSF_CHAR_VARIANT`] for Jill (the original's own
    /// selector of her room files), in a mansion room (by
    /// its origin) [`SCENARIO_FLAG_MANSION2`] for the second visit (the original's
    /// selector of the stage 6 and 7 files, which the doors already follow),
    /// and the port's [`MSF_REGION_JPN`] / [`MSF_REGION_EUR`] for the release.
    /// In normal play the first two already hold; this keeps them true for a
    /// room booted, loaded or jumped to directly.
    pub fn sync_variant_flags(&mut self) {
        use crate::scd::akscr::Region;
        let mode = |on: bool| if on { 0 } else { 1 };
        self.apply_flag(5, MSF_CHAR_VARIANT, mode(self.id.player_flag & 1 == 1));
        // The visit is the origin's: a copy of a mansion room has both.
        let origin = self.origin();
        if origin.is_mansion() {
            self.apply_flag(BANK_SCENARIO, SCENARIO_FLAG_MANSION2, mode(origin.mansion2));
        }
        self.apply_flag(5, MSF_REGION_JPN, mode(self.region == Region::Jpn));
        self.apply_flag(5, MSF_REGION_EUR, mode(self.region == Region::Eur));
    }

    /// Re-resolve the room's effect sprite metadata, re-running the two-pass
    /// page packing (the original's room effect init).
    pub fn resolve_room_effects(&mut self, room: &RoomState) {
        let mut resolved = room.effects.clone();
        effects::pages::pack(&self.weapon_effects, &mut resolved);
        self.room_effects = Rc::new(resolved);
    }

    /// Install the global weapon-FX metadata loaded from the pack.
    ///
    /// The room's sprite records must then be repacked once against the
    /// installed table with [`GameState::resolve_room_effects`], which always
    /// starts from the freshly parsed room effects. Repacking the current
    /// [`GameState::room_effects`] here would bias their UV V bytes a second
    /// time (the records are already packed once by [`GameState::new`]).
    pub fn set_weapon_effects(&mut self, weapon: effects::WeaponEffects) {
        self.weapon_effects = weapon;
    }

    /// The room the game draws, which is the loaded room unless a script
    /// rewrote the room byte. Only room 303 does, for its death replay
    /// (`setb(B_ROOM, ROOM_311, 0)`): the RDT stays loaded, but every read of
    /// `g_roomId` from then on sees room 311. `load_room_bg_image` special-cases
    /// that id, reading `RC311<camera>.pak` on each cut, and the masks and the
    /// per-camera bias tables are looked up under it too.
    ///
    /// The room byte holds the origin's room ([`GameState::enter_room`]),
    /// so a copy of room 303 draws the pack's own room 311.
    pub fn drawn_room(&self, loaded: RoomId) -> RoomId {
        let byte = self.state_bytes[1];
        let origin = self.origins.of(loaded);
        if (origin.stage, origin.room) == (3, 0x03) && byte == ROOM_SCRAPPED_HELIPORT {
            RoomId {
                room: byte,
                ..origin
            }
        } else {
            loaded
        }
    }

    /// A script's `cut_set`: the mask table is rebuilt, which also discards the
    /// toggles the same step queued for the table it replaces.
    fn cut_set_masks(&mut self) {
        self.mask_toggles.clear();
        self.mask_reload = true;
    }

    /// Store the current room camera id in both the camera state and the
    /// BioCard byte the scripts read with `setb`/`cmpb`. In RE 2 this is
    /// `Cut_change` (`0x4C4E60`), which also points `Cut_check` at the cut's
    /// own zones.
    pub fn set_camera_cut(&mut self, cut: usize) {
        self.re2.can_draw = 0;
        self.re2.cut_list = None;
        self.re2.cut_changes = self.re2.cut_changes.wrapping_add(1);
        self.write_camera_cut(cut);
    }

    /// The live cut alone (RE 2's `0x989EEA`), written with no `Cut_change`:
    /// `Cut_check` stays on the list it was walking.
    fn write_camera_cut(&mut self, cut: usize) {
        self.camera.current_cut = cut;
        self.set_byte(STATE_BYTE_ROOM_CAMERA, cut as u8);
    }

    /// The `ck` condition: true when the selected bit differs from `expected`.
    /// An out-of-range bank is false, matching the original handler.
    ///
    /// Bank 6 is not a standalone bank in the original: its SCD handlers cast
    /// `&g_message_flags` to a dword, so selectors 16..=31 address
    /// `message_flags` and 0..=15 the adjacent short-word backup. See
    /// `message_bank_selector`.
    pub fn flag_test(&self, bank: u8, sel: u8, expected: bool) -> bool {
        if bank == 6
            && let Some((main_word, mask)) = message_bank_selector(sel)
        {
            let word = if main_word {
                self.message_flags
            } else {
                self.short_message_flags
            };
            return (word & mask != 0) != expected;
        }
        match self.flags.get(usize::from(bank)) {
            Some(bank) => bank.bit(sel) != expected,
            None => false,
        }
    }

    /// Apply a `set` operation to a flag bank. `false` for a bad bank or mode.
    /// Bank 6 routes into the message words like [`GameState::flag_test`].
    pub fn apply_flag(&mut self, bank: u8, sel: u8, mode: u8) -> bool {
        if bank == 6
            && let Some((main_word, mask)) = message_bank_selector(sel)
        {
            let word = if main_word {
                &mut self.message_flags
            } else {
                &mut self.short_message_flags
            };
            match mode {
                0 => *word |= mask,
                1 => *word &= !mask,
                2 => *word ^= mask,
                _ => return false,
            }
            return true;
        }
        match self.flags.get_mut(usize::from(bank)) {
            Some(bank) => bank.apply(sel, mode),
            None => false,
        }
    }

    /// Whether a voice line is playing (`MSF_VOICE_PLAYING` in flag bank 5).
    ///
    /// The `voice_play` handler raises the bit when a line is requested and the
    /// engine clears it when the mixer reports the line finished; the event
    /// VM's F7 wait polls this through [`GameState::script_waiting`].
    pub fn voice_playing(&self) -> bool {
        self.flags[5].bit(MSF_VOICE_PLAYING)
    }

    /// The event VM's F7 wait predicate: hold the frame while a voice line
    /// plays or a message menu choice (`0x80`) is pending.
    pub fn script_waiting(&self) -> bool {
        self.voice_playing() || (self.message.menu_choice_id() & 0x80) != 0
    }

    /// Raise the voice-playing bit (a line was accepted for playback).
    pub fn set_voice_playing(&mut self) {
        self.apply_flag(5, MSF_VOICE_PLAYING, 0);
    }

    /// Clear the voice-playing bit (the line finished, failed to load, or a
    /// type-2/`bgm_stop_all` stop ran).
    pub fn clear_voice_playing(&mut self) {
        self.apply_flag(5, MSF_VOICE_PLAYING, 1);
    }

    /// Whether a film request is pending (`MSF_FMV_REQUEST` in flag bank 5).
    pub fn fmv_requested(&self) -> bool {
        self.flags[5].bit(MSF_FMV_REQUEST)
    }

    /// Take the pending film request, clearing the request bit.
    ///
    /// The engine's gameplay tick is the single consumer; a headless capture
    /// loop takes and drops the request so a film can never stall the run.
    /// One tick of the original's self-destruct clock (`0x00480c6a`). The
    /// seconds count all game; a script writing `0x7FFF` restarts them, and
    /// `MSF2_COUNTDOWN_ACTIVE` only decides whether they are shown and end in
    /// the explosion. Returns whether the clock ran out this tick: the
    /// original then skips the frame's scripts, entities and player.
    pub fn tick_countdown(&mut self) -> bool {
        let word = usize::from(STATE_WORD_COUNTDOWN);
        let dead = self.flags[5].bit(MSF_PLAYER_DEAD);
        let mut seconds = self.state_words[word] as i16;
        if self.countdown_frame > 29 || seconds == 0x7FFF {
            self.countdown_frame = 0;
            if seconds >= 0x7FFE {
                seconds = 0;
            } else if !dead {
                seconds += 1;
            }
            self.state_words[word] = seconds as u16;
        }
        if self.flags[5].bit(MSF2_COUNTDOWN_ACTIVE) {
            if self.state_words[word] == COUNTDOWN_EXPIRED {
                self.player_flags = 0;
                self.entities[0].status_flags = 0;
                self.apply_flag(5, MSF_PLAYER_DEAD, 0);
                self.apply_flag(5, MSF2_COUNTDOWN_ACTIVE, 1);
                self.apply_flag(5, MSF_FMV_REQUEST, 0);
                self.fmv.request = Some(COUNTDOWN_FILM);
                return true;
            }
            self.countdown_hud = Some(CountdownHud::new(seconds, self.countdown_frame));
        }
        if !dead {
            self.countdown_frame += 1;
        }
        false
    }

    /// Whether the seconds stand at the explosion. The original tests only
    /// the count, so an ordinary death in that one second also takes the
    /// explosion's way into the game over.
    pub fn countdown_at_explosion(&self) -> bool {
        self.state_words[usize::from(STATE_WORD_COUNTDOWN)] == COUNTDOWN_EXPIRED
    }

    pub fn take_fmv_request(&mut self) -> Option<u8> {
        let id = self.fmv.request.take();
        if id.is_some() {
            self.apply_flag(5, MSF_FMV_REQUEST, 1);
            self.fmv.taken += 1;
        }
        id
    }

    /// Whether a bank-7 room-items bit marks its item as still in the room.
    ///
    /// The original's bank starts at 0xFF ("bit set = item still here", the
    /// shipped `NEW_GAME_ROOM_ITEMS` pattern) and a pick-up clears the bit,
    /// so a set bit registers the item action and builds a visible model.
    /// Every selector value is a real bit, including `0xFF` (two shipped
    /// builds use it).
    pub fn room_item_present(&self, flag: u8) -> bool {
        self.flag_test(7, flag, false)
    }

    /// Mark a bank-7 room-items bit as taken (clear it).
    pub fn mark_item_taken(&mut self, flag: u8) {
        self.apply_flag(7, flag, 1);
    }

    /// Read one byte of the original's unbounded BioCard-relative state array.
    ///
    /// Indices below [`BIO_BLOCK_BYTES`] are the state block itself. Past it
    /// the original walks straight into the packed flag banks, so the shipped
    /// out-of-block writes alias them instead of vanishing:
    /// `52..=83` scenarioFlags2, `84..=91` locksFlags, `92..=123`
    /// enemiesFlags, `124..=155` roomItemsFlags, `156..=159` the examined-item
    /// bytes, `160..=175` scenarioFlags, `176..=195` roomFlags. Anything past
    /// the itembox area reads 0, exactly as an out-of-range byte of the
    /// original's block would only mean something for a game that packed its
    /// globals adjacently.
    fn biocard_byte(&self, index: u8) -> u8 {
        let index = usize::from(index);
        if index < BIO_BLOCK_BYTES {
            return self.state_bytes.get(index).copied().unwrap_or(0);
        }
        match index {
            52..=83 => self.flags[1].bytes()[index - 52],
            84..=91 => self.flags[2].bytes()[index - 84],
            92..=123 => self.flags[3].bytes()[index - 92],
            124..=155 => self.flags[7].bytes()[index - 124],
            156..=159 => self.message.examined[index - 156],
            160..=175 => self.flags[0].bytes()[index - 160],
            176..=195 => self.flags[8].bytes()[index - 176],
            _ => 0,
        }
    }

    /// Write one byte of the original's unbounded BioCard-relative state
    /// array. The out-of-block ranges alias the flag banks, mirroring
    /// [`Self::biocard_byte`].
    fn set_biocard_byte(&mut self, index: u8, value: u8) {
        let index = usize::from(index);
        if index < BIO_BLOCK_BYTES {
            if let Some(slot) = self.state_bytes.get_mut(index) {
                *slot = value;
            }
            return;
        }
        match index {
            52..=83 => self.flags[1].bytes_mut()[index - 52] = value,
            84..=91 => self.flags[2].bytes_mut()[index - 84] = value,
            92..=123 => self.flags[3].bytes_mut()[index - 92] = value,
            124..=155 => self.flags[7].bytes_mut()[index - 124] = value,
            156..=159 => self.message.examined[index - 156] = value,
            160..=175 => self.flags[0].bytes_mut()[index - 160] = value,
            176..=195 => self.flags[8].bytes_mut()[index - 176] = value,
            _ => {}
        }
    }

    /// Read one word of the original's BioCard-relative fading-state array:
    /// word 0 `fadingState` .. word 15 the health-status/dcMode pair, then the
    /// same flag-bank aliases as [`Self::biocard_byte`] (`16..` from
    /// scenarioFlags2, two-byte stride).
    fn biocard_word(&self, index: u8) -> u16 {
        let index = usize::from(index);
        if index < 16 {
            return self.state_words.get(index).copied().unwrap_or(0);
        }
        let lo = self.biocard_byte((0x14 + index * 2) as u8);
        let hi = self.biocard_byte((0x15 + index * 2) as u8);
        u16::from(lo) | (u16::from(hi) << 8)
    }

    /// Write one word of the BioCard-relative fading-state array.
    fn set_biocard_word(&mut self, index: u8, value: u16) {
        let index = usize::from(index);
        if index < 16 {
            if let Some(slot) = self.state_words.get_mut(index) {
                *slot = value;
            }
            return;
        }
        self.set_biocard_byte((0x14 + index * 2) as u8, value as u8);
        self.set_biocard_byte((0x15 + index * 2) as u8, (value >> 8) as u8);
    }

    /// The `cmpb` condition on the BioCard state byte at `index`.
    pub fn compare_byte(&self, index: u8, mode: u8, value: u8) -> bool {
        let state = self.biocard_byte(index);
        compare(mode, i64::from(state), i64::from(value))
    }

    /// The `cmpw` condition on the BioCard fading-state word at `index`,
    /// comparing unsigned words.
    pub fn compare_word(&self, index: u8, mode: u8, value: i16) -> bool {
        let state = self.biocard_word(index);
        compare(mode, i64::from(state), i64::from(value as u16))
    }

    /// Write one `setb` state byte.
    ///
    /// Index [`STATE_BYTE_ROOM_CAMERA`] is the live camera id, so writing it
    /// also moves [`GameState::camera`]; index [`STATE_BYTE_MENU_CHOICE`] is
    /// the window's menu-choice byte, index [`STATE_BYTE_SELECTED_ITEM`] the
    /// item name substitution reads, and [`STATE_BYTE_HEALTH_STATUS`] mirrors
    /// into [`GameState::health_status`]. Indices past the 52-byte state block
    /// alias the packed flag banks exactly like the original's unchecked
    /// `(&g_stageId)[index]` (shipped rooms use 57 and 82, both inside
    /// scenarioFlags2).
    pub fn set_byte(&mut self, index: u8, value: u8) {
        if index == STATE_BYTE_ROOM_CAMERA {
            self.camera.current_cut = usize::from(value);
        }
        if index == STATE_BYTE_MENU_CHOICE {
            self.message.set_menu_choice_id(value);
        }
        if index == STATE_BYTE_SELECTED_ITEM {
            self.selected_item = (value != 0).then_some(value);
        }
        if index == STATE_BYTE_HEALTH_STATUS {
            self.health_status = value;
        }
        self.set_biocard_byte(index, value);
    }

    /// One of RE2's flags, as the scripts' `Ck` reads it: the message bank's
    /// last byte is `fg_message`, the message's own state.
    pub fn re2_flag(&self, bank: u8, index: u8) -> bool {
        match crate::scd2::host::message_bit(bank, index) {
            Some(bit) => self.message.message_state() & bit != 0,
            None => self.re2.flag(bank, index),
        }
    }

    /// Write one of RE2's flags as the scripts' `Set` does: `op` 0 clears it,
    /// 1 raises it and 7 turns it over.
    pub fn set_re2_flag(&mut self, bank: u8, index: u8, op: u8) {
        let Some(bit) = crate::scd2::host::message_bit(bank, index) else {
            self.re2.set_flag(bank, index, op);
            return;
        };
        let state = self.message.message_state();
        let state = match op {
            0 => state & !bit,
            1 => state | bit,
            7 => state ^ bit,
            _ => return,
        };
        self.message.set_typed(state & 0x40 != 0);
        self.set_byte(STATE_BYTE_MENU_CHOICE, state & !0x40);
    }

    /// Write one `setw` state word, aliasing the flag banks past word 15.
    pub fn set_word(&mut self, index: u8, value: u16) {
        self.set_biocard_word(index, value);
    }

    /// Count one execution of a not-yet-implemented opcode.
    pub fn record_placeholder(&mut self, op: u8) {
        *self.placeholders.entry(op).or_insert(0) += 1;
    }

    /// Count one fixed tick.
    ///
    /// The play timer advances with each gameplay frame, exactly like the
    /// original's `Game_timer` running under `game_loop`. It lives in the
    /// BioCard state image (0x224) so a save/load round-trips it; films and
    /// frozen frames never call this, so they do not count.
    pub fn advance_frame(&mut self) {
        self.frame = self.frame.saturating_add(1);
        self.advance_play_timer();
    }

    /// Count one frame on the play timer.
    pub fn advance_play_timer(&mut self) {
        // RE 2's clock counts `WinMain`'s frames, whatever runs in them
        // ([`Self::step_re2_play_clock`]).
        if self.play_timer_frozen || self.is_re2_room {
            return;
        }
        let timer = self.play_timer().saturating_add(1);
        self.set_play_timer(timer);
    }

    /// The 30 Hz play timer (BioCard 0x224).
    pub fn play_timer(&self) -> u32 {
        u32::from_le_bytes(
            self.state_bytes[usize::from(STATE_BYTE_PLAY_TIMER)..][..4]
                .try_into()
                .expect("the state image holds the timer"),
        )
    }

    /// RE 2's `GameSeconds` (`0x680588`; the save work keeps it at
    /// `0x98E99C`).
    pub fn re2_game_seconds(&self) -> u32 {
        self.play_timer() / PLAY_TIMER_SECOND
    }

    /// RE 2's play clock: `GameSeconds` and `WinMain`'s count to the next
    /// (`FrameCurrent`), in sixtieths.
    pub fn re2_play_clock(&self) -> (u32, u32) {
        let timer = self.play_timer();
        let count = timer % PLAY_TIMER_SECOND * 2 + u32::from(self.re2_play_clock_half);
        (timer / PLAY_TIMER_SECOND, count)
    }

    /// Place RE 2's play clock: the seconds and the count to the next.
    pub fn set_re2_play_clock(&mut self, seconds: u32, count: u32) {
        let count = count.min(RE2_PLAY_CLOCK_SECOND - 1);
        self.re2_play_clock_half = count % 2 == 1;
        self.set_play_timer(
            seconds
                .saturating_mul(PLAY_TIMER_SECOND)
                .saturating_add(count / 2),
        );
    }

    /// `WinMain`'s count after a frame's `Psx_main`: `sixtieths` is the
    /// frame's length, 2 at 30 frames a second and 1 at 60.
    pub fn step_re2_play_clock(&mut self, sixtieths: u32) {
        let (mut seconds, mut count) = self.re2_play_clock();
        count += sixtieths;
        if count >= RE2_PLAY_CLOCK_SECOND {
            count -= RE2_PLAY_CLOCK_SECOND;
            seconds = seconds.saturating_add(1);
        }
        self.set_re2_play_clock(seconds, count);
    }

    /// `SetGameSeconds(seconds)` (`0x4428F0`), which the pause's resume
    /// calls with the seconds its press read: `WinMain`'s count to the next
    /// second (`FrameCurrent`) runs on. 1 is the call's read, not a value,
    /// so seconds of 1 are left as they stand.
    pub fn set_re2_game_seconds(&mut self, seconds: u32) {
        if seconds == 1 {
            return;
        }
        let (_, count) = self.re2_play_clock();
        self.set_re2_play_clock(seconds, count);
    }

    /// Store the 30 Hz play timer (BioCard 0x224).
    pub fn set_play_timer(&mut self, ticks: u32) {
        let offset = usize::from(STATE_BYTE_PLAY_TIMER);
        self.state_bytes[offset..offset + 4].copy_from_slice(&ticks.to_le_bytes());
    }

    /// `evt_work_set`: turn a type/index pair into a selection.
    ///
    /// Type 0 is the player, type 1 an enemy (`index` becomes slot
    /// `index + 1`), type 2 an object model and type 3 an item model. The two
    /// model kinds have no entity slot, so they clear [`Self::selected_entity`]
    /// and record [`Self::selected_model`] instead; a later actor/tween op can
    /// then resolve the record's live transform. Returns whether a valid
    /// selection was made (an out-of-range index still counts as selected, the
    /// way the original's pointer table would hand back whatever sits there).
    pub fn select_entity(&mut self, entity_type: u8, index: u8) -> bool {
        self.selected_model = None;
        match entity_type {
            0 => {
                self.selected_entity = 0;
                true
            }
            1 => {
                let slot = 1usize.checked_add(usize::from(index));
                match slot.filter(|slot| *slot < ENTITY_COUNT) {
                    Some(slot) => {
                        self.selected_entity = slot as u8;
                        true
                    }
                    None => {
                        self.selected_entity = ENTITY_NONE;
                        false
                    }
                }
            }
            2 => {
                self.selected_model = Some(ModelTarget::Object(index));
                self.selected_entity = ENTITY_NONE;
                true
            }
            3 => {
                self.selected_model = Some(ModelTarget::Item(index));
                self.selected_entity = ENTITY_NONE;
                true
            }
            _ => {
                self.selected_entity = ENTITY_NONE;
                false
            }
        }
    }

    /// One entity by slot.
    pub fn entity(&self, slot: u8) -> Option<&Entity> {
        self.entities.get(usize::from(slot))
    }

    /// One entity by slot, mutably.
    pub fn entity_mut(&mut self, slot: u8) -> Option<&mut Entity> {
        self.entities.get_mut(usize::from(slot))
    }

    /// The entity the current event selected.
    pub fn selected_entity(&self) -> Option<&Entity> {
        if self.selected_entity == ENTITY_NONE {
            return None;
        }
        self.entity(self.selected_entity)
    }

    /// The entity the current event selected, mutably.
    pub fn selected_entity_mut(&mut self) -> Option<&mut Entity> {
        if self.selected_entity == ENTITY_NONE {
            return None;
        }
        self.entity_mut(self.selected_entity)
    }

    /// `enemy` (0x1B): allocate or re-initialise one character slot from the
    /// 22-byte record. Returns whether an entity was initialised.
    ///
    /// Operand layout (byte offsets from the opcode): `+1` id, `+2`
    /// behaviour/weapon selector, `+3` guard bit, `+4` force-init, `+5` SCA
    /// hit words, `+6` rotation X, `+8` yaw, `+10` rotation Z, `+12`/`+14`/
    /// `+16` X/Y/Z, `+18` slot low nibble, `+19` animation id, `+20`
    /// animation frame, `+21` variant high nibble.
    ///
    /// A guard bit other than `0xFF` skips the whole record when the bank-3
    /// bit is already set. Monster ids (`0x00..=0x16`), the filler range and
    /// the scripted characters (`0x20..=0x2E`) all allocate; ids above the
    /// original's dispatch table are parsed by the reader but allocate
    /// nothing.
    ///
    /// The force-init byte gates the saved-state restore: without it, a
    /// matching [`GameState::saved_enemies`] entry is copied into the slot
    /// and the spawn init block is skipped. The always-run reset block then
    /// clears the state/action/animation bytes and (re)counts the slot,
    /// exactly like the original.
    pub fn spawn_enemy(&mut self, operands: &[Operand]) -> bool {
        let guard = operand_u8(operands, 2);
        if guard != 0xFF && self.flags[usize::from(BANK_ENEMIES)].bit(guard) {
            return false;
        }
        let id = operand_u8(operands, 0);
        if id > CHARACTER_ID_MAX {
            return false;
        }
        let slot = 1 + usize::from(operand_u8(operands, 11) & 0x0F);
        let force_init = operand_u8(operands, 3) != 0;
        let occupied = self.entities[slot].active();

        // The pre-block always writes the record's Y, the packed spawn-type
        // byte and the force marker before the restore runs.
        let variant = (operand_u8(operands, 11) & 0x0F)
            | ((operand_u8(operands, 14) & 0x0F) << 4)
            | if force_init { 0x80 } else { 0 };
        self.entities[slot].pos[1] = i32::from(operand_i16(operands, 9));
        self.entities[slot].variant = variant;

        // Without the force byte, a matching saved snapshot suppresses the
        // init block; the record's position is then ignored.
        let restored = !force_init && self.restore_saved_enemy(slot, variant);

        if !restored {
            let entity = &mut self.entities[slot];
            entity.id = id;
            // The init block writes exactly 1, clearing any bits an occupied
            // slot carried.
            entity.status_flags = ENTITY_STATUS_ACTIVE;
            entity.behavior_flags = operand_u8(operands, 1);
            entity.pitch = operand_i16(operands, 5) as u16;
            entity.angle = operand_u16(operands, 6);
            entity.roll = operand_u16(operands, 7);
            // The record's X and Z are zero-extended, Y is sign-extended.
            entity.pos[0] = i32::from(operand_u16(operands, 8));
            entity.pos[2] = i32::from(operand_u16(operands, 10));
            // `cmd_enemy_set` writes the SVECTOR position from the same
            // operands.
            entity.saved_pos = Some(entity.pos);
            entity.animation_id = operand_u8(operands, 12);
            entity.animation_frame_id = operand_u8(operands, 13);
            entity.timing_control = 1;
        }

        // The reset block runs whenever the status bit is set, on a restore
        // hit too: it overwrites the id/state/animation words from the record
        // but keeps the restored position.
        if self.entities[slot].status_flags & ENTITY_STATUS_ACTIVE != 0 {
            let entity = &mut self.entities[slot];
            entity.set_state(0);
            entity.set_ignore(0);
            entity.action_behavior = 0;
            entity.action_state = 0;
            entity.id = id;
            entity.death_event_id = operand_u8(operands, 2);
            entity.pitch = operand_i16(operands, 5) as u16;
            entity.roll = operand_u16(operands, 7);
            entity.hit_state = 0;
            entity.joint_scale = 0;
            entity.collision_flags = 0;
            entity.look_at_flags = 0;
            // The original points the new entity at the SCA record
            // g_scaDataTable[0] (Chris' radius/hit box) until the character's
            // state-0 init swaps in its own record. The port stores the same
            // default record; per-character volumes are derived from
            // `enemy::data` wherever the collision layer needs it, and
            // monster scripts overwrite the live fields with `e:set_sca`.
            entity.sca_radius = DEFAULT_ENEMY_RADIUS;
            entity.sca_half_height = DEFAULT_ENEMY_HALF_HEIGHT;
            entity.sca_offset = DEFAULT_ENEMY_SCA_OFFSET;
            // `pSca_hit_data` is only written by the entity's own update, so a
            // freshly spawned slot starts with the zeroed pool words until its
            // first SetEntityScaHitData.
            entity.sca_world = [0; 3];
            entity.sca_world2 = [0; 3];
            entity.sca_hit_delta = [0; 3];
            // The new character's model brings fresh joint structs: no joint
            // stays held at the world a previous occupant's script wrote.
            self.entity_anims[slot].held.clear();
            self.entity_anims[slot].loose.clear();
            if !occupied {
                self.enemy_count = self.enemy_count.saturating_add(1);
            }
        }
        true
    }

    /// `eml_state` (0x28): change one property of the enemy named by
    /// `operands[1]`. An unknown sub-command or slot is inert; the reader
    /// stops the stream before an unknown sub-command is ever decoded.
    pub fn apply_eml_state(&mut self, operands: &[Operand]) {
        let Some(slot) = operand_u8(operands, 1)
            .checked_add(1)
            .filter(|slot| usize::from(*slot) < ENTITY_COUNT)
        else {
            return;
        };
        let sub_command = operand_u8(operands, 2);
        let param = operand_u16(operands, 3);
        let entity = &mut self.entities[usize::from(slot)];
        match sub_command {
            0 => entity.behavior_flags = param as u8,
            1 => {
                entity.set_state(2);
                entity.set_ignore(0);
                entity.action_behavior = 0;
                entity.action_state = 0;
                entity.health = param as i16;
                entity.hit_state = operand_u8(operands, 4);
            }
            2 => {
                entity.action_behavior = param as u8;
                entity.action_state = 0;
            }
            3 => {
                let mode = (param >> 8) as u8;
                let value = param as u8;
                match mode {
                    0 => entity.status_flags = value,
                    1 => entity.status_flags |= value,
                    2 => entity.status_flags ^= value,
                    _ => {}
                }
            }
            5 => entity.angle = param,
            6 => entity.blend_counter = 0,
            8 => {
                entity.set_state(9);
                entity.set_ignore(0);
                entity.action_behavior = 0;
                entity.action_state = 0;
            }
            9 => {
                // The original XORs each joint's own flag bit (bit i toggles
                // joint i's flags byte); the port records the same bitfield
                // and the renderer folds it into the hidden-joint mask.
                entity.joint_flags ^= u32::from(param);
            }
            10 => entity.action_state = param as u8,
            _ => {}
        }
    }

    /// Add the raw tint deltas to every enemy slot of the given id, within
    /// the live enemy count - the original's shared additive-tint enemy scan.
    /// Slot `1 + enemy` is the port's stand-in for enemy-list index `enemy`.
    pub fn tint_enemies_by_id(&mut self, id: u8, r: i16, g: i16, b: i16) {
        let count = usize::from(self.enemy_count).min(ENTITY_COUNT - 1);
        for enemy in 0..count {
            let entity = &mut self.entities[1 + enemy];
            if entity.id == id {
                entity.add_model_tint(r, g, b);
            }
        }
    }

    /// The enemy positions the backward walk's view scan tests (the enemy
    /// loop of `player_ctrl_behavior_run`, 0x00495f1e). The original walks
    /// `g_EnemiesList`'s 30 slots and spends `g_enemy_count` on active slots
    /// only, so the scan covers the first `enemy_count` active slots. A dead
    /// or suppressed one uses up a place without being tested; an inactive
    /// slot costs nothing.
    pub fn back_walk_view_points(&self) -> impl Iterator<Item = [i32; 3]> + '_ {
        self.entities[1..=crate::combat::ENEMY_LIST_LEN]
            .iter()
            .filter(|entity| entity.active())
            .take(usize::from(self.enemy_count))
            .filter(|entity| entity.health >= 0 && entity.behavior_flags & 0x80 == 0)
            .map(|entity| entity.pos)
    }

    /// `get_eml_state` (0x39): copy an enemy's `behavior_flags` into the byte
    /// scripts read back. An out-of-range slot leaves the byte untouched.
    pub fn read_enemy_flags(&mut self, index: u8) {
        if let Some(slot) = index
            .checked_add(1)
            .filter(|slot| usize::from(*slot) < ENTITY_COUNT)
        {
            self.last_enemy_flags = self.entities[usize::from(slot)].behavior_flags;
        }
    }

    /// One native update per active entity slot (1..), called after the event
    /// VM and before the player's physics mirror. Monster slots run the pack's
    /// enemy scripts; character slots run the native driver and pause while a
    /// message masks [`MESSAGE_FLAG_ENTITIES`]. Returns the number of slots
    /// updated.
    pub fn tick_entities(
        &mut self,
        room: &mut RoomState,
        models: &mut crate::enemy::EntityModelCache,
        pack: &crate::pack::Pack,
        lua: Option<&mut crate::enemy::LuaEnemyHost>,
    ) -> usize {
        // The clone chains only draw on the frames their parent script ticks
        // them; clear the live marks before the scripts run and let
        // `enemy::web::update` re-raise them.
        for clone in self.web_clones.iter_mut().flatten() {
            clone.live = false;
        }
        for companion in self.companions.iter_mut().flatten() {
            companion.live = false;
        }
        crate::enemy::update_all(self, room, models, pack, lua)
    }

    /// Draw this gameplay frame's platform random seed (`g_RandSeed = rand()`),
    /// the original's first statement of every game_loop iteration, before the
    /// scripts and the entities: the look-at scheduling and the effect
    /// behaviours read this frame's value, and the scripts read it back through
    /// the BioCard word that `cmpw 3` indexes. The menu request is detected later in the same tick, so the frame START opens the
    /// menu still consumes exactly one draw - arklay opens the menu before the
    /// room tick, so it must draw the seed here to keep the shared stream in
    /// step with the reference.
    pub fn draw_frame_rand(&mut self) {
        let frame_rand = platform_rand(&mut self.rand_state);
        self.rand_seed = frame_rand;
        self.state_words[3] = frame_rand;
    }

    /// Roll this frame's screen-shake offset into [`GameState::screen_shake`]:
    /// the original's `ApplyScreenShake`, which `main_loop` runs at the top of
    /// every rendered frame, before the game task and its per-frame random draw.
    ///
    /// While `MSF2_SCREEN_SHAKE` is set this draws three values from the
    /// platform stream: the X and Y magnitudes (the draw's low bit, so 0 or
    /// +/-1 after the direction step) and a direction 0..=3 that negates
    /// neither, Y, X or both. The original's `rand()` is never negative, so
    /// each axis draw's sign correction collapses to its low bit and the
    /// direction is `draw & 3`. The offset is cleared to `[0, 0]` without
    /// drawing when the bit is off, and the renderer applies it to the camera
    /// projection and the background's display origin.
    ///
    /// In an RE 2 room this is `WinMain`'s `ResetGeom` instead: the offset is
    /// cleared, and only this tick's `sce_shake_on` moves the frame.
    pub fn roll_screen_shake(&mut self) {
        // RE2's `WinMain` calls `ResetGeom` before every `Psx_main`, so a
        // script's `Sce_shake_on` (`SetGeomOffset`) moves only the frame it
        // runs on.
        if self.is_re2_room {
            self.screen_shake = [0, 0];
            return;
        }
        self.screen_shake = if !self.flags[5].bit(MSF2_SCREEN_SHAKE) {
            [0, 0]
        } else {
            let x = i32::from(platform_rand(&mut self.rand_state) & 1);
            let y = i32::from(platform_rand(&mut self.rand_state) & 1);
            let direction = platform_rand(&mut self.rand_state) & 3;
            let roll = match direction {
                1 => [x, -y],
                2 => [-x, y],
                3 => [-x, -y],
                _ => [x, y],
            };
            self.screen_offset = roll;
            roll
        };
    }

    /// `Scr_effect` (`0x4C3BC0`), at the end of a `Game_loop` pass: under
    /// `fg_status`'s `0x8` or `0x4` the frame moves by the next of
    /// `Scr_quake`'s sixteen steps, over whatever `Sce_shake_on` set. It is
    /// the picture's alone: no draw of `Rnd`, and nothing else reads it.
    pub fn tick_re2_quake(&mut self) {
        use crate::scd2::host::{STATUS_BANK, STATUS_QUAKE, STATUS_QUAKE_2, STATUS_QUAKE_OFF};
        let steps = if self.re2.flag(STATUS_BANK, STATUS_QUAKE) {
            &QUAKE
        } else if self.re2.flag(STATUS_BANK, STATUS_QUAKE_2) {
            &QUAKE_2
        } else {
            return;
        };
        self.re2.quake = (self.re2.quake + 1) & 0xF;
        if !self.re2.flag(STATUS_BANK, STATUS_QUAKE_OFF) {
            let [x, y] = steps[usize::from(self.re2.quake)];
            self.screen_shake = [-x, -y];
        }
    }

    /// The frame's screen offset, which shifts the 3D projection, the masks
    /// and the sprites. `main_loop` re-centres it every frame through
    /// `ResetScreenAndRebuildSprites`, re-applying a live roll, except in a
    /// screen-border room: `ApplyShakeAndRebuildSprites` moves only the
    /// background there, so the last roll persists after the shake stops.
    pub fn screen_offset(&self) -> [i32; 2] {
        if self.flags[5].bit(MSF2_SCREEN_BORDER) {
            self.screen_offset
        } else {
            self.screen_shake
        }
    }

    /// The screen-shake offset rolled for this frame by
    /// [`GameState::roll_screen_shake`]. The renderer reads this instead of
    /// drawing the stream so that the roll happens once per tick, at the top,
    /// like the original.
    pub fn screen_shake(&self) -> [i32; 2] {
        self.screen_shake
    }

    /// One tick of the effect pool: behaviours, velocity integration, sprite
    /// animation and projection. Called after the entity/player update, before
    /// the room action probe, so an effect spawned this frame animates this
    /// frame.
    pub fn tick_effects(&mut self, room: &mut RoomState) {
        effects::behaviour::update(self, room);
    }

    /// Recompute every live slot's stored screen/depth under the room's
    /// current camera, without advancing behaviours or velocity. Called after
    /// a camera-zone switch so this frame's billboards match the camera the
    /// renderer draws (see `tick_room`).
    pub fn reproject_effects(&mut self, room: &RoomState) {
        effects::behaviour::reproject(self, room);
    }

    /// Mirror entity 0 into the engine's player state when the scripts moved
    /// it, leaving the player alone otherwise. Called after the scripts run
    /// each tick so `dir_set` and actor motions move the visible player.
    /// `g_AttractMode_RoomCameraId` (BioCard +0x203): the outgoing room id a
    /// same-stage door transition stores (0x1F after a fresh room/stage
    /// init), read by the hunter's scripted-intro camera selector and by the
    /// room scripts' `cmpb 3` tests. Stored in the state image so the two
    /// readers cannot drift apart.
    pub fn attract_room_camera_id(&self) -> u8 {
        self.state_bytes[3]
    }

    /// Set [`Self::attract_room_camera_id`].
    pub fn set_attract_room_camera_id(&mut self, value: u8) {
        self.state_bytes[3] = value;
    }

    pub fn sync_player(&self, player: &mut PlayerState) {
        let entity = &self.entities[0];
        if entity.pos != player.pos {
            player.pos = entity.pos;
            // A script wrote the entity's position (`cmd_player_pos_set`
            // writes the `position` mirror in the same instruction), so the
            // collision rollback anchor follows it.
            player.collision_mirror = [entity.pos[0], entity.pos[2]];
        }
        // RE 2's `Cdir_y` is a word nothing masks: a room's script counts a
        // turn past 0x1000 in it (room 704's `main_06`).
        let angle = if self.is_re2_room {
            entity.angle
        } else {
            entity.angle & 0x0FFF
        };
        if player.angle != angle {
            player.angle = angle;
        }
    }

    /// The player's whole `PlayerEntity` +0x00 flags byte. The port splits it
    /// between entity 0's `status_flags` and [`GameState::player_flags`] (the
    /// grab and aim bits the enemy scripts and the weapon machine write), so
    /// a reader of the original byte must see both halves.
    pub fn player_status_flags(&self) -> u8 {
        self.entities[0].status_flags | self.player_flags
    }

    /// Mirror the visible player back onto entity 0 after physics moved it, so
    /// the next script tick sees the current position. RE2's `Cdir_y` is a
    /// signed word nothing masks, so a script's turn past 4096 stays there
    /// for the next pass's `member_cmp`.
    pub fn sync_entity_from_player(&mut self, player: &PlayerState) {
        let is_re2_room = self.is_re2_room;
        let entity = &mut self.entities[0];
        entity.pos = player.pos;
        entity.angle = if is_re2_room {
            player.angle
        } else {
            player.angle & 0x0FFF
        };
    }

    /// `evt_tween_begin`: reset the selected entity as it enters the movement
    /// state (ignore flag 2, behavior and action state cleared).
    pub fn reset_tween_entity(&mut self) {
        let mut fields = match self.tween_fields() {
            Some(fields) => fields,
            None => return,
        };
        fields.set_state_byte(1, 2);
        fields.action_behavior = 0;
        fields.action_state = 0;
        self.write_tween_fields(fields);
    }

    /// Apply one actor sub-ISA instruction to the selected entity.
    ///
    /// The event VM reads the result: `Yield` keeps the slot on the same
    /// instruction for another tick and `Finished` drops it back to state 0.
    fn apply_actor_op(&mut self, op: &Op, operands: &[Operand]) -> StepResult {
        match op.mnemonic {
            "act_motion" | "act_motion_path" => self.apply_act_motion(op, operands),
            "act_nop" => StepResult::Continue,
            "act_reset" => {
                if let Some(entity) = self.selected_entity_mut() {
                    entity.set_ignore(0);
                }
                StepResult::Continue
            }
            "act_end" => StepResult::Continue,
            "act_motion_bitclr" => {
                if let Some(entity) = self.selected_entity_mut() {
                    entity.look_at_flags &= !0x10;
                }
                StepResult::Continue
            }
            "act_idle" => {
                // The idle zeroes the whole state word through +0x8A, so on
                // the player it also drops a leftover being-attacked flag (a
                // throw an event cut short, 40C's Barry rescue), which would
                // otherwise hold the player in the damage state.
                let player = self.selected_entity == 0;
                if let Some(entity) = self.selected_entity_mut() {
                    entity.state_field = 1;
                    entity.action_behavior = 0;
                    entity.action_state = 0;
                    entity.set_byte_8a(player, 0);
                }
                StepResult::Continue
            }
            "act_anim_seq" => {
                if let Some(entity) = self.selected_entity_mut() {
                    // Operand 0 is the word at script +1: its low byte is the
                    // behaviour and its bit 4 selects the collision-flag path.
                    let word0 = operand_u16(operands, 0);
                    let word1 = operand_u16(operands, 1);
                    let word2 = operand_u16(operands, 2);
                    let behavior = word0 as u8;
                    entity.set_state(8);
                    entity.set_ignore(0);
                    if behavior & 0x10 == 0 {
                        entity.action_behavior = behavior;
                        entity.action_state = 0;
                        entity.collision_flags &= 0x7F;
                    } else if entity.collision_flags & 0x80 == 0 {
                        entity.action_behavior = behavior & 0x0F;
                        entity.action_state = 0;
                        entity.collision_flags |= 0x80;
                    } else {
                        entity.action_behavior = behavior & 0x0F;
                    }
                    entity.unk_c6 = (word0 >> 8) | ((word1 as u8 as u16) << 8);
                    entity.unk_c8 = (word1 >> 8) | ((word2 as u8 as u16) << 8);
                    entity.scd_anim_param = (word2 >> 8) as u8;
                    entity.scd_timer = 0x28;
                    entity.flags = 0;
                }
                // The player's collision-callback byte aliases
                // `healthStatusFlags` (`PlayerEntity` +0xDC), so the scripted
                // animation's 0x80 control lock has to land in the canonical
                // health status too: the behavior-2/3 arrival gate reads it
                // back on the following tick, and the tick-start mirror would
                // otherwise drop it.
                if self.selected_entity == 0 {
                    let locked = self.entities[0].collision_flags & 0x80;
                    let status = (self.health_status & !0x80) | locked;
                    self.set_health_status(status);
                }
                StepResult::Continue
            }
            "act_anim_flags" => {
                if let Some(entity) = self.selected_entity_mut() {
                    let anim_data = u16::from(operand_u8(operands, 1))
                        | (u16::from(operand_u8(operands, 2)) << 8);
                    entity.set_state(8);
                    entity.set_ignore(0);
                    entity.action_behavior = 1;
                    entity.action_state = 0;
                    entity.animation_id = operand_u8(operands, 0);
                    entity.scd_anim_param = operand_u8(operands, 1);
                    entity.flags = (anim_data >> 6) & 0x3FC;
                    entity.scd_timer = 0;
                }
                StepResult::Continue
            }
            "act_anim_set" => {
                if let Some(entity) = self.selected_entity_mut() {
                    entity.set_state(8);
                    entity.set_ignore(0);
                    entity.action_behavior = operand_u8(operands, 0);
                    entity.action_state = 0;
                    entity.animation_id = operand_u8(operands, 1);
                    entity.scd_anim_param = operand_u8(operands, 2);
                    entity.scd_timer = 0;
                    entity.flags = 0;
                }
                StepResult::Continue
            }
            "act_flag_op" => {
                if let Some(entity) = self.selected_entity_mut() {
                    let mode = operand_u8(operands, 0);
                    let value = operand_u16(operands, 1);
                    match mode {
                        0 => entity.flags |= value,
                        1 => entity.flags = value,
                        2 => entity.flags ^= value,
                        _ => {}
                    }
                }
                StepResult::Continue
            }
            "act_param_set" => {
                if let Some(entity) = self.selected_entity_mut() {
                    entity.scd_timer =
                        (operand_u16(operands, 0) >> 8) | (u16::from(operand_u8(operands, 1)) << 8);
                }
                StepResult::Continue
            }
            "act_action_a" => {
                if let Some(entity) = self.selected_entity_mut() {
                    entity.animation_frame_id = operand_u8(operands, 0);
                    entity.timing_control = 0;
                    entity.blend_counter = 7;
                    entity.move_speed_current = 0;
                    if entity.flags & 0x20 != 0 {
                        entity.blend_counter = 0;
                    }
                    if entity.id < CHARACTER_ID_MIN {
                        // Monster ids remap the clip through the original's
                        // (action_state base, animation id) pair table; ids
                        // above 0x0F park in action state 3.
                        if entity.animation_id > 0x0F {
                            entity.action_state = 3;
                        } else {
                            let pair = usize::from(entity.animation_id) * 2;
                            entity.action_state = SCD_ANIM_REMAP[pair].wrapping_add(1);
                            entity.animation_id = SCD_ANIM_REMAP[pair + 1];
                        }
                    } else {
                        entity.action_state = 1;
                    }
                }
                StepResult::Continue
            }
            "act_action_b" => {
                if let Some(entity) = self.selected_entity_mut() {
                    entity.animation_frame_id = operand_u8(operands, 0);
                    entity.timing_control = 0;
                    entity.blend_counter = 7;
                    entity.move_speed_current = 0;
                    if entity.flags & 0x20 != 0 {
                        entity.blend_counter = 0;
                    }
                }
                StepResult::Continue
            }
            _ => {
                self.record_placeholder(op.op);
                StepResult::Placeholder
            }
        }
    }

    /// One actor motion instruction: record the look-at target and step sizes
    /// and return, exactly like the original's state-1 handler. The actor run
    /// never blocks on the motion; the native state-8/9 driver owns the facing
    /// and movement.
    ///
    /// Flag low nibble zero records only `lookAtFlags`. Otherwise the step is
    /// the word at instruction offset +8: its low byte the yaw step (default
    /// 0xC0), its high byte the pitch step (default 0x40). Flag `0x20` wraps
    /// negative target X/Y by +0x1000 before use, and the exact flag byte
    /// `0x93` names a live target (type 0 player, 1 enemy `index`, 2 object
    /// model, 3 item model) instead of a position.
    fn apply_act_motion(&mut self, op: &Op, operands: &[Operand]) -> StepResult {
        let flags = operand_u8(operands, 0);
        let step_word =
            u16::from(operand_u8(operands, 4)) | (u16::from(operand_u8(operands, 5)) << 8);
        let yaw_step = match step_word as u8 {
            0 => MOTION_DEFAULT_STEP,
            step => step,
        };
        let pitch_step = match (step_word >> 8) as u8 {
            0 => MOTION_DEFAULT_PITCH_STEP,
            step => step,
        };

        let mut target = None;
        let mut target_entity = None;
        let mut target_record = None;
        if flags & 0x0F != 0 {
            if flags == 0x93 {
                // The selector is the word at +2 and the index the signed word
                // at +4. Type 2 names the object table and type 3 the item
                // table; either record's live position becomes the look-at
                // target.
                let selector = operand_u8(operands, 1);
                let index = operand_i16(operands, 2);
                if selector == 2 {
                    target = usize::try_from(index)
                        .ok()
                        .and_then(|index| self.objects.record(index))
                        .map(|record| record.pos);
                    target_record = usize::try_from(index).ok().map(LookTargetRecord::Object);
                } else if selector == 3 {
                    target = usize::try_from(index)
                        .ok()
                        .and_then(|index| self.items.record(index))
                        .map(|record| record.pos);
                    target_record = usize::try_from(index).ok().map(LookTargetRecord::Item);
                } else {
                    target_entity = motion_target_slot(selector, index);
                    target = target_entity.map(|slot| self.entities[usize::from(slot)].pos);
                }
            } else {
                let mut x = i32::from(operand_i16(operands, 1));
                let mut y = i32::from(operand_i16(operands, 2));
                let z = i32::from(operand_i16(operands, 3));
                if flags & 0x20 != 0 {
                    if x < 0 {
                        x += 0x1000;
                    }
                    if y < 0 {
                        y += 0x1000;
                    }
                }
                target = Some([x, y, z]);
            }
        }

        let Some(entity) = self.selected_entity_mut() else {
            self.record_placeholder(op.op);
            return StepResult::Placeholder;
        };
        entity.look_at_flags = flags;
        if flags & 0x0F == 0 {
            return StepResult::Continue;
        }
        entity.look_at_yaw_step = yaw_step;
        entity.look_at_pitch_step = pitch_step;
        if let Some(target) = target {
            entity.target = target;
        }
        entity.target_entity = target_entity;
        entity.target_record = target_record;
        StepResult::Continue
    }

    /// Apply one tween sub-ISA instruction to the selected entity or model
    /// record. The tween state never yields.
    ///
    /// The original's state-2 movement handlers take an `Entity*`, and its
    /// room object and item records ARE entity heads, so the same handlers
    /// animate furniture as well as characters. The port carries the selected
    /// target through [`TweenFields`] and folds the result back into whichever
    /// record it came from.
    fn apply_tween_op(&mut self, op: &Op, operands: &[Operand]) -> StepResult {
        match op.mnemonic {
            "tw_nop" | "tw_end" => StepResult::Continue,
            "tw_pos_add" | "tw_pos_rot_add" | "tw_rot_add" => {
                if let Some(mut fields) = self.tween_fields() {
                    if op.mnemonic != "tw_rot_add" {
                        for axis in 0..3 {
                            fields.pos[axis] =
                                fields.pos[axis].wrapping_add(i32::from(fields.speed[axis]));
                        }
                    }
                    if op.mnemonic != "tw_pos_add" {
                        fields.rotation[0] = fields.rotation[0].wrapping_add(fields.move_step[0]);
                        fields.rotation[1] = fields.rotation[1].wrapping_add(fields.move_step[2]);
                        fields.rotation[2] =
                            fields.rotation[2].wrapping_add(fields.state_field as i16);
                    }
                    self.write_tween_fields(fields);
                }
                StepResult::Continue
            }
            "tw_set_pos" => {
                if let Some(mut fields) = self.tween_fields() {
                    fields.speed = [
                        i16::from(operand_i8(operands, 0)),
                        i16::from(operand_i8(operands, 1)),
                        i16::from(operand_i8(operands, 2)),
                    ];
                    self.write_tween_fields(fields);
                }
                StepResult::Continue
            }
            "tw_set_rot" => {
                if let Some(mut fields) = self.tween_fields() {
                    fields.move_step[0] = i16::from(operand_i8(operands, 0));
                    fields.move_step[2] = i16::from(operand_i8(operands, 1));
                    fields.state_field = operand_i8(operands, 2) as i16 as u16;
                    self.write_tween_fields(fields);
                }
                StepResult::Continue
            }
            "tw_abs_pos" => {
                if let Some(mut fields) = self.tween_fields() {
                    // A pad byte, then the three shorts at +2/+4/+6.
                    fields.pos = [
                        i32::from(operand_i16(operands, 1)),
                        i32::from(operand_i16(operands, 2)),
                        i32::from(operand_i16(operands, 3)),
                    ];
                    self.write_tween_fields(fields);
                }
                StepResult::Continue
            }
            "tw_set_field" => {
                if let Some(mut fields) = self.tween_fields() {
                    fields.set_state_byte(operand_u8(operands, 0), operand_u8(operands, 1));
                    self.write_tween_fields(fields);
                }
                StepResult::Continue
            }
            "tw_set_8a" => {
                if let Some(mut fields) = self.tween_fields() {
                    fields.hit_state = operand_u8(operands, 0);
                    self.write_tween_fields(fields);
                }
                StepResult::Continue
            }
            "tw_set_sel" => {
                if let Some(mut fields) = self.tween_fields() {
                    let selector = operand_u8(operands, 0);
                    let value = operand_u16(operands, 1);
                    fields.selector = u16::from(selector);
                    match selector {
                        0..=2 => fields.pos[usize::from(selector)] = i32::from(value as i16),
                        3 => fields.health = value as i16,
                        4 => fields.unk_c6 = value,
                        5 => fields.unk_c8 = value,
                        _ => {}
                    }
                    self.write_tween_fields(fields);
                }
                StepResult::Continue
            }
            "tw_abs_rot" => {
                if let Some(mut fields) = self.tween_fields() {
                    fields.rotation = [
                        operand_u16(operands, 1) as i16,
                        operand_u16(operands, 2) as i16,
                        operand_u16(operands, 3) as i16,
                    ];
                    self.write_tween_fields(fields);
                }
                StepResult::Continue
            }
            _ => {
                self.record_placeholder(op.op);
                StepResult::Placeholder
            }
        }
    }

    /// The tween view of the current selection: the selected entity slot, or
    /// the selected room object/item record. `None` for no selection.
    fn tween_fields(&self) -> Option<TweenFields> {
        if self.selected_entity != ENTITY_NONE {
            return self.selected_entity().map(TweenFields::from_entity);
        }
        match self.selected_model {
            Some(ModelTarget::Object(index)) => self
                .objects
                .record(usize::from(index))
                .map(TweenFields::from_object),
            Some(ModelTarget::Item(index)) => self
                .items
                .record(usize::from(index))
                .map(TweenFields::from_item),
            None => None,
        }
    }

    /// Fold a mutated tween view back into the record it came from.
    fn write_tween_fields(&mut self, fields: TweenFields) {
        if self.selected_entity != ENTITY_NONE {
            if let Some(entity) = self.selected_entity_mut() {
                fields.write_entity(entity);
            }
            return;
        }
        match self.selected_model {
            Some(ModelTarget::Object(index)) => {
                if let Some(record) = self.objects.record_mut(usize::from(index)) {
                    fields.write_object(record);
                }
            }
            Some(ModelTarget::Item(index)) => {
                if let Some(record) = self.items.record_mut(usize::from(index)) {
                    fields.write_item(record);
                }
            }
            None => {}
        }
    }

    /// The original's room-state reset: the picked and used item ids, the
    /// forward action probe and the second word of the system flags
    /// (`g_SysFlags[1]`) do not survive a frame. It runs once per gameplay
    /// frame after the command functions and the room-events check, so the
    /// action-press pulse and a used item are visible to exactly one main-script
    /// pass; the same clear runs at the top of a room load.
    pub fn room_state_reset(&mut self) {
        self.state_bytes[usize::from(STATE_BYTE_PICKED_ITEM)] = 0;
        self.state_bytes[usize::from(STATE_BYTE_PICKED_AOT)] = 0;
        self.state_bytes[usize::from(STATE_BYTE_USED_ITEM)] = 0;
        self.state_bytes[usize::from(STATE_BYTE_FWD_ACTION)] = 0;
        self.flags[usize::from(BANK_SYSTEM)].bytes_mut()[4..8].fill(0);
    }

    /// Move into `id`: the flags, state blocks and inventory survive a room
    /// change; the room action table, message, camera and per-room requests do
    /// not. The player entity slot survives; the other entity slots reset. The
    /// identity bytes are reseeded from the new room.
    pub fn enter_room(&mut self, id: RoomId, room: &RoomState) {
        // A room load runs the same per-frame reset before reseeding the rest
        // of the room state.
        self.room_state_reset();
        // The first system word is the room's own scratch (`FG_ROOM` bits
        // 0-31): it survives a frame but not a door. Every room script sets
        // and tests these bits for itself; one left set by another room
        // (room 210's bit 15) would start room 106's Barry scenes with no
        // Barry in the room and hold the player in state 8 for good.
        self.flags[usize::from(BANK_SYSTEM)].bytes_mut()[0..4].fill(0);
        // `Die`'s spiral is over the room it started in (F1's jump).
        self.re2_die_camera = None;
        self.interactive.room_reset();
        // `room_set` parks the special-room-light state at -1 (no overlay) and
        // clears the delta and the scripted channel masks.
        self.state_words[1] = 0xFFFF;
        self.state_words[2] = 0;
        // The platform random stream is a process-global: it starts at the
        // CRT default 1 and is never reseeded, not even by a room load.
        self.special_light_masks = [0; 3];
        self.got_item_slot = None;
        self.pending_reach = None;
        self.re2_key_lost = None;
        self.re2_hikidashi = hikidashi2::Hikidashi::default();
        // The load re-centres the screen offset (`CenterScreenOrigin`).
        self.screen_offset = [0, 0];
        // The original's door-animation window clears the 0x80 reach lock when
        // a transition runs, so an abandoned reach cannot freeze the
        // destination's scripted walks. The fast `0x40` drain (a room's gas)
        // ends with the room too: no script clears it, and 409 raises it
        // right after "Perhaps I should leave for a moment", 205 every frame
        // its trigger holds. Only the herb poisons (`0x02`, `0x20`) carry on.
        self.health_status &= 0x3F;
        self.event_item_used = false;
        // The effect pool and the resolved sprite metadata reset with the room
        // (the original's effect init), so no billboard leaks across a door.
        self.effects.clear();
        self.last_tracked_effect = None;
        self.effect_missing_logged.clear();
        self.objects.reset(usize::from(room.omodel_slot_count));
        self.objects.set_no_model(room);
        self.items.reset(usize::from(room.item_count));
        self.item_palette_edits.clear();
        self.object_palette_edits.clear();
        self.collision_edits.clear();
        self.camera_edits.clear();
        self.zone_edits.clear();
        self.room_light_edits.clear();
        // The original's `room_set` clears the low nibble of the main-state
        // flags, so the mirror's enable/axis bits never survive a doorway; the
        // mirror geometry, the item-box lid flow and the push latch reset with
        // them so no per-room interaction leaks into the destination.
        self.flags[5].clear_room_reset_bits();
        self.mirror = MirrorState::default();
        self.itembox = ItemBoxFlow::default();
        self.desk = DeskFlow::default();
        self.object_push = false;
        self.flags[5].apply(MSF_OBJECT_PUSH, 1);
        self.resolve_room_effects(room);
        self.id = id;
        self.door_targets.clone_from(&room.door_targets);
        self.mark_room_visited(id);
        self.apply_pending_player(id);
        self.sync_variant_flags();
        self.apply_model_switch();
        // The scripts' `B_STAGE` and `B_ROOM` are the origin's, the room the
        // scripts were written for.
        let origin = room.origin.map_or(id, |origin| id.as_origin(origin));
        self.state_bytes[0] = origin.stage;
        self.state_bytes[1] = origin.room;
        self.set_camera_cut(0);
        self.room_actions = [None; ROOM_ACTION_SLOTS];
        self.doors = [None; ROOM_ACTION_SLOTS];
        self.clear_stairs();
        let player_entity = self.entities[0];
        let previous_entities = std::mem::replace(&mut self.entities, initial_entities());
        self.entities[0] = player_entity;
        // `g_EnemiesList` is a static array: a room load only tears the live
        // status bits down (the snapshot/clear pass), so a slot respawned in
        // the destination inherits every field the outgoing room left behind.
        // The original's `cmd_enemy_set` overwrites only the record's own
        // words, so stale scratch (the action-tick counter, the look-at
        // fields, ...) survives the door exactly like this.
        for (index, entity) in previous_entities.iter().enumerate().skip(1) {
            if let Some(slot) = self.entities.get_mut(index) {
                *slot = *entity;
                // The web-thread arena and its per-entity head/count are
                // port-owned scratch that dies with the room (the arena is
                // reset just below), so they do not survive the copy.
                slot.clone_head = None;
                slot.clone_count = 0;
                // The additive model tint lives on the original's TMD model
                // objects, not the entity: the room load rebuilds them with
                // white multipliers, so a tint (Yawn's, which zeroes green)
                // never carries into the next room's enemies.
                slot.model_tint = [0; 3];
            }
        }
        self.entity_anims
            .fill_with(crate::enemy::EntityAnim::default);
        // The web-clone arena and the per-type web-joint registries reset with
        // the room (the original's room-data buffer is rebuilt on load), so no
        // thread or used-leg record leaks across a door.
        self.web_clones.fill(None);
        self.web_joint_registry = [[0; 8]; 2];
        self.web_cap_logged = false;
        // The Plant 42 companions live in the room-data buffer too: they reset
        // with the room and the shared body handle dies with them. The Tyrant
        // ribbon/ghost/limb scratch resets with it.
        self.companions.fill(None);
        self.plant42_shared_body = None;
        self.player_frozen_joints.clear();
        self.tyrant = crate::enemy::tyrant::TyrantState::default();
        self.player_attacker = None;
        self.player_damage_owner = None;
        self.enemy_count = 0;
        self.selected_entity = 0;
        self.transition = None;
        self.transition_door = None;
        self.mask_toggles.clear();
        self.mask_reload = false;
        // A door-animation message is applied while the transition runs and
        // must survive the destination's room boot, so an active window is
        // kept; otherwise the message resets and only the BioCard menu-choice
        // byte's low bit survives.
        if !self.message.active {
            // RE2's `fg_message` keeps its typed bit too: only `Mess_set`
            // clears it.
            let typed = self.message.message_state() & 0x40 != 0;
            self.reset_message();
            self.message.set_typed(typed);
            let choice = self.state_bytes[usize::from(STATE_BYTE_MENU_CHOICE)] & 0x7F;
            self.message.set_menu_choice_id(choice);
            self.state_bytes[usize::from(STATE_BYTE_MENU_CHOICE)] = choice;
            self.message_item_slot = None;
            self.message_flags = MESSAGE_FLAGS_INITIAL;
            self.short_message_flags = 0xFFFF;
        }
        self.camera = CameraState::default();
        self.typewriter = TypewriterFlow::Idle;
        self.last_interaction = None;
        self.pending_event_requests.clear();
        self.entity_sounds.clear();
        self.snd3d_requests.clear();
    }

    /// Raise the room's visited bit (`room_set_visited_flag`): the bit block
    /// below [`ROOM_FLAG_MAP_BASE`] at the stage's map group offset. The map
    /// tab tints the floor plan from these bits.
    ///
    /// The bit is the origin's: the visited bits, like the floor plans, are
    /// the original rooms', and a room past them sets none.
    pub fn mark_room_visited(&mut self, id: RoomId) {
        let id = self.origins.of(id);
        if id.room > RoomId::MAX_ROOM {
            return;
        }
        let group = usize::from((id.stage.wrapping_sub(1)) % 5).min(5);
        let bit = STAGE_ROOM_FLAG_OFFSETS[group].wrapping_add(id.room);
        self.apply_flag(BANK_ROOM_FLAGS, bit, 0);
    }

    /// Whether the room's visited bit is up.
    /// `id` is an original room (the origin [`GameState::mark_room_visited`]
    /// marks); a room past the bits is never visited.
    pub fn room_visited(&self, id: RoomId) -> bool {
        if id.room > RoomId::MAX_ROOM {
            return false;
        }
        let group = usize::from((id.stage.wrapping_sub(1)) % 5).min(5);
        let bit = STAGE_ROOM_FLAG_OFFSETS[group].wrapping_add(id.room);
        self.flags[usize::from(BANK_ROOM_FLAGS)].bit(bit)
    }

    /// Apply every queued `inst_cfg`/`cam_set` rewrite to the live room.
    ///
    /// The original scripts mutate the loaded RDT bytes in place; the engine
    /// calls this at the point the scripted write becomes visible: right after
    /// the command/event scripts run and before player physics and lighting.
    pub fn apply_room_edits(&mut self, room: &mut RoomState) {
        for edit in self.collision_edits.drain(..) {
            edit.apply(room);
        }
        for edit in self.camera_edits.drain(..) {
            edit.apply(room);
        }
        for edit in self.room_light_edits.drain(..) {
            edit.apply(room);
        }
        for edit in self.zone_edits.drain(..) {
            if let Some(zone) = room.zones.get_mut(usize::from(edit.index)) {
                zone.cam_from = edit.cam_from;
                zone.cam_to = edit.cam_to;
            }
        }
        // The two map items' pairs are darkened in place, exactly like the
        // original's CLUT rewrite at the build (the pair is tagged by index).
        for pair in self.item_palette_edits.drain(..) {
            if let Some(asset) = room
                .item_models
                .iter_mut()
                .find(|asset| asset.pair_index == usize::from(pair))
            {
                crate::objects::darken_map_palette(&mut asset.texture);
            }
        }
        for (pair, fixup) in self.object_palette_edits.drain(..) {
            if let Some(asset) = room
                .object_models
                .iter_mut()
                .find(|asset| asset.pair_index == usize::from(pair))
            {
                crate::objects::apply_palette_fixup(&mut asset.texture, fixup);
            }
        }
    }

    /// `ck_counter` (0x3C): whether the player is within `max_dist` of the
    /// selected target.
    ///
    /// Target types: `0` enemy `spec >> 8` (the port's entity slot `+ 1`),
    /// `1` omodel `spec >> 8`, `2` item model `spec >> 8`. Any other type
    /// reports false.
    pub fn distance_test(&self, target_spec: u16, max_dist: u16) -> bool {
        let target = match target_spec & 0xFF {
            0 => self
                .entities
                .get(usize::from(target_spec >> 8) + 1)
                .map(|entity| entity.pos),
            1 => self
                .objects
                .record(usize::from(target_spec >> 8))
                .map(|record| record.pos),
            2 => self
                .items
                .record(usize::from(target_spec >> 8))
                .map(|record| record.pos),
            _ => None,
        };
        target.is_some_and(|target| {
            crate::objects::within_distance(self.entities[0].pos, target, max_dist)
        })
    }

    /// The character and outfit the player currently has.
    pub fn player_choice(&self) -> PlayerChoice {
        let costume = if self.flag_test(5, MSF2_COSTUME_VARIANT, false) {
            1 + (self.costume_variant & 1)
        } else {
            0
        };
        PlayerChoice {
            character: self
                .debug
                .body
                .unwrap_or(self.state_bytes[usize::from(STATE_BYTE_CHARACTER)] & 1),
            costume,
        }
    }

    /// Switch the player to `choice` after a room load into the matching RDT
    /// variant: the outfit bit and byte and, when the character changes, the
    /// character bytes, `MSF_CHAR_VARIANT`, the maximum health and the
    /// inventory, which Jill-to-Chris truncates from eight slots to six. The
    /// current health is only clamped to the new maximum, never raised: a
    /// character switch is not a heal (INVINCIBLE is).
    pub fn apply_player_choice(&mut self, choice: PlayerChoice) {
        let character = scenario_of(choice.character);
        let body = (choice.character & 3 >= 2).then_some(choice.character & 3);
        let body_changed = self.debug.body != body;
        self.debug.body = body;
        if self.state_bytes[usize::from(STATE_BYTE_CHARACTER)] != character {
            self.state_bytes[usize::from(STATE_BYTE_CHARACTER)] = character;
            self.state_bytes[usize::from(STATE_BYTE_CHARACTER_MODEL)] = character;
            self.entities[0].id = character;
            self.apply_flag(5, MSF_CHAR_VARIANT, if character == 1 { 0 } else { 1 });
            // RE 1's maximums: an RE 2 player's is `Player_set`'s. On a room
            // load the flag is still the room's being left, which is the
            // same game's: no pack mixes the two.
            if !self.is_re2_room {
                self.max_health = character_max_health(character);
                if self.entities[0].health > self.max_health {
                    self.entities[0].health = self.max_health;
                    self.set_health_copy(self.max_health);
                }
            }
        }
        if choice.costume == 0 {
            self.apply_flag(5, MSF2_COSTUME_VARIANT, 1);
        } else {
            self.apply_flag(5, MSF2_COSTUME_VARIANT, 0);
            self.costume_variant = (choice.costume - 1) & 1;
        }
        if body_changed && !self.is_re2_room {
            // `room_set`'s Rebecca swap: her own 88 health.
            self.max_health = if body == Some(3) {
                88
            } else {
                character_max_health(character)
            };
            if self.entities[0].health > self.max_health {
                self.entities[0].health = self.max_health;
                self.set_health_copy(self.max_health);
            }
        }
        let capacity = self.inventory_capacity();
        if self.inventory.len() > capacity {
            self.inventory.truncate(capacity);
        }
        self.clear_dangling_items();
        self.rebuild_slots();
    }

    /// `RoomInit`'s model switch (0x00477904), run by every room load and
    /// by the continue path (the original's `room_set` runs after
    /// `InitializeGame` seeds the player id from the block).
    pub fn apply_model_switch(&mut self) {
        // The wardrobe stores model id `8`, which raises the alternate-outfit
        // bit and folds back to the character id; the player's model then
        // loads from the costume byte.
        let model = usize::from(STATE_BYTE_CHARACTER_MODEL);
        let was_id = self.entities[0].id;
        let switching = was_id != self.state_bytes[model];
        let costume = self.state_bytes[model] & 8 != 0 && switching;
        if costume {
            self.apply_flag(5, MSF2_COSTUME_VARIANT, 0);
            self.state_bytes[model] &= 7;
        }
        // A model id below 4 (Chris, Jill, Barry, Rebecca) from Chris or Jill
        // is the Rebecca swap: a script stores model 3 (`setb 9, 3`) and the
        // next room load makes the player id 3, which the doors with lock
        // bit 0x40 refuse (`try_door`); storing 0 makes him Chris again. The
        // switch to Rebecca backs up Chris's health, equipped item and
        // inventory and gives her 88 health and her own six slots; the switch
        // back puts his back (`begin_partner_turn`, `end_partner_turn`).
        let model_id = self.state_bytes[model];
        if model_id < 4 && self.entities[0].id < 4 {
            let was = self.entities[0].id;
            self.entities[0].id = model_id;
            if was != 3 && model_id == 3 {
                self.begin_partner_turn();
            } else if was == 3 && model_id != 3 {
                self.end_partner_turn();
            }
        } else {
            // 0x00477982: any other model id becomes the player id too, so the
            // ladder models 4 and 5 (rooms 302, 310) are stored.
            self.entities[0].id = model_id;
        }
        if switching {
            // 0x00477950: `SetupCharacterData` and `LoadSoundBank` for a model
            // below 4 from a player id at most 3, then `load_character_sfx`
            // (0x00477982) on every switch.
            if model_id < 4 && was_id <= 3 {
                self.reload_sfx_bank(1);
            }
            self.reload_sfx_bank(3);
        }
    }

    /// The switch to Rebecca: Chris's health, equipped item and inventory go
    /// into the backup, and her own slots (`rebecca_inventory`) become the
    /// inventory with 88 health. The equipped item stays only when she holds
    /// it too.
    fn begin_partner_turn(&mut self) {
        if self.partner_backup.is_some() {
            return;
        }
        let health = self.entities[0].health;
        self.partner_backup = Some(PartnerTurnBackup {
            inventory: std::mem::take(&mut self.inventory),
            health,
            max_health: self.max_health,
            equipped: self.equipped,
        });
        // 0x004778c6: `g_RoomItemBackup = g_EquippedItemId`.
        self.state_bytes[usize::from(STATE_BYTE_ROOM_ITEM_BACKUP)] = self.equipped.unwrap_or(0);
        self.inventory = self
            .rebecca_inventory
            .iter()
            .copied()
            .filter(|stack| stack.id != 0)
            .collect();
        self.rebecca_inventory = [InventoryItem::default(); INVENTORY_SLOTS_CHRIS];
        self.max_health = REBECCA_TURN_HEALTH;
        self.entities[0].health = REBECCA_TURN_HEALTH;
        self.set_health_copy(REBECCA_TURN_HEALTH);
        self.clear_dangling_items();
        self.rebuild_slots();
    }

    /// The switch back to Chris: Rebecca's slots go back into
    /// `rebecca_inventory` for her next turn, and the backup is restored.
    fn end_partner_turn(&mut self) {
        let Some(backup) = self.partner_backup.take() else {
            return;
        };
        // 0x00477914 clears `g_RoomItemBackup` once Chris's item is back.
        self.state_bytes[usize::from(STATE_BYTE_ROOM_ITEM_BACKUP)] = 0;
        self.rebecca_inventory = [InventoryItem::default(); INVENTORY_SLOTS_CHRIS];
        for (slot, stack) in self.rebecca_inventory.iter_mut().zip(self.inventory.iter()) {
            *slot = *stack;
        }
        self.inventory = backup.inventory;
        self.max_health = backup.max_health;
        self.entities[0].health = backup.health;
        self.set_health_copy(backup.health);
        self.set_equipped(backup.equipped);
        self.clear_dangling_items();
        self.rebuild_slots();
    }

    /// Apply the debug menu's pending player selection on a room load into
    /// `id`. The caller already picked `id`'s character variant when the pack
    /// has it; when it does not, the outfit still applies and the character
    /// change stays pending for the next load.
    fn apply_pending_player(&mut self, id: RoomId) {
        let Some(choice) = self.debug.pending_player else {
            return;
        };
        let character = id.player_flag & 1;
        if scenario_of(choice.character) == character {
            self.apply_player_choice(choice);
            self.debug.pending_player = None;
        } else {
            self.apply_player_choice(PlayerChoice {
                character,
                costume: choice.costume,
            });
            self.debug.pending_player = Some(choice);
        }
    }

    /// Clear the equipped and selected items when the inventory no longer
    /// holds them (after a debug edit removed or replaced their slot).
    pub fn clear_dangling_items(&mut self) {
        if let Some(item) = self.equipped
            && !self.has_item(item)
        {
            self.set_equipped(None);
        }
        if let Some(item) = self.selected_item
            && !self.has_item(item)
        {
            self.select_item(None);
        }
    }

    /// The number of inventory slots the current character uses.
    pub fn inventory_capacity(&self) -> usize {
        if let Some(size) = self.debug.inventory_size {
            return usize::from(size);
        }
        self.character_inventory_capacity()
    }

    /// The number of inventory slots the current character has of its own.
    pub fn character_inventory_capacity(&self) -> usize {
        if self.is_re2_room {
            // `inventory_size`, which `St_chenge_pl` swaps.
            return usize::from(self.re2.inventory_size);
        }
        let character = usize::from(self.id.player_flag & 1);
        if let Some(slots) = self.pack_inventory_slots[character] {
            return usize::from(slots);
        }
        if character == 1 {
            INVENTORY_SLOTS_JILL
        } else {
            INVENTORY_SLOTS_CHRIS
        }
    }

    /// Set the debug inventory size (`None`: the character's own). Items
    /// past the new size are dropped, and the equipped and selected items
    /// with them.
    pub fn set_inventory_size(&mut self, size: Option<u8>) {
        self.debug.inventory_size = size;
        let capacity = self.inventory_capacity();
        if self.inventory.len() > capacity {
            self.inventory.truncate(capacity);
        }
        self.clear_dangling_items();
        self.rebuild_slots();
    }

    /// Add `quantity` of `item` with the original's merge rules.
    ///
    /// Items whose definition sets `merge` (the ammunition and the ink
    /// ribbon) merge into an existing stack; the ribbon is always taken
    /// three at a time. A merge that would pass [`items::ITEM_QUANTITY_CAP`]
    /// caps the stack and spills the remainder into a new slot, exactly like
    /// the original's pickup path.
    pub fn add_item(&mut self, item: u8, quantity: u8) {
        let quantity = if item == items::ITEM_INK_RIBBONS && !self.is_re2_room {
            3
        } else {
            quantity
        };
        let capacity = self.inventory_capacity();
        let merges = if self.is_re2_room {
            crate::scd2::host::item_stacks(item)
        } else {
            self.item_defs.get(item).merge
        };
        // RE2's stacks stop at the item table's maximum (`0x53DE28`), and
        // what doesn't fit is the remainder (`0x4FC5B0`).
        let cap = if self.is_re2_room {
            crate::scd2::host::item_max(item)
        } else {
            items::ITEM_QUANTITY_CAP
        };
        if merges && let Some(index) = self.inventory.iter().position(|stack| stack.id == item) {
            let merged = u16::from(self.inventory[index].quantity) + u16::from(quantity);
            if merged <= u16::from(cap) {
                self.inventory[index].quantity = merged as u8;
                self.rebuild_slots();
                return;
            }
            if self.inventory.len() < capacity {
                self.inventory[index].quantity = cap;
                let spill = if self.is_re2_room {
                    (merged - u16::from(cap)) as u8
                } else {
                    (merged as u8).wrapping_add(6)
                };
                self.inventory.push(InventoryItem {
                    id: item,
                    quantity: spill,
                });
                self.rebuild_slots();
                return;
            }
        }
        self.inventory.push(InventoryItem { id: item, quantity });
        self.rebuild_slots();
    }

    /// Rebuild the inventory slot bookkeeping after an add, remove or
    /// rearrange: drop empty stacks and refresh the total-held and selected
    /// state bytes the scripts read.
    pub fn rebuild_slots(&mut self) {
        // The equipped slot stays on its item as the empty ones before it go.
        if let Some(slot) = self.equipped_slot {
            let holes = self
                .inventory
                .iter()
                .take(slot)
                .filter(|stack| stack.id == 0)
                .count();
            self.equipped_slot = Some(slot - holes);
        }
        self.inventory.retain(|stack| stack.id != 0);
        self.sync_slot_bytes();
    }

    /// The total-held and selected state bytes the scripts read.
    fn sync_slot_bytes(&mut self) {
        let held = self.inventory.iter().filter(|stack| stack.id != 0).count();
        self.state_bytes[usize::from(STATE_BYTE_TOTAL_HELD)] = held as u8;
        self.state_bytes[usize::from(STATE_BYTE_SELECTED_ITEM)] = self.selected_item.unwrap_or(0);
    }

    /// Select the inventory item under the cursor.
    pub fn select_item(&mut self, item: Option<u8>) {
        self.selected_item = item;
        self.state_bytes[usize::from(STATE_BYTE_SELECTED_ITEM)] = item.unwrap_or(0);
    }

    /// Record an item use: the `testitem`/`usedItemId` byte and the typed
    /// field the SCD conditions read.
    pub fn record_used_item(&mut self, item: u8) {
        self.last_used_item = Some(item);
        self.state_bytes[usize::from(STATE_BYTE_USED_ITEM)] = item;
    }

    /// Note that one-shot bank table `bank` was reloaded (`LoadSoundBank`,
    /// `load_room_sfx`, `Room_LoadEnemySoundBanks`, `load_character_sfx`).
    pub fn reload_sfx_bank(&mut self, bank: usize) {
        if let Some(loads) = self.sfx_bank_loads.get_mut(bank) {
            *loads = loads.wrapping_add(1);
        }
    }

    /// Equip (or clear) an item.
    pub fn set_equipped(&mut self, item: Option<u8>) {
        self.equipped = item;
        self.equipped_slot = item.and_then(|item| self.inventory.iter().position(|s| s.id == item));
        // `SetupCharacterData`'s derivation: the weapon id is the equipped
        // item's own id (the item-slot table maps every weapon to itself).
        // `menu_update_equipped_weapon` (0x00463ec0) reloads the weapon bank
        // when the raw item differs from the weapon id before the store; an
        // unequip zeroes the id without a reload.
        let previous = self.equipped_weapon_id;
        self.equipped_weapon_id = item.unwrap_or(0);
        if let Some(item) = item.filter(|item| *item != 0) {
            if item != previous {
                self.reload_sfx_bank(1);
            }
            self.weapon_bank = item;
        }
        self.state_bytes[usize::from(STATE_BYTE_EQUIPPED)] = item.unwrap_or(0);
        // The INFINITE AMMO cheat keeps every equipped weapon full, including
        // one picked up or selected after the cheat was turned on.
        if self.debug.infinite_ammo == InfiniteAmmo::Infinite {
            crate::weapons::refill_clip(self);
        }
    }

    /// The inventory index of the stack holding the equipped `weapon`: the
    /// equipped slot when it holds that weapon, else the first stack that does.
    pub fn weapon_slot(&self, weapon: u8) -> Option<usize> {
        self.equipped_slot
            .filter(|&slot| {
                self.inventory
                    .get(slot)
                    .is_some_and(|stack| stack.id == weapon)
            })
            .or_else(|| self.inventory.iter().position(|stack| stack.id == weapon))
    }

    /// Whether at least one `item` is held.
    ///
    /// The original's `item_ck`/`get_item_slot` scans slot ids regardless of
    /// quantity, so the starting knife (id 1, quantity 0) and a door key used
    /// down to an empty stack both count as held while their slot exists.
    pub fn has_item(&self, item: u8) -> bool {
        self.inventory.iter().any(|stack| stack.id == item)
    }

    /// How many `item` are held.
    pub fn item_count(&self, item: u8) -> u32 {
        self.inventory
            .iter()
            .filter(|stack| stack.id == item)
            .map(|stack| u32::from(stack.quantity))
            .sum()
    }

    /// Whether the player's character needs ink ribbons to save, from the
    /// ink ribbon options. One who does not never sees an ink ribbon either.
    ///
    /// Under `BR_INK_FLAG` scenario flag 122 decides it for both characters
    /// ([`ink_ribbons_needed`]).
    pub fn needs_ink_ribbons(&self) -> bool {
        if self.is_re2_room {
            return true;
        }
        let per_character = if self.id.player_flag & 3 == 1 {
            self.player_options.jill_ink_ribbons
        } else {
            !self.player_options.no_chris_ink_ribbons
        };
        ink_ribbons_needed(
            self.system_flag(crate::scd::opcode::system::BR_INK_FLAG),
            self.flag_test(0, BR_INK_SCENARIO_FLAG, false),
            per_character,
        )
    }

    /// Whether a bank 5 system flag (see [`crate::scd::opcode::system`]) is
    /// raised: the engine's test for the BioRand behaviour flags.
    pub fn system_flag(&self, bit: u8) -> bool {
        self.flag_test(5, bit, false)
    }

    /// How Yawn's bite poisons now ([`yawn_bite_poison`]).
    pub fn yawn_bite_poison(&self) -> YawnPoison {
        use crate::scd::opcode::system;
        yawn_bite_poison(
            self.system_flag(system::BR_YAWN_POISON),
            self.system_flag(system::DOOR_RANDOMIZER),
            self.room_visited(RoomId {
                stage: 1,
                room: 0,
                ..RoomId::default()
            }),
        )
    }

    /// The room-action typewriter handler (`room_check_actions[0x10]`).
    ///
    /// An ink ribbon starts the save prompt. A character whose ink ribbon
    /// option is off (Jill by default) may save without one, on any
    /// playthrough, and does not consume one; the other gets the "no ink
    /// ribbon" message instead. The original also made Jill need one on a
    /// second playthrough. Returns whether the prompt was shown.
    /// The ink ribbon's item id in this game.
    pub fn ink_ribbon_item(&self) -> u8 {
        if self.is_re2_room {
            crate::scd2::host::ITEM_INK_RIBBON
        } else {
            items::ITEM_INK_RIBBONS
        }
    }

    pub fn check_typewriter(&mut self) -> bool {
        if self.typewriter != TypewriterFlow::Idle {
            return false;
        }
        let free_save = !self.needs_ink_ribbons();
        let ribbon = self.has_item(self.ink_ribbon_item());
        if !ribbon && !free_save {
            self.show_message(MESSAGE_TYPEWRITER_NO_RIBBON, 0xFF);
            return false;
        }
        let message = if free_save {
            MESSAGE_TYPEWRITER_SAVE_PROMPT
        } else {
            MESSAGE_TYPEWRITER_RIBBON_PROMPT
        };
        self.show_message(message, 0xFF);
        if !self.message.active {
            return false;
        }
        let ink_ribbon = ribbon && !free_save;
        self.typewriter = TypewriterFlow::Prompt { ink_ribbon };
        true
    }

    /// The prompt's answer once the window dismissed it. `Some(ink_ribbon)`
    /// when the player confirmed the save, `None` while the prompt is up or
    /// when it was declined.
    pub fn take_typewriter_confirm(&mut self) -> Option<bool> {
        let TypewriterFlow::Prompt { ink_ribbon } = self.typewriter else {
            return None;
        };
        if self.message.active {
            return None;
        }
        self.typewriter = TypewriterFlow::Idle;
        (self.message.menu_choice_id() & 1 == 0).then_some(ink_ribbon)
    }

    /// Spend one ink ribbon the way the save flow does: record the use and
    /// remove (or decrement) the stack.
    pub fn consume_ink_ribbon(&mut self) {
        let ribbon = self.ink_ribbon_item();
        self.record_used_item(ribbon);
        let Some(index) = self
            .inventory
            .iter()
            .position(|stack| stack.id == ribbon && stack.quantity > 0)
        else {
            return;
        };
        self.inventory[index].quantity -= 1;
        if self.inventory[index].quantity == 0 {
            self.inventory.remove(index);
        }
        self.rebuild_slots();
    }

    /// The save screen's completion: raise the save counter, clamped at 99.
    pub fn increment_saves(&mut self) {
        let saves = self.state_bytes[usize::from(STATE_BYTE_SAVES)];
        self.state_bytes[usize::from(STATE_BYTE_SAVES)] = if u16::from(saves) + 1 >= 100 {
            99
        } else {
            saves + 1
        };
    }

    /// Remove one `item`, reporting whether it was held.
    pub fn remove_item(&mut self, item: u8) -> bool {
        let Some(index) = self
            .inventory
            .iter()
            .position(|stack| stack.id == item && stack.quantity > 0)
        else {
            return false;
        };
        self.inventory[index].quantity -= 1;
        if self.inventory[index].quantity == 0 {
            self.inventory.remove(index);
            self.rebuild_slots();
        }
        true
    }

    /// The original's `item_remove` (0x2C): clear the WHOLE inventory slot
    /// holding `item` and rearrange the inventory, reporting whether the item
    /// was held at all.
    ///
    /// Unlike [`Self::remove_item`] this ignores quantity, so a zero-quantity
    /// stack (the starting knife) is cleared too, exactly like the original's
    /// slot scan. The use/combine paths keep the one-unit consume.
    ///
    /// The original stores the equipped item as the 1-based index of its
    /// inventory slot and `rearrange_item_slots` *remaps* that index as the
    /// inventory compacts; it never clears the marker. This inventory is
    /// already compact, so the equivalent is: remember the equipped item's
    /// position, remove the target's first stack, then re-point at whatever
    /// now occupies the remapped slot — the next item when the equipped stack
    /// itself was removed, or nothing when it was last.
    pub fn item_remove(&mut self, item: u8) -> bool {
        let equipped_slot = self
            .equipped
            .and_then(|equipped| self.inventory.iter().position(|stack| stack.id == equipped));
        let Some(index) = self.inventory.iter().position(|stack| stack.id == item) else {
            return false;
        };
        self.inventory.remove(index);
        self.rebuild_slots();
        if let Some(slot) = equipped_slot {
            let remapped = if index < slot { slot - 1 } else { slot };
            self.set_equipped(self.inventory.get(remapped).map(|stack| stack.id));
        }
        true
    }

    /// The original's `item_record_transfer` (0x4C): move a pick-up quantity
    /// between the room action record in `slot` and the BioCard state byte at
    /// `field` (the three carried quantities live at 0x20C..0x20E).
    ///
    /// The operands are `[mode, slot, field]`. Mode 0 copies the record's
    /// quantity into the state byte, mode 1 the reverse and mode 2 looks the
    /// record's item up in the inventory and writes the held quantity into
    /// both. Every mode is a no-op when its operands cannot be resolved.
    pub fn transfer_item_record(&mut self, operands: &[Operand]) -> StepResult {
        let mode = operand_u8(operands, 0);
        let slot = usize::from(operand_u8(operands, 1));
        let field = usize::from(operand_u8(operands, 2));
        let Some(action) = self.room_actions.get(slot).copied().flatten() else {
            return StepResult::Continue;
        };
        match mode {
            0 => {
                if let Some(byte) = self.state_bytes.get_mut(field) {
                    *byte = action.item_quantity();
                }
            }
            1 => {
                if let Some(&byte) = self.state_bytes.get(field) {
                    self.set_action_quantity(slot, byte);
                }
            }
            2 => {
                let held = self
                    .inventory
                    .iter()
                    .find(|stack| stack.id == action.item_id())
                    .map(|stack| stack.quantity);
                if let Some(quantity) = held {
                    if let Some(byte) = self.state_bytes.get_mut(field) {
                        *byte = quantity;
                    }
                    self.set_action_quantity(slot, quantity);
                }
            }
            _ => {}
        }
        StepResult::Continue
    }

    /// Write the retained record quantity of room action `slot`: the item
    /// operand block's second byte, falling back to the generic params for an
    /// action that never built an item.
    fn set_action_quantity(&mut self, slot: usize, quantity: u8) {
        if let Some(action) = self.room_actions.get_mut(slot).and_then(Option::as_mut) {
            match action.item_data.as_mut() {
                Some(data) => data[1] = quantity,
                None => action.params[1] = quantity,
            }
        }
    }

    /// `ck_item_count` (0x22): the summed quantity and the matching stack count
    /// of the item group `search` selects.
    ///
    /// Groups: `0x0A` any (the original overwrites the total with each slot's
    /// own quantity rather than summing, so the total is the LAST matching
    /// stack's quantity), `0x0B` item 2, `0x0C` item 3, `0x0D` items 4/5,
    /// `0x0F` item 6, `0x10..=0x12` items 7/8/9. `0x0E` and every other
    /// selector match nothing, and the handler reports false when no stack
    /// matched regardless of the compare.
    pub fn item_family_total(&self, search: u8) -> (u32, u32) {
        let mut total = 0u32;
        let mut count = 0u32;
        for stack in &self.inventory {
            let item = stack.id;
            let matches = match search {
                0x0A => {
                    // The any-family arm keeps only the last stack's quantity.
                    total = u32::from(stack.quantity);
                    count += 1;
                    continue;
                }
                0x0B => item == 2,
                0x0C => item == 3,
                0x0D => item == 4 || item == 5,
                0x0F => item == 6,
                0x10..=0x12 => (7..=9).contains(&item),
                _ => false,
            };
            if matches {
                total = total.saturating_add(u32::from(stack.quantity));
                count += 1;
            }
        }
        (total, count)
    }

    /// Whether document `index` (`0..16`) has been collected: the room-flags
    /// bit `0x82 + index`, raised by the pickup and read by the FILE tab.
    pub fn file_collected(&self, index: u8) -> bool {
        self.flags[usize::from(BANK_ROOM_FLAGS)].bit(ROOM_FLAG_FILE_BASE.wrapping_add(index))
    }

    /// Set or clear the FILE-collected bit of document `index`.
    pub fn set_file_collected(&mut self, index: u8, value: bool) {
        let mode = if value { 0 } else { 1 };
        self.flags[usize::from(BANK_ROOM_FLAGS)]
            .apply(ROOM_FLAG_FILE_BASE.wrapping_add(index), mode);
    }

    /// Whether document item `item` has been collected; non-document ids are
    /// always `false`.
    pub fn document_collected(&self, item: u8) -> bool {
        file_index(item).is_some_and(|index| self.file_collected(index))
    }

    /// The item-box confirm action: exchange the two raw slots verbatim.
    ///
    /// The box slot takes the player slot's whole stack and the player slot
    /// takes the box stack, empty or not; nothing merges, so two stacks of the
    /// same stackable item can coexist across the swap exactly as in the
    /// original. The original clears the equipped marker when the swap takes
    /// the equipped slot away (`g_EquippedItemId` is the 1-based slot index),
    /// approximated here by clearing it when the swapped-out player stack held
    /// the equipped item.
    ///
    /// Returns whether anything moved.
    pub fn item_box_swap(&mut self, box_slot: usize, player_slot: usize) -> bool {
        if box_slot >= ITEM_BOX_SLOTS {
            return false;
        }
        let box_item = self.item_box[box_slot];
        let player_item = self.inventory.get(player_slot).copied().unwrap_or_default();
        if box_item.id == 0 && player_item.id == 0 {
            return false;
        }
        if self.equipped == Some(player_item.id) && player_item.id != 0 {
            self.set_equipped(None);
        }
        self.item_box[box_slot] = player_item;
        if player_slot < self.inventory.len() {
            if box_item.id == 0 {
                self.inventory.remove(player_slot);
            } else {
                self.inventory[player_slot] = box_item;
            }
        } else if box_item.id != 0 {
            self.inventory.push(box_item);
        }
        self.rebuild_slots();
        true
    }

    /// Write the health-status byte and mirror it into the BioCard state byte
    /// the scripts read with `cmpb` 50.
    pub fn set_health_status(&mut self, status: u8) {
        self.health_status = status;
        self.state_bytes[usize::from(STATE_BYTE_HEALTH_STATUS)] = status;
    }

    /// Mirror the player's health into the BioCard short (`g_PlayerHealthCopy`,
    /// state byte 0x1E) that `InitializeGame` and the save block maintain.
    pub fn set_health_copy(&mut self, health: i16) {
        let offset = usize::from(STATE_BYTE_HEALTH_COPY);
        self.state_bytes[offset..offset + 2].copy_from_slice(&health.to_le_bytes());
    }

    /// The INVINCIBLE cheat, run before the player machine and again after
    /// the room tick: health pinned to the maximum and the poison bits
    /// (`0x02`/`0x20`/`0x40`) and countdown cleared. The `0x80` reach lock is
    /// left alone.
    pub fn apply_invincible(&mut self) {
        self.entities[0].hidden_from_enemies = self.debug.ghost;
        if !self.debug.invincible {
            return;
        }
        self.entities[0].health = self.max_health;
        self.set_health_copy(self.max_health);
        self.set_health_status(self.health_status & !0x62);
        self.poison_timer = 0;
    }

    /// Whether the player is hidden from entity `slot`: only hostile
    /// characters (ids below the `0x20` NPC range) lose track, so partners
    /// still follow.
    pub fn ghost_hides_player_from(&self, slot: usize) -> bool {
        self.entities[0].hidden_from_enemies && self.entities[slot].id < 0x20
    }

    /// Clear the per-frame item-use flag bank. The original zeroes both
    /// `g_itemUseFlags` words at the top of every game frame, before the room
    /// scripts re-arm the bits this frame's interactions need.
    pub fn clear_item_use_flags(&mut self) {
        self.flags[usize::from(BANK_ITEM_USE)] = FlagBank::new();
    }

    /// The four-byte examined-item bank the item-name lookup reads.
    pub fn examined_flags(&self) -> [u8; 4] {
        self.message.examined
    }

    /// Mark an item examined, exactly like the original's `Flg_on` on
    /// `g_itemExaminedFlags`: only items whose lookup name class is not a real
    /// name (bit `0x80` clear) are tracked, and the class selects the bit.
    pub fn mark_examined(&mut self, item: u8) {
        let Some(record) = items::record(item) else {
            return;
        };
        if record.name_valid() {
            return;
        }
        let bank = u32::from_le_bytes(self.message.examined);
        let bank = bank | (0x8000_0000u32 >> (record.name_class & 0x1F));
        self.message.examined = bank.to_le_bytes();
    }

    /// RE 2's CHECK names an item with two names (`St_com_inspect`'s
    /// `Flg_on` on `0x98EBE4`, as its description closes). It sets the
    /// item's class whatever it is: class 0's flag, for an item with one
    /// name, is read by nothing.
    pub fn mark_re2_checked(&mut self, item: u8) {
        self.mark_examined_bit(crate::message::re2_name_class(item));
    }

    /// Set one bit of the examined bank directly (the red book's read zoom
    /// sets bit `0x0D`).
    pub fn mark_examined_bit(&mut self, bit: u8) {
        let bank = u32::from_le_bytes(self.message.examined);
        let bank = bank | (0x8000_0000u32 >> (bit & 0x1F));
        self.message.examined = bank.to_le_bytes();
    }

    /// Whether the player carries the radio (scenario bank 0, bit `0x7F`),
    /// which enables the pause menu's radio tab.
    pub fn has_radio(&self) -> bool {
        self.flags[usize::from(BANK_SCENARIO)].bit(SCENARIO_FLAG_HAS_RADIO)
    }

    /// The per-item use flag (`g_itemUseFlags` bank 9) of `item`. Key, special
    /// and chemical items are only usable while their flag is re-armed by the
    /// room scripts.
    pub fn item_use_flag(&self, item: u8) -> bool {
        self.flags[usize::from(BANK_ITEM_USE)].bit(item.wrapping_sub(0x1B))
    }

    /// Set or clear `item`'s per-item use flag.
    pub fn set_item_use_flag(&mut self, item: u8, value: bool) {
        let mode = if value { 0 } else { 1 };
        self.flags[usize::from(BANK_ITEM_USE)].apply(item.wrapping_sub(0x1B), mode);
    }

    /// Whether the current room is the guardhouse drug store, where chemicals
    /// may be combined.
    pub fn is_drug_store(&self) -> bool {
        let origin = self.origin();
        origin.stage == STAGE_GUARDHOUSE && origin.room == ROOM_DRUG_STOREHOUSE
    }

    /// Apply the menu USE action for `item`, exactly as the original's
    /// category dispatch does:
    ///
    /// - heal items apply their definition's heal effects and update
    ///   health/status; outside authentic mode a health item at full health,
    ///   and a `cure_poison`-only item while the player is not poisoned, are
    ///   still used up with no effect;
    /// - key, special and chemical items need their per-item use flag;
    /// - books only accept the red book, with flag bit `0x23`;
    /// - weapons, ammo, the empty bottle and unusable ids do nothing.
    ///
    /// It never consumes the item; the caller records and decrements it.
    pub fn use_item(&mut self, item: u8) -> UseResult {
        let def = self.item_defs.get(item);
        let (kind, effect) = (def.kind, def.heal);
        match kind {
            ItemKind::Heal => {
                let health = self.entities[0].health;
                let max = self.max_health;
                let mut healed = false;
                if health < max {
                    let raised = effect.amount.apply(health, max);
                    if raised != health {
                        self.entities[0].health = raised;
                        healed = true;
                    }
                }
                let mut cured = false;
                if effect.cure != StatusCure::None && self.health_status & 0x22 != 0 {
                    let cleared = effect.cure.apply(self.health_status);
                    match effect.cure {
                        // The 0x20 cure counts as used whenever either poison
                        // flag is up, even when only the 0x02 bit is set and
                        // nothing is actually cleared.
                        StatusCure::Poison20 => {
                            if cleared != self.health_status {
                                self.apply_flag(1, SCENARIO2_FLAG_YAWN_POISONED, 1);
                                self.set_health_status(cleared);
                            }
                            cured = true;
                        }
                        // The 0x02 cure only counts when the 0x02 bit is set.
                        StatusCure::Poison02 if self.health_status & 0x02 != 0 => {
                            self.set_health_status(cleared);
                            cured = true;
                        }
                        _ => {}
                    }
                }
                if healed || cured || self.accepts_ineffective_heal(item) {
                    UseResult::Used { healed, cured }
                } else {
                    UseResult::Unusable
                }
            }
            ItemKind::Chemical | ItemKind::Special | ItemKind::Key => {
                if self.item_use_flag(item) {
                    UseResult::Used {
                        healed: false,
                        cured: false,
                    }
                } else {
                    UseResult::Unusable
                }
            }
            ItemKind::Book => {
                if item == ITEM_RED_BOOK
                    && self.flags[usize::from(BANK_ITEM_USE)].bit(ITEM_RED_BOOK_FLAG)
                {
                    UseResult::Used {
                        healed: false,
                        cured: false,
                    }
                } else {
                    UseResult::Unusable
                }
            }
            _ => UseResult::Unusable,
        }
    }

    /// Whether a heal item with no effect this use is still used up.
    ///
    /// The original refuses these. Outside authentic mode the menu takes a
    /// health item at full health, and a `cure_poison`-only item (the blue
    /// herb) while the player is not poisoned
    /// ([`crate::item_catalog::ItemDef::accepts_ineffective_use`]); the use
    /// changes nothing but consumes the item.
    fn accepts_ineffective_heal(&self, item: u8) -> bool {
        if self.player_options.authentic {
            return false;
        }
        // Poisoned means the `0x22` bits, as in `items::cured_status`, the
        // health bar and the original's herb rule. The `0x40` fast drain is
        // not counted, so a herb used with only that set changes nothing.
        self.item_defs.get(item).accepts_ineffective_use(
            self.entities[0].health >= self.max_health,
            self.health_status & 0x22 != 0,
        )
    }

    /// Apply the menu MOVE/combine between the cursor and target slots.
    ///
    /// The cursor item's combine table selects the recipe; `new_cursor` and
    /// `new_target` replace the slot ids first and then the record's effect
    /// (ammo transfer, quantity merge, chemical flag) rearranges quantities.
    /// Empty slots are compacted afterwards. A pair with no recipe reports
    /// [`CombineResult::HerbNoRecipe`] when both ids are herbs and
    /// [`CombineResult::NoRecipe`] otherwise, exactly like the original's two
    /// distinct refusals.
    pub fn combine_slots(&mut self, cursor_slot: usize, target_slot: usize) -> CombineResult {
        match self.combine_recipe(cursor_slot, target_slot) {
            Err(result) => result,
            Ok((record, herb)) => self.apply_combine_record(cursor_slot, target_slot, record, herb),
        }
    }

    /// Resolve the menu MOVE/combine without applying a herb mix.
    ///
    /// This is the original's `menu_item_check_combine`: an ordinary recipe is
    /// applied immediately (return 4), while a herb pair is only validated so
    /// the menu can ask the `0xF5` yes/no prompt first (return 2/3). The
    /// caller applies a deferred herb mix with [`GameState::combine_slots`]
    /// after Yes.
    pub fn combine_check(&mut self, cursor_slot: usize, target_slot: usize) -> CombineCheck {
        match self.combine_recipe(cursor_slot, target_slot) {
            Err(CombineResult::HerbNoRecipe) => CombineCheck::HerbNoRecipe,
            Err(CombineResult::NeedsDrugStore) => CombineCheck::NeedsDrugStore,
            Err(_) => CombineCheck::NoRecipe,
            Ok((record, true)) => CombineCheck::Herb {
                chemical: record.effect == 4,
            },
            Ok((record, false)) => {
                self.apply_combine_record(cursor_slot, target_slot, record, false);
                CombineCheck::Applied
            }
        }
    }

    /// The recipe between the two slots, or the refusal the reference reports.
    /// `Ok` carries the record and whether the cursor item is a herb (the
    /// deferred prompt case); it never writes the inventory.
    fn combine_recipe(
        &self,
        cursor_slot: usize,
        target_slot: usize,
    ) -> Result<(items::CombineRecord, bool), CombineResult> {
        combine_recipe(
            &self.inventory,
            cursor_slot,
            target_slot,
            self.combine_rules(),
        )
    }

    /// Write a resolved recipe into the slots and run its effect.
    fn apply_combine_record(
        &mut self,
        cursor_slot: usize,
        target_slot: usize,
        record: items::CombineRecord,
        herb: bool,
    ) -> CombineResult {
        let (cursor, target) = combine_slots_after(
            &self.item_defs,
            self.inventory[cursor_slot],
            self.inventory[target_slot],
            record,
            self.player_options.authentic,
        );
        // The original's equipped marker is the slot's 1-based index, so a
        // recipe that rewrites the equipped slot's id (other rounds loaded
        // into the equipped grenade launcher turn it into that loading's
        // item) leaves the new item equipped.
        let equipped_slot = self
            .equipped
            .and_then(|equipped| self.inventory.iter().position(|stack| stack.id == equipped));
        self.inventory[cursor_slot] = cursor;
        self.inventory[target_slot] = target;
        let rewritten = equipped_slot
            .map(|slot| self.inventory[slot].id)
            .filter(|&id| id != 0 && Some(id) != self.equipped);
        if record.effect == 4 {
            self.apply_flag(0, SCENARIO_FLAG_CHEMICAL_COMBINE, 0);
        }
        self.rebuild_slots();
        if let Some(id) = rewritten {
            self.set_equipped(Some(id));
        } else if self.equipped.is_some_and(|item| !self.has_item(item)) {
            self.set_equipped(None);
        }
        CombineResult::Applied {
            herb,
            chemical: record.effect == 4,
        }
    }

    /// The rules a combine runs under here: the drug store, BioRand's herb
    /// mixes and the authentic 7-bit ammunition count.
    pub fn combine_rules(&self) -> CombineRules {
        CombineRules {
            drug_store: self.is_drug_store(),
            herb_mixes: self.system_flag(crate::scd::opcode::system::BR_HERB_MIXES),
            authentic: self.player_options.authentic,
        }
    }

    /// Drop the stair/ladder state (room change and transition teardown).
    ///
    /// The original clears the player's zone flags in `player_state_init` when
    /// the destination room loads, so a climb never survives a doorway.
    pub fn clear_stairs(&mut self) {
        self.stair_zones = StairZones::default();
        self.stair_height = None;
        self.stair_entry = None;
        self.stair_climb = false;
        self.flags[5].apply(MSF_LADDER_DOWN, 1);
        // `player_state_init` clears the zone flags when a room loads.
        self.entities[0].zone_flags = 0;
    }

    /// Whether the ladder mode flag (`MSF_LADDER_DOWN`) is raised.
    pub fn ladder_down(&self) -> bool {
        self.flags[5].bit(MSF_LADDER_DOWN)
    }

    /// Copy the stair probe's result onto the visible player: the ramp height
    /// to hold this tick, the latched entry flags and the climb behaviour.
    ///
    /// The zone flags are read live (the original's `set_stairs_zone` writes
    /// them on the player entity and the ladder's state 3 tests them), while
    /// the base comes from the latched entry. The height is applied to
    /// `player.pos[1]` immediately, exactly where the original's
    /// `stairs_height_update` writes `localMatrix.t[1]` and `posY` after the
    /// frame's movement.
    pub fn apply_stair_state(&self, player: &mut PlayerState) {
        player.stairs.height = self.stair_height;
        player.stairs.in_zone = self.entities[0].zone_flags & 0x20 != 0;
        player.stairs.ladder = self.entities[0].zone_flags & 0x10 != 0;
        if let Some(entry) = self.stair_entry {
            player.stairs.base = [entry.base_x, entry.base_z];
            if self.stair_climb {
                player.stairs.locked_angle =
                    angle_between(player.pos, [entry.target_x, 0, entry.target_z]);
            }
        }
        player.stairs.climbing = self.stair_climb;
        if let Some(height) = self.stair_height {
            player.pos[1] = height;
        }
    }

    /// `stairs_height_update`: hold the player's height on the zone's ramp.
    ///
    /// The original measures from the player's own position (`localMatrix`),
    /// not the probe point, so the caller passes the position separately.
    fn apply_stairs_height(&mut self, slot: u8, x: i32, z: i32) -> bool {
        let Some(action) = self.room_actions.get(usize::from(slot)).copied().flatten() else {
            return false;
        };
        let Some(zone) = stairs::StairZone::from_action(&action) else {
            return false;
        };
        let height = stairs::ramp_height(&zone, x, z);
        self.entities[0].pos[1] = height;
        self.stair_height = Some(height);
        true
    }

    /// `set_stairs_zone`: latch the stair/ladder entry on the player entity.
    ///
    /// Raises zone flag `0x20` (plus `0x10` for the ladder variant), stores the
    /// ladder base in `unk_c6`/`unk_c8`, toggles the entry's own low word so a
    /// two-way ladder flips ends, and raises `MSF_LADDER_DOWN`. The action
    /// press that ran this handler then selects the climb behaviour; walking
    /// into the zone no longer starts anything by itself.
    fn apply_stairs_zone(&mut self, slot: u8) -> bool {
        let Some(action) = self.room_actions.get(usize::from(slot)).copied().flatten() else {
            return false;
        };
        let Some(stairs::StairZone::Entry {
            variant,
            base_x,
            base_z,
            ..
        }) = stairs::StairZone::from_action(&action)
        else {
            return false;
        };
        let previous = self.entities[0].zone_flags;
        self.entities[0].zone_flags |= 0x20;
        if variant != 0 {
            self.entities[0].zone_flags = previous | 0x30;
        }
        self.entities[0].unk_c6 = base_x;
        self.entities[0].unk_c8 = base_z;
        self.stair_entry = Some(StairEntryState {
            slot,
            ladder: variant != 0,
            base_x,
            base_z,
            target_x: i32::from(base_x),
            target_z: i32::from(base_z),
        });
        self.flags[5].apply(MSF_LADDER_DOWN, 0);
        if let Some(action) = self.room_actions[usize::from(slot)].as_mut() {
            action.params[2] ^= 1;
        }
        self.record_interaction(slot, action.kind, None);
        true
    }

    /// Run the `set_stairs_zone` handler for `slot` (the `aot_on` path).
    pub fn fire_stairs_zone(&mut self, slot: u8) -> bool {
        self.apply_stairs_zone(slot)
    }

    /// Run the `stairs_height_update` handler for `slot` at the player's own
    /// position (the `aot_on` path).
    pub fn fire_stairs_height(&mut self, slot: u8) -> bool {
        let pos = self.entities[0].pos;
        self.apply_stairs_height(slot, pos[0], pos[2])
    }

    /// Probe the room action table for the player at `pos` facing `angle`.
    ///
    /// This is the original's `update_player_position(1)` pass: entries whose
    /// flag byte has bit 0 set are tested every frame against the reach or
    /// entity probe, while entries with bit `0x80` (and bit 0) wait for the
    /// action-press edge (`action_press`). Bit-2 entries belong to the
    /// object-side pass [`GameState::tick_objects`] runs with mask 4. Probe bit
    /// `0x40` tests the player position itself; otherwise a point 600 units in
    /// front is tested. Only the first action-key entry that matches fires, as
    /// in the original. Item and door actions act for real, a stair zone marks
    /// the player and raises the ladder mode for the press handler in
    /// [`GameState::tick_objects`], the door check handlers latch the approach
    /// side, and the menu-driven kinds record a placeholder.
    pub fn interact(&mut self, pos: [i32; 3], angle: u16, action_press: bool) {
        // The original clears `MSF2_EFFECT_ZONE` before `update_player_position`
        // every frame; the 0x0B handler re-raises it when the player is still
        // inside the zone, so the bit never latches across a frame.
        self.flags[5].apply(MSF2_EFFECT_ZONE, 1);
        // The live action table is the stair-zone store; rebuilding it here
        // also picks up `aot_reset`/`aot_on` edits and the entry's own toggled
        // word.
        self.stair_zones = StairZones::collect(&self.room_actions);
        self.stair_height = None;
        // The player-side `update_player_position` pass clears its own
        // `has_enter_switch_zone` bit before the walk; `set_stairs_zone`
        // re-raises it when a zone matches.
        self.entities[0].zone_flags &= !0x20;
        if !self.is_re2_room {
            self.probe_actions(pos, angle, 1, pos, action_press);
            return;
        }
        // An area a script fired acted in the scheduler, before `Sce_at`.
        let mut pos = pos;
        if !self.re2.pending_damage.is_empty() {
            self.apply_re2_damage(&mut pos);
            self.re2.damage_pushed = Some(pos);
        }
        // `Sce_at` (`0x4EA0D0`) runs only while the player's `Life` is not
        // below 0.
        if self.entities[0].health < 0 {
            return;
        }
        // It clears the player's `Water` before its walk; a water area
        // (`Sce_Water`) sets it again.
        self.re2.player.water = 0;
        // The action areas first, the first that answers
        // (`Sce_at_check(pPl, 1, 0x10)`), then every other area
        // (`Sce_at_check(pPl, 1, 0)`).
        let mut player = AreaCaller::Player { pos, angle };
        if action_press {
            self.sce_at_check(player, PLAYER_AREA_MASK, true);
            // The next pass starts from where a damage area pushed the player.
            let pos = self.re2.damage_pushed.unwrap_or(pos);
            player = AreaCaller::Player { pos, angle };
            // `Sce_at` runs after `Player_move`: a crouching pick-up's
            // `Sce_Item` sets the routine there and then.
            if self.re2_crouch_start {
                self.tick_re2_crouch();
            }
        }
        // `Sce_Door` returns 0, so a pressed door doesn't end `Sce_at`: the
        // passive pass and the other callers' run on that tick too (a flag
        // area set on it outlives the room change).
        self.sce_at_check(player, PLAYER_AREA_MASK, false);
        // Then each enemy in play, its `Water` cleared before its walk, each
        // room object in play and the partner.
        for slot in 0..self.re2.characters.0.len() {
            if slot == crate::scd2::host::SPLAYER_SLOT {
                continue;
            }
            if let Some(character) = self.re2.characters.0[slot].as_deref_mut()
                && character.be_flg & 1 != 0
            {
                character.work.water = 0;
            }
            self.sce_at_check(AreaCaller::Character(slot), ENEMY_AREA_MASK, false);
        }
        for index in 0..self.objects.records.len() {
            self.sce_at_check(AreaCaller::Object(index), OBJECT_AREA_MASK, false);
        }
        // The partner's `Water` (`+0x10C`) is cleared before her walk, and a
        // water area with her bit sets it again.
        if let Some(partner) = self
            .re2
            .characters
            .0
            .get_mut(crate::scd2::host::SPLAYER_SLOT)
            .and_then(|slot| slot.as_deref_mut())
            && partner.be_flg & 1 != 0
        {
            partner.work.water = 0;
        }
        self.sce_at_check(
            AreaCaller::Character(crate::scd2::host::SPLAYER_SLOT),
            PARTNER_AREA_MASK,
            false,
        );
    }

    /// `Sce_at` on the ticks of the status screen's open that still show the
    /// room (`Game_loop`'s modes 1 and 2 until the fade is done) and on the
    /// return's mode 3 tick: the scheduler is off (`fg_stop & 0x2000000`),
    /// so the areas the player is in record their hit and raise `fg_use`
    /// again for the status's USE, `Sce_Event` gates itself off, and an
    /// open door only sets `Game` to 1
    /// ([`stopped_door`](crate::scd2::host::Re2State::stopped_door)). The
    /// press pass is off too (`fg_status & 0x200000`). The other kinds that
    /// act through `Game`'s mode switch (`Sce_Item`, `Sce_Status`,
    /// `Sce_Windows`) and the back routines (`Sce_Save`, `Sce_Itembox`) are
    /// press areas in every room script, so this pass never reaches them.
    pub fn re2_stopped_area_pass(&mut self, pos: [i32; 3], angle: u16) {
        self.re2.areas_stopped = true;
        self.interact(pos, angle, false);
        self.re2.areas_stopped = false;
    }

    /// An RE2 area's gate and box where `Sce_at_check` tests them: moved by
    /// the `x` and `z` of the work or object its `Super` byte names
    /// (`0x4E9227`). A work index past the slots that hold one moves nothing.
    pub(crate) fn re2_area_gate(
        &self,
        slot: usize,
        zone: [i16; 4],
    ) -> (crate::scd2::host::ActionGate, [i16; 4]) {
        let gate = self.re2.gates[slot];
        let Some(parent) = gate.parent else {
            return (gate, zone);
        };
        let index = usize::from(parent & 0x3F);
        let pos = if parent & 0x40 != 0 {
            match index {
                0 => Some(self.re2.damage_pushed.unwrap_or(self.entities[0].pos)),
                1 => self.re2.characters.0[crate::scd2::host::SPLAYER_SLOT]
                    .as_deref()
                    .map(|character| character.body.pos),
                n => self
                    .re2
                    .characters
                    .0
                    .get(n - 2)
                    .and_then(|character| character.as_deref())
                    .map(|character| character.body.pos),
            }
        } else {
            self.objects.record(index).map(|record| record.pos)
        };
        let [x, _, z] = pos.unwrap_or_default();
        gate.shifted(zone, [x as i16, z as i16])
    }

    /// The work `Sce_at_check` tests: its position, its `Cdir_y` and its
    /// `nFloor`, or `None` for an empty slot or one not in play (`Be_flg`
    /// bit 0).
    fn area_caller_at(&self, caller: AreaCaller) -> Option<([i32; 3], u16, u8)> {
        match caller {
            // The player's `nFloor`, which the climb and the jump change on
            // their own frames rather than with the height.
            AreaCaller::Player { pos, angle } => Some((pos, angle, self.re2.player.floor)),
            AreaCaller::Object(index) => {
                let record = self.objects.records.get(index)?;
                (record.be_flg & 1 != 0).then_some((
                    record.pos,
                    record.rotation[1] as u16,
                    record.floor,
                ))
            }
            AreaCaller::Character(slot) => {
                let character = self.re2.characters.0.get(slot)?.as_deref()?;
                if character.be_flg & 1 == 0 {
                    return None;
                }
                let pos = character.body.pos;
                let floor = match &character.zombie {
                    Some(zombie) => zombie.floor,
                    // The work's `nFloor` (`+0x106`), whatever its height:
                    // the partner's, which her climb and jump keep, and a
                    // scene character's, which `Sce_em_set` writes, a script
                    // sets (member 17) and only a slope steps.
                    None => character.work.floor,
                };
                Some((pos, character.body.angle, floor))
            }
        }
    }

    /// `Sce_at_check` (`0x4E9150`): the areas of `mask` that hold `caller`,
    /// the action areas (`Sat & 0x10`) when `press`, else the others. With
    /// `Sat & 0x40` the caller's own position is tested; if that misses, or
    /// without it, `Sat & 0x20` tests the point 620 ahead of it. A body hit
    /// writes the script's body-area variable, an ahead hit the forward one.
    ///
    /// Outside `press` every hit goes in the caller's `At_sce_no` (member 9)
    /// and runs its handler, the walk going on, so the last area wins; an
    /// `SCE_AUTO` area's handler (`Nothing`, `0x4E9440`) puts the variables
    /// back. With `press`, the first hit whose kind isn't `SCE_AUTO` is
    /// recorded, runs and ends the walk. The handlers that act on the caller
    /// itself (`Sce_Water`, `Sce_Move`, `Sce_Damage`) run only for the
    /// player, but `Sce_Water` for a character too. Returns whether a press area fired.
    fn sce_at_check(&mut self, caller: AreaCaller, mask: u8, press: bool) -> bool {
        use crate::scd2::host::{
            SCE_AUTO, SCE_DAMAGE, SCE_MOVE, SCE_WATER, VAR_BODY_AREA, VAR_FORWARD_AREA,
        };
        let Some((mut pos, angle, floor)) = self.area_caller_at(caller) else {
            return false;
        };
        let (dx, dz) = crate::player::reach_offset_re2(angle);
        let reach = [pos[0] + dx, pos[1], pos[2] + dz];
        let is_player = matches!(caller, AreaCaller::Player { .. });
        for slot in 0..ROOM_ACTION_SLOTS {
            let Some(room_action) = self.room_actions[slot] else {
                continue;
            };
            let sat = self.re2.gates[slot].sat(room_action.flags);
            if sat & mask == 0 || (sat & 0x10 != 0) != press {
                continue;
            }
            let (gate, zone) = self.re2_area_gate(slot, room_action.zone);
            let saved = (
                self.re2.vars[VAR_FORWARD_AREA],
                self.re2.vars[VAR_BODY_AREA],
            );
            let body = sat & 0x40 != 0 && gate.contains(zone, pos[0], pos[2], floor);
            if body {
                self.re2.vars[VAR_BODY_AREA] = slot as u16;
            } else if sat & 0x20 != 0 && gate.contains(zone, reach[0], reach[2], floor) {
                self.re2.vars[VAR_FORWARD_AREA] = slot as u16;
            } else {
                continue;
            }
            let auto = room_action.handler == 0 || room_action.sce == SCE_AUTO;
            if press && auto {
                continue;
            }
            match caller {
                AreaCaller::Player { .. } => self.re2.player.at_sce = slot as u8,
                AreaCaller::Object(index) => self.objects.records[index].at_sce_no = slot as u8,
                AreaCaller::Character(index) => {
                    if let Some(character) = self.re2.characters.0[index].as_deref_mut() {
                        character.area = slot as u8;
                    }
                }
            }
            if auto {
                // `Nothing`.
                (
                    self.re2.vars[VAR_FORWARD_AREA],
                    self.re2.vars[VAR_BODY_AREA],
                ) = saved;
                continue;
            }
            if is_player {
                let hit = (slot as u8).saturating_add(1);
                let byte = if body {
                    STATE_BYTE_ENT_ACTION
                } else {
                    STATE_BYTE_FWD_ACTION
                };
                self.state_bytes[usize::from(byte)] = hit;
            }
            let on_caller = matches!(room_action.sce, SCE_WATER | SCE_DAMAGE | SCE_MOVE);
            if is_player || !on_caller {
                self.fire_re2_area(room_action);
                // `Sce_Damage` pushes the player there and then: the walk
                // tests the areas after it with the body where that put it,
                // but the point ahead from where the walk started.
                if is_player && !self.re2.pending_damage.is_empty() {
                    self.apply_re2_damage(&mut pos);
                    self.re2.damage_pushed = Some(pos);
                }
            } else if room_action.sce == SCE_WATER
                && let AreaCaller::Character(index) = caller
                && let Some(character) = self.re2.characters.0[index].as_deref_mut()
            {
                // `Sce_Water` writes the caller's `Water`: a script
                // character's footfalls in it splash (`Snd_se_walk`).
                character.work.water =
                    i16::from_le_bytes([room_action.params[0], room_action.params[1]]);
            }
            // Only the action pass returns on its hit: the other walk goes on
            // past a door it or the action pass queued, as `Sce_Door`
            // returns 0 (`Sce_at_check`, 0x4E9150).
            if press {
                return true;
            }
        }
        false
    }

    /// `Sce_Damage` for each area that fired and hasn't acted yet, on the
    /// player at `pos`.
    fn apply_re2_damage(&mut self, pos: &mut [i32; 3]) {
        for (zone, kind, damage) in std::mem::take(&mut self.re2.pending_damage) {
            crate::player2::sce_damage(
                &mut self.re2.player,
                pos,
                zone,
                kind,
                damage,
                &mut self.entities[0].health,
            );
        }
    }

    /// After `Sce_at`: the player goes where the damage areas pushed them,
    /// and an area fired since acts.
    pub fn take_re2_damage(&mut self, pos: &mut [i32; 3]) {
        if let Some(pushed) = self.re2.damage_pushed.take() {
            *pos = pushed;
        }
        self.apply_re2_damage(pos);
    }

    /// `check_action_object` (0x0041c150): the action-key probe
    /// `player_input_to_behavior` runs on the press edge, at the top of the
    /// player's frame-0 dispatch and so from the frame-start position.
    ///
    /// Only entries with flag bits `0x80` and `0x01` take part, and the first
    /// one whose zone holds the reach point (or the player, for `0x40`)
    /// fires. The per-frame [`Self::interact`] pass that follows the movement
    /// then runs without the press.
    pub fn check_action_object(&mut self, pos: [i32; 3], angle: u16) {
        if self.is_re2_room {
            self.sce_at_check(AreaCaller::Player { pos, angle }, PLAYER_AREA_MASK, true);
        } else {
            self.probe_actions(pos, angle, 0, pos, true);
        }
    }

    /// One `update_player_position` walk with an explicit frame mask (RE 1;
    /// an RE 2 room's walk is [`Self::sce_at_check`]).
    ///
    /// `mask` is the original's entry-flag selector: the player's own pass uses
    /// `1`, the object-side pass `update_room_objects` runs uses `4`. Entries
    /// with flag bit `0x80` are action-key entries and belong to
    /// `check_action_object`: they only fire on the action-press edge, only
    /// when their flag bit 0 is set, and only the first matching one fires.
    /// All other matching entries dispatch (the original walks the whole
    /// table). `entity_pos` is the position a `0x40` entry probes; the reach
    /// probe is always built from the player's facing. The caller clears the
    /// probed entity's `has_enter_switch_zone` bit (the player for mask 1, the
    /// object record for mask 4) before calling this.
    fn probe_actions(
        &mut self,
        pos: [i32; 3],
        angle: u16,
        mask: u8,
        entity_pos: [i32; 3],
        action_press: bool,
    ) {
        let (dx, dz) = crate::player::reach_offset(angle);
        let reach = [pos[0] + dx, pos[1], pos[2] + dz];
        let mut action_fired = false;
        for slot in 0..ROOM_ACTION_SLOTS {
            let Some(room_action) = self.room_actions[slot] else {
                continue;
            };
            if room_action.handler == 0 {
                continue;
            }
            let flags = room_action.flags;
            if flags & 0x80 != 0 {
                if !action_press || flags & 0x01 == 0 || action_fired {
                    continue;
                }
            } else if flags & mask == 0 {
                continue;
            }
            let probe = if flags & 0x40 != 0 { entity_pos } else { reach };
            if !room_action.contains(probe[0], probe[2]) {
                continue;
            }
            // Record which entry the probe hit: the forward reach point writes
            // `fwdPosActionId`, the entity-position probe `entPosActionId`.
            // Scripts read both with `cmpb` 16/17.
            let hit = (slot as u8).saturating_add(1);
            if flags & 0x40 != 0 {
                self.state_bytes[usize::from(STATE_BYTE_ENT_ACTION)] = hit;
            } else {
                self.state_bytes[usize::from(STATE_BYTE_FWD_ACTION)] = hit;
            }
            self.fire_room_action(room_action, pos);
            if flags & 0x80 != 0 {
                action_fired = true;
            }
            if self.transition.is_some() {
                break;
            }
        }
    }

    /// Dispatch one matched room action to its handler.
    fn fire_room_action(&mut self, room_action: RoomAction, pos: [i32; 3]) {
        if self.is_re2_room {
            self.fire_re2_area(room_action);
            return;
        }
        match room_action.kind {
            RoomActionKind::Door => {
                self.try_door(room_action.slot);
            }
            RoomActionKind::Item => {
                // Item actions dispatch by the handler `item_aot_set` derived
                // (ordinary 4, map 0x0F, document 0x0D, include-key 3).
                self.run_room_action(room_action.slot, room_action.handler);
            }
            RoomActionKind::Event => {
                self.start_room_event(room_action.slot);
            }
            RoomActionKind::Message => {
                let id = room_action.param_word(0);
                self.show_message_word(id, room_action.param_word(1));
                self.record_interaction(room_action.slot, room_action.kind, Some(id));
            }
            RoomActionKind::StairsHeight => {
                self.apply_stairs_height(room_action.slot, pos[0], pos[2]);
            }
            RoomActionKind::StairsZone => {
                self.apply_stairs_zone(room_action.slot);
            }
            RoomActionKind::ItemBox => {
                self.open_itembox(room_action.slot);
                self.record_interaction(room_action.slot, room_action.kind, None);
            }
            RoomActionKind::Desk => {
                self.check_desk(room_action.slot);
            }
            RoomActionKind::EffectZone => {
                self.raise_effect_zone();
            }
            RoomActionKind::DoorCheck => {
                self.apply_door_check(
                    room_action.slot,
                    room_action.handler == HANDLER_DOOR_CHECK_SIDE,
                );
            }
            RoomActionKind::FlagBankSet => {
                self.flag_bank_set(room_action.slot);
            }
            RoomActionKind::Typewriter | RoomActionKind::Other => {
                self.record_interaction(room_action.slot, room_action.kind, None);
            }
        }
    }

    /// `scene_setup` (0x0F): store the mirror geometry and write the enable /
    /// axis bits into the main-state flag bank. A mode-0 command stores the
    /// extent but leaves the pass disabled; the plane-X rooms enable it later
    /// with a plain `set`.
    ///
    /// The original also re-runs the player joint setup and allocates the
    /// mirrored joint copies here; the port allocates nothing and the renderer
    /// builds the reflected camera and visibility per frame.
    pub fn scene_setup(&mut self, operands: &[Operand]) {
        let flags = operand_u8(operands, 0);
        self.mirror.extent_min = operand_u16(operands, 1);
        self.mirror.extent_max = operand_u16(operands, 2);
        self.mirror.plane = operand_u16(operands, 3);
        self.flags[5].apply(MSF_MIRROR_ENABLE, if flags & 1 != 0 { 0 } else { 1 });
        self.flags[5].apply(MSF_MIRROR_PLANE_X, if flags & 2 != 0 { 0 } else { 1 });
    }

    /// Whether a scene's letterbox bars are up, or on their way: RE2's
    /// `fg_status` bit, RE1's `MSF_SCREEN_INTENSITY`.
    pub fn scene_bars(&self) -> bool {
        if self.is_re2_room {
            self.re2.flag(
                crate::scd2::host::STATUS_BANK,
                crate::scd2::host::STATUS_SCENE,
            )
        } else {
            self.flags[5].bit(MSF_SCREEN_INTENSITY)
        }
    }

    /// Whether the mirror pass runs (flag bank 5 bit 0).
    pub fn mirror_enabled(&self) -> bool {
        self.mirror.enabled(&self.flags)
    }

    /// Whether the mirror plane is `X = plane` rather than `Z = plane`.
    pub fn mirror_axis_x(&self) -> bool {
        self.mirror.axis_x(&self.flags)
    }

    /// `model_op` (0x34) variant 0: an audited no-op.
    ///
    /// The original first rebases the selector operand by `-0x80` and scans
    /// the four texture-queue entries for an id byte equal to the result; only
    /// a match arms the entry and reaches the model mutation. Queue ids are
    /// enemy model ids with bit 7 clear, while the object selector rebases to
    /// a value with bit 7 set, so an object-targeted command never matches and
    /// emits nothing. The port does not model the texture queue, and its enemy
    /// branch has no entities to tint, so every variant is a no-op here.
    /// Variants 1/2 only retarget a queue entry and were already inert.
    pub fn model_tint(&mut self, _operands: &[Operand]) {}

    /// `objs_hide` (0x4D): tint every player joint dark red. The original also
    /// repeats the tint on the mirror joint copies; the port's mirror pass
    /// draws the same mesh, so it follows automatically.
    pub fn player_joint_tint(&mut self) {
        self.player_tint = [0x30, 0, 0];
    }

    /// `plw_anim` (0x2B): put the player into a scripted attack animation.
    ///
    /// `behavior` is the operator of the original's signed behavior word (the
    /// word's high byte; the opcode is its low byte), so the action state is
    /// `(behavior + 2) & 0xFF` with the action behavior byte 0, exactly the
    /// original's `(val + 0x200) & 0xFF00` split. `param` carries the attack
    /// animation in its low byte and the animation frame id in its high byte,
    /// and the opcode writes the player's state byte to 8.
    pub fn attack_anim_set(&mut self, behavior: u8, param: u16) {
        let adj = (u16::from(behavior).wrapping_add(2) << 8) & 0xFF00;
        let entity = &mut self.entities[0];
        entity.set_state(8);
        // The player's +0xBD byte is the scripted clip index (`attackAnim`);
        // the port records it in `animation_id` for the scripted driver and
        // mirrors it into `attack_anim` for the player-only writers.
        entity.attack_anim = param as u8;
        entity.animation_id = param as u8;
        entity.action_behavior = adj as u8;
        entity.action_state = (adj >> 8) as u8;
        entity.animation_frame_id = (param >> 8) as u8;
        entity.unk_bf = 0;
        entity.unk_8c = 0;
    }

    /// `sys_multi` (0x33): the player property setter.
    ///
    /// Sub-commands: 0 clear equipped weapon, 1 enter the being-attacked
    /// animation, 3 write/or/xor the player flags byte, 4 force action 1/6,
    /// 5 the facing direction, 6 clear `unk_8c`, 7 reset to idle, 8
    /// write/or/xor the health-status flags, 9 XOR the joint flags, 10
    /// set/clear the `unk_e0` bit `0x40`. Unknown sub-commands are inert.
    pub fn player_prop_set(&mut self, operands: &[Operand]) {
        let sub = operand_u8(operands, 0);
        let param = operand_u16(operands, 1);
        match sub {
            0 => {
                self.set_equipped(None);
                let entity = &mut self.entities[0];
                entity.attack_anim = 0;
                entity.animation_id = 0;
            }
            1 => {
                let entity = &mut self.entities[0];
                entity.is_being_attacked = param as u8;
                entity.animation_frame_id = 0;
                entity.unk_bf = 0;
                // `attackDirection = 100`, the original's being-attacked side.
                entity.attacking_direction = 100;
                entity.move_speed_current = 0;
                entity.attack_anim = 0;
                entity.animation_id = 0;
                // The original's `*(unsigned int*)&animationId = 0x01000001`:
                // state 1, frame word 0, behavior 0, action state 1.
                entity.set_state(1);
                entity.set_ignore(0);
                entity.action_behavior = 0;
                entity.action_state = 1;
                entity.unk_8c = 3;
            }
            3 => {
                let mode = (param >> 8) as u8;
                let value = param as u8;
                match mode {
                    0 => self.player_flags = value,
                    1 => self.player_flags |= value,
                    2 => self.player_flags ^= value,
                    _ => {}
                }
            }
            4 => {
                self.entities[0].action_behavior = 1;
                self.entities[0].action_state = 6;
            }
            5 => {
                self.entities[0].angle = param & 0x0FFF;
            }
            6 => {
                self.entities[0].unk_8c = 0;
            }
            7 => {
                let entity = &mut self.entities[0];
                // The original writes state 1 and the frame word 0, behavior 0,
                // action state 2, and clears the scripted clip index (+0xBD).
                entity.set_state(1);
                entity.set_ignore(0);
                entity.animation_frame_id = 0;
                entity.action_behavior = 0;
                entity.action_state = 2;
                entity.is_being_attacked = 0;
                entity.unk_bf = 0;
                entity.attack_anim = 0;
                entity.animation_id = 0;
                entity.unk_8c = 3;
            }
            8 => {
                let mode = (param >> 8) as u8;
                let value = param as u8;
                let status = match mode {
                    0 => value,
                    1 => self.health_status | value,
                    2 => self.health_status ^ value,
                    _ => self.health_status,
                };
                self.set_health_status(status);
            }
            9 => {
                self.entities[0].joint_flags ^= u32::from(param);
            }
            10 => {
                if param & 0xFF00 == 0 {
                    self.entities[0].unk_e0 &= !0x40;
                } else {
                    self.entities[0].unk_e0 |= 0x40;
                }
            }
            _ => {}
        }
    }

    /// `timer_setup` (0x1C, the original's `room_light_fade_set`): arm the
    /// special-room-light state machine.
    ///
    /// The operand's `r` byte, signed delta and B/G/R mask seed the state: a
    /// non-zero delta restarts the state at 0 (fade up) or `0x7FFF` (fade
    /// down, i.e. a negative delta), and each masked channel is forced to
    /// `0xFF` in the overlay colour. A zero delta leaves the live state alone.
    pub fn light_fade_set(&mut self, r: u8, delta: i16, mask: u16) {
        self.state_bytes[usize::from(STATE_BYTE_SPECIAL_LIGHT_R)] = r;
        self.state_words[2] = delta as u16;
        self.special_light_masks = [
            if mask & 1 != 0 { 0xFF } else { 0 },
            if mask & 2 != 0 { 0xFF } else { 0 },
            if mask & 4 != 0 { 0xFF } else { 0 },
        ];
        if delta != 0 {
            self.state_words[1] = if delta < 1 { 0x7FFF } else { 0 };
        }
    }

    /// Advance the special-room-light state by its delta, once per rendered
    /// frame after the overlay has been drawn (the original's `main_loop`).
    /// A state parked below zero is the "no overlay" resting value and does
    /// not advance.
    pub fn advance_special_light(&mut self) {
        if (self.state_words[1] as i16) >= 0 {
            self.state_words[1] = self.state_words[1].wrapping_add(self.state_words[2]);
        }
    }

    /// The full-screen special-room-light overlay for this frame, or `None`
    /// while the state is parked below zero, the mask is all-zero or the
    /// (room, camera) pair suppresses the fade.
    ///
    /// The state's high byte is the blend intensity and the scripted channel
    /// mask bit-anded with it is the raw rect colour. The original's
    /// `draw_rect` then forces every non-zero channel to saturation and uses
    /// the LAST non-zero raw component as the alpha; the `room_light_fade_set`
    /// operand's low two bits select the per-channel variant (black veil or
    /// half alpha). The courtyard fountain's camera 3 doubles the raw channels
    /// before saturation, and the guardhouse control room draws the same rect
    /// twice.
    pub fn special_light_rect(&self, id: RoomId, camera: usize) -> Option<SpecialLight> {
        // The rooms that change the overlay are origins.
        let id = self.origins.of(id);
        let state = self.state_words[1] as i16;
        if state < 0 {
            return None;
        }
        let intensity = ((state as i32) >> 7) as u8;
        let mut channels = [
            self.special_light_masks[2] & intensity,
            self.special_light_masks[1] & intensity,
            self.special_light_masks[0] & intensity,
        ];
        if id.stage == COURTYARD_STAGE && id.room == ROOM_FOUNTAIN && camera == 3 {
            channels = channels.map(|channel| channel.saturating_mul(2));
        }
        let mut brightness = 0u8;
        for channel in channels {
            if channel != 0 {
                brightness = channel;
            }
        }
        if brightness == 0 {
            return None;
        }
        if special_light_suppressed(id, camera) {
            return None;
        }
        let variant = self.state_bytes[usize::from(STATE_BYTE_SPECIAL_LIGHT_R)] & 3;
        let (color, alpha) = match variant {
            // The black veil keeps the level as its alpha.
            2 => ([0, 0, 0], brightness),
            // Half level; the colour is the saturated mask like variants 0/1.
            3 => (
                channels.map(|channel| if channel != 0 { 0xFF } else { 0 }),
                brightness >> 1,
            ),
            _ => (
                channels.map(|channel| if channel != 0 { 0xFF } else { 0 }),
                brightness,
            ),
        };
        if alpha == 0 {
            return None;
        }
        let draws = if id.stage == STAGE_GUARDHOUSE && id.room == ROOM_CONTROL_ROOM {
            2
        } else {
            1
        };
        Some(SpecialLight {
            color,
            alpha,
            draws,
        })
    }

    /// `msgnode_set` (0x3A): rewrite a camera-switch-zone record's two header
    /// words. Operand 1 is the record's source-camera group (`+2`) and
    /// operand 2 the target camera (`+0`).
    pub fn cut_zone_set(&mut self, operands: &[Operand]) {
        self.zone_edits.push(ZoneEdit {
            index: operand_u8(operands, 0),
            cam_from: i16::from(operand_u8(operands, 1)),
            cam_to: i16::from(operand_u8(operands, 2)),
        });
    }

    /// `msg_list` (0x46): overwrite the room's three light records and the
    /// ambient colour from the scripted 44-byte block.
    ///
    /// The operand decode is the emitted `uIIIuuuuIIIIuuuuIIIIuuuuIIII`
    /// signature: one unused byte, then per light `x, y, z` (signed words),
    /// `r`, `g`, `b`, `type` (bytes) and `radius` (signed word), then the
    /// three ambient words. The original also repaints the background clear
    /// colour; the port's renderer reads the ambient through
    /// [`crate::render::Lighting::from_room`], which this edit feeds.
    pub fn room_lights_set(&mut self, operands: &[Operand]) {
        let light = |base: usize| crate::state::Light {
            pos: [
                i32::from(operand_i16(operands, base)),
                i32::from(operand_i16(operands, base + 1)),
                i32::from(operand_i16(operands, base + 2)),
            ],
            color: [
                operand_u8(operands, base + 3),
                operand_u8(operands, base + 4),
                operand_u8(operands, base + 5),
            ],
            kind: u16::from(operand_u8(operands, base + 6)),
            radius: operand_u16(operands, base + 7),
            re2_gain: None,
        };
        self.room_light_edits.push(RoomLightsEdit {
            lights: [light(1), light(9), light(17)],
            ambient: [
                operand_i16(operands, 25),
                operand_i16(operands, 26),
                operand_i16(operands, 27),
            ],
        });
    }

    /// Queue the got-item viewer for `slot` and arm its menu flags.
    ///
    /// The award itself waits for [`Self::close_got_item_viewer`], the
    /// original's item viewer calling `room_event_take_item` when it closes in
    /// got-item mode.
    pub fn arm_got_item(&mut self, slot: u8) {
        self.got_item_slot = Some(slot);
        self.apply_flag(5, MSF_MENU_GOT_ITEM, 0);
        self.apply_flag(5, MSF_MENU_ITEM_VIEW, 2);
    }

    /// The got-item viewer closed: award the armed room action and clear the
    /// menu flags. Returns whether an item was awarded.
    pub fn close_got_item_viewer(&mut self) -> bool {
        self.apply_flag(5, MSF_MENU_GOT_ITEM, 1);
        self.apply_flag(5, MSF_MENU_ITEM_VIEW, 1);
        let Some(slot) = self.got_item_slot.take() else {
            return false;
        };
        // `room_event_take_item`: award the action (the radio raises its
        // scenario flag instead of adding an inventory stack).
        let Some(action) = self.got_item_action(slot) else {
            return false;
        };
        self.award_item(slot, action)
    }

    /// The room action a got-item award (`give_item`'s viewer) takes its item
    /// from.
    ///
    /// The original's `cmd_got_item` runs handler 4 (`set_key_flag`) on the
    /// entry whatever its own handler byte, `main_menu` opens mode 4 from the
    /// flag alone, and `room_event_take_item` (0x004631c0) reads the item from
    /// the record the entry points at (+8) without testing the handler byte.
    /// So an entry an earlier award disarmed (handler 0) still awards its
    /// item: room 409's taps `give_item` the same AOT on every fill. That
    /// record is the `item_aot_set` operand block ([`RoomAction::item_data`]),
    /// which survives the disarm and an `aot_reset`. An entry that never had
    /// one (an `aot_set` entry, whose record is not an item) awards nothing:
    /// the original would read its operands as an item.
    pub fn got_item_action(&self, slot: u8) -> Option<RoomAction> {
        self.room_actions
            .get(usize::from(slot))
            .copied()
            .flatten()
            .filter(|action| action.kind == RoomActionKind::Item || action.item_data.is_some())
    }

    /// `set_key_flag` (handler 4): arm the item viewer for the ground item in
    /// `slot`.
    ///
    /// The original raises `MSF_MENU_ITEM_VIEW` and lets the main loop open
    /// its mode-3 menu, which runs the model intro and the 0xC0 yes/no prompt;
    /// the yes branch awards through [`Self::pick_up`]. Returns whether an item
    /// action was armed.
    ///
    /// When the action's reach gate is set (`item_aot_set`'s flags word bit 0)
    /// the original returns 1 instead, which routes the press through the 0x0c
    /// reach animation; the port raises the health lock and queues a
    /// [`ReachRequest`] for the player's interact behaviour, and the flag is
    /// raised by [`Self::complete_reach`] when it finishes.
    pub fn arm_item_pickup(&mut self, slot: u8) -> bool {
        let Some(action) = self.room_actions.get(usize::from(slot)).copied().flatten() else {
            return false;
        };
        if action.kind != RoomActionKind::Item {
            return false;
        }
        if action.reach_animation {
            self.queue_reach(slot, action.handler);
            return true;
        }
        self.message_item_slot = Some(slot);
        self.apply_flag(5, MSF_MENU_ITEM_VIEW, 0);
        self.record_interaction(slot, RoomActionKind::Item, None);
        true
    }

    /// `set_room_event_flag` (handler 0x0D): arm the document pick-up screen
    /// for the item in `slot`.
    ///
    /// The original raises `MSF_PICKUP_SCREEN` and opens main-menu state 8,
    /// the file-list screen that files the entry and shows global 0xC6.
    ///
    /// # Documented deviation
    ///
    /// The port does not port the state-8 file-list screen (its art, layout and
    /// navigation are a separate slice); it opens the FILE reader on the
    /// picked entry and shows the same observable result through global 0xC6,
    /// with the state-8 decide cue and the black surround of the original's
    /// panel-less screen. It files the entry through [`Self::take_document`].
    /// The reach gate works exactly as in [`Self::arm_item_pickup`], with the
    /// completion raising `MSF_PICKUP_SCREEN`.
    pub fn arm_document(&mut self, slot: u8) -> bool {
        let Some(action) = self.room_actions.get(usize::from(slot)).copied().flatten() else {
            return false;
        };
        if action.kind != RoomActionKind::Item {
            return false;
        }
        if action.reach_animation {
            self.queue_reach(slot, action.handler);
            return true;
        }
        self.message_item_slot = Some(slot);
        self.apply_flag(5, MSF_PICKUP_SCREEN, 0);
        self.record_interaction(slot, RoomActionKind::Item, None);
        true
    }

    /// The gated action-key path: raise the health lock, clear the message
    /// ready bit and queue the reach for the player behaviour (the original's
    /// `healthStatusFlags |= 0x80`, `g_message_flags &= ~0x40`, behavior 0x0c).
    fn queue_reach(&mut self, slot: u8, handler: u8) {
        self.health_status |= 0x80;
        self.message_flags &= !0x0040;
        self.pending_reach = Some(ReachRequest { slot, handler });
    }

    /// Take the queued reach request, if any, for the player behaviour.
    pub fn take_pending_reach(&mut self) -> Option<ReachRequest> {
        self.pending_reach.take()
    }

    /// The reach animation finished: raise the viewer flag the entry's handler
    /// selects, record the interaction, return the message ready bit and clear
    /// the health lock (the original's `player_behavior_0c_interact`
    /// completion).
    pub fn complete_reach(&mut self, request: ReachRequest) -> bool {
        if !self
            .room_actions
            .get(usize::from(request.slot))
            .is_some_and(|action| action.is_some_and(|action| action.handler != 0))
        {
            // The entry vanished while the reach played; still release the
            // lock so the player cannot stay frozen.
            self.health_status &= 0x7F;
            return false;
        }
        self.message_item_slot = Some(request.slot);
        if request.handler == HANDLER_DOCUMENT {
            self.apply_flag(5, MSF_PICKUP_SCREEN, 0);
        } else {
            self.apply_flag(5, MSF_MENU_ITEM_VIEW, 0);
        }
        self.record_interaction(request.slot, RoomActionKind::Item, None);
        self.message_flags |= 0x0040;
        self.health_status &= 0x7F;
        true
    }

    /// The pending item-viewer request, when one of the main-state menu bits
    /// is raised and its action entry is still present.
    ///
    /// The original tests `MSF_PICKUP_SCREEN` before the mode scan, then
    /// priority-encodes modes 4 (got item), 3 (item view) and, last, 1 (the
    /// put-down prompt, which becomes mode 6's discard prompt when the
    /// selected id is above `ITEM_OIL`). `None` when no viewer is pending.
    pub fn item_view_request(&self) -> Option<ItemViewRequest> {
        let request = if self.flags[5].bit(MSF_PICKUP_SCREEN) {
            ItemViewRequest {
                slot: self.message_item_slot?,
                kind: ItemViewKind::Document,
            }
        } else if self.flags[5].bit(MSF_MENU_GOT_ITEM) {
            ItemViewRequest {
                slot: self.got_item_slot?,
                kind: ItemViewKind::GotItem,
            }
        } else if self.flags[5].bit(MSF_MENU_ITEM_VIEW) {
            ItemViewRequest {
                slot: self.message_item_slot?,
                kind: ItemViewKind::Take,
            }
        } else if self.flags[5].bit(MSF_MENU_KEY_DEPLETED) {
            // `main_menu` (MainMenu.cpp:366) turns mode 1 into mode 6 for any
            // `g_selectedItemId > ITEM_OIL`, not only a door key; an empty
            // selection (id 0) keeps mode 1.
            let discard = self.selected_item.unwrap_or(0) > ITEM_OIL;
            return Some(ItemViewRequest {
                slot: 0,
                kind: if discard {
                    ItemViewKind::DiscardKey
                } else {
                    ItemViewKind::PutDown
                },
            });
        } else {
            return None;
        };
        if request.kind == ItemViewKind::GotItem {
            return self.got_item_action(request.slot).map(|_| request);
        }
        self.room_actions
            .get(usize::from(request.slot))
            .is_some_and(|action| action.is_some_and(|action| action.handler != 0))
            .then_some(request)
    }

    /// Consume the item-viewer menu bits and its armed slots when the mode
    /// closes (the original's `menu_restore_game_state` clearing the whole
    /// `MSF_MENU_BYTE` field).
    pub fn clear_item_view_flags(&mut self) {
        for sel in [
            MSF_PICKUP_SCREEN,
            MSF_MENU_GOT_ITEM,
            MSF_MENU_ITEM_VIEW,
            MSF_MENU_KEY_DEPLETED,
            MSF_SCRIPT_ONLY_14,
        ] {
            self.apply_flag(5, sel, 1);
        }
        self.message_item_slot = None;
        self.got_item_slot = None;
    }

    /// The pause menu closed: the original's `menu_restore_game_state`
    /// clears the whole pending-menu field ([`Self::menu_pending`]). That
    /// includes `MSF_SCRIPT_ONLY_14`, which room scripts raise (301's crank,
    /// 300, 304, 306, 307 and 30F) and nothing else clears: left raised, it
    /// holds every desk shut for the rest of the session.
    pub fn clear_menu_field(&mut self) {
        for sel in MSF_SCRIPT_ONLY_14..=MSF_PICKUP_SCREEN {
            self.apply_flag(5, sel, 1);
        }
    }

    /// Consume a raised main-menu mode 5 (`MSF_MENU_MODE_5`), which the port
    /// has no screen for. The original's menu runs the mode and its
    /// `menu_restore_game_state` clears the whole menu byte; left raised, the
    /// bit holds [`Self::menu_pending`] true and every desk refuses its press
    /// for the rest of the session.
    pub fn take_unhandled_menu_mode(&mut self) -> bool {
        if !self.flags[5].bit(MSF_MENU_MODE_5) {
            return false;
        }
        self.apply_flag(5, MSF_MENU_MODE_5, 1);
        true
    }

    /// Whether the ground pick-up armed for `slot` fits the inventory, which
    /// decides between the 0xC0 prompt and the 0xC2 refusal.
    ///
    /// The original's mode-3 test: a free inventory slot, or a stackable item
    /// that merges into an existing stack while staying under the 251 cap.
    pub fn pickup_fits(&self, slot: u8) -> bool {
        let Some(action) = self.room_actions.get(usize::from(slot)).copied().flatten() else {
            return false;
        };
        if action.kind != RoomActionKind::Item {
            return false;
        }
        if self.inventory.len() < self.inventory_capacity() {
            return true;
        }
        let item = action.item_id();
        if !self.item_defs.get(item).merge {
            return false;
        }
        let quantity = if item == items::ITEM_INK_RIBBONS && !self.is_re2_room {
            3
        } else {
            action.item_quantity().max(1)
        };
        self.inventory
            .iter()
            .any(|stack| stack.id == item && u16::from(stack.quantity) + u16::from(quantity) < 251)
    }

    /// Raise the FILE-collected bit for a document item, so the FILE tab lists
    /// it.
    pub fn mark_file_collected(&mut self, item: u8) {
        if let Some(index) = file_index(item) {
            self.apply_flag(BANK_ROOM_FLAGS, ROOM_FLAG_FILE_BASE.wrapping_add(index), 0);
        }
    }

    /// Consume a document pick-up: record the picked id, tear the model and
    /// room-items bit down and leave the inventory untouched. This is the
    /// original's state-8 completion; the FILE bit is raised by the caller when
    /// the screen opens.
    pub fn take_document(&mut self, slot: u8) -> bool {
        let Some(action) = self.room_actions.get(usize::from(slot)).copied().flatten() else {
            return false;
        };
        if action.kind != RoomActionKind::Item {
            return false;
        }
        let item = action.item_id();
        self.last_picked_item = Some(item);
        self.state_bytes[usize::from(STATE_BYTE_PICKED_ITEM)] = item;
        self.state_bytes[usize::from(STATE_BYTE_PICKED_AOT)] = slot.saturating_add(1);
        self.mark_file_collected(item);
        // The state-8 screen clears the model byte and the room-items bit but
        // never frees the sparkle pool slot.
        self.tear_down_item(slot, action, false);
        true
    }

    /// `check_door` (handler 5) and `check_door_side` (handler 6): latch the
    /// side the player approaches a door zone from.
    ///
    /// `axis_z` selects the Z-splitting sibling. The approach side (±1) is
    /// written to the entity's attack direction, the facing tests leave the
    /// side unresolved when the player looks away, and the 0x10 turn bit plus
    /// the 0x20 zone bit are raised for the door animation. The message
    /// interaction bit is cleared and `MSF2_DOOR_TURN_PENDING` is raised.
    pub fn apply_door_check(&mut self, slot: u8, axis_z: bool) {
        let Some(action) = self.room_actions.get(usize::from(slot)).copied().flatten() else {
            return;
        };
        let entity = &mut self.entities[0];
        let angle = entity.angle;
        let (player_coord, origin, extent) = if axis_z {
            (entity.pos[2], action.zone[1], action.zone[3])
        } else {
            (entity.pos[0], action.zone[0], action.zone[2])
        };
        let mut approach = 0i16;
        if (player_coord - i32::from(origin)) < (extent as u16 >> 1) as i32 {
            let turn = if axis_z { 0x800 } else { 0x400 };
            if ((i32::from(angle) + turn) & 0x800) == 0 {
                approach = 1;
            }
        } else if axis_z {
            // The side variant's angle test reads the high byte's bit 3.
            if ((angle >> 8) as u8 & 8) == 0 {
                approach = -1;
            }
        } else if ((i32::from(angle) - 0x400) & 0x800) == 0 {
            approach = -1;
        }
        let zone_bit = if axis_z { 0x60 } else { 0x20 };
        if approach != 0 {
            // The approach side lands in `attackDirection`, the word the
            // stairway's warp scales its displacement by.
            entity.action_ticks_counter = approach as u16;
            entity.animation_frame_id = 0;
            self.message_flags &= !0x0040;
            entity.zone_flags &= !0x10;
            let param = action.param_word(0) as i16;
            if (((approach >> 1) ^ param) & 1) != 0 {
                entity.zone_flags |= 0x10;
            }
        }
        entity.zone_flags |= zone_bit;
        self.flags[5].apply(MSF2_DOOR_TURN_PENDING, 0);
    }

    /// `open_itembox` (handler 8): gate and arm the lid.
    ///
    /// The port's "message system ready" test is the message window being idle
    /// (the original checks `g_message_flags` bit 0x40, which its message
    /// system maintains outside this path). The lid record is latched from the
    /// action record's +4 word. The original also refuses while the player is
    /// being attacked (`g_playerEntity.isBeingAttackedFlag == 0`, 0x0041b990),
    /// so a grabbed or bitten player cannot arm the box.
    pub fn open_itembox(&mut self, slot: u8) -> bool {
        if self.itembox.state != 0
            || self.entities[0].is_being_attacked != 0
            || self.message.active
            || self.message_menu
        {
            return false;
        }
        let Some(action) = self.room_actions.get(usize::from(slot)).copied().flatten() else {
            return false;
        };
        self.itembox.state = 1;
        self.itembox.cover = Some(usize::from(action.param_word(1)));
        self.itembox.menu_open = false;
        // The original clears bits 0, 2 and 6 so the same probe cannot re-arm,
        // and plays global SE 0x20.
        self.message_flags &= !0x0045;
        self.sfx_requests.push(0x20);
        true
    }

    /// Per-frame `check_itembox_state`: ramp the lid open past -199, ease the
    /// accumulator back down, then raise `MSF_MENU_MODE_ITEMBOX` on settle.
    pub fn check_itembox_state(&mut self) {
        match self.itembox.state {
            1 => {
                self.itembox.open_timer = 1;
                self.itembox.counter_increase = 1;
                self.itembox.state = 2;
                self.itembox_tick_lid();
            }
            2 => self.itembox_tick_lid(),
            3 => {
                let timer = self.itembox.open_timer as i16;
                if let Some(record) = self.itembox_cover_mut() {
                    record.rotation[2] = record.rotation[2].wrapping_sub(timer);
                }
                self.itembox.open_timer = self
                    .itembox
                    .open_timer
                    .wrapping_add(self.itembox.counter_increase as u16);
                if (self.itembox.open_timer as i16) < 1 {
                    // Lid settled: the box menu may open. The original
                    // restores the whole ready word (`g_message_flags =
                    // 0xffff`), not just the three bits the arm cleared.
                    self.flags[5].apply(MSF_MENU_MODE_ITEMBOX, 0);
                    self.itembox.menu_open = true;
                    self.message_flags = 0xFFFF;
                    self.itembox.state = 4;
                }
            }
            4 => {
                self.itembox.state = 0;
                if let Some(record) = self.itembox_cover_mut() {
                    record.rotation[2] = 0;
                }
                self.itembox.cover = None;
            }
            _ => {}
        }
    }

    /// State 2 of the lid flow: swing the lid further and grow the step. A
    /// missing lid record skips the swing but still runs the state machine.
    /// The step grows before the -199 test reverses it, so the easing-back
    /// phase starts from the grown step (the lid ends at -441, settling on the
    /// 41st call).
    fn itembox_tick_lid(&mut self) {
        let timer = self.itembox.open_timer as i16;
        let angle = match self.itembox_cover_mut() {
            Some(record) => {
                record.rotation[2] = record.rotation[2].wrapping_sub(timer);
                record.rotation[2]
            }
            None => -200,
        };
        self.itembox.open_timer = self
            .itembox
            .open_timer
            .wrapping_add(self.itembox.counter_increase as u16);
        if angle < -199 {
            self.itembox.state = 3;
            self.itembox.counter_increase = -self.itembox.counter_increase;
        }
    }

    fn itembox_cover_mut(&mut self) -> Option<&mut crate::objects::ObjectRecord> {
        let cover = self.itembox.cover?;
        self.objects.records.get_mut(cover)
    }

    /// Take the "open the item-box UI" edge raised when the lid settled.
    pub fn take_itembox_open(&mut self) -> bool {
        std::mem::take(&mut self.itembox.menu_open)
    }

    /// The item-box UI closed: run state 4 (restore the lid angle) next tick
    /// and drop the menu-mode flag.
    pub fn reset_itembox(&mut self) {
        self.flags[5].apply(MSF_MENU_MODE_ITEMBOX, 1);
        if self.itembox.state != 0 {
            self.itembox.state = 4;
        }
    }

    /// Whether any menu mode is pending: the original's main-state bits 8-14
    /// (`MSF_MENU_PENDING`, the whole byte-1 menu field). Any of them blocks a
    /// new desk interaction.
    pub fn menu_pending(&self) -> bool {
        (MSF_SCRIPT_ONLY_14..=MSF_PICKUP_SCREEN).any(|sel| self.flags[5].bit(sel))
    }

    /// The item action a desk action opens. The desk's second word is the room
    /// action slot of the `item_aot_set` entry that registered the same item
    /// pair; that entry carries the room-items bit, the model and the award.
    fn desk_item_action(&self, desk_slot: u8) -> Option<RoomAction> {
        let desk = self
            .room_actions
            .get(usize::from(desk_slot))
            .copied()
            .flatten()?;
        let item_slot = desk.param_word(1) as u8;
        self.room_actions
            .get(usize::from(item_slot))
            .copied()
            .flatten()
            .filter(|action| action.kind == RoomActionKind::Item)
    }

    /// Decode a door's lock byte. Vanilla: `0x80` starts locked, `0x40` turns
    /// Rebecca away and the low six bits are the lock flag. With
    /// `BR_LOCK_FULL_BYTE` raised the whole byte is the flag (0 is unlocked)
    /// and Rebecca's refusal is the room script's business, so `0x40` is part
    /// of the index.
    fn door_lock(&self, byte: u8) -> DoorLock {
        if self.system_flag(crate::scd::opcode::system::BR_LOCK_FULL_BYTE) {
            DoorLock {
                locked: byte != 0,
                refuses_rebecca: false,
                flag: byte,
            }
        } else {
            DoorLock {
                locked: byte & 0x80 != 0,
                refuses_rebecca: byte & 0x40 != 0,
                flag: byte & 0x3F,
            }
        }
    }

    /// Whether the player can pick locks. The original only tests Jill's
    /// lockpick scenario flag; outside authentic mode a lockpick in the
    /// inventory also counts, for either character.
    fn has_lockpick(&self) -> bool {
        self.flag_test(BANK_SCENARIO, SCENARIO_FLAG_HAS_LOCKPICK, false)
            || (!self.player_options.authentic && self.has_item(ITEM_LOCK_PICK))
    }

    /// The inventory item a desk key turn uses: the lockpick when
    /// [`Self::has_lockpick`], otherwise the desk key.
    fn desk_key_item(&self) -> u8 {
        if self.has_lockpick() {
            ITEM_LOCK_PICK
        } else {
            ITEM_DESK_KEY
        }
    }

    /// `check_desk` (handler 0x0E): the desk interaction.
    ///
    /// Gated on the desk flow being idle, no menu mode pending and the message
    /// window being idle (the port's stand-in for the original's message-ready
    /// flag, exactly like [`GameState::open_itembox`]). The desk's first word
    /// is the LocksFlags bit, its second the room action slot of the
    /// `item_aot_set` edge it opens and its third the close-up camera. The
    /// player's being-attacked flag has no analogue yet (no enemies or damage),
    /// so that gate is always open.
    pub fn check_desk(&mut self, slot: u8) -> bool {
        if self.desk.state != 0 || self.message.active || self.message_menu || self.menu_pending() {
            return false;
        }
        let Some(action) = self.room_actions.get(usize::from(slot)).copied().flatten() else {
            return false;
        };
        if action.kind != RoomActionKind::Desk {
            return false;
        }
        let Some(item_action) = self.desk_item_action(slot) else {
            return false;
        };
        if !self.room_item_present(item_action.room_items_flag) {
            return false;
        }
        // The original's masked character test turns id 3 (Rebecca) away:
        // the player's id, which the room load's model switch sets
        // (`apply_model_switch`), as `try_door`'s 0x40 test reads it.
        if self.entities[0].id & 3 == 3 {
            self.show_message(MESSAGE_DESK_CHARACTER, 0xFF);
            self.record_interaction(
                slot,
                RoomActionKind::Desk,
                Some(u16::from(MESSAGE_DESK_CHARACTER)),
            );
            return true;
        }
        if !self.flag_test(BANK_LOCKS, action.param_word(0) as u8, false) {
            // Locked: the desk key or the lockpick is required. With either
            // the key prompt arms; without, the "locked" message plays.
            if !self.has_item(ITEM_DESK_KEY) && !self.has_lockpick() {
                self.show_message(MESSAGE_DESK_LOCKED, 0xFF);
                self.record_interaction(
                    slot,
                    RoomActionKind::Desk,
                    Some(u16::from(MESSAGE_DESK_LOCKED)),
                );
                return true;
            }
            self.desk.action = Some(slot);
            self.desk.state = 1;
            return true;
        }
        // Unlocked: mark the item model opened, play the lid SE, cut to the
        // desk camera and start the pan countdown (state 35). The original
        // clears the ready bits so the same probe cannot re-arm this frame.
        self.desk.action = Some(slot);
        if let Some(record) = self.items.record_mut(usize::from(item_action.item_model())) {
            record.flag |= 1;
        }
        self.sfx_requests.push(SE_DESK_OPEN);
        self.desk.saved_camera = Some(self.camera.current_cut);
        self.set_camera_cut(usize::from(action.param_word(2) as u8));
        self.message_flags &= !0x0045;
        self.desk.state = 35;
        self.record_interaction(slot, RoomActionKind::Desk, None);
        true
    }

    /// Per-frame `check_desk_state`: the locked key prompt, its yes/no answer,
    /// the take-item viewer, the camera restore and the pan countdown.
    pub fn check_desk_state(&mut self) {
        // The guardhouse save room restarts the flow for Jill's first
        // playthrough, so a desk can never be left mid-state across the save.
        if self.origin().stage == STAGE_GUARDHOUSE
            && self.origin().room == ROOM_GUARDHOUSE_SAVE
            && self.id.player_flag & 3 == 1
            && !self.flag_test(BANK_SCENARIO, SCENARIO_FLAG_SECOND_PLAYTHROUGH, false)
        {
            self.desk.state = 0;
        }
        match self.desk.state {
            0 => {}
            1 | 2 => {
                // The prompt names the key the turn will use.
                self.select_item(Some(self.desk_key_item()));
                self.show_message(MESSAGE_DESK_PROMPT, 0xFF);
                self.desk.state = 3;
            }
            3 => {
                if !self.message.active {
                    if self.message.menu_choice_id() & 1 == 0 {
                        // Yes: raise the lock bit, play the key turn and show
                        // the "you used the item" message. No just closes.
                        let lock_bit = self
                            .desk
                            .action
                            .and_then(|slot| self.room_actions.get(usize::from(slot)))
                            .and_then(|action| action.as_ref())
                            .map(|action| action.param_word(0) as u8);
                        if let Some(lock_bit) = lock_bit {
                            self.apply_flag(BANK_LOCKS, lock_bit, 0);
                        }
                        self.sfx_requests.push(SE_DESK_UNLOCK);
                        self.select_item(Some(self.desk_key_item()));
                        self.show_message(MESSAGE_KEY_TURN, 0xFF);
                    }
                    self.desk.state = 0;
                }
            }
            4 => {
                if let Some(camera) = self.desk.saved_camera.take() {
                    self.set_camera_cut(camera);
                }
                let model = self
                    .desk
                    .action
                    .and_then(|slot| self.desk_item_action(slot))
                    .map(|item| usize::from(item.item_model()));
                if let Some(record) = model.and_then(|model| self.items.record_mut(model)) {
                    record.flag &= !1;
                }
                self.desk.state = 0;
            }
            5 => {
                // Open the take-item viewer on the desk's item action, exactly
                // like a ground pick-up: it shows the 0xC0 prompt or, with no
                // room, the 0xC2 refusal that leaves the item in the drawer.
                // State 4 closes the desk once the viewer has closed.
                if let Some(item) = self
                    .desk
                    .action
                    .and_then(|slot| self.desk_item_action(slot))
                {
                    self.message_item_slot = Some(item.slot);
                    self.apply_flag(5, MSF_MENU_ITEM_VIEW, 0);
                }
                self.message_flags |= 0x0045;
                self.desk.state = 4;
            }
            state => {
                // States 6..=35 (and any stray value): the camera pan counts
                // down one per frame; 35 falls through into the first step.
                self.desk.state = state - 1;
            }
        }
    }

    /// `player_input_to_behavior`'s action-key branches (0x004956a0): the
    /// press edge scans for a climbable object (a door's vault). The stairs/
    /// ladder zone branch is split out into [`Self::player_zone_behavior`]
    /// because the original runs the action-key room probe
    /// ([`Self::check_action_object`]) between this scan and that test.
    ///
    /// The engine calls this at the top of the player's frame-0 dispatch -
    /// before the tick's movement, the original's point - so the scan reads
    /// the frame-start position. The caller guarantees the press edge
    /// survived the pad blanking, the message gate is open and the player is
    /// in the pad-driven state.
    pub fn player_action_press(&mut self, player: &mut PlayerState) {
        use crate::objects;

        // The scan is part of the frame-0 dispatch: a locked behaviour (the
        // vault sequence, the ladder climb, the push) has already switched
        // the player to the frame-1 dispatch, so the press cannot re-enter
        // it.
        if player.locked != crate::player::LockedAction::None {
            return;
        }

        // A second press mid-climb verifies the facing: settling flips the
        // vault to the return side. The transition bit stays latched after a
        // climb up (the original's `check_climb_object` only clears it on the
        // verify pass), so the next press restarts the sequence on the return
        // side instead of climbing up again.
        if player.vault_bit {
            let facing = player
                .climb_object
                .and_then(|slot| self.objects.record(usize::from(slot)))
                .is_some_and(|record| objects::verify_climb_object(record, player.angle));
            if facing {
                // The verification branch clears the transition bit and the
                // input handler immediately re-raises it: behavior 10
                // restarts from state 0 with zone flag 0x10 set, so the warp
                // takes the return side and consumes the bit.
                player.vault_return = true;
                player.locked = crate::player::LockedAction::Vault;
                player.action_state = 0;
                player.move_speed_current = 0;
                // `check_climb_object`'s shared tail recomputes the side from
                // the facing on both branches.
                player.attack_direction = objects::climb_side(player.angle);
                self.entities[0].zone_flags |= 0x10;
                self.entities[0].is_being_attacked = 0x80;
                self.entities[0].animation_frame_id = 1;
                self.message_flags &= 0xFFBF;
                self.flags[5].apply(MSF_DOOR_TRANSITION, 1);
            }
        } else {
            if let Some(candidate) =
                objects::check_climb_object(&self.objects, player.pos, player.angle)
            {
                player.vault_bit = true;
                player.vault_return = false;
                player.climb_object = Some(candidate.slot as u8);
                player.attack_direction = candidate.attack_direction;
                player.locked = crate::player::LockedAction::Vault;
                player.action_state = 0;
                player.move_speed_current = 0;
                // `check_climb_object` clears the approach-side flag on the
                // scan pass; it is re-raised by the verify pass.
                self.entities[0].zone_flags &= !0x10;
                self.entities[0].is_being_attacked = 0x80;
                self.entities[0].animation_frame_id = 1;
                self.message_flags &= 0xFFBF;
                self.flags[5].apply(MSF_DOOR_TRANSITION, 1);
            }
        }
    }

    /// `player_input_to_behavior`'s stairs/ladder zone branch (0x00495727 on
    /// the press edge, and its twin after the push test without one): a
    /// raised zone flag `0x20`
    /// starts the in-room stairway (`action_behavior` 0x11) or, with the
    /// ladder mode bit up, the ladder climb (0x0B).
    ///
    /// On a press the action-key probe ([`Self::check_action_object`]) has
    /// already run this frame, so the zone it marked starts the behaviour on
    /// the same tick; a probe that consumed the press (a pickup's reach)
    /// leaves the player locked and wins. Without a press the flag is one a
    /// per-frame probe or a script's `aot_on` raised, and the original tests
    /// the push bit first, so a push in progress keeps the tick.
    pub fn player_zone_behavior(&mut self, player: &mut PlayerState, pressed: bool) {
        if player.locked != crate::player::LockedAction::None {
            return;
        }
        if player.vault_bit {
            return;
        }
        if !pressed && player.object_push {
            return;
        }
        if self.entities[0].zone_flags & 0x20 == 0 {
            return;
        }
        player.action_state = 0;
        player.move_speed_current = 0;
        self.entities[0].is_being_attacked = 0x80;
        self.entities[0].animation_frame_id = 1;
        self.message_flags &= 0xFFBF;
        if self.ladder_down() {
            player.locked = crate::player::LockedAction::Ladder;
            return;
        }
        let zone_flags = self.entities[0].zone_flags;
        player.locked = crate::player::LockedAction::Stairs;
        // `check_door` left the approach side in `attackDirection`; when its
        // facing test failed the word still holds whatever the idle countdown
        // wrote there, and the warp scales by it all the same.
        player.attack_direction = self.entities[0].action_ticks_counter as i16 as i8;
        player.stairs_reverse = zone_flags & 0x10 != 0;
        player.stairs_side_z = zone_flags & 0x40 != 0;
        player.stairs_floor = None;
    }

    /// `update_room_objects` (0x00474090): one pass over the built omodel
    /// records, run each tick after the player's physics and the player-side
    /// probe.
    ///
    /// The pass resolves active entities (a no-op with no enemies), runs the
    /// push probe (box overlap + forward held + the 470-unit reach box), starts
    /// a push on the ninth consecutive frame unless a veto fires, resolves the
    /// player out of the object (what makes objects solid), commits a moved
    /// object and shoves whatever it ran into, then runs the object-side
    /// room-action probe (mask 4).
    pub fn tick_objects(&mut self, room: &RoomState, player: &mut PlayerState) {
        use crate::objects;

        // A vault's or stairway's warp returns the message flag the action
        // scan cleared and consumes `check_door`'s turn latch.
        if std::mem::take(&mut player.door_release) {
            self.message_flags |= 0x0040;
            self.flags[5].apply(MSF2_DOOR_TURN_PENDING, 1);
        }
        // A finished ladder climb (state 8) returns the zone flag, the ladder
        // mode bit and the message flag the climb locked out.
        // The climb's start raised the sequence byte (0x80); control returns
        // with it clear, or START (gated on it) stays refused after a ladder.
        if player.ladder_release {
            player.ladder_release = false;
            if self.entities[0].is_being_attacked == 0x80 {
                self.entities[0].is_being_attacked = 0;
            }
            self.entities[0].zone_flags &= !0x10;
            self.flags[5].apply(MSF_LADDER_DOWN, 1);
            self.message_flags |= 0x0040;
        }

        // The action-press scan for a climbable object or a ladder zone runs
        // at the top of the player's frame-0 dispatch, before this pass:
        // [`GameState::player_action_press`]. The transition bit tracks the
        // vault latch: the warp clears both together on the return side, so a
        // completed vault releases it.
        self.flags[5].apply(MSF_DOOR_TRANSITION, if player.vault_bit { 0 } else { 1 });

        let was_pushing = self.object_push;
        let mut push_started = false;
        let slot_count = self.objects.records.len();
        for index in 0..slot_count {
            let mut record = self.objects.records[index];
            if !record.active() {
                continue;
            }
            // Steps 1 to 5 are RE1's push. An RE2 room's objects ran in
            // `Om_move` ([`GameState::om_move`]) before the area pass.
            if !self.is_re2_room {
                let saved = record.pos;

                // 1. every active character is pushed out of the object, with its
                // own SCA volume (`ChkEntitySlide` reads the record's radius,
                // half-height and rotated part offset).
                for slot in 1..ENTITY_COUNT {
                    let entity = self.entities[slot];
                    if !entity.active() {
                        continue;
                    }
                    let hit = crate::enemy::walk::ScaHit::character(entity.id, entity.sca_radius);
                    let ext = objects::EntityCollision {
                        flag: entity.status_flags,
                        radius: hit.radius,
                        height: hit.half_height,
                        offsets: hit.world_offset(entity.angle),
                        local_offset: [hit.offset[0], hit.offset[2]],
                    };
                    objects::chk_entity_slide(
                        &mut self.entities[slot].pos,
                        ext,
                        &mut record,
                        false,
                    );
                }

                // 2. the push probe.
                let ent_ext = objects::EntityCollision::player(player.radius);
                let mut player_pos = player.pos;
                let moved = objects::chk_entity_slide(&mut player_pos, ent_ext, &mut record, true);
                let reach = objects::chk_pl_reach_entity(player.pos, player.angle, &record);
                if moved == 0 || !player.input.up || reach.is_none() {
                    record.push_counter = 0;
                } else {
                    record.push_counter = record.push_counter.wrapping_add(1);
                    player.push_object = Some(index as u8);
                    player.push_heavy = record.model & 0x40 != 0;
                }

                // 3. start the push on the ninth frame.
                let mut restore_position = true;
                if record.flag & objects::OBJECT_FLAG_NOT_PUSHABLE == 0 && record.push_counter == 9
                {
                    if self.object_floor_probe(room, &mut record) {
                        // Parked at 10: a blocked object cannot re-trigger.
                        record.push_counter = 10;
                    } else {
                        push_started = true;
                        record.push_counter = 8;
                        player.angle = player.angle.wrapping_add(0x200) & 0xC00;

                        // A character standing where the object would go parks the
                        // counter at 10 (the original does not abort the push on
                        // this path; it just shoves the object off the character).
                        for slot in 1..ENTITY_COUNT {
                            let entity = self.entities[slot];
                            if !entity.active() {
                                continue;
                            }
                            let hit =
                                crate::enemy::walk::ScaHit::character(entity.id, entity.sca_radius);
                            let ext = objects::EntityCollision {
                                flag: entity.status_flags,
                                radius: hit.radius,
                                height: hit.half_height,
                                offsets: hit.world_offset(entity.angle),
                                local_offset: [hit.offset[0], hit.offset[2]],
                            };
                            let mut ent_pos = entity.pos;
                            if objects::chk_entity_slide(&mut ent_pos, ext, &mut record, true) != 0
                            {
                                record.push_counter = 10;
                            }
                        }

                        // Another object in the way vetoes the whole push.
                        let mut vetoed = false;
                        let others = self.objects.records.iter().take(slot_count);
                        for (other_index, mover) in others.enumerate() {
                            if other_index == index || !mover.active() {
                                continue;
                            }
                            if objects::chk_obj_slide(mover, &mut record) {
                                record.push_counter = 10;
                                vetoed = true;
                                break;
                            }
                        }

                        if !vetoed {
                            if self.entities[0].is_being_attacked != 0
                                || player.locked == crate::player::LockedAction::Push
                            {
                                // The animation is already running (or the player
                                // is otherwise committed): keep the probe's
                                // displacement, which is what slides the object.
                                restore_position = false;
                            } else {
                                // The starting frame: lock the menu out and undo
                                // the probe - the object holds still while the
                                // wind-up animation plays.
                                self.message_flags &= !0x0040;
                            }
                        }
                    }
                }
                if restore_position {
                    record.pos = saved;
                }

                // 4. resolve the player out of the object.
                let mut resolved = player.pos;
                objects::chk_entity_slide(&mut resolved, ent_ext, &mut record, false);
                player.pos = resolved;

                // 5. commit the moved object and shove whatever it ran into.
                if i32::from(record.committed[0]) != record.pos[0]
                    || i32::from(record.committed[2]) != record.pos[2]
                {
                    let others = self.objects.records.iter_mut().take(slot_count);
                    for (other_index, other) in others.enumerate() {
                        if other_index == index || !other.active() {
                            continue;
                        }
                        let mut moved = *other;
                        if objects::chk_obj_slide(&record, &mut moved) {
                            *other = moved;
                        }
                    }
                    record.committed[0] = record.pos[0] as i16;
                    record.committed[2] = record.pos[2] as i16;
                }
            }
            self.objects.records[index] = record;
            // 6. the object-side room-action probe (mask 4). The original's
            // `update_player_position` clears the passed entity's zone bit at
            // the top of the pass; here the passed entity is the object record,
            // not the player.
            // An RE2 room's objects run theirs in `Sce_at`'s order
            // ([`GameState::interact`]).
            if !self.is_re2_room {
                self.objects.records[index].zone_flags &= !0x20;
                self.probe_actions(player.pos, player.angle, 4, record.pos, false);
            }
        }

        // The enemy loops of the original are no-ops here: no enemy slot is
        // ever active, so the entity-slot pass and the enemy destination veto
        // never run.
        self.object_push = push_started;
        self.flags[5].apply(MSF_OBJECT_PUSH, if push_started { 0 } else { 1 });
        if !push_started && was_pushing {
            // The push just ended; the push behaviour watches the bit drop to
            // run its release state, and the original returns the message flag.
            self.message_flags |= 0x0040;
        }
        // The object pass resolves the LIVE player entity; this port keeps the
        // authoritative copy in `player`, so mirror the resolved position back
        // before the next frame's `sync_player` reads it.
        self.sync_entity_from_player(player);
        player.object_push = push_started;
    }

    /// The object's own floor probe, the original's `check_room_collision_two_point`:
    /// both declared body endpoints are rotated by the object's yaw (the live
    /// rotation) and by its mirror angle (`rotation_rollback[1]`), resolved
    /// against the room with shapes 4 and 5 skipped, and the object is reported
    /// blocked only when the accumulated `(flags & 0x300) >> 8` bits are
    /// nonzero. A shape push moves the object's live position along the way,
    /// exactly like the original's handlers. Flag bit `0x04` skips the probe
    /// (objects that cannot leave their footprint).
    fn object_floor_probe(
        &self,
        room: &RoomState,
        record: &mut crate::objects::ObjectRecord,
    ) -> bool {
        if record.flag & crate::objects::OBJECT_FLAG_SKIP_FLOOR_PROBE != 0 {
            return false;
        }
        let mut pos = record.pos;
        let (bits, push_z) = crate::player::object_two_point_probe(
            &room.collision,
            &mut pos,
            [
                i32::from(record.committed[0]),
                record.pos[1],
                i32::from(record.committed[2]),
            ],
            record.rotation[1] as u16,
            record.rotation_rollback[1] as u16,
            record.probe,
            i32::from(record.radius),
        );
        record.pos = pos;
        match push_z {
            Some(true) => record.flag |= crate::objects::OBJECT_FLAG_PUSH_Z,
            Some(false) => record.flag &= !crate::objects::OBJECT_FLAG_PUSH_Z,
            None => {}
        }
        bits != 0
    }

    /// `room_action_effect` (handler 0x0B): raise the effect-zone bit, which
    /// shifts every footstep sound column by -3, and on every other frame
    /// ripple the water under a moving player: a type-0x17 billboard on the
    /// player's matrix, at the next of six offsets round the feet, dropped to
    /// the surface at height 0 (`DAT_00d226e8`, never written).
    fn raise_effect_zone(&mut self) {
        const RIPPLE_X: [i32; 6] = [0, -346, -346, 0, 346, 346];
        const RIPPLE_Z: [i32; 6] = [-400, 346, -346, 346, 200, 346];
        self.flags[5].apply(MSF2_EFFECT_ZONE, 0);
        if self.player_move_speed > 0 && self.buffer_half != 0 {
            let index = usize::from(self.effect_zone_index) % RIPPLE_X.len();
            let pos = [
                RIPPLE_X[index],
                0i32.wrapping_sub(self.entities[0].pos[1]),
                RIPPLE_Z[index],
            ];
            let room = Rc::clone(&self.room_effects);
            let _slot =
                effects::create_attached(self, &room, 0x17, 8, effects::Attach::Player, pos, 0, 0);
            self.effect_zone_index = ((index + 1) % RIPPLE_X.len()) as u8;
        }
    }

    /// Run one room action handler by index, as `aot_on` and `give_item` do.
    ///
    /// Handler `0` and any unimplemented handler are inert. The ordinary item
    /// handler arms the item viewer ([`Self::arm_item_pickup`]), the document
    /// handler arms the filed screen ([`Self::arm_document`]), map items are
    /// awarded by [`Self::pick_up_map`], the door handler transitions, and the
    /// message handler shows its message.
    ///
    /// The desk handler (0x0E) runs the full lock/key/open/award flow through
    /// [`Self::check_desk`]; the effect-zone handler (0x0B) raises
    /// `MSF2_EFFECT_ZONE` and ripples the water under a moving player.
    pub fn run_room_action(&mut self, slot: u8, handler: u8) -> bool {
        let Some(action) = self.room_actions.get(usize::from(slot)).copied().flatten() else {
            return false;
        };
        match handler {
            HANDLER_DOOR => self.try_door(slot),
            HANDLER_DOOR_CHECK => {
                self.apply_door_check(slot, false);
                true
            }
            HANDLER_DOOR_CHECK_SIDE => {
                self.apply_door_check(slot, true);
                true
            }
            HANDLER_EFFECT_ZONE => {
                self.raise_effect_zone();
                true
            }
            HANDLER_INCLUDE_KEY if action.kind == RoomActionKind::Item => self.include_key(slot),
            HANDLER_ITEM if action.kind == RoomActionKind::Item => self.arm_item_pickup(slot),
            HANDLER_PICKUP_KEY if action.kind == RoomActionKind::Item => self.pick_up_map(slot),
            HANDLER_DOCUMENT if action.kind == RoomActionKind::Item => self.arm_document(slot),
            HANDLER_FLAG_BANK_SET => self.flag_bank_set(slot),
            HANDLER_DESK if action.kind == RoomActionKind::Desk => self.check_desk(slot),
            HANDLER_MESSAGE => {
                let id = action.param_word(0);
                self.show_message_word(id, action.param_word(1));
                self.record_interaction(slot, RoomActionKind::Message, Some(id));
                true
            }
            HANDLER_EVENT => self.start_room_event(slot),
            HANDLER_STAIRS_ZONE => self.fire_stairs_zone(slot),
            HANDLER_STAIRS_HEIGHT => self.fire_stairs_height(slot),
            HANDLER_ITEMBOX => {
                self.open_itembox(slot);
                self.record_interaction(slot, action.kind, None);
                true
            }
            HANDLER_TYPEWRITER => {
                self.record_interaction(slot, action.kind, None);
                true
            }
            _ => false,
        }
    }

    /// Start the event script named by a room-event action (handler 9).
    ///
    /// The action's first word is the requested event slot (`>= 8` means "any
    /// free slot") and its second word the event index, matching the original's
    /// `ScdEventEntry_Create(entry[2], entry[4])`.
    pub fn start_room_event(&mut self, slot: u8) -> bool {
        let Some(action) = self.room_actions.get(usize::from(slot)).copied().flatten() else {
            return false;
        };
        if action.handler != HANDLER_EVENT {
            return false;
        }
        let event_slot = action.params[2];
        let event = action.params[4];
        self.pending_event_requests.push(EventRequest::Start {
            slot: event_slot,
            event,
        });
        true
    }

    /// Pick up the ordinary item action in `slot`: add it to the inventory,
    /// record it and tear the model down.
    ///
    /// This is the original's `room_event_take_item`/`room_event_item_pickup`
    /// award body. It runs when the yes/no prompt is confirmed (the message
    /// post-action) or when the scripted got-item viewer closes; the room
    /// handler itself only arms the viewer ([`Self::arm_item_pickup`]). Maps
    /// take [`Self::pick_up_map`] and documents [`Self::take_document`]. The
    /// radio (0x4D) is not an inventory item: the original's take path raises
    /// scenario flag 0x7F and awards nothing, so it takes the flag-only branch
    /// here.
    pub fn pick_up(&mut self, slot: u8) -> bool {
        let Some(action) = self.room_actions.get(usize::from(slot)).copied().flatten() else {
            return false;
        };
        if action.kind != RoomActionKind::Item {
            return false;
        }
        self.award_item(slot, action)
    }

    /// The award body shared by [`Self::pick_up`] and the got-item viewer
    /// (`room_event_take_item` / `room_event_item_pickup`): add the action's
    /// item and tear its model down.
    fn award_item(&mut self, slot: u8, action: RoomAction) -> bool {
        let item = action.item_id();
        if item == ITEM_COMM_RADIO {
            // `room_event_take_item`'s radio arm raises the flag and returns
            // before the shared pickup body. The port awards immediately
            // rather than through the viewer/message chain, so it consumes the
            // action as that chain's teardown would: flag, model and
            // room-items bit, never an inventory slot.
            self.apply_flag(BANK_SCENARIO, SCENARIO_FLAG_HAS_RADIO, 0);
            self.tear_down_item(slot, action, true);
            return true;
        }
        // A pickup authored with quantity 0 (the cranks, the lighter, the
        // lockpick) is kept at 0, like the starting knife: the menu USE never
        // uses it up. Only a stacking item takes at least one.
        let quantity = if self.item_defs.get(item).merge {
            action.item_quantity().max(1)
        } else {
            action.item_quantity()
        };
        self.add_item(item, quantity);
        self.last_picked_item = Some(item);
        // BioCard 0x213 (`pickedItemId`) is what the scripts test with cmpb 19.
        self.state_bytes[usize::from(STATE_BYTE_PICKED_ITEM)] = item;
        self.state_bytes[usize::from(STATE_BYTE_PICKED_AOT)] = slot.saturating_add(1);
        self.item_events.push(item);
        // A document pickup raises its FILE-collected bit (bank 8,
        // `0x82 + (item - 0x5F)`) so the FILE tab lists it.
        if let Some(index) = file_index(item) {
            self.apply_flag(BANK_ROOM_FLAGS, ROOM_FLAG_FILE_BASE.wrapping_add(index), 0);
        }
        self.tear_down_item(slot, action, true);
        true
    }

    /// The shared model teardown of a pick-up (`room_event_item_pickup` and
    /// `pickup_key_event`): optionally free the record's sparkle slot, clear
    /// the model's drawn byte, clear the room-items "still here" bit and
    /// disarm the action.
    ///
    /// `release_sparkle` distinguishes the two original bodies: the ordinary
    /// award (`room_event_item_pickup`) frees the effect slot, while the map
    /// pick-up (`pickup_key_event`) only clears the model's byte 0 and lets
    /// the billboard expire on its own.
    fn tear_down_item(&mut self, slot: u8, action: RoomAction, release_sparkle: bool) {
        let model = usize::from(action.item_model());
        if release_sparkle {
            let sparkle = self.items.record(model).map_or(0, |record| record.sparkle);
            if sparkle != 0 {
                self.effects.release(usize::from(sparkle));
            }
        }
        if let Some(record) = self.items.record_mut(model) {
            if release_sparkle {
                record.sparkle = 0;
            }
            record.flag = 0;
        }
        // Remember the pickup in the room-items flag bank so the item does not
        // come back when the room is re-entered.
        self.mark_item_taken(action.room_items_flag);
        // The original zeroes only the entry's handler byte: the zone stays,
        // so a script can re-arm the slot (room 106 turns the ribbon's zone
        // into its typewriter once the ribbon is taken).
        if let Some(entry) = self.room_actions[usize::from(slot)].as_mut() {
            entry.handler = 0;
            entry.sce = 0;
            entry.kind = RoomActionKind::from_sce(0);
        }
        self.doors[usize::from(slot)] = None;
    }

    /// Pick up a map action (`pickup_key_event`, handler 0x0F): tear the model
    /// down, raise the map's owned bit in the room-flags bank
    /// (`0x7C + item - 0x4E`) and record the picked id. Maps never enter the
    /// inventory, and the original's map path leaves the effect pool alone, so
    /// no sparkle is freed here.
    pub fn pick_up_map(&mut self, slot: u8) -> bool {
        let Some(action) = self.room_actions.get(usize::from(slot)).copied().flatten() else {
            return false;
        };
        if action.kind != RoomActionKind::Item {
            return false;
        }
        let item = action.item_id();
        if (ITEM_MAP_FIRST..=ITEM_MAP_LAST).contains(&item) {
            self.apply_flag(
                BANK_ROOM_FLAGS,
                ROOM_FLAG_MAP_BASE.wrapping_add(item - ITEM_MAP_FIRST),
                0,
            );
        }
        self.last_picked_item = Some(item);
        self.state_bytes[usize::from(STATE_BYTE_PICKED_ITEM)] = item;
        self.state_bytes[usize::from(STATE_BYTE_PICKED_AOT)] = slot.saturating_add(1);
        self.tear_down_item(slot, action, false);
        true
    }

    /// `include_key` (handler 3): show the key prompt unless the equipped item
    /// already is the key the action needs. The prompt arms the action so its
    /// post-action pickup runs.
    pub fn include_key(&mut self, slot: u8) -> bool {
        let Some(action) = self.room_actions.get(usize::from(slot)).copied().flatten() else {
            return false;
        };
        if action.kind != RoomActionKind::Item || self.equipped == Some(action.item_id()) {
            return false;
        }
        self.show_message_for_action(slot, MESSAGE_INCLUDE_KEY, 0xFF);
        self.record_interaction(
            slot,
            RoomActionKind::Item,
            Some(u16::from(MESSAGE_INCLUDE_KEY)),
        );
        true
    }

    /// `flag_bank_set` (handler 7): set or clear one bit of the selected flag
    /// bank. The action's three words are the bank, the bit selector and a
    /// nonzero sets / zero clears flag. Both words are 16-bit in the original:
    /// the bank switch reads a word (anything past 9 falls to the item-use
    /// bank) and the selector's dword offset is `(sel >> 3) & !3`, so a
    /// selector past the first 255 bits is not truncated. Banks 5 and 6 reach
    /// only their first dword, so only the selector's low five bits apply.
    pub fn flag_bank_set(&mut self, slot: u8) -> bool {
        let Some(action) = self.room_actions.get(usize::from(slot)).copied().flatten() else {
            return false;
        };
        let bank = if action.param_word(0) <= u16::from(BANK_ITEM_USE) {
            action.param_word(0) as u8
        } else {
            BANK_ITEM_USE
        };
        let sel = if bank == 5 || bank == 6 {
            action.param_word(1) & 0x1F
        } else {
            action.param_word(1)
        };
        let mode = if action.param_word(2) != 0 { 0 } else { 1 };
        // Bank 6 shares the SCD bit handlers' dword view of the message words.
        if bank == 6
            && let Ok(sel) = u8::try_from(sel)
            && let Some((main_word, mask)) = message_bank_selector(sel)
        {
            let word = if main_word {
                &mut self.message_flags
            } else {
                &mut self.short_message_flags
            };
            match mode {
                0 => *word |= mask,
                1 => *word &= !mask,
                _ => return false,
            }
            return true;
        }
        self.flags
            .get_mut(usize::from(bank))
            .is_some_and(|flags| flags.apply_wide(sel, mode))
    }

    /// Run the door in `slot`, with the original's full interaction flow:
    /// character restriction, lock flag, required key (with the lockpick
    /// substituting for the sword key, see `has_lockpick`) and the
    /// special `0xFE`/`0xFF` keys.
    ///
    /// A key turn only raises the lock flag and plays the message; the door
    /// transitions on the next probe, exactly as in the original. The key is
    /// consumed logically (`g_eventItemUsedFlag` + the selected item) but the
    /// physical removal waits for the prompt's dismissal via
    /// [`Self::check_event_item_usage`]. RE1's locked/key-turn bank-2 cues
    /// are queued in [`GameState::sfx_requests`]; the port has no bank
    /// mapping for them yet, so the engine drains and drops them. An RE2 door
    /// goes to `try_re2_door`, which queues its room-bank sounds in
    /// `re2.sounds`. Returns whether a room transition was requested.
    pub fn try_door(&mut self, slot: u8) -> bool {
        let Some(door) = self.doors.get(usize::from(slot)).copied().flatten() else {
            return false;
        };
        if door.re2.is_some() {
            // The door a tick's walk queued first is the one taken; a later
            // area on the same tick doesn't replace it.
            if self.transition.is_some() {
                return false;
            }
            return self.try_re2_door(&door);
        }
        let lock = self.door_lock(door.lock);
        // `door_try_enter` (0x0041b41a): lock bit 0x40 bars the door to the
        // player entity id 3, Rebecca during one of her turns in Chris's game
        // (`enter_room` switches the id to the model byte). The scripts rely
        // on it: 408's door back into 40C carries the bit, so Rebecca cannot
        // walk back into the Plant 42 fight while Chris is held there.
        if lock.refuses_rebecca && self.entities[0].id & 3 == 3 {
            self.show_message(MESSAGE_WRONG_CHARACTER, 0xFF);
            return false;
        }
        // Unlocked outright, or its lock flag is already raised.
        if !lock.locked || self.flag_test(BANK_LOCKS, lock.flag, false) {
            return self.begin_transition(&door);
        }
        let need = door.key;
        if need == 0xFE {
            // Opens from the far side: show the message, then raise the flag so
            // the next probe walks through.
            self.sfx_requests.push(DOOR_CUE_OTHER_SIDE);
            self.show_message(MESSAGE_OTHER_SIDE, 0xFF);
            self.apply_flag(BANK_LOCKS, lock.flag, 0);
            return false;
        }
        if need == 0xFF {
            self.sfx_requests.push(DOOR_CUE_LOCKED);
            self.show_message(MESSAGE_LOCKED_KEY, 0xFF);
            return false;
        }
        let is_jill = self.id.player_flag & 1 == 1;
        let authentic = self.player_options.authentic;
        let sword = need == ITEM_SWORD_KEY;
        let turned = if sword && (is_jill || !authentic) && self.has_lockpick() {
            // Jill substitutes her lockpick for the sword key once she has
            // picked it up. Outside authentic mode Chris may too.
            ITEM_LOCK_PICK
        } else if sword && is_jill && (authentic || !self.has_item(need)) {
            // Jill without a lockpick; outside authentic mode she may still
            // turn a held sword key (the branch below).
            self.sfx_requests.push(DOOR_CUE_LOCKED);
            self.show_message(MESSAGE_NO_LOCKPICK, 0xFF);
            return false;
        } else if !self.has_item(need) {
            // "It's locked": keyed message indexed from the sword key.
            self.sfx_requests.push(DOOR_CUE_LOCKED);
            let index = need.wrapping_sub(ITEM_SWORD_KEY).min(10);
            self.show_message(LOCKED_MESSAGE.saturating_add(index), 0xFF);
            return false;
        } else {
            need
        };
        // The turn arms the deferred removal: the item stays in the inventory
        // until the prompt dismisses (`check_event_item_usage`).
        self.event_item_used = true;
        self.selected_item = Some(turned);
        self.state_bytes[usize::from(STATE_BYTE_SELECTED_ITEM)] = turned;
        let origin = self.origin();
        let cue = if origin.stage == LABORATORY_STAGE && origin.room == ROOM_LAB_B3_PASSAGE {
            // The lab B3 passage plays the two mechanism sounds then this cue.
            self.sfx_requests.push(DOOR_CUE_LAB_B3_A);
            self.sfx_requests.push(DOOR_CUE_LAB_B3_B);
            DOOR_CUE_LAB_B3_C
        } else {
            DOOR_CUE_KEY_TURN
        };
        self.sfx_requests.push(cue);
        self.show_message(MESSAGE_KEY_TURN, 0xFF);
        self.apply_flag(BANK_LOCKS, lock.flag, 0);
        false
    }

    /// `check_event_item_usage` (0x0041c490): consume the key a door or desk
    /// turn armed once its key-turn prompt has been dismissed.
    ///
    /// The original runs this every frame and tests the menu-choice byte's high
    /// bit; the port calls it from [`Self::update_message`] after the window
    /// settles, so the key survives while the prompt is up and leaves the
    /// inventory the moment it closes. Returns whether an item was consumed.
    pub fn check_event_item_usage(&mut self) -> bool {
        if !self.event_item_used || self.message.menu_choice_id() & 0x80 != 0 {
            return false;
        }
        self.use_selected_item();
        self.event_item_used = false;
        true
    }

    /// Decode a door record's destination byte relative to the room the record
    /// was read in.
    ///
    /// Values below `0x20` name a room in `from`'s stage; higher values also
    /// change stage as `(dest >> 5) - 1`. A door into a mansion room leads to
    /// its second visit exactly while [`SCENARIO_FLAG_MANSION2`] is set: the
    /// flag is the visit. The original's door data can also name the second
    /// visit's stages 6 and 7 (`0xC0`, `0xE0`); they read as stages 1 and 2.
    /// `0xFF` names no room.
    pub fn door_destination(&self, from: RoomId, dest: u8) -> Option<RoomId> {
        if dest == 0xFF {
            return None;
        }
        let mansion2 = self.flag_test(BANK_SCENARIO, SCENARIO_FLAG_MANSION2, false);
        let target = if dest < 0x20 {
            RoomId {
                stage: from.stage,
                room: dest,
                player_flag: from.player_flag,
                mansion2: false,
            }
        } else {
            let row = usize::from((dest >> 5) - 1);
            RoomId {
                player_flag: from.player_flag,
                ..RoomId::from_table_row(row, dest & 0x1F)
            }
        };
        // A generated stage's room keeps the visit when its own origin has
        // one; an original stage's always does.
        Some(self.origins.with_visit(target, mansion2))
    }

    /// Where `door`, armed in room `from`, leads: its [`Door::target`] when
    /// the room's `<doors>` gives one, else where its target byte points
    /// ([`GameState::door_destination`]). `None` for a door that leads
    /// nowhere.
    pub fn door_leads_to(&self, from: RoomId, door: &Door) -> Option<RoomId> {
        match door.target {
            Some(target) => {
                let mansion2 = self.flag_test(BANK_SCENARIO, SCENARIO_FLAG_MANSION2, false);
                Some(self.origins.with_visit(
                    RoomId {
                        player_flag: from.player_flag,
                        mansion2: false,
                        ..target
                    },
                    mansion2,
                ))
            }
            None => self.door_destination(from, door.next_room),
        }
    }

    /// The target the current room's `<doors>` gives a door armed in AOT
    /// `slot` with target byte `next_room`: the entry naming that byte, else
    /// the slot's entry for any byte.
    pub fn door_target_of(&self, slot: u8, next_room: u8) -> Option<RoomId> {
        let targets = self.door_targets.iter().filter(|door| door.aot == slot);
        targets
            .clone()
            .find(|door| door.next == Some(next_room))
            .or_else(|| targets.clone().find(|door| door.next.is_none()))
            .map(|door| door.target)
    }

    /// The current room as its origin plays it ([`RoomOrigins::of`]): the
    /// id that engine behaviour keyed to an original room (its quirks,
    /// music, sounds and tables) reads. The room's own id for a room
    /// without an origin.
    ///
    /// [`RoomOrigins::of`]: crate::state::RoomOrigins::of
    pub fn origin(&self) -> RoomId {
        self.origins.of(self.id)
    }

    /// The player-keyed sound banks a `Play3DSnd` cue resolves through: the
    /// character table and the loaded weapon bank.
    pub fn player_banks(&self) -> crate::sfx::PlayerBanks {
        crate::sfx::PlayerBanks {
            character: self.id.player_flag,
            weapon: self.weapon_bank,
        }
    }

    /// Arm the transition described by `door`, decoding the destination's
    /// stage change when the room byte is `>= 0x20`.
    ///
    /// Camera-only doors (record byte `+0x0B` bit `0x80`) keep the current room
    /// as the target: the transition re-aims the camera without a reload.
    /// The file stage of a door's `scd_var_stage`: `Set_door` keeps it as
    /// the script names it, and under Extreme Battle `Set_room` adds
    /// `DWORD_0098E798`'s 9 for the letter stage.
    /// `Game_loop`'s door branch under Extreme Battle (`0x4BF810`, `Game`
    /// 1): the bomb byte at 0xFF raises `fg_zapping`'s 63, and with that
    /// flag up `Set_door` runs `Ex_door` in place of the door. `raise` on
    /// the door's first frame, where the original makes the write.
    pub(crate) fn re2_ex_door(&mut self, raise: bool) -> bool {
        use crate::scd2::host::{EX_DOOR_FLAG, FG_SYSTEM_EXTREME, ZAPPING_BANK};
        if !self.re2.flag(0, FG_SYSTEM_EXTREME) {
            return false;
        }
        let full = self.re2_ex_bombs() == 0xFF;
        if raise && full {
            self.re2.set_flag(ZAPPING_BANK, EX_DOOR_FLAG, 1);
        }
        full || self.re2.flag(ZAPPING_BANK, EX_DOOR_FLAG)
    }

    /// Extreme Battle's bomb byte: `fg_item`'s flags 248 to 255
    /// (`DWORD_0098EBD0`'s low byte).
    pub(crate) fn re2_ex_bombs(&self) -> u8 {
        let bank = usize::from(crate::scd2::host::EX_PLACEMENT_BANK);
        self.re2.banks[bank][7] as u8
    }

    /// `Door_snd_trans` (`0x4507E0`), which `Set_door` calls first under
    /// Extreme Battle: once seven of the bomb places' flags are up (the
    /// four empty places and three bombs taken), it raises `fg_common`'s
    /// 0xFC and gives the rooms of stages A to C the last bomb's music
    /// (`Snd_bgm_tbl_set` with 0xFF34), all but rooms A00 to A04, A06,
    /// A0F, B08, B17, B18, C05 and C06.
    pub(crate) fn re2_door_snd_trans(&mut self) {
        use crate::scd2::host::{COMMON_BANK, EX_LAST_BOMB_FLAG, FG_SYSTEM_EXTREME};
        const MUSIC: u16 = 0xFF34;
        if !self.re2.flag(0, FG_SYSTEM_EXTREME)
            || self.re2.flag(COMMON_BANK, EX_LAST_BOMB_FLAG)
            || self.re2_ex_bombs().count_ones() < 7
        {
            return;
        }
        self.re2.set_flag(COMMON_BANK, EX_LAST_BOMB_FLAG, 1);
        let rooms: [(u8, std::ops::RangeInclusive<u8>, &[u8]); 4] = [
            (1, 5..=5, &[]),
            (1, 7..=0x17, &[0x0F]),
            (2, 0..=0x1B, &[0x08, 0x17, 0x18]),
            (3, 0..=0x0B, &[0x05, 0x06]),
        ];
        for (stage, range, but) in rooms {
            for room in range.filter(|room| !but.contains(room)) {
                self.re2.bgm.set(room, stage, MUSIC, 0);
            }
        }
    }

    pub(crate) fn re2_door_stage(&self, stage: u8) -> u8 {
        if self.re2.flag(0, crate::scd2::host::FG_SYSTEM_EXTREME) {
            stage + RE2_EXTREME_STAGES
        } else {
            stage
        }
    }

    fn begin_transition(&mut self, door: &Door) -> bool {
        let camera_only = door.camera & 0x80 != 0;
        let target = if let Some(re2) = door.re2 {
            RoomId {
                stage: self.re2_door_stage(re2.stage),
                room: re2.room,
                ..self.id
            }
        } else if camera_only {
            self.id
        } else {
            let Some(target) = self.door_leads_to(self.id, door) else {
                return false;
            };
            target
        };
        // RE 2's `Sce_Door` only sets `Game` to 1: its tick runs on to the end.
        self.door_yield = door.re2.is_none().then(|| DoorYield {
            entities: self.entities.clone(),
            rand_state: self.rand_state,
            rand_seed: self.rand_seed,
        });
        self.transition = Some(RoomTransition {
            target,
            pos: door.next_pos,
            angle: door.facing(),
        });
        self.transition_door = Some(*door);
        self.re2.door_stops_lowered = 0;
        // The original's `door_begin_transition` zeroes `g_message_flags`, so
        // the rest of the frame runs with the player machine gated off: a
        // door the scripts open (`cmd_room_action`) stops the player's update
        // on the frame it fires. The room load restores the word.
        self.message_flags = 0;
        // A stairwell or ladder door runs the climb behaviour: the original's
        // `player_door_open_sequence` owns the player's Y while the collision
        // pass is suspended. The climb faces the doorway and is torn down
        // when the destination loads. The original's door handler raises no
        // zone flag here, so none is latched.
        if door.re2.is_none() && crate::door::is_stair_type(door.door_type) {
            let target_x = i32::from(door.zone[0]) + i32::from(door.zone[2]) / 2;
            let target_z = i32::from(door.zone[1]) + i32::from(door.zone[3]) / 2;
            self.stair_entry = Some(StairEntryState {
                slot: door.slot,
                ladder: crate::door::is_ladder_type(door.door_type),
                base_x: target_x as u16,
                base_z: target_z as u16,
                target_x,
                target_z,
            });
            self.stair_climb = true;
        }
        true
    }

    /// `Sce_Door` (`0x4E9460`): nothing while `pOn_om` holds an object; else
    /// an open door starts the transition. A
    /// locked one (bit `0x80` of its lock byte, unlocked by its bit in
    /// `door_locks`) shows its message and plays its sound; a key turn or
    /// an unlock raises the bit, and the door opens on a later press.
    #[cfg(test)]
    pub(crate) fn try_re2_door_for_test(&mut self, door: &Door) -> bool {
        self.try_re2_door(door)
    }

    fn try_re2_door(&mut self, door: &Door) -> bool {
        use crate::scd2::host::{
            DOOR_LOCKED_OTHER_SIDE, DOOR_UNLOCKED, DOOR_USED_KEY, KEY_LOCKED, KEY_UNLOCK,
            door_locked_message, door_message,
        };
        use door2::{DOOR_PARTNER, SOUND_DOOR_LOCKED, SOUND_KEY_USED, SOUND_UNLOCKED};
        // Nothing while the player climbs onto or stands on an object.
        if self.re2.player.on_object.is_some() {
            return false;
        }
        if self.re2_partner_blocks_door() {
            self.show_re2_door_message(door_message(DOOR_PARTNER));
            return false;
        }
        let bit = door.lock & 0x3F;
        let word = usize::from(bit >> 5) & 1;
        let mask = 0x8000_0000 >> (bit & 31);
        if door.lock & 0x80 == 0 || self.re2.door_locks[word] & mask != 0 {
            if self.re2.areas_stopped {
                // `Game` 1 under the status open's `fg_status & 0x8000`:
                // `Game_loop` takes the status path, not `Set_door`.
                self.re2.stopped_door = true;
                return false;
            }
            return self.begin_transition(door);
        }
        // `sce_door`: a locked door opens on a later press once this one has
        // unlocked it.
        // The sound and message orders are the original's: a refused
        // `Mess_set` (a message already up) still plays the sound.
        match door.key {
            KEY_UNLOCK => {
                self.show_re2_door_message(door_message(DOOR_UNLOCKED));
                self.push_re2_sound(SOUND_UNLOCKED);
            }
            KEY_LOCKED => {
                self.push_re2_sound(SOUND_DOOR_LOCKED);
                self.show_re2_door_message(door_message(DOOR_LOCKED_OTHER_SIDE));
                return false;
            }
            key => {
                let Some(slot) = self.re2_key_slot(key) else {
                    self.push_re2_sound(SOUND_DOOR_LOCKED);
                    self.show_re2_door_message(door_locked_message(key));
                    return false;
                };
                // The message's `{string 0}` (`0x98504F`).
                self.state_bytes[usize::from(STATE_BYTE_SELECTED_ITEM)] = key;
                self.show_re2_door_message(door_message(DOOR_USED_KEY));
                self.push_re2_sound(SOUND_KEY_USED);
                self.re2_key_lost = Some(door2::KeyLost {
                    slot: slot as u8,
                    first: true,
                });
            }
        }
        self.re2.door_locks[word] |= mask;
        false
    }

    /// Fire an RE2 interaction area (`Sce_at_jump_tbl`). The kinds with no
    /// game side yet (slopes) only record their hit, which the probe already
    /// did; so does `Sce_Normal` (kind 3, `0x4E97C0`), whose handler only
    /// returns. Water (kind 7) sets the player's `Water`.
    pub fn fire_re2_area(&mut self, action: RoomAction) {
        let slot = action.slot;
        // Of the handlers, only `Sce_Event` (`0x4E9800`) tests the
        // scheduler's stop (`fg_stop & 0x2000000`), which is up on a door's
        // hand-back tick too: an area someone or something arrives in starts
        // its event from the next tick's pass. An open door only sets `Game`
        // to 1 ([`Re2State::stopped_door`]); the rest test nothing.
        if self.re2.events_stopped() && action.sce == crate::scd2::host::SCE_EVENT {
            return;
        }
        if action.sce == crate::scd2::host::SCE_WINDOWS {
            // `Sce_Windows`: game mode 7 from the next tick, with its first
            // byte plus its third shifted by 4 (room 200: mode 0, cut 15).
            self.re2_computer_request = Some(
                action.params[2]
                    .wrapping_mul(16)
                    .wrapping_add(action.params[0]),
            );
            return;
        }
        if action.sce == crate::scd2::host::SCE_FLAG_CHANGE {
            use crate::scd2::host::{STATUS_BANK, STATUS_VIEW_HELD};
            // `Sce_Flg_chg`: the words bank, flag and whether to set it, on
            // `Flg_addr`'s banks as `set` has them.
            let word = |index: usize| {
                u16::from_le_bytes([action.params[index * 2], action.params[index * 2 + 1]])
            };
            let (bank, flag, op) = (word(0) as u8, word(1) as u8, u8::from(word(2) != 0));
            // Room 704's last boss: the whole car clears `fg_status`'s `0x80`
            // after `Player_move`, so an aim holds no view there. The last of
            // a tick's areas decides, as `Swap_Cbuff` reads the word after.
            if (bank, flag) == (STATUS_BANK, STATUS_VIEW_HELD) {
                self.re2.player.view_released = op == 0;
            }
            self.re2.set_flag(bank, flag, op);
            return;
        }
        if action.sce == crate::scd2::host::SCE_STATUS {
            // `Sce_Status` (`0x4E9C80`): `Game` 1 and `fg_status`'s `0x8000`
            // with the box byte (`0x691F70`) 0, so `Game_loop` opens the
            // status screen on the next tick, as it does for START (room
            // 108's event 7 ends with one, after the water tank).
            self.re2_status_request = true;
            return;
        }
        if action.sce == crate::scd2::host::SCE_HIKIDASHI {
            self.sce_hikidashi(action);
            return;
        }
        if action.sce == crate::scd2::host::SCE_WATER {
            // `Sce_Water`: the area's first word is the water's level.
            self.re2.player.water = i16::from_le_bytes([action.params[0], action.params[1]]);
            return;
        }
        if action.sce == crate::scd2::host::SCE_DAMAGE {
            // A four-point area's first corners stand where the box would be.
            let zone = self.re2.gates[usize::from(slot)]
                .quad
                .map_or(action.zone, |quad| {
                    [quad[0][0], quad[0][1], quad[1][0], quad[1][1]]
                });
            let damage = i16::from_le_bytes([action.params[2], action.params[3]]);
            self.re2
                .pending_damage
                .push((zone, action.params[0], damage));
            return;
        }
        match action.kind {
            RoomActionKind::Door => {
                self.try_door(slot);
            }
            RoomActionKind::Item => self.pick_up_re2_item(action),
            RoomActionKind::Message => {
                // `Sce_Message` (`0x4E97D0`): `Mess_set` with the area's
                // third word as `Stop_data`'s top half.
                let up = self.message.menu_choice_id() & 0x80 != 0;
                self.show_re2_message(action.params[0]);
                if !up && self.message.active {
                    let stop = u16::from_le_bytes([action.params[4], action.params[5]]);
                    self.set_re2_message_stop(stop);
                }
            }
            RoomActionKind::Event => {
                // `Sce_event`: `[task (u16), pad, event]`.
                let event = (action.params[0], action.params[3]);
                self.re2.pending_events.push(event);
            }
            RoomActionKind::ItemBox => {
                // `Sce_Itembox`: the area's first parameter is the box's
                // object.
                self.open_re2_box_entrance(action.params[0]);
                self.record_interaction(slot, action.kind, None);
            }
            RoomActionKind::Typewriter => {
                // `Sce_Save`, whose first parameter is the save place. It runs
                // where `Sce_at` does, after `Player_move` (`GameState::sce_save`).
                self.re2_save_fired = Some(action.params[0]);
                self.record_interaction(slot, action.kind, None);
            }
            _ => {}
        }
    }

    /// `Sce_Item` (`0x4E96C0`): open the get-item window, which holds the
    /// world from the next tick. An item whose action has bit 0 is picked
    /// up crouching instead: the player's routine goes to 1, 6, 0, and
    /// `pl_mv06` opens the window when the crouch ends
    /// ([`Self::tick_re2_crouch`]). First it rewrites the area's count for
    /// the difficulty ([`crate::scd2::host::sce_item_count`]), in the room's
    /// area itself, so the change stays until the room's script sets the
    /// area again.
    fn pick_up_re2_item(&mut self, mut action: RoomAction) {
        if self.message.active || self.re2_item_get.is_some() || self.re2_crouch_item.is_some() {
            return;
        }
        action.params[1] = crate::scd2::host::sce_item_count(
            action.params[0],
            action.params[1],
            self.re2.difficulty(),
        );
        if let Some(entry) = self.room_actions[usize::from(action.slot)].as_mut() {
            entry.params[1] = action.params[1];
        }
        if action.params[4] & 1 != 0 {
            self.re2_crouch_item = Some(action);
            self.re2_crouch_start = true;
            return;
        }
        self.open_re2_item_get(action);
    }

    /// The oracle's `remove_enemies`, run where its stop in `Pad_set` falls:
    /// every enemy slot's `be_flg` bit 0 cleared but for the kept ones.
    pub fn apply_re2_no_enemies(&mut self) {
        let Some(switch) = self.re2_no_enemies.as_ref() else {
            return;
        };
        if switch.room.is_some_and(|room| room != self.id.room) {
            return;
        }
        let room = u16::from(self.id.stage) << 8 | u16::from(self.id.room);
        // `enemy_work`'s slots only: the partner (`splayer_work`) runs on.
        let enemies = self
            .re2
            .characters
            .0
            .iter_mut()
            .take(crate::scd2::host::SPLAYER_SLOT);
        for (slot, character) in enemies.enumerate() {
            if let Some(character) = character.as_deref_mut()
                && !switch.keep.iter().any(|&(kept, kept_slot)| {
                    kept_slot == slot && kept.is_none_or(|kept| kept == room)
                })
            {
                character.be_flg &= !1;
            }
        }
    }

    /// After `Player_move`: start the crouch `Sce_Item` chose, or, at
    /// `pl_mv06`'s sub 2 (`0x4DB035`), open the get-item window for its item.
    /// A crouch that something else ended (a hit, a script) drops its item.
    pub fn tick_re2_crouch(&mut self) {
        if std::mem::take(&mut self.re2_crouch_start) {
            let routine = &mut self.re2.player.routine;
            routine[1] = crate::player2::MOVE_ITEM;
            routine[2] = 0;
        } else if std::mem::take(&mut self.re2.player.item_window) {
            if let Some(action) = self.re2_crouch_item.take() {
                self.open_re2_item_get(action);
            }
        } else if !crate::player2::crouching(&self.re2.player) {
            self.re2_crouch_item = None;
        }
    }

    fn open_re2_item_get(&mut self, action: RoomAction) {
        // `Sce_Item` (`0x4E96C0`) names the area's item to the message
        // window (`Mess_item`, `0x98504F`), a file's id among them: message
        // 10's name is the file's.
        self.state_bytes[usize::from(STATE_BYTE_SELECTED_ITEM)] = action.params[0];
        self.re2_item_get = Some(Re2ItemGet {
            action,
            phase: Re2ItemGetPhase::Open,
            ticks: 0,
            fly: item_get2::Fly::default(),
            slot: None,
            file: None,
        });
    }

    /// `fg_status`'s `0x8000` for the get-item window: up from `Sce_Item`'s
    /// open to the close's ninth tick, the one before the player is handed
    /// back (`item_gvirus_60c`: the cancel cue on 3001, the bit down on
    /// 3010).
    pub fn re2_item_get_status(&self) -> bool {
        self.re2_item_get.is_some_and(|get| {
            get.phase != Re2ItemGetPhase::Close || get.ticks < ITEM_GET_CLOSE_TICKS - 1
        })
    }

    /// `fg_status`'s `0x8000` as a script reads it: a status task's screen
    /// is asked for or up. `Sce_Item`, `Sce_Status` and `Sce_84` raise it
    /// in the script's own pass, and the item box as its lid hands over.
    /// The bank doesn't hold it.
    pub fn re2_status_task_up(&self) -> bool {
        self.re2_status_task_owned() || self.re2_status_raised
    }

    /// The bit as a status task's own: asked for by `Sce_Item`, `Sce_Status`
    /// or `Sce_84`, or up with its screen. Not a script's own write of it
    /// ([`Self::re2_status_raised`]), and not the map key's press before
    /// `Game_loop` has tested it, after the scripts
    /// ([`Self::re2_status_start`] is still up).
    pub fn re2_status_task_owned(&self) -> bool {
        self.re2_item_get_status()
            || self.re2_status_request
            || self.re2_script_map.is_some()
            || (self.re2_key_map.is_some() && !self.re2_status_start)
            || self.re2_items.is_some()
            || self.re2_box_open
            || self.re2_box.is_some()
    }

    /// A room's tick with no session over it (a capture, a simulation) opens
    /// no status screen: a script's raised bit that `Game_loop` took is
    /// dropped, with the message word the request masked put back.
    pub fn drop_re2_scripted_status(&mut self) {
        if let Some(message_flags) = self.re2_status_scripted.take() {
            self.message_flags = message_flags;
        }
    }

    /// `Status`'s start (`0x501BD0`), whichever screen the task shows: the
    /// Side Pack's item flag gives the inventory its ten slots, and Leon
    /// has his lighter back once the G-Virus is gone (scenario flag 0xA2,
    /// room 611's), with the slot's count as it was, the weapon put down for
    /// a Valve Handle is taken up and the slots' first gap closes. The work block starts
    /// over: the cursors the last screen left are gone on this tick, the one
    /// before the screen's first.
    pub(crate) fn start_re2_status_task(&mut self) {
        use crate::scd2::host::{ITEM_BANK, SCENARIO_BANK, STATUS_BANK, STATUS_PLAYER};
        const SIDE_PACK_FLAG: u8 = 0x3F;
        const GVIRUS_GONE_FLAG: u8 = 0xA2;
        const LIGHTER: u8 = 0x2F;
        self.re2_status_work.start();
        if self.re2.flag(ITEM_BANK, SIDE_PACK_FLAG) {
            self.re2.inventory_size = 10;
            // An open page's slots are the inventory's, padded: the new
            // ones are the page's too, the item box's among them.
            if self.re2_items.is_some() || self.re2_box.is_some() {
                let capacity = self.inventory_capacity().max(self.inventory.len());
                self.inventory.resize(capacity, InventoryItem::default());
            }
        }
        let leon = !self.re2.flag(STATUS_BANK, STATUS_PLAYER);
        if leon && self.re2.flag(SCENARIO_BANK, GVIRUS_GONE_FLAG) {
            self.re2.personal_item[0] = LIGHTER;
        }
        self.re2.status_cut = self.re2.scd_var_cut();
        // The equipment `St_exit` put down after a used Valve Handle comes
        // back.
        if let Some((item, slot)) = self.re2.equip_stash.take() {
            self.set_equipped(item);
            self.equipped_slot = slot;
        }
        // `Sort_item` (`0x502690`), at the start's end: the slots after the
        // first empty one move up one and the last is cleared. Only a start
        // that leaves a gap (EASY's bullets in slot 3) shows it.
        let size = self.inventory.len();
        self.sort_re2_items();
        self.inventory.resize(size, InventoryItem::default());
    }

    /// Whether a pick-up that has asked for the get-item window still waits
    /// to have it: `Game_loop`'s game mode 1 goes on only when no message is
    /// up and `Fade_status(0)` says the last fade is `over`, and until then
    /// the room plays on. Room 604's sparks flash the screen with fade 0.
    pub fn re2_item_get_waits(&self, over: bool) -> bool {
        self.re2_item_get.is_some_and(|get| {
            get.phase == Re2ItemGetPhase::Open && get.ticks == 0 && (!over || self.message.active)
        })
    }

    /// Whether the get-item window's next tick is still a `Game_loop` frame
    /// under `fg_stop` (`Cut_check`, the enemies' `Root_ck`, `Esp_move`): the
    /// three while game mode 1 starts the fade and mode 2 waits for it
    /// (`0x4BFB36`), and the last, where mode 3 hands the player back and
    /// mode 5 starts. The value is `fg_stop`'s `0x10000000`: the opening
    /// fade's frames are under `0xFF000000`, so only the effects that carry
    /// on move, and the close's last is under `0xEF000000`, which moves them
    /// all.
    pub fn re2_item_get_effects_frame(&self) -> Option<bool> {
        self.re2_item_get.and_then(|get| {
            let tick = get.ticks.saturating_add(1);
            match get.phase {
                Re2ItemGetPhase::Open if tick <= ITEM_GET_FADE_TICKS => Some(true),
                Re2ItemGetPhase::Close if tick == ITEM_GET_CLOSE_TICKS => Some(false),
                _ => None,
            }
        })
    }

    /// One tick of the get-item window, before its message's. Returns the
    /// cue it plays: the cancel cue when the "taken" or "full" message has
    /// closed or a no has counted out (sub 0, `0x4FD701`).
    pub fn tick_re2_item_get(&mut self, input: status2::Input) -> Vec<status2::Sound> {
        use crate::scd2::host::{MESSAGE_FILED, MESSAGE_TAKE, file_of_item};
        let Some(mut get) = self.re2_item_get.take() else {
            return Vec::new();
        };
        let mut cues = Vec::new();
        get.ticks = get.ticks.saturating_add(1);
        // The window is the status task's, so its close ends in `St_exit`
        // too: `Cut_no` comes back and this tick's `Swap_Cbuff` loads the
        // room's view again (`BYTE_0098f07b`, `Movie_set(2)`).
        if get.phase == Re2ItemGetPhase::Close && get.ticks == ITEM_GET_UNCUT_TICK {
            self.re2.bg_load = true;
            self.fit_re2_magazine();
        }
        // `Status`'s Konami code, on the ticks its task runs the window.
        let task = match get.phase {
            Re2ItemGetPhase::Open => get.ticks >= ITEM_GET_CUT_TICK,
            Re2ItemGetPhase::Close => get.ticks <= ITEM_GET_UNCUT_TICK,
            _ => true,
        };
        if task {
            self.step_re2_konami_code();
        }
        let item = get.action.params[0];
        if get.phase == Re2ItemGetPhase::Open && get.ticks == ITEM_GET_CUT_TICK {
            // `Status`'s start, on the window's sixth tick: `Pad_rep_set(0xF01C,
            // 0x60A)`, for every pick-up.
            self.pad_repeat.set(pad_repeat::STATUS_SETTING);
            self.start_re2_status_task();
            // `St_init02` (`0x4FD2C0`) starts an item's window in routine 2,
            // `St_get_check`; a file's routine waits for the fade.
            if file_of_item(item).is_none() {
                self.re2_status_work.routine = ITEM_GET_ROUTINE_CHECK;
            }
            // Game mode's step 5 zeroes `fg_stop` there, which a drawer's
            // open raised.
            self.re2_drawer_window_stop(true);
        }
        let next = |phase| (phase, 0);
        let (phase, ticks) = match get.phase {
            // `Status`'s init, on the sixth tick for both paths: the blink
            // starts over, and a file is filed, with the page off to the
            // right (`St_init02`'s file case).
            Re2ItemGetPhase::Open if get.ticks == ITEM_GET_CUT_TICK => {
                self.re2_file.blink = status2::files::Blink::OPEN;
                if let Some(file) = file_of_item(item) {
                    get.file = Some(status2::file_get::open(
                        &mut self.re2_file,
                        &mut self.re2.files,
                        file,
                    ));
                    next(Re2ItemGetPhase::FileFade)
                } else {
                    (Re2ItemGetPhase::Open, get.ticks)
                }
            }
            Re2ItemGetPhase::FileFade if get.ticks == ITEM_GET_FILE_FADE_TICKS => {
                cues.push(status2::Sound::Page);
                next(Re2ItemGetPhase::FileRead)
            }
            Re2ItemGetPhase::FileFade => (Re2ItemGetPhase::FileFade, get.ticks),
            Re2ItemGetPhase::FileRead => {
                let mut page = get.file.expect("a file's window holds its pick-up");
                let step = page.tick(
                    &mut self.re2_file,
                    &self.re2.files,
                    input,
                    self.message.active,
                    &mut cues,
                );
                get.file = Some(page);
                match step {
                    status2::file_get::Step::Reading => (Re2ItemGetPhase::FileRead, get.ticks),
                    status2::file_get::Step::Filed => {
                        self.show_re2_global(MESSAGE_FILED);
                        (Re2ItemGetPhase::FileRead, get.ticks)
                    }
                    status2::file_get::Step::Done => {
                        self.take_re2_file(get.action);
                        cues.push(status2::Sound::Cancel);
                        next(Re2ItemGetPhase::Close)
                    }
                }
            }
            Re2ItemGetPhase::Open if get.ticks == ITEM_GET_ASK_TICK => {
                self.state_bytes[usize::from(STATE_BYTE_SELECTED_ITEM)] = item;
                let check = self.re2_item_get_slot(get.action);
                get.slot = check.ok();
                self.re2_item_get_page_check(self.re2_personal_pickup(item), &check);
                match check {
                    // `St_get_check` sends the personal slot's item to sub
                    // 0x13 before it looks at the slots: no question, and
                    // no refusal with every slot held.
                    _ if self.re2_personal_pickup(item) => {
                        get.slot = None;
                        next(Re2ItemGetPhase::Wait)
                    }
                    Ok(_) => {
                        self.show_re2_global(MESSAGE_TAKE);
                        next(Re2ItemGetPhase::Ask)
                    }
                    // Full, or one slot free for a two-slot weapon.
                    Err(message) => {
                        self.show_re2_global(message);
                        next(Re2ItemGetPhase::Shown)
                    }
                }
            }
            Re2ItemGetPhase::Ask if !self.message.active => {
                if self.message.menu_choice_id() & 1 == 0 {
                    // Sub 1 starts the picture's fly to the slot the check
                    // found (`0x4FD79A`).
                    get.fly.start(self.re2_item_get_fly_slot(get.slot));
                    next(Re2ItemGetPhase::Fly)
                } else {
                    next(Re2ItemGetPhase::Refuse)
                }
            }
            // Sub 0x14: the fly to the personal slot, with the decide cue.
            Re2ItemGetPhase::Wait if get.ticks == ITEM_GET_WAIT_TICKS => {
                get.fly.start(item_get2::PERSONAL_SLOT);
                cues.push(status2::Sound::Decide);
                next(Re2ItemGetPhase::Fly)
            }
            Re2ItemGetPhase::Fly if get.ticks == ITEM_GET_TAKE_TICK => {
                self.take_re2_item(get.action, get.slot);
                next(Re2ItemGetPhase::Shown)
            }
            Re2ItemGetPhase::Fly => {
                if get.ticks <= item_get2::FLY_TICKS {
                    get.fly.step();
                }
                (Re2ItemGetPhase::Fly, get.ticks)
            }
            // The count out ends in sub 0 too, which plays the same cue.
            Re2ItemGetPhase::Refuse if get.ticks == ITEM_GET_REFUSE_TICKS => {
                cues.push(status2::Sound::Cancel);
                next(Re2ItemGetPhase::Close)
            }
            Re2ItemGetPhase::Shown if !self.message.active => {
                cues.push(status2::Sound::Cancel);
                next(Re2ItemGetPhase::Close)
            }
            Re2ItemGetPhase::Close if get.ticks == ITEM_GET_CLOSE_TICKS => {
                // Game mode 3's `Player_move`, whose `Pl_init` hands the
                // player back standing, from a crouch too (`0x4C000D`), is
                // the engine's: it has run at the start of this pass.
                // The return puts back the `fg_stop` a drawer's open saved.
                self.re2_drawer_window_stop(false);
                // Mode 5 leaves `fg_stop` at `0xEF000000`, input bit
                // included, for the next tick's `Pad_set`, as a door does: a
                // direction held through the close moves the player a tick
                // later.
                self.re2.door_key_stop = true;
                return cues;
            }
            phase => (phase, get.ticks),
        };
        // `St_init02`'s fade draws the page through `St_disp_file` on each
        // of its sub 3's ticks, from the one after the file's set-up (its sub
        // 0 sets the sprites up and draws nothing).
        if phase == Re2ItemGetPhase::FileFade && ticks > 0 {
            self.re2_file.page_draws = self.re2_file.page_draws.saturating_add(1);
        }
        get.phase = phase;
        get.ticks = ticks;
        self.re2_item_get_page_tick(&get);
        self.re2_item_get = Some(get);
        cues
    }

    /// The page bytes this tick of the window leaves in the status task's
    /// work: `St_get_item`'s (`0x4FD6F0`), a file's `St_get_file`'s
    /// (`0x4FDC70`) and `St_main02`'s.
    fn re2_item_get_page_tick(&mut self, get: &Re2ItemGet) {
        let ticks = get.ticks;
        let page = &mut self.re2_status_work;
        match get.phase {
            // The fade's end sets the reader's routine, and each of its
            // ticks its sub and count, to the take's.
            Re2ItemGetPhase::FileRead => {
                if let Some(file) = &get.file {
                    page.routine = ITEM_GET_ROUTINE_FILE;
                    page.sub = file.sub();
                    page.count = file.count();
                }
            }
            // Sub 0x13 counts `0x691F63` up a tick each, and sub 0x14 takes
            // its last tick.
            Re2ItemGetPhase::Wait if ticks + 1 < ITEM_GET_WAIT_TICKS => page.count = ticks,
            Re2ItemGetPhase::Wait => {
                page.sub = ITEM_GET_SUB_PERSONAL_FLY;
                page.count = ticks;
            }
            // Sub 0x14 zeroes the count for its fly; a question's leaves it.
            Re2ItemGetPhase::Fly if ticks == 0 => {
                if page.sub == ITEM_GET_SUB_PERSONAL_FLY {
                    page.count = 0;
                }
                page.sub = ITEM_GET_SUB_FLY;
                page.step = get.fly.steps();
            }
            // Sub 3 on the tick before the take, whose end is sub 0.
            Re2ItemGetPhase::Fly => {
                page.step = get.fly.steps();
                if ticks + 1 == ITEM_GET_TAKE_TICK {
                    page.sub = ITEM_GET_SUB_TAKE;
                }
            }
            Re2ItemGetPhase::Shown if ticks == 0 => page.sub = 0,
            // Sub 4 counts up to 0x12, which starts the close.
            Re2ItemGetPhase::Refuse => page.sub = ITEM_GET_SUB_REFUSE + ticks,
            // `St_main02`'s routine 0 sets the fade out and routine 1 waits
            // for it, to the task's exit.
            Re2ItemGetPhase::Close if ticks == 0 => {
                page.routine = itembox2::ROUTINE_FADE_SET;
            }
            Re2ItemGetPhase::Close if ticks == 1 => page.routine = itembox2::ROUTINE_FADE_WAIT,
            _ => {}
        }
    }

    /// `St_get_check` (`0x4FD5C0`): routine 3, `St_get_item`, with sub 1 for
    /// the question, 0x13 for the personal slot's item and sub 0 for a full
    /// message, and the count byte (`0x691F63`) 1 when the item joins a stack.
    fn re2_item_get_page_check(
        &mut self,
        personal: bool,
        check: &Result<crate::scd2::host::ItemGetSlot, u8>,
    ) {
        use crate::scd2::host::ItemGetSlot;
        let page = &mut self.re2_status_work;
        page.routine = ITEM_GET_ROUTINE_ITEM;
        let (sub, count) = match check {
            _ if personal => (ITEM_GET_SUB_PERSONAL, 0),
            Ok(ItemGetSlot::Merge(_)) => (ITEM_GET_SUB_ASK, 1),
            Ok(_) => (ITEM_GET_SUB_ASK, 0),
            Err(_) => (0, 0),
        };
        page.sub = sub;
        page.count = count;
    }

    /// One tick of game mode 7's computer, on this tick's `Key` and
    /// `Key_trg` and the key repeat. Returns the cut it showed, if it
    /// changed one; the computer is dropped once its task exits.
    pub fn tick_re2_computer(&mut self) -> Option<u8> {
        use computer2::Effect;
        let mut computer = self.re2_computer.take()?;
        let capacity = self.inventory_capacity();
        let (key, key_trg) = (self.re2.key, self.re2.key_trg);
        let world = computer2::World {
            confirm: key & crate::player2::KEY_CONFIRM != 0,
            confirm_pressed: key_trg & crate::player2::KEY_CONFIRM != 0,
            cancel_pressed: key_trg & crate::player2::KEY_CANCEL != 0,
            repeat: if self.pad_repeat.flag {
                self.pad_repeat.raw
            } else {
                0
            },
            registered: self.re2.flag(
                crate::scd2::host::STATUS_BANK,
                crate::scd2::host::STATUS_REGISTERED,
            ),
            scenario_b: self.re2.flag(1, 1),
            unlocked: self.re2.flag(4, 70),
            key17: self.re2.flag(crate::scd2::host::KEY_BANK, 17),
            card: self
                .inventory
                .iter()
                .take(capacity)
                .any(|stack| stack.id == BLUE_CARD_KEY),
            message_open: self.message.active,
            message_no: self.message.menu_choice_id() & 1 != 0,
            cut: self.camera.current_cut as u8,
        };
        let mut cut = None;
        for effect in computer.tick(&world) {
            match effect {
                Effect::Sound(slot) => {
                    if let Some(id) =
                        crate::se2::SoundId::decode(0x0200_0000 | u32::from(slot) << 16)
                    {
                        self.re2
                            .sounds
                            .push(crate::scd2::host::SoundRequest::new(id, [0; 3]));
                    }
                }
                Effect::Cut(next) => {
                    // `Bg_loadPC` doesn't touch `Cut_old`. The load is
                    // pending (`BYTE_0098F07B`) even for the cut on screen.
                    // The computer writes the live cut itself (`0x4D1170`),
                    // with no `Cut_change`.
                    self.write_camera_cut(usize::from(next));
                    self.re2.bg_load = true;
                    cut = Some(next);
                }
                Effect::Unlock => self.re2.set_flag(4, 70, 1),
                Effect::TakeCard => {
                    // `Item_work[slot] = {0, 0, 0}; Sort_item()`.
                    let held = &self.inventory[..self.inventory.len().min(capacity)];
                    if held.iter().any(|stack| stack.id == BLUE_CARD_KEY) {
                        self.lose_re2_item(BLUE_CARD_KEY);
                    }
                }
                Effect::AskCard => {
                    self.state_bytes[usize::from(STATE_BYTE_SELECTED_ITEM)] = BLUE_CARD_KEY;
                    // The door table's "Will you use the {item}?", with the
                    // delays `Mess_disp` doubles while the computer runs.
                    // `Mess_set(0, 0x100, 7, ...)`: in play's place, not
                    // the get-item window's.
                    let shown = self.message.menu_choice_id() & 0x80 == 0;
                    self.show_re2_global(crate::scd2::host::door_message(DOOR_MESSAGE_USE));
                    if shown && self.message.active {
                        self.place_re2_in_play();
                        self.set_re2_message_stop(0xFF00);
                    }
                }
                Effect::FadeOff => self
                    .re2
                    .screen_fades
                    .push(crate::scd2::host::FadeWrite::Adjust(-1)),
                Effect::PadRepeat => self.pad_repeat.set(pad_repeat::KEYBOARD_SETTING),
                Effect::Registered(on) => self.re2.set_flag(
                    crate::scd2::host::STATUS_BANK,
                    crate::scd2::host::STATUS_REGISTERED,
                    u8::from(on),
                ),
                Effect::Common(index) => self.re2.set_flag(4, index, 1),
                Effect::Resume => {}
            }
        }
        if computer.done() {
            if let Some(latches) = self.re2_computer_latches.get_mut(computer.mode()) {
                *latches = computer.latches();
            }
            if let Some(key) = computer.key() {
                self.re2_heap
                    .write_top_byte(computer2::Computer::KEY_OFFSET, key);
            }
        } else {
            self.re2_computer = Some(computer);
        }
        cut
    }

    /// The oracle's `pc` field: the computer's state, `-` without one.
    pub fn re2_computer_trace(&self) -> String {
        self.re2_computer
            .as_ref()
            .map_or_else(|| "-".to_string(), computer2::Computer::trace)
    }

    /// The oracle's `inv` field: `Item_work`'s ten slots, the personal item,
    /// then how many slots the player has.
    pub fn re2_inventory_trace(&self) -> String {
        let mut slots: Vec<String> = (0..10)
            .map(|index| {
                self.inventory.get(index).map_or_else(
                    || "0:0".to_string(),
                    |stack| format!("{:x}:{}", stack.id, stack.quantity),
                )
            })
            .collect();
        let [id, count] = self.re2.personal_item;
        slots.push(format!("{id:x}:{count}"));
        format!("{}/{}", slots.join(","), self.inventory_capacity())
    }

    /// `Cut_no` while the get-item window may be up: 0 from the open's
    /// sixth tick to the close's eighth, while the room isn't drawn, so
    /// only the trace's `cam` shows it.
    pub fn re2_item_get_cut(&self, cut: usize) -> usize {
        if self.re2_item_get_clears_cut() {
            0
        } else {
            cut
        }
    }

    /// `Status`'s `St_ck_konamicode` with this tick's trigger word, every
    /// key `Pad_set` found newly down ([`pad_repeat::PadRepeat::trigger`]).
    pub fn step_re2_konami_code(&mut self) {
        // `Pad_set`'s own word (`0x9885F8`), without the option key.
        self.re2.step_konami_code(self.pad_repeat.trigger & !0x100);
    }

    /// Whether the get-item window has `Cut_no` at 0 this tick: from the
    /// open's `ITEM_GET_CUT_TICK` to the close's `ITEM_GET_UNCUT_TICK`.
    pub fn re2_item_get_clears_cut(&self) -> bool {
        let Some(get) = self.re2_item_get else {
            return false;
        };
        match get.phase {
            Re2ItemGetPhase::Open => get.ticks >= ITEM_GET_CUT_TICK,
            Re2ItemGetPhase::Close => get.ticks < ITEM_GET_UNCUT_TICK,
            Re2ItemGetPhase::FileFade | Re2ItemGetPhase::FileRead => true,
            _ => true,
        }
    }

    /// The flying picture the get-item window draws this tick: from the
    /// tick sub 1 starts it to the one before sub 2 hands over to sub 3
    /// (`0x4FFF70` draws it only in sub 2).
    pub fn re2_item_get_fly(&self) -> Option<item_get2::Fly> {
        let get = self.re2_item_get?;
        (get.phase == Re2ItemGetPhase::Fly && get.ticks < item_get2::FLY_TICKS).then_some(get.fly)
    }

    /// The file page a file's get-item window draws this tick, while it is
    /// in its file phases: `St_init02`'s fade draws the page through
    /// `St_disp_file` with the window's sub 0, so with no arrows, from the
    /// tick after the set-up, and `St_get_file` through `St_disp_file2`.
    pub fn re2_item_get_page(&self) -> Option<Vec<status2::files::PageSprite>> {
        let get = self.re2_item_get?;
        let page = get.file?;
        match get.phase {
            // The set-up's tick draws no page.
            Re2ItemGetPhase::FileFade if get.ticks == 0 => None,
            Re2ItemGetPhase::FileFade => {
                let file = self.re2_item_get_file()?;
                Some(status2::files::page_draw(
                    &self.re2_file,
                    file,
                    status2::files::PageLit::reader(0),
                ))
            }
            Re2ItemGetPhase::FileRead => page.page_draw(&self.re2_file, &self.re2.files),
            _ => None,
        }
    }

    /// The file a file's get-item window shows.
    pub fn re2_item_get_file(&self) -> Option<u8> {
        self.re2_item_get?.file?;
        Some(status2::files::file_at(
            &self.re2.files,
            self.re2_file.binder,
            self.re2_file.slot,
        ))
    }

    /// The slot the picture flies to: the stack it joins, or the first free
    /// slot (`0x502620`).
    fn re2_item_get_fly_slot(&self, slot: Option<crate::scd2::host::ItemGetSlot>) -> usize {
        match slot {
            Some(crate::scd2::host::ItemGetSlot::Merge(index)) => index,
            _ => self
                .inventory
                .iter()
                .position(|stack| stack.id == 0)
                .unwrap_or(self.inventory.len()),
        }
    }

    /// Whether `item` is the one the get-item window gives this scenario's
    /// character's personal slot (`St_is_leon`: `fg_status`'s top bit
    /// clear).
    fn re2_personal_pickup(&self, item: u8) -> bool {
        let claire = self.re2.flag(
            crate::scd2::host::STATUS_BANK,
            crate::scd2::host::STATUS_PLAYER,
        );
        item == PERSONAL_PICKUPS[usize::from(claire)]
    }

    /// Where the window's check (`0x4FD5C0`) puts the area's item.
    fn re2_item_get_slot(&self, action: RoomAction) -> Result<crate::scd2::host::ItemGetSlot, u8> {
        let [item, amount, ..] = action.params;
        crate::scd2::host::item_get_slot(&self.inventory, self.inventory_capacity(), item, amount)
    }

    /// `Set_item` (`0x502820`): the item goes into the first empty slot. A
    /// two-slot weapon takes the first two slots instead: `0x502720` moves
    /// every slot down two, the last two falling off, and the equipped slot
    /// with its item, or to none when that was in the last two. With no
    /// empty slot a one-slot item is lost: `Search_item` gives -1, and the
    /// id, the count and a clear third byte go into the slot before the
    /// first, which is `fg_key`'s second word (`0x98ED30`), the doors' locks.
    pub(crate) fn set_re2_item(&mut self, item: u8, quantity: u8) {
        let stack = InventoryItem { id: item, quantity };
        let capacity = self.inventory_capacity();
        if itembox2::is_wide(item) {
            self.inventory.splice(0..0, [stack, stack]);
            self.inventory.truncate(capacity);
            if let Some(slot) = self.equipped_slot {
                if slot + 2 < capacity {
                    self.equipped_slot = Some(slot + 2);
                } else {
                    self.set_equipped(None);
                }
            }
        } else if let Some(hole) = self.inventory.iter().position(|slot| slot.id == 0) {
            self.inventory[hole] = stack;
        } else if self.inventory.len() < capacity {
            self.inventory.push(stack);
        } else {
            let word = &mut self.re2.door_locks[1];
            *word = *word & 0xFF00_0000 | u32::from(quantity) << 8 | u32::from(item);
        }
        self.sync_slot_bytes();
    }

    /// `Sort_item` (`0x502690`): the slots after the first empty one move
    /// up one, and with its item the equipped slot (`0x691F68`) and the slot
    /// `St_exit` put down (`0x692D64`, [`crate::scd2::host::Re2State::equip_stash`]).
    pub(crate) fn sort_re2_items(&mut self) {
        let Some(hole) = self.inventory.iter().position(|slot| slot.id == 0) else {
            return;
        };
        self.inventory.remove(hole);
        if let Some(slot) = self.equipped_slot.filter(|&slot| slot > hole) {
            self.equipped_slot = Some(slot - 1);
        }
        if let Some((_, Some(slot))) = self.re2.equip_stash.as_mut()
            && *slot > hole
        {
            *slot -= 1;
        }
    }

    /// `Sce_Item_lost` (`0x4E8700`): the first slot that holds `item` is
    /// cleared, whatever its count, and `Sort_item` runs, held or not.
    pub(crate) fn lose_re2_item(&mut self, item: u8) {
        if let Some(slot) = self.inventory.iter_mut().find(|slot| slot.id == item) {
            *slot = InventoryItem::default();
        }
        self.sort_re2_items();
        self.sync_slot_bytes();
    }

    /// `Sce_item_ck_lost` (`0x4E8750`): the first slot that holds `item`
    /// loses `uses` of its count, a byte subtraction that wraps, and is
    /// cleared when that leaves none; then `Sort_item` runs. With the item
    /// not held nothing happens, the sort included.
    pub(crate) fn spend_re2_item(&mut self, item: u8, uses: u8) {
        let Some(slot) = self.inventory.iter_mut().find(|slot| slot.id == item) else {
            return;
        };
        slot.quantity = slot.quantity.wrapping_sub(uses);
        if slot.quantity == 0 {
            *slot = InventoryItem::default();
        }
        self.sort_re2_items();
        self.sync_slot_bytes();
    }

    /// Routine 3's sub 3 (`0x4FD875`): the item joins the stack the check
    /// chose, or goes where [`Self::set_re2_item`] puts it, its flag is
    /// set and its area and object go. HARD's table rewrites the area's count once more
    /// first ([`crate::scd2::host::st_get_item_count`]), and the stack's add is
    /// a byte add, which wraps.
    fn take_re2_item(
        &mut self,
        mut action: RoomAction,
        slot: Option<crate::scd2::host::ItemGetSlot>,
    ) {
        use crate::scd2::host::{ItemGetSlot, MESSAGE_TAKEN};
        action.params[1] = crate::scd2::host::st_get_item_count(
            action.params[0],
            action.params[1],
            self.re2.difficulty(),
        );
        if let Some(entry) = self.room_actions[usize::from(action.slot)].as_mut() {
            entry.params[1] = action.params[1];
        }
        let [item, amount, flag, ..] = action.params;
        match slot {
            // `Set_iwork(10, item, 1, 0)`: in place of the lighter or the
            // lockpick, one whatever the area counts.
            _ if self.re2_personal_pickup(item) => self.re2.personal_item = [item, 1],
            Some(ItemGetSlot::Merge(index)) => {
                let stack = &mut self.inventory[index];
                stack.quantity = stack.quantity.wrapping_add(amount);
            }
            // An empty slot among the held ones (EASY's start) takes a
            // one-slot item, and otherwise stays until a `Sort_item`.
            Some(ItemGetSlot::New) | None => self.set_re2_item(item, amount),
        }
        // `WORD_0098eaea`: the area's first data word, which the next
        // pass's `Sce_work_clr` sets back to 0xFFFF.
        self.re2.vars[crate::scd2::host::VAR_TAKEN_ITEM] = u16::from(item);
        self.re2
            .set_flag(crate::scd2::host::item_bank(self.id.re2_stage()), flag, 1);
        // `St_get_item` (`0x4FD6F0`): its object goes, and the twinkle with
        // it, `Esp_kill(5, n * 8 + 7, object)` with `n` the two bits (0x60,
        // the twinkle's colour, 0 being 1) of the taken area's own action
        // byte, not of the object's, which the last `item_aot_set` on that
        // object wrote and `Sce_kirakira_set` started it by.
        let [_, _, _, model, flags, ..] = action.params;
        if model < 0x20 {
            if let Some(record) = self.objects.record_mut(usize::from(model)) {
                record.be_flg = 0;
                record.flag = 0;
            }
            if flags & 0x80 != 0 {
                let row = ((flags >> 5) & 3).max(1) * 8 + 7;
                self.re2
                    .effects
                    .kill_on(5, row, crate::esp2::MatrixKey::Twinkle(model));
            }
        }
        if let Some(entry) = self.room_actions[usize::from(action.slot)].as_mut() {
            entry.sce = crate::scd2::host::SCE_AUTO;
            entry.handler = 0;
        }
        self.state_bytes[usize::from(STATE_BYTE_SELECTED_ITEM)] = item;
        self.show_re2_global(MESSAGE_TAKEN);
    }

    /// `St_get_file`'s sub 6 once message 10 is down: a file has no stack
    /// and no count, only the area's flag (`fg_item`, or `fg_item_2` from
    /// stage 4), its object (any index but 0xFF), its twinkle and the area
    /// itself. Its case 6 writes the area's first data word to
    /// `WORD_0098eaea` (variable 3), as the item path does.
    fn take_re2_file(&mut self, action: RoomAction) {
        let [_, _, flag, model, flags, ..] = action.params;
        self.re2.vars[crate::scd2::host::VAR_TAKEN_ITEM] = u16::from(action.params[0]);
        self.re2
            .set_flag(crate::scd2::host::item_bank(self.id.re2_stage()), flag, 1);
        if model != 0xFF
            && let Some(record) = self.objects.record_mut(usize::from(model))
        {
            record.be_flg = 0;
            record.flag = 0;
        }
        // `Esp_kill(5, size * 8 + 7, object)`: outside the object test, and
        // with no `.max(1)` on the size, unlike `St_get_item`'s.
        if flags & 0x80 != 0 {
            let row = ((flags >> 5) & 3) * 8 + 7;
            self.re2
                .effects
                .kill_on(5, row, crate::esp2::MatrixKey::Twinkle(model));
        }
        if let Some(entry) = self.room_actions[usize::from(action.slot)].as_mut() {
            entry.sce = crate::scd2::host::SCE_AUTO;
            entry.handler = 0;
        }
    }

    /// A room message by its RE2 number; the language key's index keeps the
    /// bits past the low six in the id's high byte ([`crate::text::message_index`]).
    /// It shows in play, where `Mess_disp` keeps the stream's counts.
    pub fn show_re2_message(&mut self, id: u8) {
        let id = u16::from(id);
        self.message.set_re2_timing(false, false);
        let shown = self.message.menu_choice_id() & 0x80 == 0;
        self.show_message_word((id & 0x3F) | ((id >> 6) << 8), RE2_MESSAGE_PAUSE);
        if shown && self.message.active {
            self.place_re2_in_play();
        }
    }

    /// `Mess_set`'s part in a message's stop word (`Stop_data`'s top half),
    /// for a message it has just taken: it keeps what `fg_stop` is now for
    /// the dismissal to put back, whatever the word, raises `fg_status`'s
    /// `0x40`, and leaves the word for `Mess_disp`'s first pass, which raises
    /// it at the tick's end, after `Esp_move` ([`Self::update_message`]). A
    /// caller that holds the world at once (`Message_on`, `Key_lost`) raises
    /// `fg_stop` itself.
    pub fn set_re2_message_stop(&mut self, stop: u16) {
        if !self.message.active {
            return;
        }
        self.re2_message_stop = Some(*self.re2.fg_stop_mut());
        self.re2_message_stop_pending = Some(stop);
        use crate::scd2::host::{STATUS_BANK, STATUS_HOLD};
        self.re2.set_flag(STATUS_BANK, STATUS_HOLD, 1);
    }

    /// `Mess_disp`'s case 0 (`0x4C8DCE`): `fg_status &= ~0x40` and
    /// `fg_stop |= Stop_data`. Returns whether a stop word went up.
    fn raise_re2_message_stop(&mut self) -> bool {
        let Some(stop) = self.re2_message_stop_pending.take() else {
            return false;
        };
        if !self.message.active {
            return false;
        }
        use crate::scd2::host::{STATUS_BANK, STATUS_HOLD};
        self.re2.set_flag(STATUS_BANK, STATUS_HOLD, 0);
        *self.re2.fg_stop_mut() |= u32::from(stop) << 16;
        stop != 0
    }

    /// The end of a message's [`Self::set_re2_message_stop`]: the dismissal
    /// puts back what `fg_stop` was at `Mess_set`.
    fn release_re2_message_stop(&mut self) {
        self.re2_message_stop_pending = None;
        if let Some(saved) = self.re2_message_stop.take() {
            *self.re2.fg_stop_mut() = saved;
        }
    }

    /// The player's weapon for [`crate::player2::player_move`].
    pub fn re2_weapon(&self) -> crate::player2::Weapon {
        let id = self.equipped_weapon_id;
        // The rounds in the equipped slot (`0x4F8620` equips by slot).
        let slot = self.weapon_slot(id);
        let rounds = slot.map_or(0, |slot| u32::from(self.inventory[slot].quantity));
        // `Tama_ck_i` and `Tama_decrease_i` read the weapon's bit of the
        // extras word first, with a slot equipped (`0x691F68` isn't 0x80).
        let infinite = slot.is_some() && self.re2.infinite(id);
        crate::player2::Weapon {
            id,
            infinite,
            // `Tama_ck_i` wants more than two in the spark shot, so a shot
            // that strikes has its three.
            // The gatling gun's bit of the extras word, which `Tama_ck_i`
            // reads before its count, is up from a new game on
            // (`Stage_init_item`). `FUN_004b73c0` clears it for the next
            // scenario's game but where the clear earns the gun
            // (`DWORD_00995b48 & 0x40`), so a player who holds the gun has
            // it, and it's taken as up.
            loaded: if infinite {
                true
            } else if id == crate::player2::SPARK {
                rounds > 2
            } else if id == crate::player2::GATLING {
                true
            } else {
                rounds != 0
            },
            // `Tama_reload_ck` never reloads the rocket launcher, nor
            // `pl_mv05_w1_t1` the grenade launcher: its rounds go in from the
            // status screen alone.
            spare: !matches!(
                id,
                crate::player2::ROCKET | crate::player2::GRENADES..=crate::player2::ACID_ROUNDS
            ) && self.item_count(re2_ammo(id).0) != 0,
            rounds: rounds.min(u32::from(u8::MAX)) as u8,
            manual: self.re2.flag(
                crate::scd2::host::COMMON_BANK,
                crate::game::status2::BURST_FLAG,
            ),
            free_aim: self.re2.extras & 1 != 0 || self.re2.censorship_off,
            handgun: self.re2.handgun,
        }
    }

    /// `Tama_decrease_i` and `Tama_reload`, for what the player's tick did.
    /// Each writes the weapon's count through `Set_iwork_num`.
    pub fn re2_settle_ammo(&mut self) {
        let weapon = self.equipped_weapon_id;
        let held = self.weapon_slot(weapon);
        let mut spent = std::mem::take(&mut self.re2.player.spent);
        if std::mem::take(&mut self.re2.player.fired) {
            // `FUN_004d58c0`: the bowgun's shot takes three.
            spent = spent.saturating_add(if weapon == crate::bow2::BOW { 3 } else { 1 });
        }
        // `Tama_decrease_i` takes nothing from a weapon whose bit of the
        // extras word is up, or whose count is 0xFF.
        if held.is_some_and(|index| {
            self.re2.infinite(weapon)
                || self
                    .inventory
                    .get(index)
                    .is_some_and(|slot| slot.quantity == 0xFF)
        }) {
            spent = 0;
        }
        if spent != 0
            && let Some(index) = held.filter(|&index| index < self.inventory.len())
        {
            let slot = &mut self.inventory[index];
            slot.quantity = slot.quantity.saturating_sub(spent);
            self.sync_re2_wide(index);
        }
        if std::mem::take(&mut self.re2.player.reloaded) {
            let (ammo, magazine) = re2_ammo(weapon);
            let Some(index) = self.inventory.iter().position(|slot| slot.id == ammo) else {
                return;
            };
            let spare = &mut self.inventory[index];
            let taken = spare.quantity.min(magazine);
            spare.quantity -= taken;
            if spare.quantity == 0 {
                // The emptied stack goes and `Sort_item` closes its gap.
                self.inventory[index] = InventoryItem::default();
                self.sort_re2_items();
            }
            if let Some(index) = self
                .weapon_slot(weapon)
                .filter(|&index| index < self.inventory.len())
            {
                let slot = &mut self.inventory[index];
                slot.quantity = slot.quantity.saturating_add(taken);
                self.sync_re2_wide(index);
            }
        }
    }

    /// The slots' two-slot marks (`Item_work`'s third bytes).
    pub(crate) fn re2_marks(&self) -> Vec<u8> {
        let slots: Vec<[u8; 2]> = self
            .inventory
            .iter()
            .map(|stack| [stack.id, stack.quantity])
            .collect();
        itembox2::marks(&slots)
    }

    /// `Set_iwork_num` (`0x502500`): a two-slot weapon's count is written
    /// to both its slots. Call after writing the count of slot `index`.
    pub(crate) fn sync_re2_wide(&mut self, index: usize) {
        let other = match self.re2_marks().get(index) {
            Some(1) => index + 1,
            Some(2) => index - 1,
            _ => return,
        };
        self.inventory[other].quantity = self.inventory[index].quantity;
    }

    /// One of the executable's own messages, for the get-item window or the
    /// status screen, whose delays `Mess_disp` doubles.
    fn show_re2_global(&mut self, id: u8) {
        self.message.set_re2_timing(true, true);
        self.show_message_word(u16::from(id) | 0x40, RE2_MESSAGE_PAUSE);
    }

    /// One of the executable's door messages, which shows in play: its
    /// delays are the stream's own.
    /// `Mess_set(0, 0x100, n, 0xFF000000)`: `Mess_disp`'s first pass raises
    /// the stop word at the end of the request's tick, after the moves, and
    /// the dismissal puts `fg_stop` back.
    pub(crate) fn show_re2_door_message(&mut self, id: u8) {
        self.message.set_re2_timing(true, false);
        let shown = self.message.menu_choice_id() & 0x80 == 0;
        self.show_message_word(u16::from(id) | 0x40, RE2_MESSAGE_PAUSE);
        if shown && self.message.active {
            self.place_re2_in_play();
            self.set_re2_message_stop(0xFF00);
        }
    }

    /// Put the message just requested where `Mess_set` puts an in-play one.
    /// Attrs `0x100` (the executable's own table: doors, desks, the
    /// typewriter, room 200's computer) and `0x300` (the room's messages)
    /// both force `Pos_xy` to `0xB90022` (x 34, y 185); only the status
    /// screen and the get-item window pass their own `0xAF0010` (x 16,
    /// y 175), the font's place. A question's choices draw where its form
    /// in `choice_data_e` (`0x52E554`) says
    /// ([`crate::message::RE2_CHOICE_FORMS`]).
    fn place_re2_in_play(&mut self) {
        self.message.place((34, 185));
    }

    /// Restore the message word a door zeroed. The original's gameplay loop
    /// re-enters through its `0xFD3F` reset after every door, camera-only or
    /// full load. A message the door animation raised keeps its pause mask
    /// and releases to the reset word.
    pub fn reset_message_flags_after_door(&mut self) {
        self.message_flags_backup = MESSAGE_FLAGS_INITIAL;
        self.message_flags = if self.message.active {
            MESSAGE_FLAGS_INITIAL & !self.message.pause
        } else {
            MESSAGE_FLAGS_INITIAL
        };
    }

    /// Request a message by id, exactly like the original's
    /// `set_message_display`: refused while one is already up. On success the
    /// pause word is masked out of [`GameState::message_flags`] and restored
    /// when the window dismisses. The encoded bytes are resolved by
    /// [`GameState::update_message`], once the engine hands over the room and
    /// text tables.
    pub fn show_message(&mut self, id: u8, pause: u16) {
        self.show_message_word(u16::from(id), pause);
    }

    /// [`GameState::show_message`] for a message id word, whose high byte
    /// reaches room messages past the 64 an id byte does
    /// ([`crate::text::message_index`]).
    pub fn show_message_word(&mut self, id: u16, pause: u16) {
        let [low, high] = id.to_le_bytes();
        if self.begin_message(low, pause) {
            self.message.id_high = high;
            self.sync_message_choice();
        }
    }

    /// Show an item description in the message window
    /// (`set_item_description_message`): the menu line, no pause mask, and
    /// the reveal's speed-up always on. `id` is the description index.
    pub fn show_item_description(&mut self, id: u8, bytes: &[u8]) {
        if !self.begin_message(id, 0) {
            return;
        }
        self.message.feed_source(bytes);
        self.message.force_speed_up();
        self.sync_message_choice();
    }

    /// The request head shared by [`GameState::show_message`] and the
    /// door-animation adapter armed in [`GameState::update_message`].
    fn begin_message(&mut self, id: u8, pause: u16) -> bool {
        if !self.message.request(id, pause, self.message_menu) {
            return false;
        }
        // The scripts pair every voiced line with its subtitle message:
        // `voice_play` raises the voice bit just before `message`.
        self.message.set_voiced(self.voice_playing());
        self.message_flags_backup = self.message_flags;
        self.message_flags &= !pause;
        true
    }

    /// Whether the displayed message's pause word masked the player
    /// state-machine bit, so the engine must skip the player's locomotion
    /// update (pad mapping included) for this tick, exactly like the original's
    /// `g_message_flags & 1` gate on `update_player_anim`.
    pub fn message_locks_controls(&self) -> bool {
        self.message_flags & MESSAGE_FLAG_PLAYER_STATE == 0
    }

    /// Whether the displayed message's pause word masked the entity-think bit,
    /// so the scripted characters freeze with the window. The original gates
    /// `character_npc_update` on this bit, not on the player-control one: a
    /// pause word can hold the characters while the player stays free, or the
    /// other way around.
    pub fn message_freezes_entities(&self) -> bool {
        self.message_flags & MESSAGE_FLAG_ENTITIES == 0
    }

    /// Whether the displayed message's pause word masked the monster-think
    /// bit. Each monster script gates its own state dispatch on this; the
    /// original's `spiderweb_update` has no gate and keeps running behind the
    /// window.
    pub fn message_freezes_monsters(&self) -> bool {
        self.message_flags & MESSAGE_FLAG_MONSTERS == 0
    }

    /// `GetPlayerInputMasked`: any d-pad direction or face button that *rose*
    /// this frame. The original masks `g_PlayerPadHeld` (its edge-detected
    /// word) with `0xF0F0`; the port's remapped word carries the directions in
    /// the low nibble and the two modelled face buttons at
    /// [`PAD_BUTTONS_HELD`], so the mask is exactly those bits.
    pub fn player_mashing(&self) -> bool {
        self.dpad_pressed & (DPAD_DIRECTIONS | PAD_BUTTONS_HELD) != 0
    }

    /// `reduce_attack_time_by_btn_press`: how many frames the mashed controls
    /// shorten the zombie bite.
    ///
    /// The original masks the two quartets of `g_PlayerPadHeld` - which its
    /// input system overwrites with the edge-detected word every tick, so only
    /// the buttons that *rose* this frame count. The d-pad half (bits 12..15)
    /// shortens the bite by 3, the face-button half (bits 4..7, carrying the
    /// confirm/action and cancel/run buttons) by 2 more. The port's remapped
    /// word keeps the directions in its low nibble and those two buttons at
    /// [`PAD_BUTTONS_HELD`].
    pub fn mash_reduce(&self) -> u8 {
        let mut reduce = 0;
        if self.dpad_pressed & DPAD_DIRECTIONS != 0 {
            reduce = 3;
        }
        if self.dpad_pressed & PAD_BUTTONS_HELD != 0 {
            reduce += 2;
        }
        reduce
    }

    /// `srand(seed)`: reseed the platform random stream. The bosses that
    /// re-roll a whole sequence of debris/limb draws call it before the loop,
    /// so the sequence is fixed per scripted action.
    pub fn srand(&mut self, seed: u32) {
        self.rand_state = seed;
    }

    /// `neptune_lfsr_bit`: one Fibonacci-LFSR step on the stored frame seed
    /// (`g_RandSeed`), taps at bits 1 and 9, feeding bit 15 when they agree,
    /// and returning the shifted seed's low byte. Mutating the stored frame
    /// seed, not a copy, is load-bearing: later readers in the same frame see
    /// the stepped value.
    pub fn lfsr_step(&mut self) -> u8 {
        let prev = self.rand_seed;
        let mut seed = prev >> 1;
        let taps = prev & 0x0202;
        if (taps >> 8) == (taps & 0xFF) {
            seed |= 0x8000;
        }
        self.rand_seed = seed;
        (self.rand_seed & 0xFF) as u8
    }

    /// Request a message and arm the room action its post-action pickup takes.
    pub fn show_message_for_action(&mut self, slot: u8, id: u8, pause: u16) {
        self.message_item_slot = Some(slot);
        self.show_message(id, pause);
    }

    /// Drop any displayed message, restore the paused flags and release the
    /// scripts' menu-choice byte.
    pub fn cancel_message(&mut self) {
        if self.message.active {
            self.message_flags = self.message_flags_backup;
            self.release_re2_message_stop();
        }
        self.reset_message();
        self.state_bytes[usize::from(STATE_BYTE_MENU_CHOICE)] = 0;
    }

    /// A new message window. The examined flags are the game's (a save
    /// holds them), not the window's: they stay.
    fn reset_message(&mut self) {
        self.message = self.message.cleared();
        self.message.re2_names = self.is_re2_room;
    }

    /// Press the action key for a message window that is waiting on one (a
    /// page break or finished text), as a cutscene skip's fast-forward does
    /// before each scene tick. The press goes through
    /// [`Self::update_message`], so the dismissal bookkeeping and any chained
    /// message run as if the player had pressed it. A reveal, a timed pause,
    /// a line timing itself out and a yes/no prompt are left alone.
    pub fn press_through_message(&mut self, room: &RoomState, text: &Text) {
        use crate::message::MessagePhase;
        if !self.message.active
            || !matches!(
                self.message.phase(),
                MessagePhase::PageWait | MessagePhase::WaitInput
            )
        {
            return;
        }
        // Release first so the press is a fresh edge whatever the window saw
        // last.
        self.update_message(MessageInput::default(), room, text);
        let press = MessageInput {
            action: true,
            ..MessageInput::default()
        };
        self.update_message(press, room, text);
    }

    /// Mirror the window's menu-choice byte into the BioCard state byte the
    /// scripts observe with `cmpb 5`.
    pub fn sync_message_choice(&mut self) {
        let choice = self.message.menu_choice_id();
        self.state_bytes[usize::from(STATE_BYTE_MENU_CHOICE)] = choice;
    }

    /// Drive the message window one fixed tick and run what it asks for.
    ///
    /// The engine calls this once per tick with the held inputs, then draws
    /// with [`crate::message::MessageWindow::draw`] after the gameplay scene
    /// and before fades. Room and global messages are resolved through
    /// [`Text::message`], so a missing global table just reads empty.
    pub fn update_message(&mut self, input: MessageInput, room: &RoomState, text: &Text) {
        // The engine's door-animation adapter writes the window's fields
        // directly; arm that request before looking its bytes up.
        if self.message.active
            && !self.message.has_source()
            && self.message.phase() == crate::message::MessagePhase::Idle
            && self.message.menu_choice_id() & 0x80 == 0
            && let Some(id) = self.message.id
        {
            let (pause, id_high) = (self.message.pause, self.message.id_high);
            self.begin_message(id, pause);
            self.message.id_high = id_high;
        }
        let was_active = self.message.active;
        if let Some(id) = self.message.id_word()
            && self.message.active
            && !self.message.has_source()
        {
            let bytes = text.message(room, id).unwrap_or(&[]).to_vec();
            self.message.feed_source(&bytes);
        }
        self.re2_message_stop_raised = self.raise_re2_message_stop();
        let selected = self.state_bytes[usize::from(STATE_BYTE_SELECTED_ITEM)];
        self.message.re2_names = self.is_re2_room;
        self.message.update(input, text, selected);
        if self.is_re2_room && self.message.took_press {
            self.re2.forget_presses();
        }
        // A dismissal (input, timer or an empty source) releases the pause
        // mask before any replacement the post-actions request. The original
        // blanks the held d-pad direction bits on a state-5/6 dismissal unless
        // the message's flags bit 0 protects them.
        if was_active && !self.message.active {
            if self.message_flags & 1 == 0 {
                self.dpad_blanked |= self.dpad_held & DPAD_DIRECTIONS;
            }
            self.message_flags = self.message_flags_backup;
            self.release_re2_message_stop();
        }
        let pause = self.message.pause;
        for action in self.message.take_actions() {
            match action {
                MessageAction::Chain(id) => self.show_message(id, pause),
                MessageAction::TakeItem => {
                    self.take_message_item();
                }
                MessageAction::UseSelectedItem => self.use_selected_item(),
                MessageAction::DiscardSelectedItem => self.discard_selected_item(),
            }
        }
        self.sync_message_choice();
    }

    /// Post-action 0: award the armed room action's item. The radio's
    /// scenario-flag branch lives in [`Self::pick_up`]. Returns whether
    /// anything was taken.
    pub fn take_message_item(&mut self) -> bool {
        let Some(slot) = self.message_item_slot.take() else {
            return false;
        };
        self.pick_up(slot)
    }

    /// Post-action 1: the original's `use_room_action_item`. The lockpick is
    /// exempt, weapons are unequipped and removed, and consumables lose one
    /// unit; a door key that hits zero raises the key-depleted flag and stays
    /// in the inventory as an empty stack.
    pub fn use_selected_item(&mut self) {
        let Some(item) = self.selected_item else {
            return;
        };
        self.record_used_item(item);
        if item == ITEM_LOCK_PICK {
            return;
        }
        let Some(index) = self.inventory.iter().position(|stack| stack.id == item) else {
            return;
        };
        if item < ITEM_CLIP {
            if self.equipped == Some(item) {
                self.set_equipped(None);
            }
            self.inventory.remove(index);
            self.rebuild_slots();
            return;
        }
        let quantity = self.inventory[index].quantity;
        if quantity == 0 {
            return;
        }
        self.inventory[index].quantity = quantity - 1;
        if quantity - 1 == 0 {
            if is_door_key(item) {
                self.apply_flag(5, MSF_MENU_KEY_DEPLETED, 0);
                return;
            }
            self.inventory.remove(index);
            self.rebuild_slots();
        }
    }

    /// Post-action 2: drop the selected item's whole stack. The original only
    /// reaches this from script data; there is no player-facing discard.
    pub fn discard_selected_item(&mut self) {
        let Some(item) = self.selected_item else {
            return;
        };
        if let Some(index) = self.inventory.iter().position(|stack| stack.id == item) {
            self.inventory.remove(index);
            self.rebuild_slots();
        }
    }

    fn record_interaction(&mut self, slot: u8, kind: RoomActionKind, message: Option<u16>) {
        self.last_interaction = Some(RoomInteraction {
            slot,
            kind,
            message,
        });
    }
}

/// Encode one tick's input into the D-pad word the scripts read.
///
/// The layout is the port's documented approximation of `g_PlayerDpadHeld`:
/// bit 0 up/forward (the walk behaviour's `held & 1`), bit 1 down, bit 2 left,
/// bit 3 right, bit 4 run, bit 6 fire, bit 7 action, bit 8 aim. Skipped
/// `dpad_word` bits are the original's button remap slots this port does not
/// surface to scripts.
pub fn dpad_word(input: &crate::player::Input) -> u16 {
    let mut word = 0u16;
    if input.up {
        word |= 0x0001;
    }
    if input.down {
        word |= 0x0002;
    }
    if input.left {
        word |= 0x0004;
    }
    if input.right {
        word |= 0x0008;
    }
    if input.run {
        word |= 0x0010;
    }
    if input.fire {
        word |= 0x0040;
    }
    if input.action_held {
        word |= 0x0080;
    }
    if input.aim {
        word |= 0x0100;
    }
    word
}

/// Compare `state` against `value` with the shared condition mode table.
fn compare(mode: u8, state: i64, value: i64) -> bool {
    match mode {
        0 => value == state,
        1 => state > value,
        2 => state >= value,
        3 => state < value,
        4 => state <= value,
        5 => value != state,
        _ => false,
    }
}

/// The [`ScdHost`] implementation backed by a [`GameState`].
pub struct ScdGameHost<'a> {
    state: &'a mut GameState,
}

impl<'a> ScdGameHost<'a> {
    /// Drive `state`.
    pub fn new(state: &'a mut GameState) -> Self {
        Self { state }
    }

    /// The state being driven.
    pub fn state(&self) -> &GameState {
        self.state
    }

    /// The state being driven, mutably.
    pub fn state_mut(&mut self) -> &mut GameState {
        self.state
    }

    /// The engine's interaction check: probe the room action table for the
    /// player at `pos` facing `angle`; only entries matching the original's
    /// probe masks act.
    pub fn interact(&mut self, pos: [i32; 3], angle: u16, action: bool) {
        self.state.interact(pos, angle, action);
    }

    fn placeholder(&mut self, op: &Op) -> StepResult {
        self.state.record_placeholder(op.op);
        StepResult::Placeholder
    }

    fn equipped_test(&self, operands: &[Operand]) -> StepResult {
        let item = operand_u8(operands, 0);
        condition_result(self.state.equipped == Some(item))
    }

    /// Whether `slot` holds an ink ribbon the player's character needs none
    /// of, or nothing (item 0, a slot a generated game empties). A script
    /// re-arming it as an item is ignored, so the ribbon stays hidden, a
    /// typewriter swapped in for it stays, and an empty slot never opens a
    /// pickup.
    fn hidden_ribbon(&self, slot: u8) -> bool {
        self.state
            .room_actions
            .get(usize::from(slot))
            .copied()
            .flatten()
            .and_then(|action| action.item_data)
            .is_some_and(|data| self.skipped_item(data[0]))
    }

    /// Whether an `item_aot_set` of `item` is skipped, its zone kept inert:
    /// an ink ribbon the player's character needs none of, or item 0, which
    /// a generated game's emptied slots hold (staging's `Item(0, 0)`).
    fn skipped_item(&self, item: u8) -> bool {
        item == 0 || (item == self.state.ink_ribbon_item() && !self.state.needs_ink_ribbons())
    }

    fn store_action(&mut self, action: RoomAction) {
        if let Some(slot) = self.state.room_actions.get_mut(usize::from(action.slot)) {
            *slot = Some(action);
        }
    }

    fn store_door(&mut self, mut door: Door) {
        door.target = self.state.door_target_of(door.slot, door.next_room);
        if let Some(slot) = self.state.doors.get_mut(usize::from(door.slot)) {
            *slot = Some(door);
        }
    }
}

/// The record-shaped fields the event VM's tween sub-ISA reads and writes.
///
/// The original's state-2 movement handlers take an `Entity*`, and its room
/// object and item records are entity heads, so the same handlers drive
/// characters and furniture. The port's selection is either a live entity
/// slot or a model record, so the handlers work on this view and
/// [`GameState::write_tween_fields`] folds it back.
struct TweenFields {
    /// Live 32-bit position.
    pos: [i32; 3],
    /// Rotation triple (pitch, yaw, roll).
    rotation: [i16; 3],
    /// `tw_set_pos` step added by `tw_pos_add`.
    speed: [i16; 3],
    /// `tw_set_rot` step added by `tw_rot_add`.
    move_step: [i16; 3],
    /// The packed `+0x84` word: low byte state, high byte ignore.
    state_field: u16,
    /// State-block byte `+0x86`.
    action_behavior: u8,
    /// State-block byte `+0x87`.
    action_state: u8,
    /// State-block word `+0x88`.
    health: i16,
    /// State-block byte `+0x8A`.
    hit_state: u8,
    /// The `+0xC6` word `tw_set_sel` selector 4 writes.
    unk_c6: u16,
    /// The `+0xC8` word `tw_set_sel` selector 5 writes.
    unk_c8: u16,
    /// The last `tw_set_sel` selector.
    selector: u16,
}

impl TweenFields {
    fn from_entity(entity: &Entity) -> Self {
        Self {
            pos: entity.pos,
            rotation: [entity.pitch as i16, entity.angle as i16, entity.roll as i16],
            speed: entity.move_speed,
            move_step: entity.move_step,
            state_field: entity.state_field,
            action_behavior: entity.action_behavior,
            action_state: entity.action_state,
            health: entity.health,
            hit_state: entity.hit_state,
            unk_c6: entity.unk_c6,
            unk_c8: entity.unk_c8,
            selector: entity.selector,
        }
    }

    fn write_entity(self, entity: &mut Entity) {
        entity.pos = self.pos;
        entity.pitch = self.rotation[0] as u16;
        entity.angle = self.rotation[1] as u16;
        entity.roll = self.rotation[2] as u16;
        entity.move_speed = self.speed;
        entity.move_step = self.move_step;
        entity.state_field = self.state_field;
        entity.action_behavior = self.action_behavior;
        entity.action_state = self.action_state;
        entity.health = self.health;
        entity.hit_state = self.hit_state;
        entity.unk_c6 = self.unk_c6;
        entity.unk_c8 = self.unk_c8;
        entity.selector = self.selector;
    }

    fn from_object(record: &objects::ObjectRecord) -> Self {
        Self::from_scratch(record.pos, record.rotation, &record.tween)
    }

    fn write_object(self, record: &mut objects::ObjectRecord) {
        let (pos, rotation) = self.write_scratch(&mut record.tween);
        record.pos = pos;
        record.rotation = rotation;
    }

    fn from_item(record: &objects::ItemRecord) -> Self {
        Self::from_scratch(record.pos, record.rotation, &record.tween)
    }

    fn write_item(self, record: &mut objects::ItemRecord) {
        let (pos, rotation) = self.write_scratch(&mut record.tween);
        record.pos = pos;
        record.rotation = rotation;
    }

    fn from_scratch(pos: [i32; 3], rotation: [i16; 3], tween: &objects::TweenScratch) -> Self {
        Self {
            pos,
            rotation,
            speed: tween.speed,
            move_step: tween.move_step,
            state_field: tween.state_field,
            action_behavior: tween.action_behavior,
            action_state: tween.action_state,
            health: tween.health,
            hit_state: tween.hit_state,
            unk_c6: tween.unk_c6,
            unk_c8: tween.unk_c8,
            selector: tween.selector,
        }
    }

    /// Split the view back into the record's position/rotation and the tween
    /// scratch, which is left updated in `tween`.
    fn write_scratch(self, tween: &mut objects::TweenScratch) -> ([i32; 3], [i16; 3]) {
        tween.speed = self.speed;
        tween.move_step = self.move_step;
        tween.state_field = self.state_field;
        tween.action_behavior = self.action_behavior;
        tween.action_state = self.action_state;
        tween.health = self.health;
        tween.hit_state = self.hit_state;
        tween.unk_c6 = self.unk_c6;
        tween.unk_c8 = self.unk_c8;
        tween.selector = self.selector;
        (self.pos, self.rotation)
    }

    /// `scd_event_state2_movement` case 0x08: one byte into the state block.
    fn set_state_byte(&mut self, offset: u8, value: u8) -> bool {
        match offset {
            0 => self.state_field = (self.state_field & 0xFF00) | u16::from(value),
            1 => self.state_field = (self.state_field & 0x00FF) | (u16::from(value) << 8),
            2 => self.action_behavior = value,
            3 => self.action_state = value,
            4 => self.health = (self.health & !0x00FF) | i16::from(value),
            5 => self.health = (self.health & 0x00FF) | (i16::from(value) << 8),
            6 => self.hit_state = value,
            _ => return false,
        }
        true
    }
}

/// Build the generic action parameter block: handler, flags and three words.
/// Whether a room action entry's +2 word (bytes 2..4 of its params) is
/// nonzero: the gate `set_key_flag`/`set_room_event_flag` test to route the
/// press through the 0x0c reach animation.
fn params_reach_gate(params: &[u8; 8]) -> bool {
    params[2] != 0 || params[3] != 0
}

fn action_params(handler: u8, flags: u8, operands: &[Operand], word_start: usize) -> [u8; 8] {
    let mut params = [0u8; 8];
    params[0] = handler;
    params[1] = flags;
    for index in 0..3 {
        let bytes = operand_u16(operands, word_start + index).to_le_bytes();
        params[2 + index * 2] = bytes[0];
        params[3 + index * 2] = bytes[1];
    }
    params
}

impl ScdHost for ScdGameHost<'_> {
    fn on_flow(&mut self, op: &Op, operands: &[Operand]) -> StepResult {
        match op.op {
            0x0E | 0x32 => StepResult::Continue,
            // `testitem`/`testpickup`: the original compares against the raw
            // BioCard byte, so id 0 is true while no item has been used or
            // picked rather than the "none" sentinel the `Option` implies.
            0x10 => {
                let item = operand_u8(operands, 0);
                condition_result(self.state.state_bytes[usize::from(STATE_BYTE_USED_ITEM)] == item)
            }
            0x11 => {
                let item = operand_u8(operands, 0);
                condition_result(
                    self.state.state_bytes[usize::from(STATE_BYTE_PICKED_ITEM)] == item,
                )
            }
            0x1A => condition_result(self.state.has_item(operand_u8(operands, 0))),
            0x1D => self.equipped_test(operands),
            0x22 => {
                let search = operand_u8(operands, 0);
                let mode = operand_u8(operands, 1);
                let value = operand_u8(operands, 2);
                let (total, stacks) = self.state.item_family_total(search);
                condition_result(stacks > 0 && compare(mode, i64::from(total), i64::from(value)))
            }
            // `ck_bits` (0x38): `held & mask` with an invert byte.
            0x38 => {
                let invert = operand_u8(operands, 0) != 0;
                let mask = operand_u16(operands, 1);
                let held = self.state.state_words[usize::from(STATE_WORD_DPAD_HELD)];
                condition_result((held & mask != 0) != invert)
            }
            // `ck_counter` (0x3C): the player's XZ distance to an enemy or
            // object model against the maximum.
            0x3C => {
                let target = operand_u16(operands, 1);
                let max_dist = operand_u16(operands, 2);
                condition_result(self.state.distance_test(target, max_dist))
            }
            // `ck_tween` (0x3F, the original's `cmd_player_dir_test`): a
            // wrap-aware range test on the player's facing angle.
            0x3F => {
                let min = operand_u16(operands, 1);
                let max = operand_u16(operands, 2);
                let dir = self.state.entities[0].angle;
                condition_result(dir.wrapping_sub(min) <= max.wrapping_sub(min))
            }
            // `costume_ck` (0x50): the original ignores the operand byte and
            // returns `g_bCostumeVariant`, so the condition is true exactly
            // when the alternate-outfit bit was set by a preceding
            // `costume_set`.
            0x50 => condition_result(self.state.costume_variant & 1 != 0),
            _ => self.placeholder(op),
        }
    }

    fn on_flags(&mut self, op: &Op, operands: &[Operand]) -> StepResult {
        match op.op {
            0x04 => {
                let bank = operand_u8(operands, 0);
                let sel = operand_u8(operands, 1);
                let expected = operand_u8(operands, 2) != 0;
                condition_result(self.state.flag_test(bank, sel, expected))
            }
            0x05 => {
                let bank = operand_u8(operands, 0);
                let sel = operand_u8(operands, 1);
                let mode = operand_u8(operands, 2);
                if self.state.apply_flag(bank, sel, mode) {
                    StepResult::Continue
                } else {
                    self.placeholder(op)
                }
            }
            0x06 => {
                let index = operand_u8(operands, 0);
                let mode = operand_u8(operands, 1);
                let value = operand_u8(operands, 2);
                condition_result(self.state.compare_byte(index, mode, value))
            }
            0x07 => {
                let index = operand_u8(operands, 1);
                let mode = operand_u8(operands, 2);
                let value = operand_i16(operands, 3);
                condition_result(self.state.compare_word(index, mode, value))
            }
            0x08 => {
                self.state
                    .set_byte(operand_u8(operands, 0), operand_u8(operands, 1));
                StepResult::Continue
            }
            0x31 => {
                self.state
                    .set_word(operand_u8(operands, 0), operand_u16(operands, 1));
                StepResult::Continue
            }
            _ => self.placeholder(op),
        }
    }

    fn on_camera(&mut self, op: &Op, operands: &[Operand]) -> StepResult {
        match op.op {
            0x09 => {
                let cut = self.state.camera.current_cut;
                self.state.camera.saved_cut = Some(cut);
                self.state.set_byte(STATE_BYTE_CUT, cut as u8);
                self.state
                    .set_camera_cut(usize::from(operand_u8(operands, 0)));
                self.state.camera.locked = true;
                self.state.cut_set_masks();
                StepResult::Continue
            }
            0x0A => {
                if let Some(saved) = self.state.camera.saved_cut.take() {
                    self.state.set_camera_cut(saved);
                    self.state.set_byte(STATE_BYTE_CUT, saved as u8);
                }
                self.state.camera.locked = false;
                self.state.cut_set_masks();
                StepResult::Continue
            }
            0x23 => {
                self.state.camera.locked = operand_u8(operands, 0) != 0;
                StepResult::Continue
            }
            // `timer_setup` (0x1C, the original's `room_light_fade_set`).
            0x1C => {
                self.state.light_fade_set(
                    operand_u8(operands, 0),
                    operand_i16(operands, 1),
                    operand_u16(operands, 2),
                );
                StepResult::Continue
            }
            // `msgnode_set` (0x3A): the host cannot borrow the room, so the
            // camera-zone rewrite is queued and applied by the room tick.
            0x3A => {
                self.state.cut_zone_set(operands);
                StepResult::Continue
            }
            // `cam_set` (0x40): the host cannot borrow the room, so the
            // camera rewrite is queued and applied by the room tick.
            0x40 => {
                self.state
                    .camera_edits
                    .push(crate::objects::camera_edit(operands));
                StepResult::Continue
            }
            // `msg_list` (0x46): the full room-light rewrite is queued for the
            // same seam.
            0x46 => {
                self.state.room_lights_set(operands);
                StepResult::Continue
            }
            _ => self.placeholder(op),
        }
    }

    fn on_message(&mut self, op: &Op, operands: &[Operand]) -> StepResult {
        match op.op {
            0x0B => {
                self.state
                    .show_message(operand_u8(operands, 0), operand_u16(operands, 1));
                StepResult::Continue
            }
            0x53 => {
                self.state
                    .show_message_word(operand_u16(operands, 1), operand_u16(operands, 2));
                StepResult::Continue
            }
            // `voice_play` (0x1E, the original's `xa_on`): type 1 queues a voice
            // line, type 2
            // stops the active one. Every shipped site is type 1; the type-2
            // path is kept for completeness and for a host-driven stop.
            0x1E => {
                let kind = operand_u8(operands, 0);
                let id = operand_u16(operands, 1);
                match kind {
                    1 => {
                        // The original's tables are per stage row; the
                        // request formats the row's pack entry directly.
                        let row = self.state.origin().table_row() as u8;
                        // The one mixed-well-down line: stage 1's id 0x33,
                        // on the first visit.
                        let volume = if row == 0 && id == 0x33 { -300 } else { 0 };
                        self.state.voice.request = Some(VoiceRequest {
                            path: voice::pack_path(row, id),
                            volume,
                            pan: 0,
                        });
                        self.state.set_voice_playing();
                    }
                    2 => {
                        self.state.voice.request = None;
                        self.state.voice.stop_requested = true;
                        self.state.clear_voice_playing();
                    }
                    // Unknown types consume the opcode and do nothing.
                    _ => {}
                }
                StepResult::Continue
            }
            // `movie_on` (0x29, the original's `cmd_fmv_set`): queue a film and
            // raise the request bit the engine consumes on the next tick. The
            // reader decodes the one-byte operand (the original reads the
            // operand word's high byte); ids outside 0-28 and the null id 10
            // are counted misses so a bad script cannot deadlock the room.
            0x29 => {
                let id = operand_u8(operands, 0);
                if movie::name(id).is_some() {
                    self.state.fmv.request = Some(id);
                    self.state.apply_flag(5, MSF_FMV_REQUEST, 0);
                } else {
                    self.state.fmv.misses += 1;
                }
                StepResult::Continue
            }
            _ => self.placeholder(op),
        }
    }

    fn on_room_action(&mut self, op: &Op, operands: &[Operand]) -> StepResult {
        match op.op {
            0x0C => {
                let slot = operand_u8(operands, 0);
                let zone = [
                    operand_i16(operands, 1),
                    operand_i16(operands, 2),
                    operand_i16(operands, 3),
                    operand_i16(operands, 4),
                ];
                let door = Door {
                    slot,
                    zone,
                    direction: operand_u8(operands, 5),
                    sfx: operand_u8(operands, 6),
                    door_type: operand_u8(operands, 7),
                    camera: operand_u8(operands, 8),
                    next_room: operand_u8(operands, 10),
                    // The original zero-extends X and Z and sign-extends Y.
                    next_pos: [
                        i32::from(operand_i16(operands, 11) as u16),
                        i32::from(operand_i16(operands, 12)),
                        i32::from(operand_i16(operands, 13) as u16),
                    ],
                    next_angle: operand_i16(operands, 14),
                    lock: operand_u8(operands, 9),
                    key: operand_u8(operands, 15),
                    sub_type: operand_u8(operands, 16),
                    re2: None,
                    target: None,
                };
                let action = RoomAction {
                    slot,
                    kind: RoomActionKind::Door,
                    zone,
                    sce: HANDLER_DOOR,
                    handler: HANDLER_DOOR,
                    flags: door.sub_type,
                    room_items_flag: 0xFF,
                    reach_animation: false,
                    item_data: None,
                    params: [
                        door.lock,
                        door.next_room,
                        door.key,
                        door.sub_type,
                        operand_u8(operands, 5),
                        operand_u8(operands, 6),
                        operand_u8(operands, 7),
                        operand_u8(operands, 8),
                    ],
                };
                self.store_action(action);
                self.store_door(door);
                StepResult::Continue
            }
            0x0D => {
                let slot = operand_u8(operands, 0);
                let handler = operand_u8(operands, 5);
                let flags = operand_u8(operands, 6);
                let zone = [
                    operand_i16(operands, 1),
                    operand_i16(operands, 2),
                    operand_i16(operands, 3),
                    operand_i16(operands, 4),
                ];
                let params = action_params(handler, flags, operands, 7);
                let action = RoomAction {
                    slot,
                    kind: RoomActionKind::from_sce(handler),
                    zone,
                    sce: handler,
                    handler,
                    flags,
                    params,
                    item_data: None,
                    room_items_flag: 0xFF,
                    // The first data word is the entry's +2 gating word.
                    reach_animation: params_reach_gate(&params),
                };
                self.store_action(action);
                StepResult::Continue
            }
            0x12 => {
                let slot = operand_u8(operands, 0);
                let handler = operand_u8(operands, 1);
                let flags = operand_u8(operands, 2);
                let hidden_ribbon = self.hidden_ribbon(slot);
                if let Some(action) = self
                    .state
                    .room_actions
                    .get_mut(usize::from(slot))
                    .and_then(Option::as_mut)
                    .filter(|_| {
                        !(hidden_ribbon
                            && RoomActionKind::from_sce(handler) == RoomActionKind::Item)
                    })
                {
                    // The original rewrites the entry's bytes 0..7 but keeps the
                    // operand-record pointer at +8, so the retained item
                    // operands (`item_data`) survive a reset even when the
                    // handler stops naming an item entry; room 300's map event
                    // relies on that after the init re-arms slot 4 as an event.
                    action.handler = handler;
                    action.flags = flags;
                    action.kind = RoomActionKind::from_sce(handler);
                    action.params = action_params(handler, flags, operands, 3);
                    // The rewrite includes the +2 gating word, so a reset
                    // can drop (or add) an item's reach animation: room
                    // 10D's statue items reset it to 0 once the statue turns.
                    action.reach_animation = params_reach_gate(&action.params);
                }
                StepResult::Continue
            }
            0x13 => {
                let slot = operand_u8(operands, 0);
                let handler = operand_u8(operands, 1);
                let flags = operand_u8(operands, 2);
                let hidden_ribbon = self.hidden_ribbon(slot);
                if let Some(action) = self
                    .state
                    .room_actions
                    .get_mut(usize::from(slot))
                    .and_then(Option::as_mut)
                    .filter(|_| {
                        !(hidden_ribbon
                            && RoomActionKind::from_sce(handler) == RoomActionKind::Item)
                    })
                {
                    action.handler = handler;
                    action.flags = flags;
                    action.kind = RoomActionKind::from_sce(handler);
                    action.params[0] = handler;
                    action.params[1] = flags;
                }
                StepResult::Continue
            }
            // `evt_exec`: queue an event script start. The engine applies the
            // shared start/kill queue in program order on the next drain,
            // exactly like the original's `cmd_scd_event_create`.
            0x14 => {
                let slot = operand_u8(operands, 1);
                let event = operand_u8(operands, 2);
                self.state
                    .pending_event_requests
                    .push(EventRequest::Start { slot, event });
                StepResult::Continue
            }
            0x24 => {
                self.state
                    .run_room_action(operand_u8(operands, 0), operand_u8(operands, 1));
                StepResult::Continue
            }
            0x2D => {
                // `give_item` arms the got-item viewer. Every shipped site
                // passes handler 4 (`set_key_flag`), which only raises the
                // item-view flag in the original; the award runs when the
                // viewer closes (`close_got_item_viewer`), not here.
                let slot = operand_u8(operands, 0);
                self.state.arm_got_item(slot);
                StepResult::Finished
            }
            // `task_kill`: deactivate a running event slot. The host cannot
            // reach the event VM's slots, so the request shares the `evt_exec`
            // queue and the engine applies both in program order.
            0x44 => {
                self.state
                    .pending_event_requests
                    .push(EventRequest::Kill(operand_u8(operands, 0)));
                StepResult::Continue
            }
            _ => self.placeholder(op),
        }
    }

    fn on_item(&mut self, op: &Op, operands: &[Operand]) -> StepResult {
        match op.op {
            0x18 => {
                // The build's action handler is derived from the item id:
                // ordinary items get the pickup handler, maps the key-pickup
                // event and documents their own. An ink ribbon is skipped (its
                // room-items bit cleared, its zone kept inert) for a character
                // who needs none; the original skips it on Jill's first
                // playthrough. Item 0, an emptied slot, is skipped the same
                // way but leaves its bit alone.
                // The crank's hex handle (0x1E) gets an extra texture-dirty
                // write in the original; it has no analogue in the port
                // (documented no-op).
                // Byte layout: slot/rot, zone x4, item type, quantity, model
                // index, sca parent, model X, model Y, model Z, anim word,
                // roomItems flag, entry flags, flags word.
                let slot = operand_u8(operands, 0) & 0x7F;
                let item = operand_u8(operands, 5);
                let quantity = operand_u8(operands, 6);
                let model = operand_u8(operands, 7);
                let parent = operand_u8(operands, 8);
                let x = operand_i16(operands, 9).to_le_bytes();
                let z = operand_i16(operands, 11).to_le_bytes();
                let room_items_flag = operand_u8(operands, 13);
                let flags_word = operand_u16(operands, 15);
                if self.skipped_item(item) {
                    if item != 0 {
                        self.state.mark_item_taken(room_items_flag);
                    }
                    // Port-only: the original leaves the slot unwritten, so a
                    // room that swaps the ribbon's zone for a typewriter once
                    // it is taken (room 106) gets no zone. Keep the zone,
                    // inert, for that `aot_reset`.
                    let item_data = [item, quantity, model, parent, x[0], x[1], z[0], z[1]];
                    self.store_action(RoomAction {
                        slot,
                        kind: RoomActionKind::from_sce(0),
                        zone: [
                            operand_i16(operands, 1),
                            operand_i16(operands, 2),
                            operand_i16(operands, 3),
                            operand_i16(operands, 4),
                        ],
                        sce: 0,
                        handler: 0,
                        flags: operand_u8(operands, 14),
                        params: [0; 8],
                        item_data: Some(item_data),
                        room_items_flag,
                        reach_animation: false,
                    });
                    return StepResult::Continue;
                }
                let present = self.state.room_item_present(room_items_flag);
                let handler = if present { item_handler(item) } else { 0 };
                // The record is built even when the flag marks it taken, so the
                // build-order byte keeps naming every declaration; a hidden
                // record keeps its flag byte 0.
                let previous_asset = self.state.items.last_asset;
                let built = self
                    .state
                    .items
                    .build(operands, present, self.state.origin());
                // The courtyard and guardhouse maps darken their pair's 256
                // palette entries, but only when the pair changes (the
                // original's last-item-data cache).
                if built
                    && matches!(item, ITEM_MAP_COURTYARD | ITEM_MAP_GUARDHOUSE)
                    && previous_asset != Some(model)
                {
                    self.state.item_palette_edits.push(model);
                }
                // The `0x8000` flag spawns the item's pick-up sparkle while the
                // room-items bit still marks it present. Both of the original's
                // paths land the sparkle on the item: unparented it spawns
                // against the item's own matrix at (0, bias, 0), parented
                // against the parent's with the local position plus the bias
                // (equal to the item's composed frame at (0, bias, 0) for the
                // item's Y-only model rotation). [`Attach::Item`] resolves that
                // composed frame live, so the sparkle rides the item's parent
                // chain even while the parent record is inactive.
                if built && present && flags_word & 0x8000 != 0 {
                    let bias = objects::sparkle_bias(flags_word);
                    let room = Rc::clone(&self.state.room_effects);
                    let sparkle = effects::create_attached(
                        self.state,
                        &room,
                        EFFECT_ITEM_SPARKLE,
                        objects::sparkle_effect_id(flags_word),
                        effects::Attach::Item(model),
                        [0, bias, 0],
                        0,
                        0,
                    )
                    .unwrap_or(0);
                    if let Some(record) = self.state.items.record_mut(usize::from(model)) {
                        record.sparkle = sparkle;
                    }
                }
                // A taken item keeps an inert entry (handler 0) like the
                // original's, so a script can still re-arm its zone.
                {
                    let action = RoomAction {
                        slot,
                        zone: [
                            operand_i16(operands, 1),
                            operand_i16(operands, 2),
                            operand_i16(operands, 3),
                            operand_i16(operands, 4),
                        ],
                        kind: if present {
                            RoomActionKind::Item
                        } else {
                            RoomActionKind::from_sce(0)
                        },
                        sce: handler,
                        handler,
                        flags: operand_u8(operands, 14),
                        params: [item, quantity, model, parent, x[0], x[1], z[0], z[1]],
                        item_data: Some([item, quantity, model, parent, x[0], x[1], z[0], z[1]]),
                        room_items_flag,
                        // The original writes the flags word masked to bit 0
                        // into the entry's +2 gating word, which
                        // `set_key_flag`/`set_room_event_flag` test: nonzero
                        // routes the press through the 0x0c reach animation.
                        reach_animation: flags_word & 1 != 0,
                    };
                    self.store_action(action);
                }
                StepResult::Continue
            }
            // `item_remove`: clear the whole slot holding the item and
            // rearrange the inventory (a condition: absent reports false).
            0x2C => {
                let removed = self.state.item_remove(operand_u8(operands, 0));
                condition_result(removed)
            }
            // `model_flag_set` (0x19): write the item record's byte 0
            // wholesale. The original touches only that byte: clearing the
            // model does not free the pick-up sparkle, which expires on its
            // own animation schedule and keeps its handle in the record.
            0x19 => {
                let index = usize::from(operand_u8(operands, 0));
                let value = operand_u8(operands, 1);
                if let Some(record) = self.state.items.record_mut(index) {
                    record.flag = value;
                }
                StepResult::Continue
            }
            // `item_record_transfer`: move a pick-up quantity between the room
            // action record and the BioCard state bytes.
            0x4C => self.state.transfer_item_record(operands),
            _ => self.placeholder(op),
        }
    }

    fn on_enemy(&mut self, op: &Op, operands: &[Operand]) -> StepResult {
        match op.op {
            // enemy: the 22-byte character spawn record.
            0x1B => {
                self.state.spawn_enemy(operands);
                StepResult::Continue
            }
            // eml_state: the multi-subcommand enemy property setter.
            0x28 => {
                self.state.apply_eml_state(operands);
                StepResult::Continue
            }
            // get_eml_state: read the enemy's behaviour_flags back.
            0x39 => {
                self.state.read_enemy_flags(operand_u8(operands, 0));
                StepResult::Continue
            }
            // pos_set: enemyIdx, position.pad, yaw, roll, x, y, z.
            0x21 => {
                let index = operand_u8(operands, 0);
                if let Some(entity) = self.state.entities.get_mut(usize::from(index) + 1) {
                    entity.pos = [
                        i32::from(operand_i16(operands, 4)),
                        i32::from(operand_i16(operands, 5)),
                        i32::from(operand_i16(operands, 6)),
                    ];
                    // `cmd_enemy_pos_set` writes the SVECTOR position too.
                    entity.saved_pos = Some(entity.pos);
                    entity.pitch = operand_i16(operands, 1) as u16;
                    entity.angle = operand_i16(operands, 2) as u16 & 0x0FFF;
                    entity.roll = operand_i16(operands, 3) as u16;
                    entity.flags &= 0xFFF3;
                    // Only the position: the slot stays as the room's
                    // `enemy` records left it. Every shipped `pos_set` names
                    // a slot its room spawns, so a slot left inactive is one
                    // whose record the enemy bank skipped (that monster is
                    // dead). Marking it active would raise the stale monster
                    // the slot held in the previous room, outside
                    // `enemy_count` and so out of every weapon's reach (204's
                    // second researcher once one is killed).
                }
                StepResult::Continue
            }
            // spd_set: entity index (0 player), new posY word. The original
            // writes `g_playerEntity.posY` (entity +0x8E), the floor reference
            // the shadow pass reads - NOT the transform's Y. Selector 0 is the
            // only form the shipped scripts use.
            0x41 => {
                let slot = usize::from(operand_u8(operands, 0));
                if slot == 0 {
                    self.state.entities[0].floor_step = operand_i16(operands, 1);
                } else if let Some(entity) = self.state.entities.get_mut(slot) {
                    entity.pos[1] = i32::from(operand_i16(operands, 1));
                }
                StepResult::Continue
            }
            _ => self.placeholder(op),
        }
    }

    fn on_player(&mut self, op: &Op, operands: &[Operand]) -> StepResult {
        match op.op {
            // dir_set: pad, position.pad (pitch), yaw, speed.x, x, y, z.
            0x20 => {
                let entity = &mut self.state.entities[0];
                entity.pos = [
                    i32::from(operand_i16(operands, 4)),
                    i32::from(operand_i16(operands, 5)),
                    i32::from(operand_i16(operands, 6)),
                ];
                entity.pitch = operand_i16(operands, 1) as u16;
                entity.angle = operand_i16(operands, 2) as u16 & 0x0FFF;
                entity.move_speed[0] = operand_i16(operands, 3);
                entity.flags &= 0xFFF3;
                entity.set_active(true);
                StepResult::Continue
            }
            // spd_add: signed byte added to the player posY (entity +0x8E), the
            // shadow's floor reference - NOT the transform's Y. The room-310
            // elevator events pair it with a tween that moves the transform, so
            // applying it to the position doubled the ride and overshot the
            // destination floor.
            0x45 => {
                let entity = &mut self.state.entities[0];
                entity.floor_step = entity
                    .floor_step
                    .wrapping_add(i16::from(operand_i8(operands, 0)));
                StepResult::Continue
            }
            // `plw_anim` (0x2B): the scripted attack animation. The behavior
            // word's low byte is the consumed opcode, so operand 0 is its high
            // byte and operand 1 holds attackAnim/animation_frame_id.
            0x2B => {
                let behavior = operand_u8(operands, 0);
                let param =
                    u16::from(operand_u8(operands, 1)) | (u16::from(operand_u8(operands, 2)) << 8);
                self.state.attack_anim_set(behavior, param);
                StepResult::Continue
            }
            // `sys_multi` (0x33): the player property setter.
            0x33 => {
                self.state.player_prop_set(operands);
                StepResult::Continue
            }
            // objs_hide: the player joint tint.
            0x4D => {
                self.state.player_joint_tint();
                StepResult::Continue
            }
            _ => self.placeholder(op),
        }
    }

    /// The object-model opcodes: build, flag write, counter compare, the two
    /// transform setters and the gated-off model tint. The `obj` record layout
    /// and every room/slot positional override live in
    /// [`crate::objects::ObjectTable::build`].
    fn on_model(&mut self, op: &Op, operands: &[Operand]) -> StepResult {
        match op.op {
            0x1F => {
                let fixup = self
                    .state
                    .objects
                    .palette_fixup(operands, self.state.origin());
                if self.state.objects.build(operands, self.state.origin())
                    && let Some(fixup) = fixup
                {
                    self.state.object_palette_edits.push((0, fixup));
                }
                StepResult::Continue
            }
            // `inst_cfg` (0x30): queue the collision-boundary rewrite; the
            // room tick applies it before physics.
            0x30 => {
                self.state
                    .collision_edits
                    .push(crate::objects::collision_edit(operands));
                StepResult::Continue
            }
            0x35 => {
                // `objtbl_b_set`: table 0 writes an omodel byte, table 1 the
                // item table. The water-tank entry's forced omodel clear fires
                // before the table selector, so it is tried first and wins for
                // both tables.
                if !self.state.objects.set_flag(operands, self.state.origin()) {
                    self.state.items.set_flag(operands);
                }
                StepResult::Continue
            }
            // `ck_anim` (0x36): compare the record's push counter.
            0x36 => condition_result(self.state.objects.compare_counter(operands)),
            // `eml_rot` (0x3B): selectors below 0x8000 name the item table.
            0x3B => {
                if !self.state.objects.rotate(operands) {
                    self.state.items.rotate(operands);
                }
                StepResult::Continue
            }
            // `eml_pos` (0x47): the object index is the first operand byte.
            0x47 => {
                self.state.objects.transform(operands);
                StepResult::Continue
            }
            // `model_op` (0x34): every form is an audited no-op (the
            // texture-queue gate never matches an object selector).
            0x34 => {
                self.state.model_tint(operands);
                StepResult::Continue
            }
            _ => self.placeholder(op),
        }
    }

    /// The six effect opcodes: spawn, tracked spawn, the two typed clears, the
    /// pool clear and the mass header-flag modifier.
    ///
    /// `effect` (0x2A) reads signed positions; `effect_tracked` (0x3D) zero-
    /// extends them and records the spawn for `effect_kill_a`. `effect_kill_b`
    /// (0x42) compares only the low byte of its depth operand, and `mass_mask`
    /// (0x4E) mode must be OR (0), AND-NOT (1) or XOR (2) to act.
    fn on_effect(&mut self, op: &Op, operands: &[Operand]) -> StepResult {
        match op.op {
            0x2A => {
                let effect_type = operand_u8(operands, 0);
                let depth = operand_u8(operands, 1);
                let parent = operand_u8(operands, 2);
                let pos = [
                    i32::from(operand_i16(operands, 3)),
                    i32::from(operand_i16(operands, 4)),
                    i32::from(operand_i16(operands, 5)),
                ];
                let yaw = operand_i16(operands, 6);
                let room = Rc::clone(&self.state.room_effects);
                effects::create(self.state, &room, effect_type, depth, parent, pos, yaw, 0);
                StepResult::Continue
            }
            0x3D => {
                let effect_type = operand_u8(operands, 0);
                let depth = operand_u8(operands, 1);
                let parent = operand_u8(operands, 2);
                let pos = [
                    i32::from(operand_u16(operands, 3)),
                    i32::from(operand_u16(operands, 4)),
                    i32::from(operand_u16(operands, 5)),
                ];
                let yaw = operand_i16(operands, 6);
                let room = Rc::clone(&self.state.room_effects);
                effects::create(self.state, &room, effect_type, depth, parent, pos, yaw, 0);
                self.state.last_tracked_effect =
                    Some((effect_type, effects::Attach::from_parent(parent)));
                StepResult::Continue
            }
            0x3E => {
                if let Some((effect_type, attach)) = self.state.last_tracked_effect {
                    self.state.effects.kill_matching_attach(effect_type, attach);
                }
                StepResult::Continue
            }
            0x42 => {
                let effect_type = operand_u8(operands, 0);
                let depth = (operand_u16(operands, 1) & 0xFF) as u8;
                self.state.effects.kill_matching_depth(effect_type, depth);
                StepResult::Continue
            }
            0x48 => {
                self.state.effects.clear();
                StepResult::Continue
            }
            0x4E => {
                let mode = operand_u8(operands, 0);
                let mask = operand_u16(operands, 1);
                self.state.effects.modify_flags(mode, mask);
                StepResult::Continue
            }
            _ => self.placeholder(op),
        }
    }

    fn on_sound(&mut self, op: &Op, operands: &[Operand]) -> StepResult {
        match op.op {
            // `se_play_3d`: bank/id/volume plus a position form. Types 0-3
            // carry a 10-byte instruction and queue a request (type 3 without a
            // position); the 6-byte form (type 4+) has no case in the original
            // and is consumed silently. Type 2 indexes an enemy that can never
            // exist in this milestone, so it is counted and dropped.
            0x17 => {
                let bank = operand_u8(operands, 0);
                let id = operand_u8(operands, 1);
                let volume = operand_i8(operands, 2);
                let pos_type = operand_u8(operands, 3);
                match pos_type {
                    0 => {
                        let x = i32::from(operand_i16(operands, 5));
                        let z = i32::from(operand_i16(operands, 6));
                        self.state.snd3d_requests.push(Snd3dRequest {
                            bank,
                            id,
                            volume,
                            pos: Snd3dPos::Point([x, 0, z]),
                        });
                    }
                    1 => {
                        let pos = self.state.entities[0].pos;
                        self.state.snd3d_requests.push(Snd3dRequest {
                            bank,
                            id,
                            volume,
                            pos: Snd3dPos::Point(pos),
                        });
                    }
                    2 => {
                        // The reference plays the cue at
                        // `g_EnemiesList[enemy].scaMatrixData.localMatrix.t`;
                        // the port's enemy slot 0 is entity 1. Only an index
                        // past the entity table (which the original would read
                        // out of bounds) is dropped.
                        let enemy = usize::from(operand_u8(operands, 4));
                        if let Some(entity) = self.state.entities.get(1 + enemy) {
                            self.state.snd3d_requests.push(Snd3dRequest {
                                bank,
                                id,
                                volume,
                                pos: Snd3dPos::Point(entity.pos),
                            });
                        } else {
                            self.state.snd3d_enemy_drops += 1;
                        }
                    }
                    3 => {
                        // The original calls `play_sfx(sndType, sndType)`,
                        // ignoring the parsed id: bank and id are both the bank
                        // operand.
                        self.state.snd3d_requests.push(Snd3dRequest {
                            bank,
                            id: bank,
                            volume,
                            pos: Snd3dPos::None,
                        });
                    }
                    // The 6-byte form (position type 4+) has no case in the
                    // original's switch: it consumes the instruction silently.
                    _ => {}
                }
                StepResult::Continue
            }
            // `snd_fade_set`: arm the channel fade table.
            0x27 => {
                crate::bgm::build_snd_fade_tbl(
                    self.state,
                    operand_i8(operands, 0),
                    crate::bgm::SCRIPT_FADE,
                );
                StepResult::Continue
            }
            // `snd_pan_vol_set`: cache the raw pan/volume pair and set the
            // channel's millibel volume from it. The original passes both
            // bytes through a `short` cast, so 0xFF is -1, and its `set_volume`
            // clamps the result to the audible `-9999..=-1` range.
            0x2F => {
                let channel = operand_u8(operands, 0);
                let pan = operand_i8(operands, 1);
                let volume = operand_i8(operands, 2);
                if let Some(bank) = self.state.bgm.channels.get_mut(usize::from(channel)) {
                    bank.pan_pair = (pan as u8, volume as u8);
                    if bank.track.is_some() {
                        bank.volume = crate::sfx::pan_volume(i32::from(pan), i32::from(volume))
                            .clamp(-9999, -1);
                    }
                }
                StepResult::Continue
            }
            // `bgm_volume_ramp`: arm the ramp on an enabled, loaded channel.
            0x43 => {
                crate::bgm::start_volume_ramp(
                    self.state,
                    operand_u8(operands, 0),
                    operand_i8(operands, 1),
                    operand_u8(operands, 2),
                );
                StepResult::Continue
            }
            // `bgm_play`: `operand` is the channel; start the loaded bank (a
            // no-op bank is loaded) and set its enable bit.
            0x15 => {
                let channel = operand_u8(operands, 0);
                if let Some(bank) = self.state.bgm.channels.get_mut(usize::from(channel))
                    && bank.track.is_some()
                {
                    bank.restart = true;
                }
                self.state.bgm.state |= u16::from(channel_bit(channel));
                StepResult::Continue
            }
            // `bgm_stop`: only acts when the channel's bit was set; stops and
            // resets its volume (`-1`), exactly like the original.
            0x16 => {
                let channel = operand_u8(operands, 0);
                let bit = u16::from(channel_bit(channel));
                if self.state.bgm.state & bit != 0 {
                    if let Some(bank) = self.state.bgm.channels.get_mut(usize::from(channel)) {
                        bank.restart = false;
                        bank.volume = -1;
                    }
                    self.state.bgm.state &= !bit;
                }
                StepResult::Continue
            }
            // `room_bgm_state_set`: write the per-stage/room BGM state table, not the
            // live byte. Operands are stage (0-based), room and value.
            0x37 => {
                let stage = usize::from(operand_u8(operands, 0));
                let room = usize::from(operand_u8(operands, 1));
                let value = operand_u8(operands, 2);
                if let Some(slot) = self.state.room_bgm.get_mut(stage * 32 + room) {
                    *slot = value;
                }
                StepResult::Continue
            }
            // `bgm_restore`: shift the saved channel mask back down and
            // restart every channel whose bit is set again. The original gates
            // the whole handler on the room's target state byte.
            0x4A => {
                if self.state.bgm.target != 0xFF {
                    self.state.bgm.state >>= 8;
                    for index in 0..BGM_CHANNELS {
                        if self.state.bgm.state & (8u16 << index) != 0
                            && let Some(bank) = self.state.bgm.channels.get_mut(index)
                            && bank.track.is_some()
                        {
                            bank.restart = true;
                        }
                    }
                }
                StepResult::Continue
            }
            // `bgm_stop_all`: stop all three banks and the voice, then save the
            // live channel mask in the high byte. The target byte guard matches
            // `bgm_restore`: a `0xFF` room leaves both opcodes inert.
            0x4B => {
                if self.state.bgm.target != 0xFF {
                    for bank in &mut self.state.bgm.channels {
                        bank.restart = false;
                    }
                    self.state.bgm.state <<= 8;
                    self.state.voice.request = None;
                    self.state.voice.stop_requested = true;
                    self.state.clear_voice_playing();
                }
                StepResult::Continue
            }
            _ => self.placeholder(op),
        }
    }

    fn on_misc(&mut self, op: &Op, operands: &[Operand]) -> StepResult {
        // `room_sprite_hide` (0x49): queue a room-sprite group id for hiding.
        // Operand 0xFF clears the pending mask instead of adding to it; the
        // engine's mask pass clears the selected groups. The original reads
        // the opcode word and keeps its high byte, which is this operand byte.
        if op.op == 0x49 {
            let selector = operand_u8(operands, 0);
            if selector == 0xFF {
                self.state.sprite_hide = 0;
            } else {
                self.state.sprite_hide |= 1u32 << (selector & 0x1F);
            }
            return StepResult::Continue;
        }
        match op.mnemonic {
            // `aot_switch` (0x25): pad, sprite group id, disable flag. A zero
            // disable byte enables the group, anything else hides it. The
            // engine applies the queued toggles to the current camera cut.
            "aot_switch" => {
                self.state.mask_toggles.push(MaskToggle {
                    group: operand_u8(operands, 1),
                    active: operand_u8(operands, 2) == 0,
                });
                StepResult::Continue
            }
            "scene_setup" => {
                self.state.scene_setup(operands);
                StepResult::Continue
            }
            "evt_work_set" => {
                self.state
                    .select_entity(operand_u8(operands, 0), operand_u8(operands, 1));
                StepResult::Continue
            }
            "evt_tween_begin" => {
                self.state.reset_tween_entity();
                StepResult::Continue
            }
            mnemonic if mnemonic.starts_with("act_") => self.state.apply_actor_op(op, operands),
            mnemonic if mnemonic.starts_with("tw_") => self.state.apply_tween_op(op, operands),
            // `costume_set` (0x4F): store the operand's low bit, the original's
            // one-byte `g_bCostumeVariant`.
            "costume_set" => {
                self.state.costume_variant = operand_u8(operands, 0) & 1;
                StepResult::Continue
            }
            _ => self.placeholder(op),
        }
    }

    fn on_select_entity(&mut self, entity_type: u8, index: u8) {
        self.state.select_entity(entity_type, index);
    }

    fn flag_test(&mut self, bank: u8, bit: u8, expected: bool) -> bool {
        self.state.flag_test(bank, bit, expected)
    }

    fn script_waiting(&mut self) -> bool {
        self.state.script_waiting()
    }

    fn take_event_requests(&mut self) -> Vec<EventRequest> {
        std::mem::take(&mut self.state.pending_event_requests)
    }
}

impl GameState {
    /// `Snd_se_on`'s read, and write, of the room bank's tone for `id` where
    /// the room's `rbj_reset` left the pointers; `None` with the bank's own.
    pub fn read_room_tone(&mut self, id: crate::se2::SoundId) -> Option<crate::se2::RoomTone> {
        let origin = self.origin();
        let (id, level) =
            crate::se2::room_case(origin.re2_stage(), origin.room, None, self.re2.pl_id, id);
        let sound = self.re2.room_sound.as_mut()?;
        Some(sound.read(&mut self.re2_heap, id.slot, level))
    }

    /// What `sce_bgm_control` and a room's music ask about where they run.
    pub fn re2_music_place(&self) -> crate::bgm2::Place {
        let origin = self.origin();
        crate::bgm2::Place {
            // `scd_var_stage`: a letter stage's room is its stage's.
            stage: origin.re2_stage().saturating_sub(1),
            room: origin.room,
            cut: self.camera.current_cut,
            system: self.re2.banks[0][0],
            player: u8::from(self.re2.flag(1, crate::scd2::host::STATUS_PLAYER)),
        }
    }
}

/// The original's three BGM channel banks (`g_SndBank`).
pub const BGM_CHANNELS: usize = 3;

/// The BGM state bit for `channel`, or zero when the channel is out of range.
fn channel_bit(channel: u8) -> u8 {
    1u8.checked_shl(u32::from(channel) + 3).unwrap_or(0)
}

/// The room-action handler an `item_aot_set` item id selects: maps use
/// `pickup_key_event` (0x0F), documents `set_room_event_flag` (0x0D) and
/// everything ordinary the pickup handler (4).
pub(crate) fn item_handler(item: u8) -> u8 {
    if item < ITEM_MAP_FIRST {
        HANDLER_ITEM
    } else if item <= ITEM_MAP_LAST {
        HANDLER_PICKUP_KEY
    } else {
        HANDLER_DOCUMENT
    }
}

/// The entity slot an `act_motion` target pair resolves to: type 0 the player,
/// type 1 enemy `index` (slot `index + 1`). Object models have no entity this
/// slice; item models resolve to their record position in `apply_act_motion`.
fn motion_target_slot(entity_type: u8, index: i16) -> Option<u8> {
    match entity_type {
        0 => Some(0),
        1 => u8::try_from(index)
            .ok()
            .and_then(|index| 1u8.checked_add(index))
            .filter(|slot| usize::from(*slot) < ENTITY_COUNT),
        _ => None,
    }
}

/// 12-bit angle from `from` to `to` on the XZ plane. Angle 0 faces +X and
/// increasing yaw turns towards -Z, the engine's movement convention.
fn angle_between(from: [i32; 3], to: [i32; 3]) -> u16 {
    let dx = (to[0] as i16).wrapping_sub(from[0] as i16);
    let dz = (to[2] as i16).wrapping_sub(from[2] as i16);
    if dx != 0 {
        let slope = (i32::from(dz) * 4096) / i32::from(dx);
        let angle = (f64::from(slope) / 4096.0).atan() * (2048.0 / std::f64::consts::PI);
        let quadrant = if dx < 0 { 0x800 } else { 0 };
        return ((-(quadrant + angle as i32)) as u32 & 0x0FFF) as u16;
    }
    ((if dz > 0 { 0x800 } else { 0 }) + 0x400) as u16
}

fn condition_result(value: bool) -> StepResult {
    if value {
        StepResult::Continue
    } else {
        StepResult::Finished
    }
}

fn operand_u8(operands: &[Operand], index: usize) -> u8 {
    operands.get(index).map_or(0, |operand| operand.value as u8)
}

fn operand_i8(operands: &[Operand], index: usize) -> i8 {
    operands.get(index).map_or(0, |operand| operand.value as i8)
}

fn operand_u16(operands: &[Operand], index: usize) -> u16 {
    operands
        .get(index)
        .map_or(0, |operand| operand.value as u16)
}

fn operand_i16(operands: &[Operand], index: usize) -> i16 {
    operands
        .get(index)
        .map_or(0, |operand| operand.value as i16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extreme_battles_doors_lead_to_the_letter_stages() {
        let mut game = GameState::default();
        assert_eq!(game.re2_door_stage(6), 6);
        game.re2
            .set_flag(0, crate::scd2::host::FG_SYSTEM_EXTREME, 1);
        let to = RoomId {
            stage: game.re2_door_stage(6),
            room: 0x14,
            ..game.id
        };
        assert_eq!((to.stage_char(), to.re2_stage()), ('f', 6));
        // The music's place is `scd_var_stage`'s: F14 is stage 5's room
        // 0x14, as `Snd_bgm_ck` and `plays_once` read it.
        game.id = to;
        assert_eq!(
            (game.re2_music_place().stage, game.re2_music_place().room),
            (5, 0x14)
        );
    }
    use crate::scd::ir::{Decoded, Insn, Scripts, Stream, StreamKind};
    use crate::scd::opcode::{actor_op, command_op, event_control_op, event_top_op, tween_op};
    use crate::scd::vm::EventVm;

    fn operands(values: &[i64]) -> Vec<Operand> {
        values
            .iter()
            .map(|&value| Operand {
                value,
                target: None,
            })
            .collect()
    }

    fn op(code: u8) -> &'static Op {
        command_op(code).unwrap()
    }

    #[test]
    fn a_captured_player_keeps_the_rotation_its_hold_wrote() {
        let mut state = GameState::new(RoomId::parse("2000").unwrap(), &RoomState::default());
        let held = crate::anim::Mat4x3 {
            r: crate::anim::rotation_matrix(0x200, 0x100, 0x40),
            t: [100, -200, 300],
        };
        state.hold_player_matrix(&held);
        assert_eq!(state.entities[0].pos, held.t);
        assert_eq!(state.player_matrix([1, 2, 3], 0x400).r, held.r);
        assert_eq!(state.player_matrix([1, 2, 3], 0x400).t, [1, 2, 3]);

        // Released, the facing builds the rotation again.
        state.entities[0].zone_flags &= !0x80;
        assert_eq!(
            state.player_matrix([1, 2, 3], 0x400),
            crate::anim::entity_matrix([1, 2, 3], 0x400)
        );
    }

    /// An RE 2 room's player stands on the matrix `RotMatrix` makes, which
    /// the simulation's parts hang from, and an RE 1 room's on RE 1's.
    #[test]
    fn the_players_matrix_is_in_the_rooms_games_arithmetic() {
        let mut state = game();
        for angle in [0, 0x123, 0xABC] {
            state.is_re2_room = false;
            let re1 = state.player_matrix([1, 2, 3], angle);
            assert_eq!(re1, crate::anim::entity_matrix([1, 2, 3], angle));
            state.is_re2_room = true;
            let m = crate::player2::rot_matrix([0, angle as i16, 0]);
            let body = crate::player2::Matrix { m, t: [1, 2, 3] };
            assert_eq!(state.player_matrix([1, 2, 3], angle), body.drawn());
            assert_ne!(re1, body.drawn(), "{angle:#x}");
        }
    }

    fn game() -> GameState {
        GameState::new(RoomId::parse("1001").unwrap(), &RoomState::default())
    }

    #[test]
    fn the_self_destruct_clock_counts_three_minutes_and_turns_red_for_the_last() {
        let mut game = GameState::new(RoomId::parse("3031").unwrap(), &RoomState::default());
        let word = usize::from(STATE_WORD_COUNTDOWN);
        game.state_words[word] = 0x7FFF;
        game.apply_flag(5, MSF2_COUNTDOWN_ACTIVE, 0);
        assert!(!game.tick_countdown());
        let hud = game.countdown_hud.clone().unwrap();
        assert_eq!((hud.text.as_str(), hud.red), (" 2:59:91", false));
        for _ in 0..29 {
            assert!(!game.tick_countdown());
        }
        let hud = game.countdown_hud.clone().unwrap();
        assert_eq!(
            hud.text, " 2:59:00",
            "the second's last tick: 29/-3+9, 30%10"
        );
        assert!(!game.tick_countdown());
        assert_eq!(game.state_words[word], 1);
        assert_eq!(game.countdown_hud.clone().unwrap().text, " 2:58:91");

        game.state_words[word] = 0x77;
        game.countdown_frame = 0;
        game.tick_countdown();
        assert!(!game.countdown_hud.clone().unwrap().red, "119 seconds in");
        game.state_words[word] = 0x78;
        game.tick_countdown();
        assert!(game.countdown_hud.clone().unwrap().red, "120 seconds in");

        // The second that reaches 180 ends it, without one more drawn.
        game.state_words[word] = 179;
        game.countdown_frame = 30;
        game.countdown_hud = None;
        game.player_flags = 0x12;
        assert!(game.tick_countdown());
        assert_eq!(game.countdown_hud, None);
        assert_eq!(game.player_flags, 0);
        assert!(game.flags[5].bit(MSF_PLAYER_DEAD));
        assert!(!game.flags[5].bit(MSF2_COUNTDOWN_ACTIVE));
        assert_eq!(game.take_fmv_request(), Some(2));
        assert!(game.countdown_at_explosion());
    }

    /// `Prim14` counts its cells from the top of the grid, where a space is
    /// 0x20 and a digit 0x30; a message's bytes start two rows further on.
    #[test]
    fn re2_clock_text_is_drawn_from_a_messages_bytes() {
        let hud = CountdownHud {
            text: " 1^09=8".to_string(),
            red: false,
        };
        assert_eq!(hud.message_text(0xA4), [0, 13, 58, 12, 21, 0xA4, 20]);
    }

    #[test]
    fn the_clock_runs_unseen_until_the_flag_and_stops_for_the_dead() {
        let mut game = GameState::new(RoomId::parse("3031").unwrap(), &RoomState::default());
        let word = usize::from(STATE_WORD_COUNTDOWN);
        for _ in 0..31 {
            assert!(!game.tick_countdown());
        }
        assert_eq!(game.state_words[word], 1, "it counts all game");
        assert_eq!(game.countdown_hud, None, "and shows nothing");
        game.state_words[word] = 179;
        game.countdown_frame = 30;
        assert!(!game.tick_countdown(), "no flag, no explosion");
        assert_eq!(game.state_words[word], 180);

        game.state_words[word] = 5;
        game.countdown_frame = 30;
        game.apply_flag(5, MSF_PLAYER_DEAD, 0);
        game.tick_countdown();
        assert_eq!(game.state_words[word], 5);
        assert_eq!(game.countdown_frame, 0, "the second restarts, then stays");
        game.tick_countdown();
        assert_eq!(game.countdown_frame, 0);
    }

    /// `Status`'s start (`0x501BD0`) before a pick-up's window: the weapon
    /// `St_exit` put down after a Valve Handle is in hand again and the
    /// slots' gap is closed, so the item goes after EASY's bullets.
    #[test]
    fn a_pick_ups_window_takes_the_weapon_up_and_closes_the_gap() {
        let stack = |id, quantity| InventoryItem { id, quantity };
        let mut game = GameState::new(
            RoomId::parse("1020").unwrap(),
            &crate::state::RoomState::default(),
        );
        game.is_re2_room = true;
        game.inventory = vec![stack(2, 18), stack(1, 1), stack(0, 0), stack(0x14, 120)];
        game.set_equipped(Some(2));
        game.re2.vars[crate::scd2::host::VAR_USED_ITEM] = 0x32;
        game.put_down_re2_equip();
        assert_eq!(game.equipped, None);
        game.open_re2_item_get(RoomAction {
            slot: 7,
            kind: RoomActionKind::Item,
            zone: [0; 4],
            sce: 2,
            handler: 0,
            flags: 0,
            params: [0x26, 1, 0, 0, 0, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        for _ in 0..ITEM_GET_CUT_TICK {
            game.tick_re2_item_get(status2::Input::default());
        }
        assert_eq!((game.equipped, game.equipped_slot), (Some(2), Some(0)));
        assert_eq!(game.re2.equip_stash, None);
        assert_eq!(
            game.inventory[..3],
            [stack(2, 18), stack(1, 1), stack(0x14, 120)]
        );
        game.set_re2_item(0x26, 1);
        assert_eq!(game.inventory[3], stack(0x26, 1));
    }

    /// `Set_item` (`0x502820`): a one-slot item takes the first empty slot,
    /// a two-slot weapon the first two, with every slot moved down two.
    #[test]
    fn set_re2_item_fills_the_first_gap_or_moves_the_slots_down() {
        let stack = |id, quantity| InventoryItem { id, quantity };
        // EASY's start: the bullets in slot 3, slot 2 empty.
        let easy = vec![stack(2, 18), stack(1, 1), stack(0, 0), stack(0x14, 120)];
        let mut game = GameState {
            is_re2_room: true,
            inventory: easy.clone(),
            equipped_slot: Some(0),
            ..Default::default()
        };
        game.set_re2_item(0x26, 1);
        assert_eq!(
            game.inventory,
            [stack(2, 18), stack(1, 1), stack(0x26, 1), stack(0x14, 120)]
        );
        // No gap: the next slot, and no slot once every one is held.
        game.set_re2_item(0x27, 1);
        assert_eq!(game.inventory[4], stack(0x27, 1));
        let capacity = game.inventory_capacity();
        game.inventory.resize(capacity, stack(0x23, 1));
        game.re2.door_locks = [0x1234_5678, 0x8765_4321];
        game.set_re2_item(0x28, 1);
        assert_eq!(game.inventory.len(), capacity);
        assert_eq!(game.item_count(0x28), 0);
        // It goes into the slot before the first: the doors' second word.
        assert_eq!(game.re2.door_locks, [0x1234_5678, 0x8700_0128]);

        // A two-slot weapon: the gap moves down with the rest.
        game.inventory = easy;
        game.set_re2_item(crate::player2::SMG, 100);
        assert_eq!(
            game.inventory,
            [
                stack(crate::player2::SMG, 100),
                stack(crate::player2::SMG, 100),
                stack(2, 18),
                stack(1, 1),
                stack(0, 0),
                stack(0x14, 120)
            ]
        );
        assert_eq!(game.equipped_slot, Some(2));
        // The last two slots fall off, an equipped one with its item.
        game.inventory = (0..capacity)
            .map(|slot| stack(0x20 + slot as u8, 1))
            .collect();
        game.equipped = Some(0x20 + capacity as u8 - 1);
        game.equipped_slot = Some(capacity - 1);
        game.set_re2_item(crate::player2::SPARK, 100);
        assert_eq!(game.inventory.len(), capacity);
        assert_eq!(game.inventory[2], stack(0x20, 1));
        assert_eq!(
            game.inventory[capacity - 1],
            stack(0x20 + capacity as u8 - 3, 1)
        );
        assert_eq!((game.equipped, game.equipped_slot), (None, None));
    }

    /// `Sort_item` (`0x502690`) closes the first gap and moves the equipped
    /// slot with its item: after `Sce_Item_lost`, which clears a whole
    /// slot, and after a reload that empties a stack before the weapon.
    #[test]
    fn a_closed_gap_moves_the_equipped_slot_with_its_item() {
        let stack = |id, quantity| InventoryItem { id, quantity };
        let mut game = GameState {
            is_re2_room: true,
            equipped: Some(3),
            equipped_weapon_id: 3,
            equipped_slot: Some(2),
            inventory: vec![
                stack(0x30, 1),
                stack(RE2_HANDGUN_BULLETS, 5),
                stack(3, 2),
                stack(RE2_HANDGUN_BULLETS, 30),
            ],
            ..Default::default()
        };
        game.lose_re2_item(0x30);
        assert_eq!(game.inventory[1], stack(3, 2));
        assert_eq!(game.equipped_slot, Some(1));
        // Not held: the sort still runs, on no gap.
        game.lose_re2_item(0x31);
        assert_eq!(game.inventory.len(), 3);
        // The first stack of rounds goes whole into the handgun.
        game.re2.player.reloaded = true;
        game.re2_settle_ammo();
        assert_eq!(
            game.inventory,
            [stack(3, 7), stack(RE2_HANDGUN_BULLETS, 30)]
        );
        assert_eq!(game.equipped_slot, Some(0));
        // The whole slot goes, whatever its count.
        game.lose_re2_item(RE2_HANDGUN_BULLETS);
        assert_eq!(game.inventory, [stack(3, 7)]);
    }

    /// `Sce_item_ck_lost`: rooms 401 and 601 take one use of an item.
    #[test]
    fn spending_an_item_takes_uses_and_frees_the_slot_at_none() {
        let stack = |id, quantity| InventoryItem { id, quantity };
        let mut game = GameState {
            is_re2_room: true,
            equipped: Some(2),
            equipped_weapon_id: 2,
            equipped_slot: Some(1),
            inventory: vec![stack(0x1F, 2), stack(2, 18), stack(1, 1)],
            ..Default::default()
        };
        // Uses left: the count alone changes.
        game.spend_re2_item(0x1F, 1);
        assert_eq!(game.inventory, [stack(0x1F, 1), stack(2, 18), stack(1, 1)]);
        assert_eq!(game.equipped_slot, Some(1));
        // The last one: the slot goes and `Sort_item` moves the rest up,
        // the held slot with its weapon.
        game.spend_re2_item(0x1F, 1);
        assert_eq!(game.inventory, [stack(2, 18), stack(1, 1)]);
        assert_eq!(game.equipped_slot, Some(0));
    }

    /// With the item not held `Sce_item_ck_lost` doesn't reach `Sort_item`
    /// (`Sce_Item_lost` does); held, it sorts whether or not its slot went;
    /// and the count is a byte, so more uses than are held wrap it.
    #[test]
    fn spending_an_item_sorts_only_when_it_is_held() {
        let stack = |id, quantity| InventoryItem { id, quantity };
        // EASY's start: a gap before the handgun.
        let easy = || GameState {
            is_re2_room: true,
            equipped_slot: Some(3),
            inventory: vec![stack(1, 1), stack(0x62, 2), stack(0, 0), stack(2, 18)],
            ..Default::default()
        };
        let mut game = easy();
        game.spend_re2_item(0x1F, 1);
        assert_eq!(game.inventory, easy().inventory, "not held: nothing");
        assert_eq!(game.equipped_slot, Some(3));

        game.spend_re2_item(0x62, 1);
        assert_eq!(game.inventory, [stack(1, 1), stack(0x62, 1), stack(2, 18)]);
        assert_eq!(game.equipped_slot, Some(2));

        game.spend_re2_item(0x62, 3);
        assert_eq!(game.inventory[1], stack(0x62, 254), "1 - 3 as a byte");
    }

    /// `Sort_item` moves the slot `St_exit` put down as it moves the held
    /// one: the handgun put down in slot 1 for a used Valve Handle is taken
    /// up again from slot 0 once the item before it has gone.
    #[test]
    fn sort_item_moves_the_slot_that_was_put_down() {
        let stack = |id, quantity| InventoryItem { id, quantity };
        let mut game = GameState {
            is_re2_room: true,
            equipped: Some(2),
            equipped_weapon_id: 2,
            equipped_slot: Some(1),
            inventory: vec![stack(0x1F, 1), stack(2, 18), stack(1, 1)],
            ..Default::default()
        };
        game.re2.vars[crate::scd2::host::VAR_USED_ITEM] = 0x32;
        game.put_down_re2_equip();
        assert_eq!(game.re2.equip_stash, Some((Some(2), Some(1))));
        assert_eq!(game.equipped, None);

        game.spend_re2_item(0x1F, 1);
        assert_eq!(game.inventory, [stack(2, 18), stack(1, 1)]);
        assert_eq!(game.re2.equip_stash, Some((Some(2), Some(0))));

        // A gap after the slot that was put down leaves it.
        game.lose_re2_item(1);
        assert_eq!(game.re2.equip_stash, Some((Some(2), Some(0))));
    }

    /// `Sort_item` closes the first gap, not the one just made: an item
    /// that isn't held still sorts, and a reload that empties its stack
    /// after an earlier gap leaves the stack's own slot empty.
    #[test]
    fn sort_item_closes_the_first_gap_whichever_was_made() {
        let stack = |id, quantity| InventoryItem { id, quantity };
        // EASY's start, the gap before the bullets.
        let mut game = GameState {
            is_re2_room: true,
            equipped_slot: Some(3),
            inventory: vec![stack(1, 1), stack(0x26, 1), stack(0, 0), stack(2, 18)],
            ..Default::default()
        };
        game.lose_re2_item(0x31);
        assert_eq!(game.inventory, [stack(1, 1), stack(0x26, 1), stack(2, 18)]);
        assert_eq!(game.equipped_slot, Some(2));

        let mut game = GameState {
            is_re2_room: true,
            equipped: Some(3),
            equipped_weapon_id: 3,
            equipped_slot: Some(0),
            inventory: vec![
                stack(3, 2),
                stack(0, 0),
                stack(RE2_HANDGUN_BULLETS, 5),
                stack(0x30, 1),
            ],
            ..Default::default()
        };
        game.re2.player.reloaded = true;
        game.re2_settle_ammo();
        assert_eq!(game.inventory, [stack(3, 7), stack(0, 0), stack(0x30, 1)]);
        assert_eq!(game.equipped_slot, Some(0));
    }

    /// The empty slots a rebuild drops take the equipped slot up with them.
    #[test]
    fn a_rebuild_keeps_the_equipped_slot_on_its_item() {
        let stack = |id, quantity| InventoryItem { id, quantity };
        let mut game = GameState {
            equipped_slot: Some(3),
            inventory: vec![stack(0, 0), stack(1, 1), stack(0, 0), stack(2, 18)],
            ..Default::default()
        };
        game.rebuild_slots();
        assert_eq!(game.inventory, [stack(1, 1), stack(2, 18)]);
        assert_eq!(game.equipped_slot, Some(1));
    }

    /// `Set_iwork_num` (`0x502500`): a shot and a reload write the count
    /// of a two-slot weapon to both its slots, whichever half is equipped.
    #[test]
    fn a_two_slot_weapons_count_is_kept_in_both_slots() {
        let stack = |id, quantity| InventoryItem { id, quantity };
        for equipped in [0, 1] {
            let mut game = GameState {
                equipped_weapon_id: crate::player2::SMG,
                equipped_slot: Some(equipped),
                inventory: vec![
                    stack(crate::player2::SMG, 50),
                    stack(crate::player2::SMG, 50),
                    stack(2, 18),
                    stack(re2_ammo(crate::player2::SMG).0, 30),
                ],
                ..Default::default()
            };
            game.re2.player.fired = true;
            game.re2.player.spent = 4;
            game.re2_settle_ammo();
            assert_eq!(
                game.inventory[..3],
                [
                    stack(crate::player2::SMG, 45),
                    stack(crate::player2::SMG, 45),
                    stack(2, 18)
                ],
                "equipped slot {equipped}"
            );
            game.re2.player.reloaded = true;
            game.re2_settle_ammo();
            // The thirty spare rounds go in, and their empty stack goes;
            // the one-slot item beside the weapon keeps its own count.
            assert_eq!(
                game.inventory,
                [
                    stack(crate::player2::SMG, 75),
                    stack(crate::player2::SMG, 75),
                    stack(2, 18)
                ],
                "equipped slot {equipped}"
            );
        }
        // A weapon held in one slot (mark 0) writes that slot alone.
        let mut game = GameState {
            inventory: vec![stack(crate::player2::SMG, 50), stack(2, 18)],
            ..Default::default()
        };
        game.inventory[0].quantity = 7;
        game.sync_re2_wide(0);
        game.sync_re2_wide(1);
        game.sync_re2_wide(9);
        assert_eq!(
            game.inventory,
            [stack(crate::player2::SMG, 7), stack(2, 18)]
        );
    }

    #[test]
    fn a_re2_reload_fills_up_to_a_magazine_and_spends_the_stack() {
        let mut game = GameState {
            equipped_weapon_id: 3,
            inventory: vec![
                InventoryItem { id: 3, quantity: 1 },
                InventoryItem {
                    id: RE2_HANDGUN_BULLETS,
                    quantity: 20,
                },
            ],
            ..Default::default()
        };
        game.re2.player.fired = true;
        game.re2_settle_ammo();
        assert_eq!(game.item_count(3), 0);
        assert!(!game.re2_weapon().loaded);
        assert!(game.re2_weapon().spare);

        game.re2.player.reloaded = true;
        game.re2_settle_ammo();
        assert_eq!(game.item_count(3), 13);
        assert_eq!(game.item_count(RE2_HANDGUN_BULLETS), 7);

        game.re2.player.reloaded = true;
        game.re2_settle_ammo();
        assert_eq!(game.item_count(3), 20);
        assert_eq!(game.inventory.len(), 1, "the empty stack is gone");
        assert!(!game.re2_weapon().spare);
    }

    /// `Tama_ck_i` and `Tama_decrease_i` with the weapon's bit of the extras
    /// word up (the status screen's Konami code): an empty handgun is
    /// loaded and a shot takes nothing; with the bit down it spends.
    #[test]
    fn a_re2_weapon_with_its_extras_bit_never_runs_out() {
        let mut game = GameState {
            equipped_weapon_id: 3,
            inventory: vec![InventoryItem { id: 3, quantity: 0 }],
            ..Default::default()
        };
        assert!(!game.re2_weapon().loaded);
        game.re2.extras = 0xFFFF_FF00;
        assert!(game.re2_weapon().loaded && game.re2_weapon().infinite);
        game.inventory[0].quantity = 5;
        game.re2.player.fired = true;
        game.re2_settle_ammo();
        assert_eq!(game.item_count(3), 5);
        // The code's second entry: the word's 0x1 and the gatling gun's.
        game.re2.extras = 1 | 0x2000;
        assert!(!game.re2_weapon().infinite);
        game.re2.player.fired = true;
        game.re2_settle_ammo();
        assert_eq!(game.item_count(3), 4);
        // No slot holds the weapon: `0x691F68` is 0x80, so the bit isn't read.
        game.re2.extras = 0xFFFF_FF00;
        game.inventory.clear();
        assert!(!game.re2_weapon().loaded);
    }

    /// The gate of the aim's turn to an enemy: `0x98E9C4 & 1`, and
    /// ARRANGE MODE's `fg_system` bit.
    #[test]
    fn the_extras_lowest_bit_and_arrange_mode_leave_the_aim_free() {
        let mut game = GameState::default();
        assert!(!game.re2_weapon().free_aim);
        game.re2.extras = 0xFFFF_FF00;
        assert!(!game.re2_weapon().free_aim);
        game.re2.extras = 1;
        assert!(game.re2_weapon().free_aim);
        game.re2.extras = 0;
        game.re2.start_new_game(false, false, true);
        assert!(game.re2_weapon().free_aim);
    }

    /// `Tama_reload` with `Item_data_tbl`'s loads: six for the Colt and
    /// fifteen for the Beretta, both of the handgun bullets.
    #[test]
    fn a_re2_colt_loads_six_and_a_beretta_fifteen_handgun_rounds() {
        for (weapon, load) in [(crate::player2::COLT, 6), (crate::player2::BERETTA, 15)] {
            let mut game = GameState {
                equipped_weapon_id: weapon,
                inventory: vec![
                    InventoryItem {
                        id: weapon,
                        quantity: 0,
                    },
                    InventoryItem {
                        id: RE2_HANDGUN_BULLETS,
                        quantity: 40,
                    },
                ],
                ..Default::default()
            };
            assert!(game.re2_weapon().spare);
            game.re2.player.reloaded = true;
            game.re2_settle_ammo();
            assert_eq!(game.item_count(weapon), load);
            assert_eq!(game.item_count(RE2_HANDGUN_BULLETS), 40 - load);
        }
    }

    /// `Item_data_tbl` and `Mix_null`: the sub-machine gun loads a hundred
    /// machine gun bullets and the flamethrower a hundred of fuel, and the
    /// rounds a burst spent come off the gun.
    #[test]
    fn a_re2_burst_spends_its_rounds_and_reloads_a_hundred() {
        for (weapon, ammo) in [
            (crate::player2::SMG, 0x1B),
            (crate::player2::FLAMETHROWER, 0x17),
        ] {
            assert_eq!(re2_ammo(weapon), (ammo, 100));
            let mut game = GameState {
                equipped_weapon_id: weapon,
                inventory: vec![
                    InventoryItem {
                        id: weapon,
                        quantity: 2,
                    },
                    InventoryItem {
                        id: ammo,
                        quantity: 250,
                    },
                ],
                ..Default::default()
            };
            assert_eq!(game.re2_weapon().rounds, 2);
            game.re2.player.spent = 2;
            game.re2_settle_ammo();
            assert_eq!(game.item_count(weapon), 0);
            assert_eq!(game.re2.player.spent, 0);
            game.re2.player.reloaded = true;
            game.re2_settle_ammo();
            assert_eq!(game.item_count(weapon), 100);
            assert_eq!(game.item_count(ammo), 150);
        }
    }

    /// `Mix_null` gives the spark shot item 0x1C to load, a hundred at a time
    /// (`Item_data_tbl`), and `Tama_ck_i` wants more than two rounds in it:
    /// with one or two the hold reloads, or clicks with none to load.
    #[test]
    fn a_re2_spark_shot_fires_on_three_and_loads_its_own() {
        let spark = crate::player2::SPARK;
        assert_eq!(re2_ammo(spark), (0x1C, 100));
        for (rounds, loaded) in [(1, false), (2, false), (3, true), (0xFF, true)] {
            let mut game = GameState {
                equipped_weapon_id: spark,
                inventory: vec![InventoryItem {
                    id: spark,
                    quantity: rounds,
                }],
                ..Default::default()
            };
            let weapon = game.re2_weapon();
            assert_eq!(weapon.loaded, loaded, "{rounds} rounds");
            assert!(!weapon.spare, "no 0x1C, nothing to load");
            game.inventory.push(InventoryItem {
                id: 0x1C,
                quantity: 150,
            });
            assert!(game.re2_weapon().spare);
        }
    }

    /// `Tama_reload_ck` never reloads the rocket launcher, whatever the
    /// inventory has; its shot takes one, from four to none.
    #[test]
    fn a_re2_rocket_launcher_never_reloads_and_fires_one_a_shot() {
        let rocket = crate::player2::ROCKET;
        let mut game = GameState {
            equipped_weapon_id: rocket,
            inventory: vec![
                InventoryItem {
                    id: rocket,
                    quantity: 1,
                },
                InventoryItem {
                    id: RE2_HANDGUN_BULLETS,
                    quantity: 30,
                },
            ],
            ..Default::default()
        };
        let weapon = game.re2_weapon();
        assert!(weapon.loaded && !weapon.spare);
        game.re2.player.fired = true;
        game.re2_settle_ammo();
        assert_eq!(game.item_count(rocket), 0);
        let weapon = game.re2_weapon();
        assert!(!weapon.loaded && !weapon.spare);
    }

    #[test]
    fn a_re2_shotgun_reloads_from_its_own_shells() {
        let mut game = GameState {
            equipped_weapon_id: 7,
            inventory: vec![
                InventoryItem { id: 7, quantity: 0 },
                InventoryItem {
                    id: RE2_HANDGUN_BULLETS,
                    quantity: 20,
                },
                InventoryItem {
                    id: 0x15,
                    quantity: 7,
                },
            ],
            ..Default::default()
        };
        assert!(game.re2_weapon().spare);
        game.re2.player.reloaded = true;
        game.re2_settle_ammo();
        assert_eq!(game.item_count(7), 5);
        assert_eq!(game.item_count(0x15), 2);
        assert_eq!(game.item_count(RE2_HANDGUN_BULLETS), 20);
    }

    /// `Item_data_tbl` and `Mix_null`: the bowgun reloads 18 of its own bolts.
    #[test]
    fn the_re2_bowgun_reloads_eighteen_of_its_bolts() {
        let bow = crate::bow2::BOW;
        let stack = |id, quantity| InventoryItem { id, quantity };
        let mut game = GameState {
            equipped_weapon_id: bow,
            inventory: vec![stack(bow, 0), stack(RE2_HANDGUN_BULLETS, 30)],
            ..Default::default()
        };
        assert!(!game.re2_weapon().spare, "bullets aren't its ammunition");

        game.inventory.push(stack(0x1D, 30));
        assert!(game.re2_weapon().spare);
        game.re2.player.reloaded = true;
        game.re2_settle_ammo();
        assert_eq!(game.item_count(bow), 18);
        assert_eq!(game.item_count(0x1D), 12);
        assert_eq!(game.item_count(RE2_HANDGUN_BULLETS), 30);
    }

    /// `pl_mv05_w1_t1` never reloads weapons 9 to 0xB, whatever the player
    /// carries.
    #[test]
    fn the_re2_grenade_launcher_never_reloads() {
        for launcher in [9, 0x0A, 0x0B] {
            let mut inventory = vec![InventoryItem {
                id: launcher,
                quantity: 0,
            }];
            for id in [RE2_HANDGUN_BULLETS, 0x18, 0x19, 0x1A] {
                inventory.push(InventoryItem { id, quantity: 6 });
            }
            let game = GameState {
                equipped_weapon_id: launcher,
                inventory,
                ..Default::default()
            };
            let weapon = game.re2_weapon();
            assert!(!weapon.loaded && !weapon.spare);
        }
    }

    #[test]
    fn two_stacks_of_one_item_merge_through_the_combine_tables() {
        // Two ink-ribbon slots merge up to the 0xFA cap. They cannot be built
        // through `add_item` (that already merges stacks), so push both.
        let mut state = game();
        for _ in 0..2 {
            state.inventory.push(InventoryItem {
                id: 0x2F,
                quantity: 3,
            });
        }
        let result = state.combine_slots(0, 1);
        assert!(matches!(result, CombineResult::Applied { .. }));
        assert_eq!(state.inventory.len(), 1);
        assert_eq!(state.inventory[0].quantity, 3 + 3);
    }

    #[test]
    fn the_ammunition_transfer_truncates_to_seven_bits_only_when_authentic() {
        assert_eq!(combine_count(200, false), 200);
        assert_eq!(combine_count(200, true), 72);
    }

    #[test]
    fn two_herbs_without_a_recipe_are_their_own_result() {
        let mut state = game();
        state.add_item(0x43, 1); // red herb
        state.add_item(0x45, 1); // blue herb
        assert_eq!(state.combine_slots(0, 1), CombineResult::HerbNoRecipe);
        assert_eq!(state.inventory.len(), 2);
    }

    #[test]
    fn combine_check_defers_herbs_and_applies_other_recipes() {
        // The menu MOVE confirm checks first: a herb mix is only validated so
        // the 0xF5 prompt can ask, while an ordinary recipe applies at once.
        let mut state = game();
        state.add_item(0x44, 1); // green herb
        state.add_item(0x43, 1); // red herb
        assert_eq!(
            state.combine_check(0, 1),
            CombineCheck::Herb { chemical: false }
        );
        assert_eq!(state.inventory.len(), 2, "the herb mix waits for Yes");
        assert_eq!(state.inventory[0].id, 0x44);
        assert_eq!(state.inventory[1].id, 0x43);
        assert!(matches!(
            state.combine_slots(0, 1),
            CombineResult::Applied { herb: true, .. }
        ));

        let mut state = game();
        state.add_item(0x02, 1); // Beretta
        state.add_item(0x0B, 30); // handgun ammo
        assert_eq!(state.combine_check(0, 1), CombineCheck::Applied);
        assert_eq!(state.inventory[0].quantity, 15, "the ammo applied now");
        assert_eq!(state.inventory[1].quantity, 16);
    }

    fn insn(offset: usize, op: &'static Op, decoded: Decoded, len: usize, values: &[i64]) -> Insn {
        Insn {
            offset,
            op: op.op,
            bytes: vec![op.op; len],
            decoded,
            operands: operands(values),
        }
    }

    fn event_insn(offset: usize, op: &'static Op, len: usize, values: &[i64]) -> Insn {
        insn(offset, op, Decoded::Event(op), len, values)
    }

    fn actor_insn(offset: usize, op: &'static Op, len: usize, values: &[i64]) -> Insn {
        insn(offset, op, Decoded::Actor(op), len, values)
    }

    fn tween_insn(offset: usize, op: &'static Op, len: usize, values: &[i64]) -> Insn {
        insn(offset, op, Decoded::Tween(op), len, values)
    }

    fn control_insn(offset: usize, op: &'static Op, len: usize, values: &[i64]) -> Insn {
        insn(offset, op, Decoded::Control(op), len, values)
    }

    fn event_scripts(events: Vec<Vec<Insn>>) -> Scripts {
        Scripts {
            events: events
                .into_iter()
                .enumerate()
                .map(|(index, insns)| Stream {
                    kind: StreamKind::Event(index as u8),
                    offset: 0,
                    insns,
                    trailing: Vec::new(),
                })
                .collect(),
            ..Scripts::default()
        }
    }

    #[test]
    fn constructor_seeds_the_identity_bytes() {
        let state = game();
        assert_eq!(state.state_bytes[0], 1);
        assert_eq!(state.state_bytes[1], 0);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_ROOM_CAMERA)], 0);
        assert_eq!(state.state_bytes[3], 0x1F);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_CHARACTER)], 1);
        assert_eq!(state.camera, CameraState::default());
        assert_eq!(state.frame, 0);
    }

    #[test]
    fn setb_2_moves_the_camera() {
        let mut state = game();
        state.set_byte(STATE_BYTE_ROOM_CAMERA, 4);
        assert_eq!(state.camera.current_cut, 4);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_ROOM_CAMERA)], 4);
    }

    #[test]
    fn flag_bits_are_msb_first() {
        let mut bank = FlagBank::new();
        assert!(!bank.bit(0));
        assert!(bank.apply(0, 0));
        assert_eq!(bank.byte(3), 0x80);
        assert!(bank.bit(0));
        assert!(bank.apply(0, 1));
        assert_eq!(bank.byte(3), 0x00);
        assert!(!bank.bit(0));
        assert!(bank.apply(0, 2));
        assert!(bank.bit(0));
        assert!(bank.apply(0, 2));
        assert!(!bank.bit(0));

        assert!(bank.apply(31, 0));
        assert_eq!(bank.byte(0), 0x01);
        assert!(bank.bit(31));

        assert!(bank.apply(0x20, 0));
        assert_eq!(bank.byte(7), 0x80);
        assert!(bank.bit(0x20));

        assert!(bank.apply(0xE0, 0));
        assert_eq!(bank.byte(31), 0x80);
        assert!(bank.bit(0xE0));

        assert!(!bank.apply(0, 3));
        assert_eq!(bank.byte(3), 0x00);
    }

    #[test]
    fn ck_is_true_when_the_bit_differs_from_expected() {
        let mut state = game();
        assert!(!state.flag_test(0, 0, false));
        assert!(state.flag_test(0, 0, true));
        assert!(state.apply_flag(0, 0, 0));
        assert!(state.flag_test(0, 0, false));
        assert!(!state.flag_test(0, 0, true));
        assert!(!state.flag_test(10, 0, true));
        assert!(!state.flag_test(10, 0, false));
    }

    #[test]
    fn bank_six_addresses_the_message_words() {
        let mut state = game();
        // Selector 23 is the dword's MSB-first mask 0x100 of `message_flags`;
        // the initial seed has it set.
        assert!(state.flag_test(6, 23, false), "0xFD3F has bit 8 set");
        assert!(state.apply_flag(6, 23, 1), "the controls clear");
        assert_eq!(state.message_flags & MESSAGE_FLAG_CONTROLS, 0);
        assert!(!state.flag_test(6, 23, false), "the clear is visible to ck");
        assert!(state.apply_flag(6, 23, 0), "the controls restore");
        assert_ne!(state.message_flags & MESSAGE_FLAG_CONTROLS, 0);
        // Selector 29 is the dword's MSB-first mask 0x4 (the monster-think
        // bit); selector 28 is 0x8 (the effects bit).
        assert!(state.apply_flag(6, 29, 1));
        assert_eq!(state.message_flags & MESSAGE_FLAG_MONSTERS, 0);
        assert!(state.apply_flag(6, 28, 1));
        assert_eq!(state.message_flags & MESSAGE_FLAG_EFFECTS, 0);
        // Selectors 0..=15 address the adjacent short-word backup.
        assert!(state.apply_flag(6, 0, 1));
        assert_eq!(state.short_message_flags & 0x8000, 0, "sel 0 sets MSB");
        assert!(state.apply_flag(6, 0, 0));
        assert_eq!(state.short_message_flags & 0x8000, 0x8000);
        // A selector past the first dword does not alias the message words;
        // the port parks it in the standalone bank instead of writing past
        // them.
        let before = (state.message_flags, state.short_message_flags);
        assert!(state.apply_flag(6, 0x25, 0));
        assert_eq!((state.message_flags, state.short_message_flags), before);
    }

    #[test]
    fn cmpb_uses_the_shared_mode_table() {
        let mut state = game();
        state.state_bytes[5] = 10;
        assert!(state.compare_byte(5, 0, 10));
        assert!(!state.compare_byte(5, 0, 11));
        assert!(state.compare_byte(5, 1, 9));
        assert!(!state.compare_byte(5, 1, 10));
        assert!(state.compare_byte(5, 2, 10));
        assert!(!state.compare_byte(5, 2, 11));
        assert!(state.compare_byte(5, 3, 11));
        assert!(!state.compare_byte(5, 3, 10));
        assert!(state.compare_byte(5, 4, 10));
        assert!(!state.compare_byte(5, 4, 9));
        assert!(state.compare_byte(5, 5, 9));
        assert!(!state.compare_byte(5, 5, 10));
        assert!(!state.compare_byte(5, 6, 10));
    }

    #[test]
    fn cmpw_compares_unsigned_state_words() {
        let mut state = game();
        state.state_words[4] = 300;
        assert!(state.compare_word(4, 0, 300));
        assert!(!state.compare_word(4, 0, 299));
        assert!(state.compare_word(4, 1, 299));
        assert!(!state.compare_word(4, 1, 300));
        assert!(state.compare_word(4, 2, 300));
        assert!(state.compare_word(4, 3, 301));
        assert!(state.compare_word(4, 4, 300));
        assert!(state.compare_word(4, 5, 299));

        state.state_words[6] = 1;
        assert!(!state.compare_word(6, 1, -1));
        assert!(state.compare_word(6, 3, -1));
    }

    #[test]
    fn conditions_report_continue_and_finished() {
        let mut state = game();
        state.state_bytes[1] = 5;
        let mut host = ScdGameHost::new(&mut state);
        assert_eq!(
            host.on_flags(op(0x06), &operands(&[1, 0, 5])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flags(op(0x06), &operands(&[1, 0, 4])),
            StepResult::Finished
        );
        assert_eq!(
            host.on_flags(op(0x04), &operands(&[0, 3, 0])),
            StepResult::Finished
        );
        assert_eq!(
            host.on_flags(op(0x04), &operands(&[0, 3, 1])),
            StepResult::Continue
        );
    }

    #[test]
    fn spd_add_writes_the_posy_floor_reference_not_the_position() {
        // `cmd_player_posy_add` (0x45) adjusts `g_playerEntity.posY` (entity
        // +0x8E), the floor reference the shadow pass reads. Applying it to
        // the transform doubled ROOM310's elevator ride and overshot the
        // destination floor.
        let mut state = game();
        state.entities[0].pos = [100, 200, 300];
        state.entities[0].floor_step = 7;
        let mut host = ScdGameHost::new(&mut state);
        assert_eq!(
            host.on_player(op(0x45), &operands(&[0xF8])),
            StepResult::Continue
        );
        assert_eq!(host.state().entities[0].pos, [100, 200, 300]);
        assert_eq!(host.state().entities[0].floor_step, -1);

        // `spd_set` (0x41) writes the same word for the player selector.
        assert_eq!(
            host.on_enemy(op(0x41), &operands(&[0, 2500])),
            StepResult::Continue
        );
        assert_eq!(host.state().entities[0].pos, [100, 200, 300]);
        assert_eq!(host.state().entities[0].floor_step, 2500);
    }

    #[test]
    fn setb_and_setw_write_the_state_blocks() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_flags(op(0x08), &operands(&[7, 42, 0])),
                StepResult::Continue
            );
            assert_eq!(host.state().state_bytes[7], 42);
            assert_eq!(
                host.on_flags(op(0x31), &operands(&[9, 0x1234])),
                StepResult::Continue
            );
            assert_eq!(host.state().state_words[9], 0x1234);
            host.on_flags(op(0x08), &operands(&[200, 1, 0]));
            host.on_flags(op(0x31), &operands(&[40, 1]));
        }
        assert_eq!(state.state_bytes[7], 42);
        assert_eq!(state.state_words[9], 0x1234);
    }

    #[test]
    fn cutnext_cutcurr_and_cut_auto_move_and_lock_the_camera() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_camera(op(0x09), &operands(&[3])),
                StepResult::Continue
            );
            assert_eq!(host.state().camera.current_cut, 3);
            assert_eq!(host.state().camera.saved_cut, Some(0));
            assert!(host.state().camera.locked);

            assert_eq!(
                host.on_camera(op(0x0A), &operands(&[0])),
                StepResult::Continue
            );
            assert_eq!(host.state().camera.current_cut, 0);
            assert_eq!(host.state().camera.saved_cut, None);
            assert!(!host.state().camera.locked);

            host.on_camera(op(0x23), &operands(&[1]));
            assert!(host.state().camera.locked);
            host.on_camera(op(0x23), &operands(&[0]));
            assert!(!host.state().camera.locked);
        }
        assert_eq!(state.camera.current_cut, 0);
    }

    #[test]
    fn a_long_message_carries_the_high_byte_of_its_id_word() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_message(op(0x53), &operands(&[0, 0x186, 79])),
                StepResult::Continue
            );
        }
        assert_eq!(state.message.id, Some(0x86));
        assert_eq!(state.message.id_word(), Some(0x186));
        assert_eq!(state.message.pause, 79);
        // A short message has none.
        state.message = Default::default();
        state.show_message(0x86, 0);
        assert_eq!(state.message.id_word(), Some(0x86));
    }

    #[test]
    fn message_sets_id_pause_and_active() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_message(op(0x0B), &operands(&[170, 79])),
                StepResult::Continue
            );
            assert_eq!(host.state().message.id, Some(170));
            assert_eq!(host.state().message.pause, 79);
            assert!(host.state().message.active);
            assert_eq!(host.state().message.menu_choice_id(), 0x80);
        }
        assert_eq!(
            state.state_bytes[usize::from(STATE_BYTE_MENU_CHOICE)],
            0x80,
            "the scripts observe the window through cmpb 5"
        );
    }

    /// Encode room messages in the RDT block format: a `u16` offset table
    /// followed by the streams.
    fn room_message_block(messages: &[&[u8]]) -> Vec<u8> {
        let mut block = Vec::new();
        let mut offset = (messages.len() * 2) as u16;
        for message in messages {
            block.extend_from_slice(&offset.to_le_bytes());
            offset += message.len() as u16;
        }
        for message in messages {
            block.extend_from_slice(message);
        }
        block
    }

    fn room_with_messages(messages: &[&[u8]]) -> RoomState {
        RoomState {
            messages: Some(room_message_block(messages)),
            ..RoomState::default()
        }
    }

    /// Drive a room message to the yes/no prompt and confirm it.
    fn confirm_yes_no(state: &mut GameState, room: &RoomState) {
        let text = Text::default();
        for _ in 0..2_000 {
            state.update_message(MessageInput::default(), room, &text);
            if state.message.phase() == crate::message::MessagePhase::YesNo {
                break;
            }
        }
        assert_eq!(
            state.message.phase(),
            crate::message::MessagePhase::YesNo,
            "message never reached the yes/no prompt"
        );
        state.update_message(
            MessageInput {
                action: true,
                ..MessageInput::default()
            },
            room,
            &text,
        );
    }

    #[test]
    fn update_message_resolves_room_bytes_and_releases_cmpb_five() {
        let mut state = game();
        let room = room_with_messages(&[&[0x0C, 0x01, 0x00]]);
        state.show_message(0, 7);
        assert!(state.message.active);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_MENU_CHOICE)], 0x80);
        assert!(state.compare_byte(STATE_BYTE_MENU_CHOICE, 0, 0x80));

        let text = Text::default();
        for _ in 0..2 {
            state.update_message(MessageInput::default(), &room, &text);
        }
        assert_eq!(
            state.message.phase(),
            crate::message::MessagePhase::WaitInput
        );
        assert!(state.compare_byte(STATE_BYTE_MENU_CHOICE, 0, 0x80));

        state.update_message(
            MessageInput {
                action: true,
                ..MessageInput::default()
            },
            &room,
            &text,
        );
        assert!(!state.message.active);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_MENU_CHOICE)], 0);
        assert!(state.compare_byte(STATE_BYTE_MENU_CHOICE, 0, 0));
    }

    /// `Mess_disp` writes `Key` for a press it takes, confirm or cancel, and
    /// not when state 6 closes the message on its own time under a held key.
    #[test]
    fn an_re2_message_spends_the_press_it_takes_in_the_key_word() {
        let room = room_with_messages(&[&[0x0C, 0x01, 0x00], &[0x0C, 0x01, 0x03]]);
        let text = Text::default();
        let confirm = MessageInput {
            action: true,
            ..MessageInput::default()
        };
        let cancel = MessageInput {
            cancel: true,
            ..MessageInput::default()
        };
        for (message, press, key) in [(0, confirm, 0xFFFF), (0, cancel, 0xFFFF), (1, confirm, 1)] {
            let mut state = game();
            state.is_re2_room = true;
            state.show_message(message, 0);
            state.re2.key = 1;
            if message == 0 {
                for _ in 0..4 {
                    state.update_message(MessageInput::default(), &room, &text);
                }
                assert_eq!(state.re2.key, 1);
            }
            for _ in 0..20 {
                state.update_message(press, &room, &text);
            }
            assert!(!state.message.active);
            assert_eq!(state.re2.key, key);
        }
    }

    #[test]
    fn show_message_refuses_while_one_is_up() {
        let mut state = game();
        state.show_message(0xAA, 1);
        state.show_message(0xBB, 2);
        assert_eq!(state.message.id, Some(0xAA));
        assert_eq!(state.message.pause, 1);
    }

    #[test]
    fn message_pause_word_masks_and_restores_the_player_state_flags() {
        let room = room_with_messages(&[&[0x0C, 0x01, 0x00]]);
        let text = Text::default();
        let mut state = game();
        assert!(!state.message_locks_controls());
        assert_eq!(state.message_flags, MESSAGE_FLAGS_INITIAL);

        // 0xFF masks the whole low byte, clearing the player-state bit 0:
        // the state machine locks until the window dismisses, then the flags
        // are restored.
        state.show_message(0, 0xFF);
        assert!(state.message_locks_controls());
        assert_eq!(state.message_flags & MESSAGE_FLAG_PLAYER_STATE, 0);
        for _ in 0..4 {
            state.update_message(MessageInput::default(), &room, &text);
        }
        assert_eq!(
            state.message.phase(),
            crate::message::MessagePhase::WaitInput
        );
        state.update_message(MessageInput::default(), &room, &text);
        state.update_message(
            MessageInput {
                action: true,
                ..MessageInput::default()
            },
            &room,
            &text,
        );
        assert!(!state.message.active);
        assert!(!state.message_locks_controls());
        assert_eq!(state.message_flags, MESSAGE_FLAGS_INITIAL);

        // A pause word that clears only the d-pad gate (0x100) does not touch
        // bit 0, so the state machine keeps running; the door-animation and
        // typewriter flow uses exactly that shape.
        state.show_message(0, MESSAGE_FLAG_CONTROLS);
        assert!(!state.message_locks_controls());
        assert_eq!(
            state.message_flags & MESSAGE_FLAG_PLAYER_STATE,
            MESSAGE_FLAG_PLAYER_STATE
        );
        state.cancel_message();
        assert_eq!(state.message_flags, MESSAGE_FLAGS_INITIAL);
        state.show_message(0, 0);
        assert!(!state.message_locks_controls());
    }

    /// The get-item window closes through `St_exit` too, whose `Status_flg |=
    /// 1` for a gun with rounds in it comes with the room's view.
    #[test]
    fn the_item_windows_close_fits_the_held_guns_magazine() {
        for (rounds, status) in [(0, 0), (18, 1)] {
            let mut state = game();
            state.is_re2_room = true;
            state.inventory = vec![InventoryItem {
                id: 2,
                quantity: rounds,
            }];
            state.set_equipped(Some(2));
            state.open_re2_item_get(RoomAction {
                slot: 0,
                kind: RoomActionKind::Item,
                zone: [0; 4],
                sce: 2,
                handler: 0,
                flags: 0,
                params: [0x26, 1, 0, 0, 0, 0, 0, 0],
                item_data: None,
                room_items_flag: 0xFF,
                reach_animation: false,
            });
            let get = state.re2_item_get.as_mut().unwrap();
            get.phase = Re2ItemGetPhase::Close;
            get.ticks = ITEM_GET_UNCUT_TICK - 2;
            state.tick_re2_item_get(status2::Input::default());
            assert_eq!(state.re2.player.status_flg, 0);
            state.tick_re2_item_get(status2::Input::default());
            assert_eq!(state.re2.player.status_flg, status, "{rounds} rounds");
        }
    }

    #[test]
    fn enter_room_drops_the_model_tint_of_the_previous_rooms_enemies() {
        let mut state = game();
        state.entities[1].add_model_tint(-1, 0, 0);
        assert_eq!(state.entities[1].model_tint_rgb()[1], 0, "green is zeroed");
        state.entities[1].action_ticks_counter = 7;
        state.enter_room(RoomId::parse("1010").unwrap(), &RoomState::default());
        assert_eq!(state.entities[1].model_tint_rgb(), [255; 3]);
        // Other slot scratch still carries over, as in the original.
        assert_eq!(state.entities[1].action_ticks_counter, 7);
    }

    /// The examined flags are the game's, which a save holds: a room's load
    /// and a cancelled message make a new window and leave them.
    #[test]
    fn the_examined_flags_outlive_the_message_window() {
        let mut state = game();
        state.is_re2_room = true;
        state.mark_re2_checked(0x59);
        let spade = (0x8000_0000u32 >> 1).to_le_bytes();
        assert_eq!(state.examined_flags(), spade);

        state.enter_room(RoomId::parse("1010").unwrap(), &RoomState::default());
        assert!(!state.message.active);
        assert_eq!(state.examined_flags(), spade);
        assert!(
            state.message.re2_names,
            "the names are RE 2's from the start"
        );

        state.show_message(0x40, 0xFF);
        state.cancel_message();
        assert!(!state.message.active);
        assert_eq!(state.examined_flags(), spade);
        assert!(state.message.re2_names);

        // RE 1's flags too.
        let mut state = game();
        state.mark_examined_bit(0x0D);
        let flags = state.examined_flags();
        state.enter_room(RoomId::parse("1010").unwrap(), &RoomState::default());
        state.show_message(0x40, 0xFF);
        state.cancel_message();
        assert_eq!(state.examined_flags(), flags);
        assert!(!state.message.re2_names);
    }

    #[test]
    fn enter_room_keeps_an_active_door_message() {
        let mut state = game();
        state.show_message(0x40, 0xFF);
        assert!(state.message.active);
        state.enter_room(RoomId::parse("1010").unwrap(), &RoomState::default());
        assert!(
            state.message.active,
            "a door-animation message survives the room swap"
        );
        assert_eq!(state.message.id, Some(0x40));
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_MENU_CHOICE)], 0x80);

        state.cancel_message();
        state.enter_room(RoomId::parse("1011").unwrap(), &RoomState::default());
        assert!(!state.message.active);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_MENU_CHOICE)], 0);
    }

    #[test]
    fn door_adapter_direct_fields_are_armed_by_update() {
        let mut state = game();
        let room = room_with_messages(&[&[0x0C, 0x01, 0x00]]);
        // The door-animation adapter writes the window fields directly.
        state.message.id = Some(0);
        state.message.pause = 0xFE;
        state.message.active = true;
        state.update_message(MessageInput::default(), &room, &Text::default());
        assert_eq!(
            state.message.phase(),
            crate::message::MessagePhase::Reveal,
            "the direct request armed and revealed a character"
        );
        assert_eq!(state.message.pause, 0xFE);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_MENU_CHOICE)], 0x80);
    }

    #[test]
    fn script_setb_five_feeds_the_window_and_six_the_selected_item() {
        let mut state = game();
        state.set_byte(STATE_BYTE_MENU_CHOICE, 0x81);
        assert_eq!(state.message.menu_choice_id(), 0x81);
        state.set_byte(STATE_BYTE_SELECTED_ITEM, 0x41);
        assert_eq!(state.selected_item, Some(0x41));
        assert_eq!(
            state.state_bytes[usize::from(STATE_BYTE_SELECTED_ITEM)],
            0x41
        );
    }

    #[test]
    fn message_use_action_consumes_the_selected_item() {
        let room = room_with_messages(&[&[0x0C, 0x08, 0x00, 0x0A, 0x01]]);

        // A consumable loses one unit.
        let mut state = game();
        state.add_item(0x0B, 2);
        state.select_item(Some(0x0B));
        state.show_message(0, 0);
        confirm_yes_no(&mut state, &room);
        assert_eq!(state.item_count(0x0B), 1);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_USED_ITEM)], 0x0B);
        assert_eq!(state.last_used_item, Some(0x0B));

        // A weapon is unequipped and removed.
        let mut state = game();
        state.add_item(1, 1);
        state.set_equipped(Some(1));
        state.select_item(Some(1));
        state.show_message(0, 0);
        confirm_yes_no(&mut state, &room);
        assert!(!state.has_item(1));
        assert_eq!(state.equipped, None);

        // The lockpick is never consumed.
        let mut state = game();
        state.add_item(ITEM_LOCK_PICK, 1);
        state.select_item(Some(ITEM_LOCK_PICK));
        state.show_message(0, 0);
        confirm_yes_no(&mut state, &room);
        assert!(state.has_item(ITEM_LOCK_PICK));
        assert_eq!(
            state.state_bytes[usize::from(STATE_BYTE_USED_ITEM)],
            ITEM_LOCK_PICK
        );

        // A door key that hits zero raises the depletion flag and stays as an
        // empty stack: `has_item` still finds the slot (the original's
        // quantity-independent scan) while the count reads zero.
        let mut state = game();
        state.add_item(0x35, 1);
        state.select_item(Some(0x35));
        state.show_message(0, 0);
        confirm_yes_no(&mut state, &room);
        assert!(state.has_item(0x35), "the empty slot is still held");
        assert_eq!(state.item_count(0x35), 0);
        assert!(
            state
                .inventory
                .iter()
                .any(|stack| stack.id == 0x35 && stack.quantity == 0)
        );
        assert!(state.flags[5].bit(MSF_MENU_KEY_DEPLETED));
    }

    #[test]
    fn message_yes_no_post_action_two_discards_the_stack() {
        let mut state = game();
        let room = room_with_messages(&[&[0x0C, 0x08, 0x00, 0x0A, 0x02]]);
        state.add_item(0x0B, 3);
        state.select_item(Some(0x0B));
        state.show_message(0, 0);
        confirm_yes_no(&mut state, &room);
        assert!(!state.has_item(0x0B));
    }

    #[test]
    fn message_chain_starts_the_next_id() {
        let mut state = game();
        let room = room_with_messages(&[&[0x0C, 0x08, 0x00, 0x09, 0x01], &[0x0D, 0x01, 0x00]]);
        state.show_message(0, 5);
        confirm_yes_no(&mut state, &room);
        assert_eq!(state.message.id, Some(1));
        assert!(state.message.active);
        assert_eq!(state.message.pause, 5, "the chain keeps the pause word");
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_MENU_CHOICE)], 0x80);
    }

    #[test]
    fn message_take_item_picks_up_the_armed_action() {
        let mut state = game();
        let room = room_with_messages(&[&[0x0C, 0x08, 0x00, 0x0A, 0x00]]);
        state.room_actions[3] = Some(item_action(3, 0x41, 1, [0, 0, 100, 100]));
        state.show_message_for_action(3, 0, 0xFF);
        confirm_yes_no(&mut state, &room);
        assert!(state.has_item(0x41));
        assert!(
            state.room_actions[3].is_none_or(|a| a.handler == 0),
            "the action is consumed"
        );
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_PICKED_ITEM)], 0x41);
    }

    #[test]
    fn message_take_item_radio_raises_the_scenario_flag() {
        let mut state = game();
        let room = room_with_messages(&[&[0x0C, 0x08, 0x00, 0x0A, 0x00]]);
        state.room_actions[3] = Some(item_action(3, ITEM_COMM_RADIO, 1, [0, 0, 100, 100]));
        state.show_message_for_action(3, 0, 0xFF);
        confirm_yes_no(&mut state, &room);
        assert!(state.flag_test(0, SCENARIO_FLAG_HAS_RADIO, false));
        assert!(!state.has_item(ITEM_COMM_RADIO));
    }

    #[test]
    fn bgm_play_and_stop_set_bits_and_restart_loaded_banks() {
        let mut state = game();
        // Nothing is playing yet, so the enable bits start clear (the reset
        // value 0xFF marks "no music" as a whole, not an all-bits mask).
        state.bgm.state = 0;
        // A loaded bank on channels 0 and 2; channel 1 is empty.
        state.bgm.channels[0].track = Some(0x013);
        state.bgm.channels[2].track = Some(0x107);
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_sound(op(0x15), &operands(&[0])),
                StepResult::Continue
            );
            assert_eq!(
                host.on_sound(op(0x15), &operands(&[2])),
                StepResult::Continue
            );
            assert!(host.state().bgm.channels[0].restart);
            assert!(!host.state().bgm.channels[1].restart, "no bank loaded");
            assert!(host.state().bgm.channels[2].restart);
            assert_eq!(host.state().bgm.state, 0x08 | 0x20);

            // A stop only acts when the bit was set, resets the volume and
            // clears the restart edge.
            assert_eq!(
                host.on_sound(op(0x16), &operands(&[0])),
                StepResult::Continue
            );
            assert_eq!(host.state().bgm.state, 0x20);
            assert_eq!(host.state().bgm.channels[0].volume, -1);
            assert!(!host.state().bgm.channels[0].restart);
            // Channel 1's bit was never set: the stop is a no-op.
            assert_eq!(
                host.on_sound(op(0x16), &operands(&[1])),
                StepResult::Continue
            );
            assert_eq!(host.state().bgm.state, 0x20);
        }
    }

    #[test]
    fn bgm_bank_shifts_save_and_restore_the_mask() {
        let mut state = game();
        state.bgm.channels[0].track = Some(0x013);
        state.bgm.state = 0x08 | 0x20;
        // The room's target state byte is not 0xFF, so both handlers act.
        state.bgm.target = 0x28;
        let mut host = ScdGameHost::new(&mut state);
        // 0x4B stops everything and shifts the mask into the high byte.
        assert_eq!(
            host.on_sound(op(0x4B), &operands(&[0])),
            StepResult::Continue
        );
        assert_eq!(host.state().bgm.state, (0x08 | 0x20) << 8);
        // 0x4A shifts it back and restarts the channels whose bits survive.
        assert_eq!(
            host.on_sound(op(0x4A), &operands(&[0])),
            StepResult::Continue
        );
        assert_eq!(host.state().bgm.state, 0x08 | 0x20);
        assert!(host.state().bgm.channels[0].restart);
    }

    #[test]
    fn bgm_bank_handlers_are_inert_in_a_ff_room() {
        let mut state = game();
        state.bgm.target = 0xFF;
        state.bgm.state = 0x08;
        state.bgm.channels[0].track = Some(0x013);
        let mut host = ScdGameHost::new(&mut state);
        assert_eq!(
            host.on_sound(op(0x4B), &operands(&[0])),
            StepResult::Continue
        );
        assert_eq!(
            host.state().bgm.state,
            0x08,
            "0x4B leaves the live byte untouched without a target"
        );
        assert_eq!(
            host.on_sound(op(0x4A), &operands(&[0])),
            StepResult::Continue
        );
        assert_eq!(host.state().bgm.state, 0x08);
        assert!(!host.state().bgm.channels[0].restart);
    }

    #[test]
    fn snd_pan_vol_set_stores_the_pair_and_sets_the_volume() {
        let mut state = game();
        state.bgm.channels[1].track = Some(0x101);
        state.bgm.channels[1].volume = -9999;
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_sound(op(0x2F), &operands(&[1, 95, 95])),
                StepResult::Continue
            );
        }
        assert_eq!(state.bgm.channels[1].pan_pair, (95, 95));
        assert_eq!(
            state.bgm.channels[1].volume,
            crate::sfx::pan_volume(95, 95),
            "the seed's -9999 is replaced by the pan pair's millibels"
        );
        // The original sign-extends both bytes through a `short` cast, so
        // 0xFF is -1 and the result clamps to the audible floor.
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_sound(op(0x2F), &operands(&[1, 0xFF, 0xFF]));
        }
        assert_eq!(state.bgm.channels[1].pan_pair, (0xFF, 0xFF));
        assert_eq!(
            state.bgm.channels[1].volume, -9999,
            "a 255/255 pair is silence, not a loud positive gain"
        );
        // An unloaded channel caches the pair but keeps its volume.
        let mut host = ScdGameHost::new(&mut state);
        host.on_sound(op(0x2F), &operands(&[0, 10, 10]));
        assert_eq!(state.bgm.channels[0].pan_pair, (10, 10));
        assert_eq!(state.bgm.channels[0].volume, 0);
    }

    #[test]
    fn bgm_volume_ramp_arms_only_enabled_loaded_channels() {
        let mut state = game();
        state.bgm.state = 0x10;
        state.bgm.channels[1].track = Some(0x101);
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_sound(op(0x43), &operands(&[1, -95, 30])),
                StepResult::Continue
            );
        }
        assert_eq!(state.bgm.ramp.channel, 1);
        assert_eq!(state.bgm.ramp.direction, (-95 / 30) * 0x4E);
        assert_eq!(state.bgm.ramp.frames_left, 60);

        // Channel 0 is disabled and unloaded: the request is refused.
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_sound(op(0x43), &operands(&[0, 10, 10]));
            // A zero frame count would fault the original's divide; refused.
            host.on_sound(op(0x43), &operands(&[1, 10, 0]));
        }
        assert_eq!(state.bgm.ramp.channel, 1, "the live ramp is untouched");
        assert_eq!(state.bgm.ramp.frames_left, 60);
    }

    #[test]
    fn snd_fade_set_builds_the_step_table() {
        let mut state = game();
        state.bgm.channels[0].track = Some(0x013);
        state.bgm.channels[0].volume = -1;
        state.bgm.channels[1].track = Some(0x101);
        state.bgm.channels[1].volume = -9999;
        {
            let mut host = ScdGameHost::new(&mut state);
            // 251 as a signed char is -5: the fade-out direction.
            assert_eq!(
                host.on_sound(op(0x27), &operands(&[251])),
                StepResult::Continue
            );
        }
        assert_eq!(state.bgm.fade.dist_steps, -5 * 0x4E);
        assert_eq!(state.bgm.fade.kind, 0x7F);
        assert_eq!(
            state.bgm.fade.steps[0],
            (-10000 - -1) / (-5 * 0x4E),
            "a full-volume channel needs its share of steps"
        );
        assert_eq!(state.bgm.fade.steps[1], 0, "-9999 is already silent");
        assert_eq!(state.bgm.fade.steps[2], 0, "no bank loaded");
    }

    #[test]
    fn room_bgm_state_writes_the_per_room_table() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        // stage 1 (0-based), room 0x0F, value 0x40.
        assert_eq!(
            host.on_sound(op(0x37), &operands(&[1, 0x0F, 0x40])),
            StepResult::Continue
        );
        assert_eq!(host.state().room_bgm[32 + 0x0F], 0x40);
        assert_eq!(
            host.state().bgm.state,
            0xFF,
            "0x37 never touches the live byte"
        );
    }

    #[test]
    fn effect_zone_action_raises_the_slow_footstep_bit() {
        let mut state = game();
        state.room_actions[0] = Some(RoomAction {
            slot: 0,
            kind: RoomActionKind::EffectZone,
            zone: [0, 0, 100, 100],
            sce: HANDLER_EFFECT_ZONE,
            handler: HANDLER_EFFECT_ZONE,
            // Probe the entity position itself, once per frame.
            flags: 0x41,
            params: [0; 8],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        // Inside the zone the frame's probe raises the bit.
        state.interact([50, 0, 50], 0, false);
        assert!(
            state.flags[5].bit(MSF2_EFFECT_ZONE),
            "the zone raises the slow-footstep bit"
        );
        // Stepping outside clears it on the next frame.
        state.interact([5000, 0, 5000], 0, false);
        assert!(
            !state.flags[5].bit(MSF2_EFFECT_ZONE),
            "the bit never latches across frames"
        );
        // The direct handler path (`cmd_room_action`) raises it too.
        assert!(state.run_room_action(0, HANDLER_EFFECT_ZONE));
        assert!(state.flags[5].bit(MSF2_EFFECT_ZONE));
    }

    #[test]
    fn effect_zone_drops_a_ripple_under_a_moving_player_every_other_frame() {
        use crate::effects::fixtures::{block, sprite};
        let mut state = game();
        state.weapon_effects.sprites.push(sprite(
            0x17,
            std::array::from_fn(|_| vec![vec![block(2, 0, 0)]]),
        ));
        state.entities[0].pos = [0, -1800, 0];
        state.room_actions[0] = Some(RoomAction {
            slot: 0,
            kind: RoomActionKind::EffectZone,
            zone: [0, 0, 100, 100],
            sce: HANDLER_EFFECT_ZONE,
            handler: HANDLER_EFFECT_ZONE,
            flags: 0x41,
            params: [0; 8],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        // Standing still, or on the frame the sprite animations skip, there
        // is no ripple.
        state.buffer_half = 1;
        assert!(state.run_room_action(0, HANDLER_EFFECT_ZONE));
        state.player_move_speed = 40;
        state.buffer_half = 0;
        assert!(state.run_room_action(0, HANDLER_EFFECT_ZONE));
        assert_eq!(state.effects.active_count(), 0);
        // Moving on a drawing frame: one ripple per frame, round the six
        // offsets about the player, at the floor under the player's height.
        state.buffer_half = 1;
        let expected = [
            [0, -400],
            [-346, 346],
            [-346, -346],
            [0, 346],
            [346, 200],
            [346, 346],
            [0, -400],
        ];
        for (frame, [x, z]) in expected.into_iter().enumerate() {
            assert!(state.run_room_action(0, HANDLER_EFFECT_ZONE));
            let ripple = state.effects.slot(63 - frame).expect("a seated ripple");
            assert_eq!(ripple.effect_type, 0x17);
            assert_eq!(ripple.depth_group, 8);
            assert_eq!(ripple.attach, crate::effects::Attach::Player);
            assert_eq!(ripple.spawn_pos, [x, 1800, z]);
        }
    }

    #[test]
    fn se_play_3d_parses_every_position_type() {
        let mut state = game();
        state.entities[0].pos = [100, 20, 300];
        // Enemy slot 6 is entity 7 (slot 0 -> entity 1).
        state.entities[7].pos = [70, 80, 90];
        {
            let mut host = ScdGameHost::new(&mut state);
            // Type 0: the scratch point (x, 0, z).
            host.on_sound(op(0x17), &operands(&[2, 23, 0, 0, 0, -5, 7]));
            // Type 1: the player's position.
            host.on_sound(op(0x17), &operands(&[3, 2, 1, 1, 0, 0, 0]));
            // Type 2: an enemy index; the cue plays at that entity's position.
            host.on_sound(op(0x17), &operands(&[2, 11, 0, 2, 6, 0, 0]));
            // Type 3: queued without a position, with the original's
            // `play_sfx(sndType, sndType)` id quirk.
            host.on_sound(op(0x17), &operands(&[1, 7, 0, 3, 0, 0, 0]));
            // The 6-byte form (type 4+): no case in the original's switch, so
            // the instruction is consumed silently.
            host.on_sound(op(0x17), &operands(&[4, 23, 0, 4, 0]));
            // An enemy index past the entity table is dropped.
            host.on_sound(op(0x17), &operands(&[2, 11, 0, 2, 31, 0, 0]));
        }
        assert_eq!(
            state.snd3d_requests,
            vec![
                Snd3dRequest {
                    bank: 2,
                    id: 23,
                    volume: 0,
                    pos: Snd3dPos::Point([-5, 0, 7]),
                },
                Snd3dRequest {
                    bank: 3,
                    id: 2,
                    volume: 1,
                    pos: Snd3dPos::Point([100, 20, 300]),
                },
                Snd3dRequest {
                    bank: 2,
                    id: 11,
                    volume: 0,
                    pos: Snd3dPos::Point([70, 80, 90]),
                },
                Snd3dRequest {
                    bank: 1,
                    id: 1,
                    volume: 0,
                    pos: Snd3dPos::None,
                },
            ]
        );
        assert_eq!(state.snd3d_enemy_drops, 1);
    }

    #[test]
    fn voice_play_type_one_queues_a_line_and_raises_the_wait_bit() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_message(op(0x1E), &operands(&[1, 9])),
                StepResult::Continue
            );
            assert_eq!(
                host.state().voice.request,
                Some(VoiceRequest {
                    path: "voice/01_09.wav".to_string(),
                    volume: 0,
                    pan: 0,
                })
            );
            assert!(host.state().voice_playing());
            assert_eq!(host.state().voice.misses, 0);
        }
    }

    #[test]
    fn voice_play_resolves_each_stage_to_its_row() {
        let cases: [(&str, u16, &str); 7] = [
            ("1000", 0, "voice/01_00.wav"),
            ("2000", 0, "voice/02_00.wav"),
            ("3000", 0, "voice/03_00.wav"),
            ("4000", 0, "voice/04_00.wav"),
            ("5000", 0, "voice/05_00.wav"),
            ("6000", 0, "voice/01_00.wav"),
            ("7000", 0, "voice/02_00.wav"),
        ];
        for (room, id, expected) in cases {
            let id_room = RoomId::parse(room).unwrap();
            let mut state = GameState::new(id_room, &RoomState::default());
            let mut host = ScdGameHost::new(&mut state);
            host.on_message(op(0x1E), &operands(&[1, i64::from(id)]));
            assert_eq!(
                host.state()
                    .voice
                    .request
                    .as_ref()
                    .map(|request| request.path.as_str()),
                Some(expected),
                "room {room} id {id}"
            );
        }
    }

    #[test]
    fn voice_play_stage_one_id_0x33_is_mixed_down() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_message(op(0x1E), &operands(&[1, 0x33]));
            assert_eq!(host.state().voice.request.as_ref().unwrap().volume, -300);
        }
        // The quirk only covers the mansion 1F/2F row (0-based stage 0).
        let mut state = GameState::new(RoomId::parse("2000").unwrap(), &RoomState::default());
        let mut host = ScdGameHost::new(&mut state);
        host.on_message(op(0x1E), &operands(&[1, 0x33]));
        assert_eq!(host.state().voice.request.as_ref().unwrap().volume, 0);
    }

    #[test]
    fn voice_play_empty_records_and_out_of_range_ids_still_queue_a_path() {
        // 0-based stage 4 (the guardhouse table) id 181 is an empty record:
        // the request still formats its row entry, and the engine's failed
        // load counts the miss without ever stalling the F7 wait.
        let id = RoomId {
            stage: 5,
            room: 0,
            player_flag: 0,
            mansion2: false,
        };
        let mut state = GameState::new(id, &RoomState::default());
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_message(op(0x1E), &operands(&[1, 181]));
            assert_eq!(
                host.state()
                    .voice
                    .request
                    .as_ref()
                    .map(|request| request.path.as_str()),
                Some("voice/05_b5.wav")
            );
            assert!(host.state().voice_playing(), "the wait bit is raised");
            assert_eq!(host.state().voice.misses, 0, "the engine counts the miss");
            host.on_message(op(0x1E), &operands(&[1, 9999]));
            assert_eq!(
                host.state()
                    .voice
                    .request
                    .as_ref()
                    .map(|request| request.path.as_str()),
                Some("voice/05_270f.wav")
            );
            assert_eq!(host.state().voice.misses, 0);
        }
    }

    #[test]
    fn voice_play_type_two_stops_and_clears_the_wait() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_message(op(0x1E), &operands(&[1, 9]));
            assert!(host.state().voice_playing());
            assert_eq!(
                host.on_message(op(0x1E), &operands(&[2, 0])),
                StepResult::Continue
            );
            assert!(host.state().voice.request.is_none());
            assert!(host.state().voice.stop_requested);
            assert!(!host.state().voice_playing());
        }
    }

    #[test]
    fn voice_play_unknown_types_are_inert() {
        let mut state = game();
        let before = state.voice.clone();
        let mut host = ScdGameHost::new(&mut state);
        assert_eq!(
            host.on_message(op(0x1E), &operands(&[3, 9])),
            StepResult::Continue
        );
        assert_eq!(host.state().voice, before);
        assert!(!host.state().voice_playing());
    }

    /// Extreme Battle's door runs under the mode's bit with `fg_zapping`'s
    /// 63 up, which the door's first frame raises once the bomb byte is
    /// full; no other game has it.
    #[test]
    fn re2_ex_door_takes_the_modes_bit_and_the_flag_or_the_four_bombs() {
        use crate::scd2::host::{EX_DOOR_FLAG, EX_PLACEMENT_BANK, FG_SYSTEM_EXTREME, ZAPPING_BANK};
        let mut state = GameState::default();
        let bombs = usize::from(EX_PLACEMENT_BANK);
        state.re2.banks[bombs][7] = 0xFF;
        state.re2.set_flag(ZAPPING_BANK, EX_DOOR_FLAG, 1);
        assert!(!state.re2_ex_door(true), "the main game has no such door");
        state.re2.set_flag(ZAPPING_BANK, EX_DOOR_FLAG, 0);
        state.re2.set_flag(0, FG_SYSTEM_EXTREME, 1);
        state.re2.banks[bombs][7] = 0x1234_56FE;
        assert_eq!(state.re2_ex_bombs(), 0xFE);
        assert!(!state.re2_ex_door(true));
        // A stage's last door: its script raised the flag.
        state.re2.set_flag(ZAPPING_BANK, EX_DOOR_FLAG, 1);
        assert!(state.re2_ex_door(false));
        state.re2.set_flag(ZAPPING_BANK, EX_DOOR_FLAG, 0);
        // The four bombs: the door is known before its first frame, which
        // makes the write.
        state.re2.banks[bombs][7] |= 0xFF;
        assert!(state.re2_ex_door(false));
        assert!(!state.re2.flag(ZAPPING_BANK, EX_DOOR_FLAG));
        assert!(state.re2_ex_door(true));
        assert!(state.re2.flag(ZAPPING_BANK, EX_DOOR_FLAG));
    }

    /// `Door_snd_trans`: nothing under seven of the bomb places' flags;
    /// with seven, `fg_common`'s 0xFC and the last bomb's music in stages
    /// A to C but for the rooms its loops step over, once.
    #[test]
    fn re2_door_snd_trans_gives_the_last_bombs_music_at_seven_flags() {
        use crate::scd2::host::{
            COMMON_BANK, EX_LAST_BOMB_FLAG, EX_PLACEMENT_BANK, FG_SYSTEM_EXTREME,
        };
        let mut state = GameState::default();
        let bombs = usize::from(EX_PLACEMENT_BANK);
        let word = |state: &GameState, stage: u8, room: u8| {
            let music = state.re2.bgm.get(stage, room).expect("the room has a row");
            u16::from(music.main) | u16::from(music.sub) << 8
        };
        state.re2.banks[bombs][7] = 0x7F;
        state.re2_door_snd_trans();
        assert!(
            !state.re2.flag(COMMON_BANK, EX_LAST_BOMB_FLAG),
            "the main game"
        );
        state.re2.set_flag(0, FG_SYSTEM_EXTREME, 1);
        state.re2.banks[bombs][7] = 0x3F;
        state.re2_door_snd_trans();
        assert!(!state.re2.flag(COMMON_BANK, EX_LAST_BOMB_FLAG), "six flags");
        assert_ne!(word(&state, 0, 5), 0xFF34);
        state.re2.banks[bombs][7] = 0x7F;
        state.re2_door_snd_trans();
        assert!(state.re2.flag(COMMON_BANK, EX_LAST_BOMB_FLAG));
        for (stage, room) in [
            (0, 5),
            (0, 7),
            (0, 0x17),
            (1, 0),
            (1, 0x1B),
            (2, 0),
            (2, 0x0B),
        ] {
            assert_eq!(
                word(&state, stage, room),
                0xFF34,
                "stage {stage} room {room:02X}"
            );
        }
        for (stage, room) in [
            (0, 4),
            (0, 6),
            (0, 0x0F),
            (0, 0x18),
            (1, 8),
            (1, 0x17),
            (1, 0x18),
            (2, 5),
            (2, 6),
            (2, 0x0C),
            (3, 0),
        ] {
            assert_ne!(
                word(&state, stage, room),
                0xFF34,
                "stage {stage} room {room:02X}"
            );
        }
        // Once: a room's own later word stays.
        state.re2.bgm.set(5, 1, 0x1234, 0);
        state.re2_door_snd_trans();
        assert_eq!(word(&state, 0, 5), 0x1234);
    }

    /// `SetGameSeconds` from the pause's resume: the seconds go back and
    /// the count to the next one runs on; 1 is the call's read, which
    /// leaves the seconds as they stand.
    #[test]
    fn re2_game_seconds_go_back_with_the_frames_to_the_next_kept() {
        let mut state = GameState::default();
        state.set_re2_play_clock(7, 4);
        assert_eq!(state.re2_game_seconds(), 7);
        state.set_re2_play_clock(9, 13);
        state.set_re2_game_seconds(7);
        assert_eq!(state.re2_play_clock(), (7, 13));
        state.set_re2_game_seconds(0);
        assert_eq!(state.re2_play_clock(), (0, 13));
        state.set_re2_play_clock(5, 3);
        state.set_re2_game_seconds(1);
        assert_eq!(state.re2_play_clock(), (5, 3));
    }

    /// `WinMain`'s count: 2 a frame in play makes a second every 30
    /// frames, with an odd count kept over the second; 1 a frame under a
    /// 60 frames a second screen takes 60. RE 2's game counts no frame of
    /// its own on the timer, which stays 30 to the second for the menus
    /// and the saves that read it.
    #[test]
    fn re2_clock_makes_a_second_at_sixty_and_keeps_what_is_over() {
        let mut state = GameState {
            is_re2_room: true,
            ..Default::default()
        };
        state.set_re2_play_clock(6, 37);
        assert_eq!(state.play_timer(), 30 * 6 + 18);
        for _ in 0..11 {
            state.step_re2_play_clock(2);
        }
        assert_eq!(state.re2_play_clock(), (6, 59));
        state.step_re2_play_clock(2);
        assert_eq!(state.re2_play_clock(), (7, 1));
        for _ in 0..59 {
            state.step_re2_play_clock(1);
        }
        assert_eq!(state.re2_play_clock(), (8, 0));
        state.advance_frame();
        assert_eq!(state.play_timer(), 30 * 8);
    }

    #[test]
    fn a_frozen_play_timer_still_counts_frames() {
        let mut state = game();
        state.advance_frame();
        assert_eq!((state.frame, state.play_timer()), (1, 1));
        state.play_timer_frozen = true;
        state.advance_frame();
        assert_eq!((state.frame, state.play_timer()), (2, 1));
        state.play_timer_frozen = false;
        state.advance_frame();
        assert_eq!((state.frame, state.play_timer()), (3, 2));
    }

    #[test]
    fn script_waiting_follows_the_voice_flag_and_menu_choice() {
        let mut state = game();
        assert!(!state.script_waiting());
        state.set_voice_playing();
        assert!(state.script_waiting());
        state.clear_voice_playing();
        state.message.set_menu_choice_id(0x80);
        assert!(state.script_waiting());
        state.message.set_menu_choice_id(0x81);
        assert!(state.script_waiting());
        state.message.set_menu_choice_id(0x01);
        assert!(!state.script_waiting());
    }

    #[test]
    fn the_wardrobe_model_byte_raises_the_outfit_bit_on_room_entry() {
        let mut state = game();
        let model = usize::from(STATE_BYTE_CHARACTER_MODEL);
        state.entities[0].id = 0;
        state.state_bytes[model] = 8;
        state.enter_room(RoomId::parse("1010").unwrap(), &RoomState::default());
        assert!(state.flag_test(5, MSF2_COSTUME_VARIANT, false));
        assert_eq!(state.state_bytes[model], 0, "folded back to the character");
        // A plain model byte leaves the bit alone.
        state.apply_flag(5, MSF2_COSTUME_VARIANT, 1);
        state.enter_room(RoomId::parse("1011").unwrap(), &RoomState::default());
        assert!(!state.flag_test(5, MSF2_COSTUME_VARIANT, false));
    }

    /// Chris's game plays Rebecca by storing model 3 (40C's Plant 42 scene)
    /// and Chris again by storing 0 (40F's V-JOLT pour). The room load makes
    /// the model the player id, as `room_set` does; the doors with lock bit
    /// 0x40 then bar Rebecca. 408's door back into 40C is one: walking it
    /// during her turn ran 40C's init for Chris early, which withered Plant
    /// 42 there and cleared the hold that later lifts Chris off the room's
    /// edge, where 40F's door drops him, so he was stranded outside the walls.
    #[test]
    fn the_model_byte_switches_the_player_id_on_room_entry() {
        let mut state = game();
        let model = usize::from(STATE_BYTE_CHARACTER_MODEL);
        state.entities[0].id = 0;
        state.state_bytes[model] = 3;
        // The store alone does not switch: the next room load does.
        assert_eq!(state.entities[0].id, 0);
        state.enter_room(RoomId::parse("4080").unwrap(), &RoomState::default());
        assert_eq!(state.entities[0].id, 3, "Rebecca's turn");
        assert_eq!(state.state_bytes[model], 3);

        let restricted = door(1, 0x40);
        state.room_actions[0] = Some(door_action(restricted));
        state.doors[0] = Some(restricted);
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_none(), "408 -> 40C is barred to her");
        assert_eq!(state.message.id, Some(0xD6));

        state.state_bytes[model] = 0;
        state.enter_room(RoomId::parse("40C0").unwrap(), &RoomState::default());
        assert_eq!(state.entities[0].id, 0, "Chris again");

        // The continue path seeds the id from the block's character, then
        // runs the same switch.
        state.state_bytes[model] = 3;
        state.apply_model_switch();
        assert_eq!(state.entities[0].id, 3);
    }

    /// `room_set`'s model switch reloads the weapon bank (`LoadSoundBank`)
    /// for a model below 4 from a player id at most 3 and the character
    /// banks (`load_character_sfx`) on every switch; a room load without a
    /// switch reloads neither.
    #[test]
    fn a_model_switch_reloads_the_weapon_and_character_banks() {
        let mut state = game();
        let model = usize::from(STATE_BYTE_CHARACTER_MODEL);
        state.state_bytes[model] = state.entities[0].id;
        let loads = state.sfx_bank_loads;
        state.apply_model_switch();
        assert_eq!(state.sfx_bank_loads, loads, "no switch, no reload");

        state.state_bytes[model] = 3;
        state.apply_model_switch();
        assert_eq!(state.sfx_bank_loads[1], loads[1].wrapping_add(1));
        assert_eq!(state.sfx_bank_loads[3], loads[3].wrapping_add(1));

        // A ladder model only reloads the character banks.
        let loads = state.sfx_bank_loads;
        state.state_bytes[model] = 4;
        state.apply_model_switch();
        assert_eq!(state.sfx_bank_loads[1], loads[1]);
        assert_eq!(state.sfx_bank_loads[3], loads[3].wrapping_add(1));
    }

    /// `menu_update_equipped_weapon` compares the raw item with the weapon
    /// id, which an unequip zeroes: re-equipping the same weapon reloads
    /// its bank, and equipping the one already held does not.
    #[test]
    fn re_equipping_a_weapon_reloads_its_bank() {
        let mut state = game();
        state.set_equipped(Some(2));
        let loads = state.sfx_bank_loads[1];
        state.set_equipped(Some(2));
        assert_eq!(state.sfx_bank_loads[1], loads, "already held");
        state.set_equipped(None);
        assert_eq!(state.sfx_bank_loads[1], loads, "an unequip loads nothing");
        state.set_equipped(Some(2));
        assert_eq!(state.sfx_bank_loads[1], loads.wrapping_add(1));
    }

    /// The ladder models 4 and 5 (rooms 302 and 310) become the player id
    /// too (`room_set` 0x00477982). Neither is Rebecca, so the lock-0x40 door
    /// lets them through, where id 3 is barred, and storing 0 again leaves
    /// no swap behind.
    #[test]
    fn the_ladder_models_store_the_player_id() {
        let mut state = game();
        let model = usize::from(STATE_BYTE_CHARACTER_MODEL);
        let restricted = door(1, 0x40);
        let walk_through = |state: &mut GameState| {
            state.room_actions[0] = Some(door_action(restricted));
            state.doors[0] = Some(restricted);
            state.transition = None;
            state.interact([-550, 0, 50], 0, true);
            state.transition.is_some()
        };
        for ladder in [4, 5] {
            state.state_bytes[model] = ladder;
            state.enter_room(RoomId::parse("3020").unwrap(), &RoomState::default());
            assert_eq!(state.entities[0].id, ladder);
            assert!(walk_through(&mut state), "model {ladder} is not Rebecca");
        }
        state.entities[0].id = 3;
        assert!(!walk_through(&mut state), "the 0x40 door bars id 3");

        state.state_bytes[model] = 0;
        state.enter_room(RoomId::parse("3020").unwrap(), &RoomState::default());
        assert_eq!(state.entities[0].id, 0);
        assert!(state.partner_backup.is_none());
    }

    /// Her turn is hers in kit too: `room_set` backs up Chris's health,
    /// equipped item and slots and gives her 88 health and her own six.
    /// Played on his, the serum run (20D to 100 after Yawn's bite) found his
    /// six slots full and could not take the serum.
    #[test]
    fn rebeccas_turn_swaps_in_her_own_health_and_slots() {
        let mut state = game();
        let model = usize::from(STATE_BYTE_CHARACTER_MODEL);
        let stack = |id, quantity| InventoryItem { id, quantity };
        state.entities[0].id = 0;
        state.max_health = 140;
        state.entities[0].health = 97;
        state.inventory = vec![stack(0x02, 12), stack(0x0B, 15), stack(0x34, 1)];
        state.rebuild_slots();
        state.set_equipped(Some(0x02));
        state.rebecca_inventory[0] = stack(0x02, 15);

        state.state_bytes[model] = 3;
        state.enter_room(RoomId::parse("20D0").unwrap(), &RoomState::default());
        assert_eq!(state.entities[0].id, 3);
        assert_eq!(state.inventory, vec![stack(0x02, 15)], "her own slots");
        assert_eq!(state.entities[0].health, REBECCA_TURN_HEALTH);
        assert_eq!(state.max_health, REBECCA_TURN_HEALTH);
        assert!(!state.has_item(0x34));
        // A room load during her turn keeps it.
        state.inventory.push(stack(0x42, 1));
        state.entities[0].health = 60;
        state.enter_room(RoomId::parse("1000").unwrap(), &RoomState::default());
        assert!(state.has_item(0x42));
        assert_eq!(state.entities[0].health, 60);

        state.state_bytes[model] = 0;
        state.enter_room(RoomId::parse("20D0").unwrap(), &RoomState::default());
        assert_eq!(state.entities[0].id, 0);
        assert_eq!(
            state.inventory,
            vec![stack(0x02, 12), stack(0x0B, 15), stack(0x34, 1)]
        );
        assert_eq!(state.entities[0].health, 97);
        assert_eq!(state.max_health, 140);
        assert_eq!(state.equipped, Some(0x02));
        assert_eq!(state.rebecca_inventory[0], stack(0x02, 15));
        assert_eq!(
            state.rebecca_inventory[1],
            stack(0x42, 1),
            "kept for her next turn"
        );
        assert!(state.partner_backup.is_none());
    }

    #[test]
    fn costume_set_stores_the_low_bit_and_costume_ck_tests_it() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(host.state().costume_variant, 0);
            // The condition is false until `costume_set` writes a bit.
            assert_eq!(
                host.on_flow(op(0x50), &operands(&[0])),
                StepResult::Finished
            );
            assert_eq!(
                host.on_misc(op(0x4F), &operands(&[3])),
                StepResult::Continue
            );
            assert_eq!(host.state().costume_variant, 1);
            // `costume_ck` ignores its operand byte.
            assert_eq!(
                host.on_flow(op(0x50), &operands(&[0xFF])),
                StepResult::Continue
            );
            // Only the operand's low bit is stored.
            assert_eq!(
                host.on_misc(op(0x4F), &operands(&[2])),
                StepResult::Continue
            );
            assert_eq!(host.state().costume_variant, 0);
            assert_eq!(
                host.on_flow(op(0x50), &operands(&[0])),
                StepResult::Finished
            );
        }
    }

    #[test]
    fn costume_ops_do_not_record_placeholders() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_misc(op(0x4F), &operands(&[1]));
            host.on_flow(op(0x50), &operands(&[0]));
        }
        assert!(!state.placeholders.contains_key(&0x4F));
        assert!(!state.placeholders.contains_key(&0x50));
    }

    #[test]
    fn nops_do_not_record_placeholders() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        assert_eq!(
            host.on_flow(op(0x0E), &operands(&[0])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x32), &operands(&[0, 0, 0])),
            StepResult::Continue
        );
        assert!(host.state().placeholders.is_empty());
    }

    /// A state with `slots` declared omodel records.
    fn object_game(slots: u8) -> GameState {
        let room = RoomState {
            omodel_slot_count: slots,
            ..RoomState::default()
        };
        GameState::new(RoomId::parse("1001").unwrap(), &room)
    }

    /// A state for `room_id` with `slots` declared item-model records.
    fn item_game(room_id: &str, slots: u8) -> GameState {
        let room = RoomState {
            item_count: slots,
            ..RoomState::default()
        };
        let mut state = GameState::new(RoomId::parse(room_id).unwrap(), &room);
        // The room-items bank ships all-set ("bit = item still here"); the
        // fixtures' `item_values` blocks name flag bit 1, so seed it.
        state.apply_flag(7, 1, 0);
        state
    }

    /// The 16 decoded `item_aot_set` operands for slot 0 and `model`.
    fn item_values(item: u8, model: u8, parent: u8, pos: [i64; 3]) -> Vec<i64> {
        vec![
            0,
            0,
            0,
            100,
            100,
            i64::from(item),
            1,
            i64::from(model),
            i64::from(parent),
            pos[0],
            pos[1],
            pos[2],
            0,
            1,
            0,
            0,
        ]
    }

    /// The 23 decoded `obj` operand bytes for slot 0.
    fn obj_values() -> Vec<i64> {
        let mut values = vec![0, 0x41, 0xFF, 100, -200, 300, 0x1234];
        values.extend([0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
        values.extend([0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00]);
        values
    }

    #[test]
    fn obj_handler_builds_the_record_and_counts() {
        let mut state = object_game(2);
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_model(op(0x1F), &operands(&obj_values())),
                StepResult::Continue
            );
            assert_eq!(host.state().objects.built, 1);
            let record = host.state().objects.record(0).unwrap();
            assert_eq!(record.flag, 0x41);
            assert_eq!(record.model, 0);
            assert_eq!(record.parent, 0xFF);
            assert_eq!(record.pos, [100, -200, 300]);
            assert_eq!(record.committed, [100, -200, 300]);
            assert_eq!(record.entry_flags, 0x1234);
            assert_eq!(record.rotation, [0, 0x1234, 0]);
            assert_eq!(
                record.probe,
                [
                    [0x2211u16 as i16, 0x4433u16 as i16],
                    [0x6655u16 as i16, 0x8877u16 as i16]
                ]
            );
            assert_eq!(record.radius, 0xAA99u16 as i16);
            assert_eq!(
                record.half_extents,
                [0xEEDDu16 as i16, 0xCCBBu16 as i16, 0x00FF]
            );
            assert_eq!(record.asset, Some(0));
        }
        assert!(state.placeholders.is_empty());
    }

    #[test]
    fn objtbl_and_ck_anim_handlers_route_through_the_host() {
        let mut state = object_game(4);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_model(op(0x1F), &operands(&obj_values()));
            // objtbl_b_set table 0 writes the flag byte.
            assert_eq!(
                host.on_model(op(0x35), &operands(&[0, 0, 0x80])),
                StepResult::Continue
            );
            assert_eq!(host.state().objects.record(0).unwrap().flag, 0x80);
            // ck_anim compares the push counter.
            host.state_mut().objects.record_mut(0).unwrap().push_counter = 7;
            assert_eq!(
                host.on_model(op(0x36), &operands(&[0, 0, 7])),
                StepResult::Continue
            );
            assert_eq!(
                host.on_model(op(0x36), &operands(&[0, 0, 8])),
                StepResult::Finished
            );
        }
        assert!(state.placeholders.is_empty());
    }

    #[test]
    fn eml_rot_and_eml_pos_handlers_write_the_record() {
        let mut state = object_game(2);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_model(op(0x1F), &operands(&obj_values()));
            // eml_rot: selector 0x80 names omodel 0; rotates X and Z.
            assert_eq!(
                host.on_model(op(0x3B), &operands(&[0x80, 0x1111, 0x2222])),
                StepResult::Continue
            );
            let record = host.state().objects.record(0).unwrap();
            assert_eq!(record.rotation, [0x1111, 0x1234, 0x2222]);
            // A selector below 0x8000 names the item table; a typed no-op.
            assert_eq!(
                host.on_model(op(0x3B), &operands(&[1, 0x3333, 0x4444])),
                StepResult::Continue
            );
            assert_eq!(
                host.state().objects.record(0).unwrap().rotation,
                [0x1111, 0x1234, 0x2222]
            );
            // eml_pos: the object index is the first operand byte.
            assert_eq!(
                host.on_model(op(0x47), &operands(&[0, 0x10, -0x20, 0x30, -1, 2, -3])),
                StepResult::Continue
            );
            let record = host.state().objects.record(0).unwrap();
            assert_eq!(record.rotation, [0x10, -0x20, 0x30]);
            assert_eq!(record.pos, [-1, 2, -3]);
            assert_eq!(record.committed, [-1, 2, -3]);
        }
        assert!(state.placeholders.is_empty());
    }

    #[test]
    fn inst_cfg_queues_and_applies_a_collision_edit() {
        let mut room = RoomState::default();
        room.collision.quadrants[2].push(crate::state::CollisionRect {
            x_max: 1,
            z_max: 2,
            x_min: 3,
            z_min: 4,
            kind: 5,
            flags: 0xF000,
        });
        let mut state = object_game(0);
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_model(op(0x30), &operands(&[2, 0, 0x05, 0x11, 0x22, 0x33, 0x44])),
                StepResult::Continue
            );
            assert_eq!(host.state().collision_edits.len(), 1);
        }
        state.apply_room_edits(&mut room);
        let record = room.collision.quadrants[2][0];
        assert_eq!(
            (record.x_min, record.z_min, record.x_max, record.z_max),
            (0x11, 0x22, 0x33, 0x44)
        );
        assert_eq!(record.flags, 0xF500);
        assert!(state.collision_edits.is_empty());
    }

    #[test]
    fn cam_set_queues_and_applies_a_camera_edit() {
        let mut room = RoomState {
            cuts: vec![Default::default(); 3],
            ..RoomState::default()
        };
        let mut state = object_game(0);
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_camera(op(0x40), &operands(&[2, 100, -200, 300, 1, 2, 3, 4])),
                StepResult::Continue
            );
            assert_eq!(host.state().camera_edits.len(), 1);
        }
        state.apply_room_edits(&mut room);
        let cut = &room.cuts[2];
        assert_eq!(cut.pos, [100, -200, 300]);
        assert_eq!(cut.look_at, [1, 2, 3]);
        assert_eq!(cut.fov, 4);
        assert!(state.camera_edits.is_empty());
    }

    #[test]
    fn ck_counter_tests_the_omodel_and_enemy_distance() {
        let mut state = object_game(1);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_model(op(0x1F), &operands(&obj_values()));
            // The record sits at (100, -200, 300); the player at the origin.
            let exact = ((100f64 * 100.0 + 300f64 * 300.0).sqrt()) as u16;
            assert_eq!(
                host.on_flow(op(0x3C), &operands(&[0, 1, i64::from(exact) + 1])),
                StepResult::Continue
            );
            assert_eq!(
                host.on_flow(op(0x3C), &operands(&[0, 1, i64::from(exact) - 1])),
                StepResult::Finished
            );
            // Type 2 is the item-model table; the unbuilt table misses.
            assert_eq!(
                host.on_flow(op(0x3C), &operands(&[0, 2, 1000])),
                StepResult::Finished
            );
            // Type 0 names enemy slot `index + 1`.
            host.state_mut().entities[1].pos = [0, 0, 5];
            assert_eq!(
                host.on_flow(op(0x3C), &operands(&[0, 0, 10])),
                StepResult::Continue
            );
            host.state_mut().entities[1].pos = [0, 0, 500];
            assert_eq!(
                host.on_flow(op(0x3C), &operands(&[0, 0, 10])),
                StepResult::Finished
            );
        }
    }

    #[test]
    fn unimplemented_classes_record_placeholder_counts() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_sound(op(0x26), &operands(&[0])),
                StepResult::Placeholder
            );
            assert_eq!(
                host.on_effect(op(0x2E), &operands(&[0])),
                StepResult::Placeholder
            );
        }
        assert_eq!(state.placeholders.len(), 2);
        assert_eq!(state.placeholders[&0x26], 1);
        assert_eq!(state.placeholders[&0x2E], 1);
        for implemented in [0x1C_u8, 0x2B, 0x33, 0x3A, 0x46, 0x4C] {
            assert!(
                !state.placeholders.contains_key(&implemented),
                "{implemented:#04x} is implemented now"
            );
        }
    }

    #[test]
    fn movie_on_parses_the_one_byte_id_and_raises_the_request_bit() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_message(op(0x29), &operands(&[3])),
                StepResult::Continue
            );
        }
        assert_eq!(state.fmv.request, Some(3));
        assert!(state.fmv_requested(), "the film request bit is raised");
        assert_eq!(state.fmv.misses, 0);
        assert_eq!(state.fmv.taken, 0);

        // The one-shot take clears both the slot and the bit.
        assert_eq!(state.take_fmv_request(), Some(3));
        assert_eq!(state.fmv.request, None);
        assert!(!state.fmv_requested());
        assert_eq!(state.fmv.taken, 1);
        assert_eq!(state.take_fmv_request(), None);
        assert_eq!(state.fmv.taken, 1);
    }

    #[test]
    fn movie_on_accepts_every_named_id_and_rejects_the_rest() {
        for id in 0..=28u8 {
            let mut state = game();
            let expected = id != 10;
            {
                let mut host = ScdGameHost::new(&mut state);
                assert_eq!(
                    host.on_message(op(0x29), &operands(&[i64::from(id)])),
                    StepResult::Continue
                );
            }
            if expected {
                assert_eq!(state.fmv.request, Some(id), "id {id} is named");
                assert!(state.fmv_requested());
                assert_eq!(state.fmv.misses, 0);
            } else {
                assert_eq!(state.fmv.request, None, "id {id} is the null entry");
                assert!(!state.fmv_requested());
                assert_eq!(state.fmv.misses, 1);
            }
        }

        for id in [29u8, 30, 255] {
            let mut state = game();
            {
                let mut host = ScdGameHost::new(&mut state);
                assert_eq!(
                    host.on_message(op(0x29), &operands(&[i64::from(id)])),
                    StepResult::Continue
                );
            }
            assert_eq!(state.fmv.request, None, "id {id} is out of range");
            assert!(!state.fmv_requested());
            assert_eq!(state.fmv.misses, 1);
        }
    }

    #[test]
    fn a_second_movie_on_replaces_the_pending_request() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_message(op(0x29), &operands(&[5]));
            host.on_message(op(0x29), &operands(&[12]));
        }
        assert_eq!(state.fmv.request, Some(12), "one request slot");
        assert_eq!(state.fmv.misses, 0);
    }

    /// A state with one weapon effect sprite (type 9, one block per depth row).
    fn effect_game() -> GameState {
        let mut state = game();
        let rows = std::array::from_fn(|_| vec![vec![crate::effects::fixtures::block(2, 0, 0)]]);
        state
            .weapon_effects
            .sprites
            .push(crate::effects::fixtures::sprite(9, rows));
        state
    }

    #[test]
    fn room_sprite_hide_queues_and_wipes_the_mask() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        // The operand byte names the bit (mod 32); 0xFF wipes the queue.
        assert_eq!(
            host.on_misc(op(0x49), &operands(&[0x02])),
            StepResult::Continue
        );
        assert_eq!(host.state().sprite_hide, 1 << 2);
        assert_eq!(
            host.on_misc(op(0x49), &operands(&[0x25])),
            StepResult::Continue
        );
        assert_eq!(host.state().sprite_hide, (1 << 2) | (1 << 5));
        assert_eq!(
            host.on_misc(op(0x49), &operands(&[0xFF])),
            StepResult::Continue
        );
        assert_eq!(host.state().sprite_hide, 0);
        assert!(host.state().placeholders.is_empty());
    }

    #[test]
    fn effect_opcodes_do_not_record_placeholders() {
        let mut state = effect_game();
        let mut host = ScdGameHost::new(&mut state);
        for (opcode, args) in [
            (0x2A, vec![9, 0, 0, 0, 0, 0, 0]),
            (0x3D, vec![9, 0, 0, 0, 0, 0, 0]),
            (0x3E, vec![0]),
            (0x42, vec![9, 0]),
            (0x48, vec![0]),
            (0x4E, vec![0, 0]),
        ] {
            assert_eq!(
                host.on_effect(op(opcode), &operands(&args)),
                StepResult::Continue,
                "opcode 0x{opcode:02X}"
            );
        }
        assert!(host.state().placeholders.is_empty());
    }

    #[test]
    fn effect_spawn_uses_signed_positions_and_the_attach_parent() {
        let mut state = effect_game();
        let mut host = ScdGameHost::new(&mut state);
        assert_eq!(
            host.on_effect(op(0x2A), &operands(&[9, 0, 3, -100, -200, -300, 0x0600])),
            StepResult::Continue
        );
        let effect = host.state().effects.slot(63).unwrap();
        assert_eq!(effect.effect_type, 9);
        assert_eq!(effect.attach, effects::Attach::Entity(2));
        assert_eq!(effect.local_offset, [-100, -200, -300]);
        assert_eq!(effect.spawn_pos, [-100, -200, -300]);
        assert_eq!(effect.yaw, 0x0600);
        assert_eq!(effect.sprite, Some(9));
        assert!(host.state().placeholders.is_empty());
    }

    #[test]
    fn effect_tracked_zero_extends_positions_and_records_the_spawn() {
        let mut state = effect_game();
        let mut host = ScdGameHost::new(&mut state);
        assert_eq!(
            host.on_effect(op(0x3D), &operands(&[9, 0, 0, 0xFF9C, 0xFF38, 0xFED4, 0])),
            StepResult::Continue
        );
        let effect = host.state().effects.slot(63).unwrap();
        assert_eq!(effect.spawn_pos, [0xFF9C, 0xFF38, 0xFED4]);
        assert_eq!(
            host.state().last_tracked_effect,
            Some((9, effects::Attach::Identity))
        );
        assert!(host.state().placeholders.is_empty());
    }

    #[test]
    fn effect_kill_a_clears_the_last_tracked_type_and_attach() {
        let mut state = effect_game();
        let mut host = ScdGameHost::new(&mut state);
        host.on_effect(op(0x3D), &operands(&[9, 0, 0, 1, 2, 3, 0]));
        host.on_effect(op(0x3D), &operands(&[9, 0, 1, 4, 5, 6, 0]));
        host.on_effect(op(0x2A), &operands(&[9, 0, 0, 7, 8, 9, 0]));
        assert_eq!(host.state().effects.active_count(), 3);
        assert_eq!(
            host.on_effect(op(0x3E), &operands(&[0])),
            StepResult::Continue
        );
        // The last tracked spawn attached to the player, so only it is freed.
        assert_eq!(host.state().effects.active_count(), 2);
        assert!(host.state().placeholders.is_empty());
    }

    #[test]
    fn effect_kill_b_clears_type_and_low_depth_byte() {
        let mut state = effect_game();
        let mut host = ScdGameHost::new(&mut state);
        host.on_effect(op(0x2A), &operands(&[9, 7, 0, 0, 0, 0, 0]));
        host.on_effect(op(0x2A), &operands(&[9, 0x107, 0, 0, 0, 0, 0]));
        host.on_effect(op(0x2A), &operands(&[9, 8, 0, 0, 0, 0, 0]));
        assert_eq!(host.state().effects.active_count(), 3);
        assert_eq!(
            host.on_effect(op(0x42), &operands(&[9, 0x0207])),
            StepResult::Continue
        );
        assert_eq!(host.state().effects.active_count(), 1);
        let remaining: Vec<u8> = host
            .state()
            .effects
            .active()
            .map(|(_, effect)| effect.depth_group)
            .collect();
        assert_eq!(remaining, [8]);
        assert!(host.state().placeholders.is_empty());
    }

    #[test]
    fn effect_clear_frees_the_whole_pool() {
        let mut state = effect_game();
        let mut host = ScdGameHost::new(&mut state);
        for _ in 0..3 {
            host.on_effect(op(0x2A), &operands(&[9, 0, 0, 0, 0, 0, 0]));
        }
        assert_eq!(host.state().effects.active_count(), 3);
        assert_eq!(
            host.on_effect(op(0x48), &operands(&[0])),
            StepResult::Continue
        );
        assert_eq!(host.state().effects.active_count(), 0);
        assert_eq!(
            host.state().effects.free_slots(),
            effects::EFFECT_POOL_SIZE as u8
        );
        assert!(host.state().placeholders.is_empty());
    }

    #[test]
    fn mass_mask_modes_write_the_header_flag_word() {
        let mut state = effect_game();
        let mut host = ScdGameHost::new(&mut state);
        host.on_effect(op(0x2A), &operands(&[9, 0, 0, 0, 0, 0, 0]));
        assert_eq!(
            host.on_effect(op(0x4E), &operands(&[0, 0x0004])),
            StepResult::Continue
        );
        assert_eq!(host.state().effects.slot(63).unwrap().flags(), 0x0004);
        host.on_effect(op(0x4E), &operands(&[2, 0x0001]));
        assert_eq!(host.state().effects.slot(63).unwrap().flags(), 0x0005);
        host.on_effect(op(0x4E), &operands(&[1, 0x0004]));
        assert_eq!(host.state().effects.slot(63).unwrap().flags(), 0x0001);
        // Modes above 2 are inert.
        host.on_effect(op(0x4E), &operands(&[3, 0xFFFF]));
        assert_eq!(host.state().effects.slot(63).unwrap().flags(), 0x0001);
        assert!(host.state().placeholders.is_empty());
    }

    #[test]
    fn aot_switch_queues_mask_group_toggles() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        // `aot_switch(pad, group, disable)`: a zero high byte enables.
        assert_eq!(
            host.on_misc(op(0x25), &operands(&[0, 3, 0])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_misc(op(0x25), &operands(&[0xAA, 7, 1])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_misc(op(0x25), &operands(&[0, 0, 0])),
            StepResult::Continue
        );
        assert!(host.state().placeholders.is_empty());
        assert_eq!(
            state.mask_toggles,
            [
                MaskToggle {
                    group: 3,
                    active: true
                },
                MaskToggle {
                    group: 7,
                    active: false
                },
                MaskToggle {
                    group: 0,
                    active: true
                },
            ]
        );
    }

    #[test]
    fn aot_switch_never_touches_the_effect_pool() {
        let mut state = effect_game();
        let room_effects = std::rc::Rc::clone(&state.room_effects);
        crate::effects::create(&mut state, &room_effects, 9, 0, 0, [0, 0, 0], 0, 0);
        assert_eq!(state.effects.active_count(), 1);
        let before = state.effects.slot(63).unwrap().flags();
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_misc(op(0x25), &operands(&[0, 3, 1])),
                StepResult::Continue
            );
        }
        // The mask switch only queues a toggle; the `mass_mask` opcode is the
        // only thing that writes effect header flags.
        assert_eq!(state.effects.slot(63).unwrap().flags(), before);
        assert_eq!(state.effects.active_count(), 1);
    }

    #[test]
    fn weapon_install_packs_the_room_sprites_once() {
        use crate::effects::fixtures;
        use crate::effects::room::{TimGeometry, UvRecord, WeaponEffects};

        let mut room = crate::state::RoomState::default();
        room.effects.index[0] = 3;
        let mut sprite = fixtures::sprite(3, std::array::from_fn(|_| Vec::new()));
        sprite.geometry = TimGeometry {
            width: 64,
            height: 40,
            clut_rows: 2,
        };
        sprite.info.uvs = vec![UvRecord {
            u: 8,
            v: 12,
            pivot_x: 64,
            pivot_y: 64,
        }];
        room.effects.sprites.push(sprite);

        let mut weapon = WeaponEffects::default();
        weapon.index[0] = 9;
        let mut weapon_sprite = fixtures::sprite(9, std::array::from_fn(|_| Vec::new()));
        weapon_sprite.geometry = TimGeometry {
            width: 128,
            height: 50,
            clut_rows: 3,
        };
        weapon.sprites.push(weapon_sprite);

        let mut expected = room.effects.clone();
        crate::effects::pages::pack(&weapon, &mut expected);

        let id = crate::state::RoomId::parse("1010").unwrap();
        let mut state = GameState::new(id, &room);
        let packed_by_new = (*state.room_effects).clone();
        state.set_weapon_effects(weapon);
        assert_eq!(
            (*state.room_effects).clone(),
            packed_by_new,
            "installing the weapon table must not re-pack the room records"
        );
        state.resolve_room_effects(&room);
        assert_eq!(
            (*state.room_effects).clone(),
            expected,
            "resolve_room_effects must re-pack from the fresh room data once"
        );
        assert_eq!(state.room_effects.sprites[0].info.page_id, 0x18);
        assert_eq!(state.room_effects.sprites[0].info.page_v, 50);
        assert_eq!(state.room_effects.sprites[0].info.uvs[0].v, 62);
    }

    #[test]
    fn enter_room_clears_the_effect_pool() {
        use crate::state::RoomId;
        let mut state = effect_game();
        let room_effects = std::rc::Rc::clone(&state.room_effects);
        crate::effects::create(&mut state, &room_effects, 9, 0, 0, [0, 0, 0], 0, 0);
        assert_eq!(state.effects.active_count(), 1);
        state.enter_room(
            RoomId::parse("1020").unwrap(),
            &crate::state::RoomState::default(),
        );
        assert_eq!(
            state.effects.active_count(),
            0,
            "no slot leaks across a door"
        );
        assert_eq!(
            state.effects.free_slots(),
            crate::effects::EFFECT_POOL_SIZE as u8
        );
        assert_eq!(state.last_tracked_effect, None);
        assert!(state.effect_missing_logged.is_empty());
    }

    #[test]
    fn camera_only_door_keeps_the_current_room_as_target() {
        let mut state = game();
        let mut door = door(0x41, 0);
        door.camera = 0x80 | 2;
        state.room_actions[0] = Some(door_action(door));
        state.doors[0] = Some(door);
        state.interact([-550, 0, 50], 0, true);
        let transition = state.transition.expect("camera-only transition");
        assert_eq!(transition.target, state.id);
        assert_eq!(state.transition_door.unwrap().camera, 0x80 | 2);
    }

    /// Only what a script lowers after the door opens lets go of its stops:
    /// `Sce_Door` raises again what was lowered before.
    #[test]
    fn a_door_raises_the_stops_a_script_lowered_before_it() {
        let mut state = GameState {
            id: RoomId::parse("4010").unwrap(),
            is_re2_room: true,
            ..GameState::default()
        };
        state.re2.set_flag(2, 1, 0);
        let door = Door {
            camera: 0x80,
            ..Door::default()
        };
        assert!(state.begin_transition(&door));
        state.re2.script_door = true;
        let partner = crate::scd2::host::SPLAYER_SLOT;
        assert!(state.re2.character_stopped(partner));
        state.re2.set_flag(2, 1, 0);
        assert!(!state.re2.character_stopped(partner));
    }

    #[test]
    fn a_door_zeroes_the_message_word_until_the_post_door_reset() {
        let mut state = game();
        let door = door(0x41, 0);
        state.room_actions[0] = Some(door_action(door));
        state.doors[0] = Some(door);
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_some());
        assert_eq!(
            state.message_flags, 0,
            "door_begin_transition clears the word"
        );

        state.reset_message_flags_after_door();
        assert_eq!(state.message_flags, MESSAGE_FLAGS_INITIAL);

        // A door-animation message raised on the zeroed word keeps its pause
        // mask and releases to the reset word, not to the zero it captured.
        state.message_flags = 0;
        state.show_message(0, 0xFF);
        state.reset_message_flags_after_door();
        assert_eq!(state.message_flags, MESSAGE_FLAGS_INITIAL & !0xFF);
        state.cancel_message();
        assert_eq!(state.message_flags, MESSAGE_FLAGS_INITIAL);
    }

    #[test]
    fn evt_work_set_selects_the_entity_slot() {
        let mut state = game();
        let op = event_top_op(0x04).unwrap();
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_misc(op, &operands(&[1, 2, 0])),
                StepResult::Continue
            );
            assert_eq!(host.state().selected_entity, 3);
            assert_eq!(
                host.on_misc(op, &operands(&[0, 9, 0])),
                StepResult::Continue
            );
            assert_eq!(host.state().selected_entity, 0);
            assert_eq!(
                host.on_misc(op, &operands(&[2, 0, 0])),
                StepResult::Continue
            );
            assert_eq!(host.state().selected_entity, ENTITY_NONE);
        }
    }

    #[test]
    fn dir_set_writes_the_player_entity() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_player(op(0x20), &operands(&[0, 0, 2048, 0, 6800, 0, 9000])),
                StepResult::Continue
            );
        }
        assert_eq!(state.entities[0].pos, [6800, 0, 9000]);
        assert_eq!(state.entities[0].angle, 2048);
        assert!(state.entities[0].active());
    }

    /// Operand list of an `enemy` (0x1B) spawn record, in signature order.
    fn enemy_record(id: u8, behavior: u8, guard: u8, force: u8, slot: u8) -> Vec<Operand> {
        operands(&[
            i64::from(id),
            i64::from(behavior),
            i64::from(guard),
            i64::from(force),
            2,    // SCA hit words
            7,    // rotation X
            2220, // yaw
            9,    // rotation Z
            7280, // X
            0,    // Y
            3920, // Z
            i64::from(slot),
            0x10, // animation id
            0x0C, // animation frame
            3,    // variant high nibble
        ])
    }

    #[test]
    fn enemy_spawn_initialises_the_character_slot() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        assert_eq!(
            host.on_enemy(op(0x1B), &enemy_record(0x23, 0x06, 0xFF, 1, 0)),
            StepResult::Continue
        );
        let entity = host.state().entity(1).expect("enemy slot 0 -> entity 1");
        assert_eq!(entity.id, 0x23);
        assert_eq!(entity.behavior_flags, 0x06);
        assert!(entity.active());
        assert_eq!(entity.pos, [7280, 0, 3920]);
        assert_eq!(entity.pitch, 7);
        assert_eq!(entity.angle, 2220);
        assert_eq!(entity.roll, 9);
        assert_eq!(entity.animation_id, 0x10);
        assert_eq!(entity.animation_frame_id, 0x0C);
        assert_eq!(entity.timing_control, 1);
        assert_eq!(entity.death_event_id, 0xFF);
        assert_eq!(entity.variant, 0x30 | 0x80);
        assert_eq!(entity.sca_radius, DEFAULT_ENEMY_RADIUS);
        assert_eq!(entity.sca_half_height, DEFAULT_ENEMY_HALF_HEIGHT);
        assert_eq!(entity.sca_offset, DEFAULT_ENEMY_SCA_OFFSET);
        assert_eq!(entity.state(), 0);
        assert_eq!(entity.ignore(), 0);
        assert_eq!(entity.action_behavior, 0);
        assert_eq!(entity.action_state, 0);
        assert_eq!(entity.hit_state, 0);
        assert_eq!(entity.look_at_flags, 0);
        assert_eq!(host.state().enemy_count, 1);
    }

    #[test]
    fn enemy_spawn_zero_extends_xz_and_sign_extends_y() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        // X and Z are unsigned operands; Y is signed.
        let record = operands(&[0x23, 0, 0xFF, 1, 0, 0, 0, 0, -1, -1, -32768, 0, 0, 0, 0]);
        assert_eq!(host.on_enemy(op(0x1B), &record), StepResult::Continue);
        assert_eq!(host.state().entities[1].pos, [0xFFFF, -1, 0x8000]);
    }

    #[test]
    fn enemy_guard_bit_skips_the_record() {
        let mut state = game();
        state.flags[usize::from(BANK_ENEMIES)].apply(5, 0);
        let mut host = ScdGameHost::new(&mut state);
        assert_eq!(
            host.on_enemy(op(0x1B), &enemy_record(0x23, 0x06, 5, 1, 0)),
            StepResult::Continue
        );
        assert!(!host.state().entities[1].active());
        assert_eq!(host.state().enemy_count, 0);
    }

    #[test]
    fn enemy_guard_ff_ignores_the_enemy_bank() {
        let mut state = game();
        state.flags[usize::from(BANK_ENEMIES)].apply(5, 0);
        let mut host = ScdGameHost::new(&mut state);
        assert_eq!(
            host.on_enemy(op(0x1B), &enemy_record(0x23, 0x06, 0xFF, 1, 0)),
            StepResult::Continue
        );
        assert!(host.state().entities[1].active());
        assert_eq!(host.state().enemy_count, 1);
    }

    /// Documented deviation: the original's no-force path runs the saved-state
    /// restore and re-initialises when it misses; the port has no snapshot
    /// store, so it keeps the occupied slot. Every shipped character record
    /// Without a matching saved snapshot, a no-force record re-initialises
    /// the occupied slot in place (the original's reset block); with one, the
    /// snapshot is restored and the record's position is ignored.
    #[test]
    fn enemy_spawn_without_force_reinitialises_an_occupied_slot() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        host.on_enemy(op(0x1B), &enemy_record(0x23, 0x06, 0xFF, 1, 0));
        host.on_enemy(op(0x1B), &enemy_record(0x27, 0x02, 0xFF, 0, 0));
        let entity = host.state().entities[1];
        assert_eq!(entity.id, 0x27, "the record re-initialised the slot");
        assert_eq!(entity.behavior_flags, 0x02);
        assert_eq!(host.state().enemy_count, 1);
        assert!(
            host.state()
                .saved_enemies
                .iter()
                .all(|enemy| !enemy.occupied())
        );
    }

    #[test]
    fn enemy_spawn_without_force_restores_a_matching_snapshot() {
        let mut state = game();
        state.saved_enemies[0] = crate::combat::SavedEnemyState {
            status_flags: 1,
            behavior_flags: 0x06,
            room: state.id.room,
            enemy_type: 0x30,
            state: 1,
            pos: [700, -20, 900],
            angle: 0x123,
            valid: 5,
        };
        let mut host = ScdGameHost::new(&mut state);
        host.on_enemy(op(0x1B), &enemy_record(0x23, 0x06, 0xFF, 0, 0));
        let entity = host.state().entities[1];
        assert_eq!(entity.id, 0x23, "the reset block still writes the id");
        assert_eq!(entity.pos, [700, 0, 900], "the saved X/Z were restored");
        assert_eq!(entity.angle, 0x123);
        assert_eq!(entity.behavior_flags, 0x06);
        assert!(!host.state().saved_enemies[0].occupied());
        assert_eq!(host.state().enemy_count, 1);
    }

    #[test]
    fn enemy_force_init_reinitialises_an_occupied_slot() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        host.on_enemy(op(0x1B), &enemy_record(0x23, 0x06, 0xFF, 1, 0));
        host.on_enemy(op(0x1B), &enemy_record(0x27, 0x02, 0xFF, 1, 0));
        let entity = host.state().entities[1];
        assert_eq!(entity.id, 0x27);
        assert_eq!(entity.behavior_flags, 0x02);
        assert_eq!(host.state().enemy_count, 1, "re-init does not double count");
    }

    #[test]
    fn an_enemy_spawned_over_a_slot_drops_its_held_joints() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        host.on_enemy(op(0x1B), &enemy_record(0x08, 0x06, 0xFF, 1, 0));
        host.state_mut().entity_anims[1]
            .held
            .push((12, crate::anim::Mat4x3::default()));
        host.on_enemy(op(0x1B), &enemy_record(0x27, 0x02, 0xFF, 0, 0));
        assert!(host.state().entity_anims[1].held.is_empty());
    }

    #[test]
    fn enemy_slot_nibble_selects_the_entity_and_counts_allocations() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        host.on_enemy(op(0x1B), &enemy_record(0x23, 0, 0xFF, 1, 0));
        host.on_enemy(op(0x1B), &enemy_record(0x27, 0, 0xFF, 1, 3));
        assert!(host.state().entities[1].active());
        assert!(host.state().entities[4].active());
        assert_eq!(host.state().enemy_count, 2);
    }

    #[test]
    fn enemy_monster_ids_allocate_and_out_of_range_ids_do_not() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        // Monster ids allocate like characters; 0x2F and above are outside the
        // original's dispatch table and allocate nothing.
        for id in [0x00, 0x11, 0x15, 0x16, 0x1F] {
            assert_eq!(
                host.on_enemy(op(0x1B), &enemy_record(id, 0, 0xFF, 1, 0)),
                StepResult::Continue
            );
        }
        assert!(host.state().entities[1].active());
        assert_eq!(
            host.state().entities[1].id,
            0x1F,
            "the last monster id wins"
        );
        assert_eq!(host.state().enemy_count, 1, "the slot was re-initialised");

        host.on_enemy(op(0x1B), &enemy_record(0x2F, 0, 0xFF, 1, 1));
        assert!(!host.state().entities[2].active());
        assert_eq!(host.state().enemy_count, 1);
    }

    #[test]
    fn eml_state_writes_behaviour_and_action_fields() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        let op = op(0x28);
        // Sub 0: behavior_flags.
        assert_eq!(
            host.on_enemy(op, &operands(&[0, 0, 0, 0x42, 0])),
            StepResult::Continue
        );
        assert_eq!(host.state().entities[1].behavior_flags, 0x42);
        // Sub 2: action_behavior, clearing action_state.
        host.state_mut().entities[1].action_state = 7;
        host.on_enemy(op, &operands(&[0, 0, 2, 0x35, 0]));
        assert_eq!(host.state().entities[1].action_behavior, 0x35);
        assert_eq!(host.state().entities[1].action_state, 0);
        // Sub 10: action_state.
        host.on_enemy(op, &operands(&[0, 0, 10, 3, 0]));
        assert_eq!(host.state().entities[1].action_state, 3);
        // Sub 1: state 2 with health and hit state.
        host.state_mut().entities[1].set_state(8);
        host.state_mut().entities[1].set_ignore(4);
        host.on_enemy(op, &operands(&[0, 0, 1, 96, 5]));
        let entity = host.state().entities[1];
        assert_eq!(entity.state(), 2);
        assert_eq!(entity.ignore(), 0);
        assert_eq!(entity.health, 96);
        assert_eq!(entity.hit_state, 5);
        assert_eq!(entity.action_behavior, 0);
        assert_eq!(entity.action_state, 0);
    }

    #[test]
    fn eml_state_status_flags_modes() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        let op = op(0x28);
        // The high byte selects write (0), OR (1) or XOR (2); the low byte is
        // the value.
        host.on_enemy(op, &operands(&[0, 0, 3, 0x0003, 0]));
        assert_eq!(host.state().entities[1].status_flags, 0x03);
        host.on_enemy(op, &operands(&[0, 0, 3, 0x0104, 0]));
        assert_eq!(host.state().entities[1].status_flags, 0x07);
        host.on_enemy(op, &operands(&[0, 0, 3, 0x0202, 0]));
        assert_eq!(host.state().entities[1].status_flags, 0x05);
        host.on_enemy(op, &operands(&[0, 0, 3, 0x0908, 0]));
        assert_eq!(host.state().entities[1].status_flags, 0x05);
    }

    #[test]
    fn eml_state_yaw_blend_follow_state_and_joints() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        let op = op(0x28);
        // Sub 5: yaw.
        host.on_enemy(op, &operands(&[0, 0, 5, 0x0ABC, 0]));
        assert_eq!(host.state().entities[1].angle, 0x0ABC);
        // Sub 6: blend counter cleared.
        host.state_mut().entities[1].blend_counter = 9;
        host.on_enemy(op, &operands(&[0, 0, 6, 0, 0]));
        assert_eq!(host.state().entities[1].blend_counter, 0);
        // Sub 8: the follow state entry.
        host.state_mut().entities[1].set_state(1);
        host.state_mut().entities[1].set_ignore(3);
        host.state_mut().entities[1].action_behavior = 5;
        host.state_mut().entities[1].action_state = 5;
        host.on_enemy(op, &operands(&[0, 0, 8, 0, 0]));
        let entity = host.state().entities[1];
        assert_eq!(entity.state(), 9);
        assert_eq!(entity.ignore(), 0);
        assert_eq!(entity.action_behavior, 0);
        assert_eq!(entity.action_state, 0);
        // Sub 9: joint flags XOR.
        host.state_mut().entities[1].joint_flags = 0x0005;
        host.on_enemy(op, &operands(&[0, 0, 9, 0x0003, 0]));
        assert_eq!(host.state().entities[1].joint_flags, 0x0006);
    }

    #[test]
    fn eml_state_ignores_unknown_slots_and_subcommands() {
        let mut state = game();
        state.entities[1].behavior_flags = 3;
        let mut host = ScdGameHost::new(&mut state);
        host.on_enemy(op(0x28), &operands(&[0, 0, 4, 0, 0]));
        host.on_enemy(op(0x28), &operands(&[0, 0xFE, 0, 0, 0]));
        assert_eq!(host.state().entities[1].behavior_flags, 3);
    }

    #[test]
    fn tick_entities_walks_active_slots_and_freezes_with_a_message() {
        let mut state = game();
        state.entities[1].id = crate::enemy::FIRST_ID;
        state.entities[3].id = crate::enemy::FIRST_ID + 1;
        state.entities[1].set_active(true);
        state.entities[3].set_active(true);
        let mut room = RoomState::default();
        let pack =
            crate::pack::Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap())
                .unwrap();
        let mut models = crate::enemy::EntityModelCache::default();
        assert_eq!(state.tick_entities(&mut room, &mut models, &pack, None), 2);
        assert!(state.entities[1].active());
        assert!(state.entities[3].active());

        // A message whose pause word masks the character-think bit freezes the
        // characters, and the character driver must not run behind the window.
        state.show_message(1, MESSAGE_FLAG_ENTITIES);
        assert!(state.message_freezes_entities());
        assert_eq!(state.tick_entities(&mut room, &mut models, &pack, None), 0);

        // The player-state bit is a different one: a message that only masks
        // it keeps the characters running.
        state.cancel_message();
        state.show_message(1, MESSAGE_FLAG_PLAYER_STATE);
        assert!(state.message_locks_controls());
        assert!(!state.message_freezes_entities());
        assert_eq!(state.tick_entities(&mut room, &mut models, &pack, None), 2);
    }

    #[test]
    fn scratch_word_accessors_compose_adjacent_bytes_little_endian() {
        let mut entity = Entity::default();
        entity.set_writhe_velocity(-0x1234);
        assert_eq!(
            (entity.attacking_direction, entity.dir_control_flags),
            (0xCC, 0xED)
        );
        assert_eq!(entity.writhe_velocity(), -0x1234);

        entity.set_writhe_amplitude(0x1600);
        assert_eq!((entity.tex_bank, entity.seq_counter), (0x00, 0x16));
        assert_eq!(entity.writhe_amplitude(), 0x1600);

        entity.set_tint_flashes(-1);
        assert_eq!((entity.angle_turn_delta, entity.move_timer), (0xFF, 0xFF));
        assert_eq!(entity.tint_flashes(), -1);

        entity.set_groan_timer(0x0028);
        assert_eq!((entity.action_speed, entity.hit_threshold), (0x28, 0x00));
        assert_eq!(entity.groan_timer(), 0x28);

        entity.set_sink_wobble(0x0200);
        assert_eq!((entity.behavior_step, entity.action_counter), (0x00, 0x02));
        assert_eq!(entity.sink_wobble(), 0x0200);
    }

    #[test]
    fn wasp_scratch_words_share_the_dword_and_keep_their_neighbour() {
        let mut entity = Entity::default();
        entity.set_wasp_distance(0x1234);
        assert_eq!(entity.wasp_distance(), 0x1234);
        assert_eq!(entity.wasp_collision(), 0, "the high half starts clear");
        entity.set_wasp_collision(0xABCD);
        assert_eq!(entity.wasp_collision(), 0xABCD);
        assert_eq!(entity.wasp_distance(), 0x1234, "the low half is preserved");
        assert_eq!(entity.subpixel_pos_x, 0xABCD_1234u32 as i32);
        entity.set_wasp_distance(0xFFF0);
        assert_eq!(
            entity.wasp_distance(),
            0xFFF0,
            "the distance word is a raw u16 view"
        );
        assert_eq!(
            entity.wasp_collision(),
            0xABCD,
            "and does not disturb the top"
        );
        assert_eq!(entity.stored_pos_z(), 0xABCD_FFF0u32 as i32);
    }

    #[test]
    fn stored_position_words_compose_three_fields_and_a_dword() {
        let mut entity = Entity::default();
        entity.set_stored_pos_x(-0x0007_1234);
        assert_eq!(entity.splatter_flag, 0xCC);
        assert_eq!(entity.bob_speed, 0xED);
        assert_eq!(entity.reaction_timer, -8);
        assert_eq!(entity.stored_pos_x(), -0x0007_1234);

        entity.set_stored_pos_z(0x1234_5678);
        assert_eq!(entity.subpixel_pos_x, 0x1234_5678);
        assert_eq!(entity.stored_pos_z(), 0x1234_5678);
    }

    #[test]
    fn adder_scratch_words_compose_the_shared_bytes() {
        let mut entity = Entity::default();
        entity.set_sca_active(0x0201);
        assert_eq!((entity.splatter_flag, entity.bob_speed), (0x01, 0x02));
        assert_eq!(entity.sca_active(), 0x0201);

        entity.set_sca_touch(-2);
        assert_eq!((entity.tex_bank, entity.seq_counter), (0xFE, 0xFF));
        assert_eq!(entity.sca_touch(), -2);

        entity.set_room_collision(0x0102);
        assert_eq!((entity.is_moving, entity.move_max_steps), (0x02, 0x01));
        assert_eq!(entity.room_collision(), 0x0102);

        entity.set_stuck_frames(0x00FF);
        assert_eq!(entity.reaction_timer, 0x00FF);
        assert_eq!(entity.stuck_frames(), 0x00FF);

        // The dword view over the same bytes still composes over the words.
        entity.set_stored_pos_x(0x1234_5678);
        assert_eq!(entity.sca_active(), 0x5678);
        assert_eq!(entity.stuck_frames(), 0x1234);
        assert_eq!(entity.stored_pos_x(), 0x1234_5678);
    }

    #[test]
    fn monster_plant_scratch_views_compose_the_shared_bytes() {
        let mut e = Entity::default();
        e.set_mp_dist(-0x0001_2345);
        assert_eq!(
            (
                e.attacking_direction,
                e.dir_control_flags,
                e.tex_bank,
                e.seq_counter,
            ),
            (0xBB, 0xDC, 0xFE, 0xFF)
        );
        assert_eq!(e.mp_dist(), -0x0001_2345);

        e.set_mp_holdoff(-0x1234);
        assert_eq!((e.angle_turn_delta, e.move_timer), (0xCC, 0xED));
        assert_eq!(e.mp_holdoff(), -0x1234);

        e.set_mp_anim_end(0x1234);
        assert_eq!((e.is_moving, e.move_max_steps), (0x34, 0x12));
        assert_eq!(e.mp_anim_end(), 0x1234);

        e.set_mp_seg(-2);
        assert_eq!((e.splatter_flag, e.bob_speed), (0xFE, 0xFF));
        assert_eq!(e.mp_seg(), -2);

        e.set_mp_timer_a(-0x0C);
        assert_eq!(e.reaction_timer, -0x0C);
        assert_eq!(e.mp_timer_a(), -0x0C);

        // The timer/fidget pair shares the fixed-position dword and neither
        // half disturbs the other.
        e.set_mp_timer_b(0x003C);
        assert_eq!(e.mp_timer_b(), 0x003C);
        assert_eq!(e.mp_fidget(), 0);
        e.set_mp_fidget(-3);
        assert_eq!(e.mp_fidget(), -3);
        assert_eq!(e.mp_timer_b(), 0x003C);
        assert_eq!(e.subpixel_pos_x, 0xFFFD_003C_u32 as i32);

        e.set_mp_alerted(0x0102);
        assert_eq!((e.action_speed, e.hit_threshold), (0x02, 0x01));
        assert_eq!(e.mp_alerted(), 0x0102);

        e.set_mp_angle_bk(-0x1234);
        assert_eq!((e.behavior_step, e.action_counter), (0xCC, 0xED));
        assert_eq!(e.mp_angle_bk(), -0x1234);

        e.set_mp_swerve(3);
        assert_eq!((e.move_speed_byte, e.turn_speed), (0x03, 0x00));
        assert_eq!(e.mp_swerve(), 3);

        e.set_mp_shadow(0x0101);
        assert_eq!((e.internal_timer, e.scratch_183), (0x01, 0x01));
        assert_eq!(e.mp_shadow(), 0x0101);

        e.set_mp_hits(5);
        assert_eq!((e.stagger_timer, e.scratch_189), (5, 0));
        assert_eq!(e.mp_hits(), 5);

        e.set_mp_step_word(0x0304);
        assert_eq!((e.action_behavior, e.action_state), (0x04, 0x03));
        assert_eq!(e.mp_step_word(), 0x0304);
    }

    #[test]
    fn computer_arm_scratch_views_compose_the_shared_bytes() {
        let mut e = Entity::default();
        e.set_arm_vel_x(-1);
        assert_eq!(e.arm_vel_x(), -1);
        e.set_arm_vel_z(-0x0001_2345);
        assert_eq!((e.angle_turn_delta, e.move_timer), (0xBB, 0xDC));
        assert_eq!(e.arm_vel_z(), -0x0001_2345);
        e.set_arm_pos_x(0x1234_5678);
        assert_eq!(
            (e.splatter_flag, e.bob_speed, e.reaction_timer),
            (0x78, 0x56, 0x1234)
        );
        assert_eq!(e.arm_pos_x(), 0x1234_5678);
        e.set_arm_pos_z(-2);
        assert_eq!(e.arm_pos_z(), -2);
        assert_eq!(e.subpixel_pos_x, -2);
        e.set_arm_y(0x0001_0203);
        assert_eq!(e.arm_y(), 0x0001_0203);
        assert_eq!(
            (
                e.action_speed,
                e.hit_threshold,
                e.behavior_step,
                e.action_counter
            ),
            (0x03, 0x02, 0x01, 0x00)
        );
        e.set_arm_vel_y(-0x0002_0304);
        assert_eq!(e.arm_vel_y(), -0x0002_0304);

        // The gate word is the low half of the state-mirror dword and leaves
        // the bytes above it alone.
        e.state_mirror = 0xFFFF_FFFF;
        e.set_arm_gate(0x0032);
        assert_eq!(e.arm_gate(), 0x0032);
        assert_eq!(e.state_mirror, 0xFFFF_0032);
        e.set_arm_gate(-1);
        assert_eq!(e.arm_gate(), -1);
    }

    #[test]
    fn srand_reseeds_the_stream_and_the_frame_seed_steps_the_lfsr() {
        let mut state = GameState::default();
        state.srand(0xB23);
        assert_eq!(state.rand_state, 0xB23, "the stream is reseeded");
        state.rand_seed = 0x0020;
        // prev = 0x0020: taps = 0x0000, they agree, so bit 15 is fed back and
        // the shifted seed becomes 0x8010.
        assert_eq!(state.lfsr_step(), 0x10);
        assert_eq!(state.rand_seed, 0x8010);
        // prev = 0x0006: taps = bit 1 set, bit 9 clear, they disagree; the
        // shifted seed keeps bit 15 clear.
        state.rand_seed = 0x0006;
        assert_eq!(state.lfsr_step(), 0x03);
        assert_eq!(state.rand_seed, 0x0003);
        assert_eq!(
            state.monster_plant_sides, 0,
            "the shared register starts clear"
        );
    }

    #[test]
    fn crow_altitude_bounds_are_signed_views_of_the_adder_words() {
        let mut entity = Entity::default();
        entity.set_crow_floor_limit(-0x0BB8);
        assert_eq!(entity.room_collision(), 0xF448, "the raw word wraps");
        assert_eq!(entity.crow_floor_limit(), -0x0BB8);
        entity.set_room_collision(0x0102);
        assert_eq!(entity.crow_floor_limit(), 0x0102, "the shared word");

        entity.set_crow_ceil_limit(-0x1194);
        assert_eq!(entity.sca_active(), 0xEE6C);
        assert_eq!(entity.crow_ceil_limit(), -0x1194);
        assert_eq!(
            entity.room_collision(),
            0x0102,
            "the two bounds occupy independent words"
        );

        // The crow's own typed fields and the stored velocity keep their
        // widths.
        entity.floor_step = -3399;
        entity.swerve = -0x40;
        entity.swerve_latch = 4;
        entity.struggle = -1;
        entity.alt_bias = -400;
        entity.speed = [1, 0, -2];
        assert_eq!(
            (
                entity.floor_step,
                entity.swerve,
                entity.swerve_latch,
                entity.struggle,
                entity.alt_bias,
                entity.speed,
            ),
            (-3399, -0x40, 4, -1, -400, [1, 0, -2])
        );
    }

    #[test]
    fn player_mashing_masks_the_directions_and_the_action_bit() {
        let mut state = GameState::default();
        assert!(!state.player_mashing(), "a quiet pad is no mash");
        state.dpad_pressed = 0x0010;
        assert!(state.player_mashing(), "the run button counts");
        state.dpad_pressed = 0x0004;
        assert!(state.player_mashing(), "a d-pad direction counts");
        state.dpad_pressed = PAD_ACTION_HELD;
        assert!(state.player_mashing(), "the action button counts");
        state.dpad_pressed = 0x0040 | 0x0100;
        assert!(!state.player_mashing(), "unmapped bits do not");
    }

    #[test]
    fn mash_reduce_counts_buttons_and_directions() {
        let mut state = GameState::default();
        assert_eq!(state.mash_reduce(), 0);
        state.dpad_pressed = PAD_ACTION_HELD;
        assert_eq!(state.mash_reduce(), 2, "the face button");
        state.dpad_pressed = 0x0004;
        assert_eq!(state.mash_reduce(), 3, "a direction");
        state.dpad_pressed = PAD_ACTION_HELD | 0x0004;
        assert_eq!(state.mash_reduce(), 5, "both");
    }

    #[test]
    fn zombie_scratch_views_compose_and_round_trip() {
        let mut e = Entity::default();
        // The four state bytes and the mirror dword.
        e.set_state_word(0x03020101);
        assert_eq!(
            (e.state(), e.ignore(), e.action_behavior, e.action_state),
            (1, 1, 2, 3)
        );
        e.state_mirror = 0x07060504;
        e.set_state_word(e.state_mirror);
        assert_eq!(
            (e.state(), e.ignore(), e.action_behavior, e.action_state),
            (4, 5, 6, 7)
        );

        // The +0x170 turn accumulator and the +0x172 movement word.
        e.set_zombie_turn_delta(-8);
        assert_eq!(e.zombie_turn_delta(), -8);
        assert_eq!((e.angle_turn_delta, e.move_timer), (0xF8, 0xFF));
        e.set_zombie_move_word(0x0201);
        assert_eq!((e.is_moving, e.move_max_steps), (1, 2));
        assert_eq!(e.zombie_move_word(), 0x0201);

        // The +0x174 part word and the +0x178..0x17B byte/word aliases.
        e.set_zombie_part_word(0x0102);
        assert_eq!((e.splatter_flag, e.bob_speed), (2, 1));
        e.set_zombie_unk_178(9);
        e.set_zombie_unk_179(8);
        e.set_zombie_wander_word(0x1234);
        assert_eq!((e.zombie_unk_178(), e.zombie_unk_179()), (9, 8));
        assert_eq!(e.zombie_wander_word(), 0x1234);
        assert_eq!(e.stored_pos_z(), 0x1234_0809);

        // The joint flag byte: bit 0 is the active/hidden bit, bits 1-7 the
        // gore state.
        e.set_joint_flag(4, 0x0D);
        assert_eq!(e.joint_flag(4), 0x0D);
        assert_eq!(e.joint_flags_hi[4], 0x0C);
        assert_eq!(e.joint_flags & (1 << 4), 0, "visible");
        e.set_joint_flag(4, 0x0C);
        assert_eq!(e.joint_flag(4), 0x0C);
        assert_eq!(e.joint_flags & (1 << 4), 1 << 4, "hidden");
        // Other joints are untouched.
        assert_eq!(e.joint_flag(5), 1);
    }

    #[test]
    fn additive_model_tint_rebases_green_and_accumulates() {
        let mut entity = Entity::default();
        assert_eq!(entity.model_tint_rgb(), [255, 255, 255]);

        // (0, -1, -2): the brighter of red/green is red, so green drops one
        // step and blue two; green is then forced off and blue stays above
        // the 0.36 floor.
        entity.add_model_tint(0, -1, -2);
        assert_eq!(entity.model_tint, [0, -31, -2]);
        assert_eq!(entity.model_tint_rgb(), [255, 0, (29 * 255 / 31) as u8]);

        // Five more flashes walk blue down to 19/31; green stays off.
        for _ in 0..5 {
            entity.add_model_tint(0, -1, -2);
        }
        assert_eq!(entity.model_tint[2], -12);
        assert_eq!(entity.model_tint_rgb()[2], (19 * 255 / 31) as u8);

        // Enough flashes pin the channels at the dark end.
        for _ in 0..20 {
            entity.add_model_tint(0, -1, -2);
        }
        assert_eq!(entity.model_tint, [0, -31, -31]);
        assert_eq!(entity.model_tint_rgb(), [255, 0, 0]);

        // The blue floor snaps the channel off below 12/31.
        let mut entity = Entity::default();
        entity.model_tint[2] = -20;
        entity.add_model_tint(0, 0, 0);
        assert_eq!(entity.model_tint[2], -31);
    }

    #[test]
    fn tint_queue_clamps_signed_bytes_and_stores_the_words() {
        let mut entity = Entity::default();
        entity.queue_model_tint(0, -6, -12, 0, 0x100);
        assert_eq!(entity.tint_queue, [0, -6, -12]);
        assert_eq!(entity.tint_queue_word_a, 0);
        assert_eq!(entity.tint_queue_word_b, 0x100);
        assert!(entity.tint_queue_armed);

        // The add wraps through the signed byte before the clamp, exactly
        // like the original's byte store.
        entity.tint_queue[0] = 127;
        entity.queue_model_tint(1, 0, 0, 0, 0);
        assert_eq!(entity.tint_queue[0], -31, "0x80 wraps to -128, then clamps");

        entity.retarget_model_tint(5, 6, 7, 1, 2);
        assert_eq!(entity.tint_queue, [5, 6, 7]);
        assert_eq!((entity.tint_queue_word_a, entity.tint_queue_word_b), (1, 2));
        assert!(entity.tint_queue_armed);
    }

    #[test]
    fn tint_scan_matches_by_id_within_the_enemy_count() {
        let mut state = game();
        state.entities[1].id = 0x0e;
        state.entities[2].id = 0x0e;
        state.entities[3].id = 0x13;
        state.enemy_count = 2;
        state.tint_enemies_by_id(0x0e, 0, -1, -2);
        assert_eq!(state.entities[1].model_tint, [0, -31, -2]);
        assert_eq!(state.entities[2].model_tint, [0, -31, -2]);
        assert_eq!(
            state.entities[3].model_tint,
            [0, 0, 0],
            "an id past the live count is not scanned"
        );
    }

    #[test]
    fn back_walk_scan_spends_its_count_on_active_slots_only() {
        let mut state = game();
        state.entities[1].pos = [100, 0, 0];
        state.entities[2].set_active(true);
        state.entities[2].pos = [200, 0, 0];
        state.entities[3].set_active(true);
        state.entities[3].pos = [300, 0, 0];
        state.enemy_count = 1;
        let points: Vec<_> = state.back_walk_view_points().collect();
        assert_eq!(points, [[200, 0, 0]], "slot 3 is past the count");
        state.enemy_count = 2;
        let points: Vec<_> = state.back_walk_view_points().collect();
        assert_eq!(points, [[200, 0, 0], [300, 0, 0]]);
    }

    #[test]
    fn back_walk_scan_counts_dead_and_suppressed_enemies_without_testing_them() {
        let mut state = game();
        state.entities[1].set_active(true);
        state.entities[1].health = -1;
        state.entities[1].pos = [100, 0, 0];
        state.entities[2].set_active(true);
        state.entities[2].behavior_flags = 0x80;
        state.entities[2].pos = [200, 0, 0];
        state.entities[3].set_active(true);
        state.entities[3].pos = [300, 0, 0];
        state.enemy_count = 2;
        assert_eq!(state.back_walk_view_points().count(), 0);
        state.enemy_count = 3;
        let points: Vec<_> = state.back_walk_view_points().collect();
        assert_eq!(points, [[300, 0, 0]]);
    }

    #[test]
    fn back_walk_scan_stops_at_the_thirtieth_enemy_slot() {
        let mut state = game();
        state.entities[30].set_active(true);
        state.entities[30].pos = [300, 0, 0];
        state.entities[31].set_active(true);
        state.entities[31].pos = [400, 0, 0];
        state.enemy_count = 31;
        let points: Vec<_> = state.back_walk_view_points().collect();
        assert_eq!(points, [[300, 0, 0]], "slot 31 is past the 30-slot list");
    }

    #[test]
    fn platform_rand_follows_the_msvc_recurrence_from_the_crt_default_seed() {
        // The first draws of `state = state * 214013 + 2531011`, bits 16..30,
        // from the CRT default seed 1 (the process-global start); the values
        // are computed from the recurrence.
        let mut state = 1u32;
        let mut expected_state = 1u32;
        for expected in [41u16, 18467, 6334, 26500, 19169, 15724] {
            expected_state = expected_state.wrapping_mul(214013).wrapping_add(2531011);
            assert_eq!(platform_rand(&mut state), expected);
            assert_eq!(state, expected_state);
        }
    }

    #[test]
    fn the_frame_draw_lands_in_bio_card_word_three() {
        let mut state = game();
        state.draw_frame_rand();

        // The frame draw is the stream's first value from the CRT default 1.
        let draw = 41u16;
        assert_eq!(state.rand_state, 2745024);
        assert_eq!(state.rand_seed, draw);
        assert_eq!(state.state_words[3], draw);
        // The scripts' `cmpw 3` reads the word (mode 0 is unsigned equality).
        assert!(state.compare_word(3, 0, draw as i16));
        assert!(!state.compare_word(3, 0, 42));
    }

    /// `Scr_effect`: `fg_status`'s `0x8` goes before `0x4`, both step one
    /// count and set the offset over a script's, and `0x2` steps it and
    /// leaves the offset alone.
    #[test]
    fn re2_quake_moves_the_frame_by_the_next_step_of_its_table() {
        use crate::scd2::host::{STATUS_BANK, STATUS_QUAKE, STATUS_QUAKE_2, STATUS_QUAKE_OFF};
        const SCRIPTS: [i32; 2] = [7, -7];
        let mut game = GameState::new(RoomId::parse("702").unwrap(), &RoomState::default());
        let mut pass = |step: u8, flags: &[u8]| {
            for flag in [STATUS_QUAKE, STATUS_QUAKE_2, STATUS_QUAKE_OFF] {
                game.re2
                    .set_flag(STATUS_BANK, flag, flags.contains(&flag).into());
            }
            game.re2.quake = step;
            game.screen_shake = SCRIPTS;
            game.tick_re2_quake();
            (game.re2.quake, game.screen_shake)
        };
        assert_eq!(pass(4, &[]), (4, SCRIPTS));
        // `0x52D838`.
        for (from, step, offset) in [
            (0, 1, [0, 0]),
            (2, 3, [0, -1]),
            (3, 4, [-1, -1]),
            (13, 14, [-1, -1]),
            (15, 0, [0, -1]),
        ] {
            assert_eq!(pass(from, &[STATUS_QUAKE]), (step, offset));
            assert_eq!(pass(from, &[STATUS_QUAKE, STATUS_QUAKE_2]), (step, offset));
        }
        // `0x52D858`.
        for (from, step, offset) in [
            (0, 1, [0, 0]),
            (2, 3, [0, -3]),
            (3, 4, [-1, 0]),
            (9, 10, [-2, -1]),
            (15, 0, [0, -2]),
        ] {
            assert_eq!(pass(from, &[STATUS_QUAKE_2]), (step, offset));
        }
        for flag in [STATUS_QUAKE, STATUS_QUAKE_2] {
            assert_eq!(pass(15, &[flag, STATUS_QUAKE_OFF]), (0, SCRIPTS));
        }
    }

    #[test]
    fn screen_shake_draws_three_values_and_clears_when_the_bit_is_off() {
        let mut state = game();
        // The bit is clear: the offset is cleared without touching the stream.
        let frozen = state.rand_state;
        state.roll_screen_shake();
        assert_eq!(state.screen_shake(), [0, 0]);
        assert_eq!(state.rand_state, frozen);

        state.flags[5].apply(MSF2_SCREEN_SHAKE, 0);
        // X = 41 & 1 = 1, Y = 18467 & 1 = 1, direction 6334 & 3 = 2 negates X.
        state.roll_screen_shake();
        assert_eq!(state.screen_shake(), [-1, 1]);
        // X = 26500 & 1 = 0, Y = 19169 & 1 = 1, direction 15724 & 3 = 0.
        state.roll_screen_shake();
        assert_eq!(state.screen_shake(), [0, 1]);
        assert_eq!(state.rand_state, 1_030_492_215, "six draws consumed");
    }

    #[test]
    fn re2_resets_a_scripts_shake_at_the_next_frame() {
        let mut state = game();
        state.is_re2_room = true;
        // 40D's quake ends on `sce_shake_on 0, 2`: that frame draws two rows up.
        state.screen_shake = [0, -2];
        assert_eq!(state.screen_offset(), [0, -2]);
        let frozen = state.rand_state;
        state.roll_screen_shake();
        assert_eq!(state.screen_shake(), [0, 0]);
        assert_eq!(state.screen_offset(), [0, 0]);
        assert_eq!(state.rand_state, frozen);
    }

    #[test]
    fn a_screen_border_room_keeps_the_last_shake_offset() {
        let mut state = game();
        state.flags[5].apply(MSF2_SCREEN_SHAKE, 0);
        state.roll_screen_shake();
        assert_eq!(state.screen_offset(), [-1, 1]);
        state.flags[5].apply(MSF2_SCREEN_SHAKE, 1);
        state.roll_screen_shake();
        // An ordinary room re-centres as soon as the shake stops ...
        assert_eq!(state.screen_shake(), [0, 0]);
        assert_eq!(state.screen_offset(), [0, 0]);
        // ... a screen-border room keeps the final roll.
        state.flags[5].apply(MSF2_SCREEN_BORDER, 0);
        assert_eq!(state.screen_offset(), [-1, 1]);
    }

    #[test]
    fn get_eml_state_reads_the_behavior_flags() {
        let mut state = game();
        state.entities[2].behavior_flags = 0x5A;
        let mut host = ScdGameHost::new(&mut state);
        assert_eq!(
            host.on_enemy(op(0x39), &operands(&[1])),
            StepResult::Continue
        );
        assert_eq!(host.state().last_enemy_flags, 0x5A);
        // An out-of-range enemy index leaves the byte alone.
        host.on_enemy(op(0x39), &operands(&[0x7F]));
        assert_eq!(host.state().last_enemy_flags, 0x5A);
    }

    /// Decode one actor instruction from its exact bytes, wrapped in the
    /// `evt_actor_begin`/`act_end`/`evt_finish` scaffolding the event stream
    /// needs, and return the decoded actor instruction.
    fn actor_bytes(bytes: &[u8]) -> Insn {
        let mut data = vec![0x01];
        data.extend_from_slice(bytes);
        data.extend_from_slice(&[0x8B, 0xFF]);
        let (insns, trailing) = crate::scd::reader::decode_event_stream(&data, 0, data.len());
        assert!(trailing.is_empty(), "fixture left trailing bytes");
        assert_eq!(insns[1].bytes, bytes, "fixture decoded the wrong width");
        insns[1].clone()
    }

    /// Feed one decoded actor instruction to the host.
    fn dispatch_actor(host: &mut ScdGameHost<'_>, insn: &Insn) -> StepResult {
        let Decoded::Actor(op) = insn.decoded else {
            panic!("fixture is not an actor instruction");
        };
        host.on_misc(op, &insn.operands)
    }

    #[test]
    fn actor_motion_byte_fixture_records_the_target_and_steps() {
        let mut state = game();
        state.selected_entity = 0;
        state.entities[0].pos = [10, 0, 20];
        let mut host = ScdGameHost::new(&mut state);
        // flags 0x13 (yaw+pitch, position mode), target (1000, -2, 0x500),
        // yaw step 0x28, pitch step 0x14.
        let insn = actor_bytes(&[0x81, 0x13, 0xE8, 0x03, 0xFE, 0xFF, 0x00, 0x05, 0x28, 0x14]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        let entity = host.state().entities[0];
        assert_eq!(entity.pos, [10, 0, 20], "the actor run never moves");
        assert_eq!(entity.look_at_flags, 0x13);
        assert_eq!(entity.target, [1000, -2, 0x500]);
        assert_eq!(entity.target_entity, None);
        assert_eq!(entity.look_at_yaw_step, 0x28);
        assert_eq!(entity.look_at_pitch_step, 0x14);
    }

    #[test]
    fn actor_motion_defaults_the_steps_and_keeps_the_flags_byte() {
        let mut state = game();
        state.selected_entity = 0;
        state.entities[0].look_at_flags = 0x10;
        let mut host = ScdGameHost::new(&mut state);
        let insn = actor_bytes(&[0x81, 0x11, 0x64, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        let entity = host.state().entities[0];
        assert_eq!(entity.target, [100, 0, 0]);
        assert_eq!(entity.look_at_yaw_step, 0xC0);
        assert_eq!(entity.look_at_pitch_step, 0x40);
    }

    #[test]
    fn actor_motion_zero_low_nibble_records_only_flags() {
        let mut state = game();
        state.selected_entity = 0;
        state.entities[0].target = [7, 8, 9];
        state.entities[0].look_at_yaw_step = 0x55;
        let mut host = ScdGameHost::new(&mut state);
        let insn = actor_bytes(&[0x81, 0x10]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        let entity = host.state().entities[0];
        assert_eq!(entity.look_at_flags, 0x10);
        assert_eq!(entity.target, [7, 8, 9], "no target without a low nibble");
        assert_eq!(entity.look_at_yaw_step, 0x55);
    }

    #[test]
    fn actor_motion_wraps_negative_coordinates() {
        let mut state = game();
        state.selected_entity = 0;
        let mut host = ScdGameHost::new(&mut state);
        // flags 0x33: yaw+pitch plus the +0x1000 wrap for negative x/y.
        let insn = actor_bytes(&[0x81, 0x33, 0x9C, 0xFF, 0x38, 0xFF, 0x00, 0x00, 0x20, 0x20]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        assert_eq!(
            host.state().entities[0].target,
            [0x1000 - 100, 0x1000 - 200, 0]
        );
    }

    #[test]
    fn actor_target_entity_uses_its_position() {
        let mut state = game();
        state.selected_entity = 0;
        state.entities[1].pos = [50, 0, 0];
        let mut host = ScdGameHost::new(&mut state);
        // flags 0x93: target entity type 1, index 0.
        let insn = actor_bytes(&[0x81, 0x93, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        assert_eq!(host.state().entities[0].target, [50, 0, 0]);
        assert_eq!(host.state().entities[0].target_entity, Some(1));
    }

    #[test]
    fn act_end_keeps_the_ignore_flag_while_act_reset_clears_it() {
        let mut state = game();
        state.selected_entity = 0;
        state.entities[0].set_ignore(3);
        let mut host = ScdGameHost::new(&mut state);

        // 0x8B (act_end) leaves the flag alone; 0x80 (act_reset) clears it and
        // falls through to the same state-exit path. Both exit the actor
        // sub-ISA, so they are dispatched directly rather than through the
        // byte-fixture helper.
        let end = actor_op(0x8B).unwrap();
        assert_eq!(host.on_misc(end, &[]), StepResult::Continue);
        assert_eq!(
            host.state().entities[0].ignore(),
            3,
            "act_end must not clear the ignore flag"
        );

        let reset = actor_op(0x80).unwrap();
        assert_eq!(host.on_misc(reset, &[]), StepResult::Continue);
        assert_eq!(
            host.state().entities[0].ignore(),
            0,
            "act_reset clears the ignore flag"
        );
    }

    /// `act_idle` zeroes the state word through +0x8A: the player's
    /// being-attacked flag and another entity's hit state. 40C's Barry
    /// rescue throws Jill (flag 1) and idles her from its actor script; a
    /// flag left set holds her in the damage state for good.
    #[test]
    fn act_idle_clears_the_byte_at_8a_by_slot() {
        let mut state = game();
        state.selected_entity = 0;
        state.entities[0].is_being_attacked = 1;
        state.entities[0].hit_state = 0x11;
        let mut host = ScdGameHost::new(&mut state);
        let idle = actor_op(0x86).unwrap();
        assert_eq!(host.on_misc(idle, &[]), StepResult::Continue);
        assert_eq!(host.state().entities[0].is_being_attacked, 0);
        assert_eq!(host.state().entities[0].state(), 1);

        let mut state = game();
        state.selected_entity = 1;
        state.entities[1].hit_state = 0x11;
        state.entities[1].is_being_attacked = 1;
        let mut host = ScdGameHost::new(&mut state);
        assert_eq!(host.on_misc(idle, &[]), StepResult::Continue);
        assert_eq!(host.state().entities[1].hit_state, 0);
        assert_eq!(host.state().entities[1].is_being_attacked, 1);
    }

    #[test]
    fn actor_run_completes_in_one_tick() {
        // A whole actor run: motion, animation and end. The VM must execute
        // every opcode in a single step, exactly like the original.
        let scripts = event_scripts(vec![vec![
            event_insn(0x1000, event_top_op(0x01).unwrap(), 1, &[]),
            actor_insn(
                0x1001,
                actor_op(0x81).unwrap(),
                10,
                &[0x13, 100, 0, 0, 0, 0],
            ),
            actor_insn(0x100B, actor_op(0x85).unwrap(), 4, &[7, 0x10, 0x21]),
            actor_insn(0x100F, actor_op(0x8B).unwrap(), 1, &[]),
            control_insn(0x1010, event_control_op(0xFF).unwrap(), 1, &[]),
        ]]);
        let mut state = game();
        let mut vm = EventVm::new(&scripts);
        vm.start(0, 0);
        let mut host = ScdGameHost::new(&mut state);
        vm.step(&mut host);
        assert_eq!(vm.active_slots(), 0, "the actor run completed in one tick");
        let entity = state.entities[0];
        assert_eq!(entity.target, [100, 0, 0]);
        assert_eq!(entity.state(), 8);
        assert_eq!(entity.action_behavior, 7);
        assert_eq!(entity.animation_id, 0x10);
        assert_eq!(entity.scd_anim_param, 0x21);
    }

    #[test]
    fn act_anim_seq_byte_fixture_maps_behavior_target_and_param() {
        let mut state = game();
        state.selected_entity = 0;
        state.entities[0].collision_flags = 0x80;
        let mut host = ScdGameHost::new(&mut state);
        // ROOM20D0's Richard walk: behaviour 3, target (7380, 2440), param 0x21.
        let insn = actor_bytes(&[0x83, 0x03, 0xD4, 0x1C, 0x88, 0x09, 0x21]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        let entity = host.state().entities[0];
        assert_eq!(entity.state(), 8);
        assert_eq!(entity.ignore(), 0);
        assert_eq!(entity.action_behavior, 3);
        assert_eq!(entity.action_state, 0);
        assert_eq!(entity.unk_c6, 0x1CD4);
        assert_eq!(entity.unk_c8, 0x0988);
        assert_eq!(entity.scd_anim_param, 0x21);
        assert_eq!(entity.scd_timer, 0x28);
        assert_eq!(entity.flags, 0);
        assert_eq!(
            entity.collision_flags, 0,
            "bit 7 is cleared when bit 4 is off"
        );
    }

    #[test]
    fn act_anim_seq_collision_flag_paths() {
        // Behaviour bit 4 set with the collision flag clear: set it and mask
        // the behaviour to its low nibble.
        let mut state = game();
        state.selected_entity = 0;
        let mut host = ScdGameHost::new(&mut state);
        let insn = actor_bytes(&[0x83, 0x13, 0xD4, 0x1C, 0x88, 0x09, 0x21]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        assert_eq!(state.entities[0].action_behavior, 3);
        assert_eq!(state.entities[0].collision_flags, 0x80);

        // Already set: keep it and leave action_state untouched.
        state.entities[0].action_state = 5;
        let mut host = ScdGameHost::new(&mut state);
        let insn = actor_bytes(&[0x83, 0x13, 0xD4, 0x1C, 0x88, 0x09, 0x21]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        assert_eq!(state.entities[0].action_behavior, 3);
        assert_eq!(state.entities[0].collision_flags, 0x80);
        assert_eq!(state.entities[0].action_state, 5);
    }

    #[test]
    fn act_anim_flags_byte_fixture_maps_id_param_and_flags() {
        let mut state = game();
        state.selected_entity = 0;
        let mut host = ScdGameHost::new(&mut state);
        let insn = actor_bytes(&[0x84, 0x20, 0x21, 0x02]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        let entity = host.state().entities[0];
        assert_eq!(entity.state(), 8);
        assert_eq!(entity.action_behavior, 1);
        assert_eq!(entity.action_state, 0);
        assert_eq!(entity.animation_id, 0x20);
        assert_eq!(entity.scd_anim_param, 0x21);
        assert_eq!(entity.flags, 8);
        assert_eq!(entity.scd_timer, 0);
    }

    #[test]
    fn act_anim_set_byte_fixture_maps_behavior_id_and_param() {
        let mut state = game();
        state.selected_entity = 0;
        let mut host = ScdGameHost::new(&mut state);
        let insn = actor_bytes(&[0x85, 0x07, 0x10, 0x21]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        let entity = host.state().entities[0];
        assert_eq!(entity.state(), 8);
        assert_eq!(entity.action_behavior, 7);
        assert_eq!(entity.action_state, 0);
        assert_eq!(entity.animation_id, 0x10);
        assert_eq!(entity.scd_anim_param, 0x21);
        assert_eq!(entity.scd_timer, 0);
        assert_eq!(entity.flags, 0);
    }

    #[test]
    fn act_param_set_byte_fixture_writes_the_timer() {
        let mut state = game();
        state.selected_entity = 0;
        let mut host = ScdGameHost::new(&mut state);
        let insn = actor_bytes(&[0x88, 0x00, 0x34, 0x12]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        assert_eq!(host.state().entities[0].scd_timer, 0x1234);
    }

    #[test]
    fn act_action_a_byte_fixture_maps_frame_blend_and_state() {
        let mut state = game();
        state.selected_entity = 0;
        state.entities[0].id = 0x27;
        state.entities[0].flags = 0x20;
        let mut host = ScdGameHost::new(&mut state);
        let insn = actor_bytes(&[0x89, 0x0F]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        let entity = host.state().entities[0];
        assert_eq!(entity.animation_frame_id, 0x0F);
        assert_eq!(entity.timing_control, 0);
        assert_eq!(entity.blend_counter, 0, "flag 0x20 zeroes the blend");
        assert_eq!(entity.move_speed_current, 0);
        assert_eq!(entity.action_state, 1, "characters take the simple path");

        // Monster ids remap the animation through the pair table.
        let mut state = game();
        state.selected_entity = 0;
        state.entities[0].id = 0x05;
        state.entities[0].animation_id = 5;
        let mut host = ScdGameHost::new(&mut state);
        let insn = actor_bytes(&[0x89, 0x0F]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        assert_eq!(state.entities[0].action_state, 2);
        assert_eq!(state.entities[0].animation_id, 0);

        // An id above 0x0F parks in action state 3.
        state.entities[0].animation_id = 0x10;
        let mut host = ScdGameHost::new(&mut state);
        let insn = actor_bytes(&[0x89, 0x0F]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        assert_eq!(state.entities[0].action_state, 3);
    }

    #[test]
    fn act_action_b_byte_fixture_never_touches_action_state() {
        let mut state = game();
        state.selected_entity = 0;
        state.entities[0].id = 0x27;
        state.entities[0].action_state = 2;
        let mut host = ScdGameHost::new(&mut state);
        let insn = actor_bytes(&[0x8A, 0x16]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        let entity = host.state().entities[0];
        assert_eq!(entity.animation_frame_id, 0x16);
        assert_eq!(entity.timing_control, 0);
        assert_eq!(entity.blend_counter, 7);
        assert_eq!(entity.move_speed_current, 0);
        assert_eq!(entity.action_state, 2, "0x8A leaves the action state alone");
    }

    #[test]
    fn tween_position_integrates_over_ticks() {
        let scripts = event_scripts(vec![vec![
            event_insn(0x2000, event_top_op(0x03).unwrap(), 1, &[]),
            tween_insn(0x2001, tween_op(0x05).unwrap(), 4, &[0, 0, 10]),
            tween_insn(0x2005, tween_op(0x07).unwrap(), 8, &[0, 0, 0, 0]),
            tween_insn(0x200D, tween_op(0x02).unwrap(), 1, &[]),
            control_insn(0x200E, event_control_op(0xFE).unwrap(), 1, &[]),
            tween_insn(0x200F, tween_op(0x02).unwrap(), 1, &[]),
            control_insn(0x2010, event_control_op(0xFE).unwrap(), 1, &[]),
            tween_insn(0x2011, tween_op(0x02).unwrap(), 1, &[]),
            tween_insn(0x2012, tween_op(0x01).unwrap(), 1, &[]),
            control_insn(0x2013, event_control_op(0xFF).unwrap(), 1, &[]),
        ]]);
        let mut state = game();
        let mut vm = EventVm::new(&scripts);
        vm.start(0, 0);
        for _ in 0..6 {
            let mut host = ScdGameHost::new(&mut state);
            vm.step(&mut host);
        }
        assert_eq!(vm.active_slots(), 0);
        assert_eq!(state.entities[0].pos, [0, 0, 30]);
    }

    #[test]
    fn tween_rotation_adds_the_step_fields() {
        let mut state = game();
        state.entities[0].move_step = [5, 0, 7];
        state.entities[0].state_field = 9;
        let mut host = ScdGameHost::new(&mut state);
        let op = tween_op(0x03).unwrap();
        assert_eq!(host.on_misc(op, &operands(&[])), StepResult::Continue);
        let entity = host.state().entities[0];
        assert_eq!(entity.pitch, 5);
        assert_eq!(entity.angle, 7);
        assert_eq!(entity.roll, 9);
    }

    #[test]
    fn tween_ops_drive_a_selected_model_record() {
        let mut state = game();
        state.objects = ObjectTable::new(1);
        state.selected_entity = ENTITY_NONE;
        state.selected_model = Some(ModelTarget::Object(0));
        {
            let mut host = ScdGameHost::new(&mut state);
            // `tw_set_rot 0, 0x3C, 0` then two `tw_rot_add`s: two yaw steps.
            let set_rot = tween_op(0x06).unwrap();
            assert_eq!(
                host.on_misc(set_rot, &operands(&[0, 0x3C, 0])),
                StepResult::Continue
            );
            let rot_add = tween_op(0x03).unwrap();
            assert_eq!(host.on_misc(rot_add, &operands(&[])), StepResult::Continue);
            assert_eq!(host.on_misc(rot_add, &operands(&[])), StepResult::Continue);
            // `tw_set_pos 0, 0, 10` then `tw_pos_add`: the record's live
            // position integrates the scratch speed.
            let set_pos = tween_op(0x05).unwrap();
            assert_eq!(
                host.on_misc(set_pos, &operands(&[0, 0, 10])),
                StepResult::Continue
            );
            let pos_add = tween_op(0x02).unwrap();
            assert_eq!(host.on_misc(pos_add, &operands(&[])), StepResult::Continue);
        }
        let record = &state.objects.records[0];
        assert_eq!(record.rotation[1], 0x78, "two 60-unit yaw steps");
        assert_eq!(record.pos[2], 10, "the position step integrated");
        assert_eq!(
            record.tween.move_step[2], 0x3C,
            "the rotation step persists on the record"
        );
    }

    #[test]
    fn tween_absolute_and_selector_ops_write_the_entity() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        assert_eq!(
            host.on_misc(tween_op(0x07).unwrap(), &operands(&[0, 10, 20, 30])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_misc(tween_op(0x0B).unwrap(), &operands(&[0, 1, 2, 3])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_misc(tween_op(0x0A).unwrap(), &operands(&[3, 96])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_misc(tween_op(0x09).unwrap(), &operands(&[7])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_misc(tween_op(0x08).unwrap(), &operands(&[2, 4])),
            StepResult::Continue
        );
        let entity = host.state().entities[0];
        assert_eq!(entity.pos, [10, 20, 30]);
        assert_eq!(entity.pitch, 1);
        assert_eq!(entity.angle, 2);
        assert_eq!(entity.roll, 3);
        assert_eq!(entity.health, 96);
        assert_eq!(entity.selector, 3);
        assert_eq!(entity.hit_state, 7);
        assert_eq!(entity.action_behavior, 4);
    }

    #[test]
    fn tween_begin_resets_the_selected_entity() {
        let mut state = game();
        state.entities[0].action_behavior = 4;
        state.entities[0].action_state = 9;
        {
            let mut host = ScdGameHost::new(&mut state);
            let op = event_top_op(0x02).unwrap();
            assert_eq!(host.on_misc(op, &operands(&[])), StepResult::Continue);
        }
        assert_eq!(state.entities[0].action_behavior, 0);
        assert_eq!(state.entities[0].action_state, 0);
        assert_eq!(state.entities[0].ignore(), 2);
    }

    #[test]
    fn sync_player_mirrors_entity_zero_into_the_player() {
        let mut state = game();
        let mut player =
            crate::player::spawn(RoomId::parse("1001").unwrap(), &RoomState::default());
        state.entities[0].pos = [100, 0, 200];
        state.entities[0].angle = 0x456;
        state.sync_player(&mut player);
        assert_eq!(player.pos, [100, 0, 200]);
        assert_eq!(player.angle, 0x456);

        state.sync_player(&mut player);
        assert_eq!(player.pos, [100, 0, 200]);
        assert_eq!(player.angle, 0x456);

        // RE 1's facing is 12 bits; RE 2's is the whole word.
        state.entities[0].angle = 4100;
        state.sync_player(&mut player);
        assert_eq!(player.angle, 4);
        state.is_re2_room = true;
        state.sync_player(&mut player);
        assert_eq!(player.angle, 4100);
    }

    #[test]
    fn angle_and_rotation_helpers_follow_the_engine_convention() {
        assert_eq!(angle_between([0, 0, 0], [100, 0, 0]), 0);
        assert_eq!(angle_between([0, 0, 0], [0, 0, -100]), 0x400);
        assert_eq!(angle_between([0, 0, 0], [0, 0, 100]), 0xC00);
        assert_eq!(angle_between([50, 0, 50], [50, 0, 50]), 0x400);
    }

    fn item_action(slot: u8, item: u8, quantity: u8, zone: [i16; 4]) -> RoomAction {
        RoomAction {
            slot,
            kind: RoomActionKind::Item,
            zone,
            sce: HANDLER_ITEM,
            handler: HANDLER_ITEM,
            flags: 0x81,
            params: [item, quantity, 1, 0xFF, 0, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        }
    }

    fn door_action(door: Door) -> RoomAction {
        RoomAction {
            slot: door.slot,
            kind: RoomActionKind::Door,
            zone: door.zone,
            sce: HANDLER_DOOR,
            handler: HANDLER_DOOR,
            flags: door.sub_type,
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
            params: [
                door.lock,
                door.next_room,
                door.key,
                door.sub_type,
                0,
                0,
                0,
                0,
            ],
        }
    }

    fn door(next_room: u8, lock: u8) -> Door {
        Door {
            slot: 0,
            zone: [0, 0, 100, 100],
            direction: 0,
            sfx: 0,
            door_type: 0,
            camera: 0,
            next_room,
            next_pos: [555, 0, 666],
            next_angle: 1024,
            lock,
            key: 0,
            sub_type: 0x81,
            re2: None,
            target: None,
        }
    }

    #[test]
    fn action_zone_containment_is_inclusive_and_unsigned() {
        let action = RoomAction {
            slot: 0,
            kind: RoomActionKind::Other,
            zone: [100, 200, 300, 400],
            sce: 0,
            handler: 1,
            flags: 0,
            params: [0; 8],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        };
        assert!(action.contains(100, 200));
        assert!(action.contains(400, 600));
        assert!(!action.contains(99, 200));
        assert!(!action.contains(100, 199));
        assert!(!action.contains(401, 200));
        assert!(!action.contains(100, 601));

        let wrapped = RoomAction {
            zone: [-1, -1, 1, 1],
            ..action
        };
        assert!(wrapped.contains(65535, 65535));
        assert!(!wrapped.contains(-1, -1));
    }

    #[test]
    fn door_aot_set_stores_the_door_record() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            let result = host.on_room_action(
                op(0x0C),
                &operands(&[
                    0, 2700, 500, 1700, 1800, 3, 0, 0, 4, 0, 1, 8700, 0, 7900, 1024, 0, 129,
                ]),
            );
            assert_eq!(result, StepResult::Continue);
        }
        let action = state.room_actions[0].expect("door action");
        assert_eq!(action.kind, RoomActionKind::Door);
        assert_eq!(action.zone, [2700, 500, 1700, 1800]);
        assert_eq!(action.handler, HANDLER_DOOR);
        let stored = state.doors[0].expect("door record");
        assert_eq!(stored.next_room, 1);
        assert_eq!(stored.next_pos, [8700, 0, 7900]);
        assert_eq!(stored.next_angle, 1024);
        assert_eq!(stored.lock, 0);
        assert_eq!(stored.key, 0);
        assert_eq!(stored.sub_type, 129);
    }

    #[test]
    fn a_door_target_names_a_room_its_byte_cannot() {
        use crate::state::{DoorTarget, RoomOrigins};
        let high = RoomId::parse_room("09-40").unwrap();
        let mut state = game();
        state.origins = RoomOrigins::new([((9, 0x40), (1, 0x06)), ((9, 0x41), (3, 0x05))]);
        state.door_targets = vec![
            DoorTarget {
                aot: 0,
                next: None,
                target: high,
            },
            DoorTarget {
                aot: 0,
                next: Some(0x45),
                target: RoomId::parse_room("09-41").unwrap(),
            },
        ];
        assert_eq!(state.door_target_of(0, 0x01), Some(high));
        assert_eq!(
            state.door_target_of(0, 0x45),
            RoomId::parse_room("09-41"),
            "the entry naming the byte wins"
        );
        assert_eq!(state.door_target_of(1, 0x01), None);
        // `door_aot_set` arms it; the record keeps its own byte.
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_room_action(
                op(0x0C),
                &operands(&[
                    0, 2700, 500, 1700, 1800, 3, 0, 0, 4, 0, 1, 8700, 0, 7900, 1024, 0, 129,
                ]),
            );
        }
        let stored = state.doors[0].expect("door record");
        assert_eq!((stored.next_room, stored.target), (1, Some(high)));
        // The player's digit is the player's; the visit is the scenario's,
        // through the target's origin.
        let to = state.door_leads_to(state.id, &stored).unwrap();
        assert_eq!(
            to,
            RoomId {
                player_flag: 1,
                ..high
            }
        );
        assert!(state.apply_flag(0, SCENARIO_FLAG_MANSION2, 0));
        assert!(state.door_leads_to(state.id, &stored).unwrap().mansion2);
        let lab = Door {
            target: RoomId::parse_room("09-41"),
            ..stored
        };
        assert!(!state.door_leads_to(state.id, &lab).unwrap().mansion2);
        // A door with no target goes where its byte says.
        let plain = Door {
            target: None,
            ..stored
        };
        assert_eq!(
            state.door_leads_to(state.id, &plain),
            state.door_destination(state.id, 1)
        );
        // Interacting walks through it.
        let mut state = game();
        state.door_targets = vec![DoorTarget {
            aot: 0,
            next: None,
            target: high,
        }];
        let armed = Door {
            target: state.door_target_of(0, 0x1F),
            ..door(0x1F, 0)
        };
        state.room_actions[0] = Some(door_action(armed));
        state.doors[0] = Some(armed);
        state.interact([-550, 0, 50], 0, true);
        let transition = state.transition.expect("transition");
        assert_eq!(
            transition.target,
            RoomId {
                player_flag: 1,
                ..high
            }
        );
        // Inside a generated stage, a byte under 0x20 stays on it.
        let inside = state.door_destination(transition.target, 0x05).unwrap();
        assert_eq!((inside.stage, inside.room), (9, 5));
    }

    #[test]
    fn aot_set_classifies_the_sce_byte() {
        let cases: [(u8, RoomActionKind); 12] = [
            (1, RoomActionKind::Door),
            (2, RoomActionKind::Message),
            (4, RoomActionKind::Item),
            (7, RoomActionKind::FlagBankSet),
            (8, RoomActionKind::ItemBox),
            (9, RoomActionKind::Event),
            (10, RoomActionKind::Other),
            (12, RoomActionKind::StairsZone),
            (14, RoomActionKind::Desk),
            (15, RoomActionKind::Item),
            (16, RoomActionKind::Typewriter),
            (17, RoomActionKind::StairsHeight),
        ];
        for (sce, kind) in cases {
            let mut state = game();
            {
                let mut host = ScdGameHost::new(&mut state);
                assert_eq!(
                    host.on_room_action(
                        op(0x0D),
                        &operands(&[2, 100, 200, 300, 400, i64::from(sce), 0x81, 7, 8, 9,]),
                    ),
                    StepResult::Continue
                );
            }
            let action = state.room_actions[2].expect("action");
            assert_eq!(action.kind, kind, "sce {sce}");
            assert_eq!(action.zone, [100, 200, 300, 400]);
            assert_eq!(action.handler, sce);
            assert_eq!(action.flags, 0x81);
            assert_eq!(action.param_word(0), 7);
            assert_eq!(action.param_word(1), 8);
            assert_eq!(action.param_word(2), 9);
        }
    }

    #[test]
    fn stairs_height_update_ramps_the_player_height() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            // `aot_set` slot 4: zone [1000, 2000, 4000, 1000], handler 0x11,
            // flags 0x41 (own position, player pass), high-X edge, length 100,
            // step 36.
            host.on_room_action(
                op(0x0D),
                &operands(&[4, 1000, 2000, 4000, 1000, 0x11, 0x41, 1, 100, 36]),
            );
        }
        assert_eq!(state.stair_zones.zones().len(), 0, "store fills on probe");

        // High-X edge: local = (1000 + 4000) - x = 5000 - x.
        state.entities[0].pos = [5000, 0, 2500];
        state.interact([5000, 0, 2500], 0, false);
        assert_eq!(state.stair_zones.zones().len(), 1);
        assert_eq!(state.stair_height, Some(36));
        assert_eq!(state.entities[0].pos[1], 36);

        state.entities[0].pos = [3000, 0, 2500];
        state.interact([3000, 0, 2500], 0, false);
        assert_eq!(state.stair_height, Some(21 * 36));
        assert_eq!(state.entities[0].pos[1], 21 * 36);

        // Outside the zone nothing is applied and the height clears.
        state.interact([900, 0, 2500], 0, false);
        assert_eq!(state.stair_height, None);

        // `apply_stair_state` copies the ramp onto the visible player.
        let mut player = crate::player::spawn(RoomId::default(), &RoomState::default());
        player.pos = [3000, 0, 2500];
        state.interact([3000, 0, 2500], 0, false);
        state.apply_stair_state(&mut player);
        assert_eq!(player.stairs.height, Some(21 * 36));
        assert_eq!(player.pos[1], 21 * 36);
    }

    #[test]
    fn stairs_height_uses_the_player_position_not_the_probe() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            // Flags 0x01 (no own-position bit): the probe is the 600-unit
            // reach point, but the height still measures the player.
            host.on_room_action(
                op(0x0D),
                &operands(&[0, 1000, 2000, 4000, 1000, 0x11, 0x01, 0, 100, 10]),
            );
        }
        state.entities[0].pos = [2500, 0, 2500];
        // Facing +X the reach point is 3100, inside the zone.
        state.interact([2500, 0, 2500], 0, false);
        assert_eq!(state.stair_height, Some(16 * 10));
        // The probe itself would have measured 3100 -> 22 steps.
        assert_ne!(state.stair_height, Some(22 * 10));
    }

    #[test]
    fn set_stairs_zone_latches_the_ladder_entry() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            // Slot 2, handler 0x0C, action-key probe, ladder variant 1, base
            // (5000, 6000).
            host.on_room_action(
                op(0x0D),
                &operands(&[2, 1000, 2000, 1000, 1000, 0x0C, 0x81, 1, 5000, 6000]),
            );
        }
        state.entities[0].pos = [1300, 0, 2500];
        state.interact([1300, 0, 2500], 0, true);
        let entry = state.stair_entry.expect("entry latched");
        assert_eq!(entry.slot, 2);
        assert!(entry.ladder);
        assert_eq!((entry.base_x, entry.base_z), (5000, 6000));
        assert_eq!((entry.target_x, entry.target_z), (5000, 6000));
        assert_eq!(state.entities[0].zone_flags & 0x30, 0x30);
        assert_eq!(state.entities[0].unk_c6, 5000);
        assert_eq!(state.entities[0].unk_c8, 6000);
        assert!(state.ladder_down());
        // Marking the zone no longer starts the climb; the action press does.
        assert!(!state.stair_climb);
        // The entry's own low word toggled, so a two-way ladder flips ends.
        assert_eq!(state.room_actions[2].unwrap().param_word(0), 0);

        // The action key is required: an idle probe leaves the entry alone.
        let mut fresh = game();
        {
            let mut host = ScdGameHost::new(&mut fresh);
            host.on_room_action(
                op(0x0D),
                &operands(&[2, 1000, 2000, 1000, 1000, 0x0C, 0x81, 1, 5000, 6000]),
            );
        }
        fresh.entities[0].pos = [1300, 0, 2500];
        fresh.interact([1300, 0, 2500], 0, false);
        assert!(fresh.stair_entry.is_none());
        assert_eq!(fresh.entities[0].zone_flags & 0x20, 0);
    }

    #[test]
    fn aot_on_runs_the_stair_handlers() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_room_action(
                op(0x0D),
                &operands(&[1, 0, 0, 100, 100, 0x11, 0x01, 0, 10, 5]),
            );
            host.on_room_action(
                op(0x0D),
                &operands(&[3, 0, 0, 100, 100, 0x0C, 0x01, 0, 7, 8]),
            );
        }
        state.entities[0].pos = [50, 0, 50];
        assert!(state.run_room_action(1, HANDLER_STAIRS_HEIGHT));
        assert_eq!(state.stair_height, Some(30));
        assert_eq!(state.entities[0].pos[1], 30);

        assert!(state.run_room_action(3, HANDLER_STAIRS_ZONE));
        let entry = state.stair_entry.expect("entry latched");
        assert!(!entry.ladder, "variant 0 is not the ladder variant");
        assert_eq!((entry.base_x, entry.base_z), (7, 8));
        assert_eq!(state.entities[0].zone_flags & 0x20, 0x20);
        assert!(state.ladder_down());
    }

    #[test]
    fn the_ladder_zone_marks_on_press_and_starts_the_climb() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            // Slot 2, handler 0x0C, action-key probe, ladder variant 1, base
            // (5000, 6000); the zone covers the reach point at x 1900.
            host.on_room_action(
                op(0x0D),
                &operands(&[2, 1000, 2000, 1000, 1000, 0x0C, 0x81, 1, 5000, 6000]),
            );
        }
        let mut player =
            crate::player::spawn(RoomId::parse("1000").unwrap(), &RoomState::default());
        player.pos = [1300, 0, 2500];

        // Walking into the zone does not mark or start anything.
        state.interact(player.pos, 0, false);
        assert_eq!(state.entities[0].zone_flags & 0x20, 0);
        state.tick_objects(&RoomState::default(), &mut player);
        assert_eq!(player.locked, crate::player::LockedAction::None);

        // The action press runs `set_stairs_zone`; the zone test then starts
        // the climb in the same frame, the reference's order.
        player.input.action_pressed = true;
        state.interact(player.pos, 0, true);
        assert_eq!(state.entities[0].zone_flags & 0x30, 0x30);
        assert!(state.ladder_down());
        state.player_zone_behavior(&mut player, true);
        state.tick_objects(&RoomState::default(), &mut player);
        assert_eq!(player.locked, crate::player::LockedAction::Ladder);
        assert_eq!(player.action_state, 0);

        // A second press mid-climb neither flips the vault nor restarts.
        player.input.action_pressed = true;
        state.player_zone_behavior(&mut player, true);
        state.tick_objects(&RoomState::default(), &mut player);
        assert_eq!(player.locked, crate::player::LockedAction::Ladder);
        assert!(!player.vault_bit);
    }

    #[test]
    fn the_ladder_release_returns_the_zone_and_message_flags() {
        let mut state = game();
        state.entities[0].zone_flags = 0x30;
        state.flags[5].apply(MSF_LADDER_DOWN, 0);
        state.entities[0].is_being_attacked = 0x80;
        let mut player =
            crate::player::spawn(RoomId::parse("1000").unwrap(), &RoomState::default());
        player.stairs.ladder = true;
        player.ladder_release = true;

        state.tick_objects(&RoomState::default(), &mut player);

        assert!(!player.ladder_release);
        assert_eq!(
            state.entities[0].is_being_attacked, 0,
            "START is open again"
        );
        assert_eq!(state.entities[0].zone_flags & 0x10, 0);
        assert!(!state.ladder_down());
        assert_ne!(state.message_flags & 0x40, 0, "message flag returned");
    }

    #[test]
    fn aot_switch_toggles_survive_the_ladder_zone_probe() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            // `aot_switch(pad, group, disable)` plus an action-key ladder zone.
            host.on_misc(op(0x25), &operands(&[0, 3, 0]));
            host.on_room_action(
                op(0x0D),
                &operands(&[2, 1000, 2000, 1000, 1000, 0x0C, 0x81, 1, 5000, 6000]),
            );
        }
        let queued = state.mask_toggles.clone();
        state.entities[0].pos = [1300, 0, 2500];
        state.interact(state.entities[0].pos, 0, true);
        assert_eq!(
            state.mask_toggles, queued,
            "the ladder probe must not disturb the mask-group queue"
        );
        assert!(state.ladder_down());
    }

    #[test]
    fn enter_room_resets_the_ladder_and_object_state() {
        let mut state = game();
        state.entities[0].zone_flags = 0x30;
        state.flags[5].apply(MSF_LADDER_DOWN, 0);
        state.stair_entry = Some(StairEntryState {
            slot: 2,
            ladder: true,
            base_x: 5,
            base_z: 6,
            target_x: 5,
            target_z: 6,
        });
        state.stair_climb = true;
        state.stair_height = Some(10);
        state.objects.records = vec![crate::objects::ObjectRecord::default()];
        state.objects.built = 1;

        state.enter_room(
            RoomId::parse("1010").unwrap(),
            &RoomState {
                omodel_slot_count: 0,
                ..RoomState::default()
            },
        );

        assert_eq!(state.entities[0].zone_flags, 0);
        assert!(!state.ladder_down());
        assert!(state.stair_entry.is_none());
        assert!(!state.stair_climb);
        assert!(state.stair_height.is_none());
        assert_eq!(state.objects.built, 0);
        assert!(state.objects.records.is_empty());
    }

    #[test]
    fn enter_room_clears_the_room_reset_flags_and_interactions() {
        let mut state = game();
        // ROOM112's mirror and two script-only low-nibble bits, plus a live
        // item-box flow and push latch from the outgoing room.
        state.scene_setup(&operands(&[0x01, 4100, 10000, 5700]));
        assert!(state.mirror_enabled());
        assert_eq!(state.mirror.plane, 5700);
        state.flags[5].apply(28, 0);
        state.flags[5].apply(29, 0);
        // The second main-state dword's low nibble (bank 5 selectors
        // 0x3C..0x3F, e.g. the boulder screen shake) clears with it.
        state.flags[5].apply(0x3E, 0);
        state.itembox.state = 2;
        state.itembox.cover = Some(0);
        state.desk.state = 35;
        state.desk.action = Some(3);
        state.desk.saved_camera = Some(2);
        state.object_push = true;
        state.flags[5].apply(MSF_OBJECT_PUSH, 0);
        state
            .pending_event_requests
            .push(EventRequest::Start { slot: 2, event: 5 });
        state.pending_event_requests.push(EventRequest::Kill(6));

        state.enter_room(RoomId::parse("1140").unwrap(), &RoomState::default());

        assert_eq!(
            state.flags[5].bytes()[0] & 0x0F,
            0,
            "room_set clears the main-state low nibble"
        );
        assert_eq!(
            state.flags[5].bytes()[4] & 0x0F,
            0,
            "the second dword's low nibble clears too"
        );
        assert!(!state.mirror_enabled());
        assert!(!state.mirror_axis_x());
        assert_eq!(state.mirror, MirrorState::default());
        assert_eq!(state.itembox, ItemBoxFlow::default());
        assert_eq!(state.desk, DeskFlow::default());
        assert!(!state.object_push);
        assert!(!state.flags[5].bit(MSF_OBJECT_PUSH));
        assert!(
            state.pending_event_requests.is_empty(),
            "queued starts and kills reset"
        );
    }

    #[test]
    fn aot_reset_and_arm_update_existing_slots_only() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_room_action(op(0x0D), &operands(&[1, 0, 0, 10, 10, 8, 0x81, 1, 2, 3]));
            assert_eq!(
                host.on_room_action(op(0x12), &operands(&[1, 9, 0x80, 4, 5, 6])),
                StepResult::Continue
            );
            assert_eq!(host.state().room_actions[1].unwrap().handler, 9);
            assert_eq!(host.state().room_actions[1].unwrap().flags, 0x80);
            assert_eq!(host.state().room_actions[1].unwrap().param_word(2), 6);

            assert_eq!(
                host.on_room_action(op(0x13), &operands(&[1, 16, 0x01])),
                StepResult::Continue
            );
            assert_eq!(host.state().room_actions[1].unwrap().handler, 16);
            assert_eq!(host.state().room_actions[1].unwrap().flags, 0x01);

            assert_eq!(
                host.on_room_action(op(0x12), &operands(&[7, 9, 0, 0, 0, 0])),
                StepResult::Continue
            );
            assert!(host.state().room_actions[7].is_none());
        }
    }

    #[test]
    fn aot_reset_to_event_queues_the_script() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_room_action(op(0x0D), &operands(&[0, 0, 0, 10, 10, 9, 0xC1, 9, 7, 0]));
            host.on_room_action(op(0x12), &operands(&[0, 9, 0xC1, 9, 7, 0]));
        }
        let action = state.room_actions[0].expect("event action");
        assert_eq!(action.kind, RoomActionKind::Event);
        state.interact([5, 0, 5], 0, true);
        assert_eq!(
            state.pending_event_requests,
            vec![EventRequest::Start { slot: 9, event: 7 }]
        );
    }

    #[test]
    fn aot_reset_keeps_an_items_operands_and_room_flag() {
        let mut state = item_game("1000", 1);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&item_values(0x50, 0, 0xFF, [1, 2, 3])));
            // The init re-arms the slot as an event, then the map event resets
            // it back to the key-pickup handler and runs it. The original keeps
            // the operand-record pointer at +8 across both writes.
            host.on_room_action(op(0x12), &operands(&[0, 9, 0x81, 2, 2, 0]));
            assert_eq!(
                host.state().room_actions[0].unwrap().kind,
                RoomActionKind::Event
            );
            host.on_room_action(op(0x12), &operands(&[0, 0x0F, 0x81, 0, 0, 0]));
            host.on_room_action(op(0x24), &operands(&[0, 0x0F, 0]));
        }
        assert_eq!(state.last_picked_item, Some(0x50));
        assert!(state.inventory.is_empty(), "maps are never awarded");
        assert!(state.flags[8].bit(ROOM_FLAG_MAP_BASE + 2));
        assert!(!state.room_item_present(1));
        assert!(state.room_actions[0].is_none_or(|a| a.handler == 0));
    }

    #[test]
    fn action_entries_fire_on_the_press_edge_never_while_held() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            // Slot 0, handler 9, action-key forward probe.
            host.on_room_action(
                op(0x0D),
                &operands(&[0, 0, 0, 2000, 2000, 9, 0x81, 9, 7, 0]),
            );
        }
        state.entities[0].pos = [100, 0, 100];

        // The press edge queues the event once.
        state.interact(state.entities[0].pos, 0, true);
        assert_eq!(
            state.pending_event_requests,
            vec![EventRequest::Start { slot: 9, event: 7 }]
        );
        state.pending_event_requests.clear();

        // The same entry with the button held must not re-fire: the engine
        // passes the press edge, not the held level.
        state.interact(state.entities[0].pos, 0, false);
        assert!(
            state.pending_event_requests.is_empty(),
            "a held action re-triggered the event site"
        );
    }

    #[test]
    fn picked_up_items_stay_taken() {
        let mut state = game();
        // The new-game room-items bank has the bit set ("still here").
        state.apply_flag(7, 23, 0);
        let item_operands = [
            3, 0, 0, 100, 100, 0x42, 1, 1, 0xFF, 50, 0, 50, 0, 23, 0x81, 0,
        ];
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&item_operands));
        }
        assert!(state.room_actions[3].is_some());
        state.interact([-550, 0, 50], 0, true);
        assert!(state.flags[5].bit(MSF_MENU_ITEM_VIEW), "the probe arms it");
        assert!(state.take_message_item(), "the prompt's award runs");
        assert_eq!(state.last_picked_item, Some(0x42));
        assert!(
            !state.room_item_present(23),
            "a pickup must clear its room-items flag"
        );

        // Re-running the init script must not bring the item back.
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&item_operands));
        }
        assert!(state.room_actions[3].is_none_or(|a| a.handler == 0));
    }

    #[test]
    fn item_aot_set_stores_item_fields() {
        // Chris: the ink-ribbon skip is Jill's first-playthrough only.
        let room = RoomState {
            item_count: 1,
            ..RoomState::default()
        };
        let mut state = GameState::new(RoomId::parse("1000").unwrap(), &room);
        state.apply_flag(7, 22, 0);
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_item(
                    op(0x18),
                    &operands(&[
                        1, 4140, 7730, 1800, 1800, 0x2F, 3, 0, 255, 5040, -910, 8630, 0, 22, 0x81,
                        0,
                    ]),
                ),
                StepResult::Continue
            );
        }
        let action = state.room_actions[1].expect("item action");
        assert_eq!(action.kind, RoomActionKind::Item);
        assert_eq!(action.zone, [4140, 7730, 1800, 1800]);
        assert_eq!(action.item_id(), 0x2F);
        assert_eq!(action.item_quantity(), 3);
        assert_eq!(action.item_model(), 0);
        assert_eq!(action.item_position(), [5040, 0, 8630]);
        assert_eq!(action.flags, 0x81);
        assert_eq!(action.handler, HANDLER_ITEM);

        // The record keeps the operand's Y that the action's copy drops.
        let record = state.items.record(0).expect("item record");
        assert_eq!(record.flag, 1);
        assert_eq!(record.model, 0);
        assert_eq!(record.parent, 0xFF);
        assert_eq!(record.pos, [5040, -910, 8630]);
        assert_eq!(record.committed, [5040, -910, 8630]);
        assert_eq!(record.rotation, [0, 0, 0]);
        assert_eq!(record.asset, Some(0));
        assert_eq!(record.sparkle, 0);
        assert_eq!(record.alt_rotation, 0x4000_0000);
    }

    #[test]
    fn item_aot_set_captures_the_reach_gate() {
        let room = RoomState {
            item_count: 1,
            ..RoomState::default()
        };
        let mut state = GameState::new(RoomId::parse("1000").unwrap(), &room);
        state.apply_flag(7, 22, 0);
        {
            let mut host = ScdGameHost::new(&mut state);
            // The flags word's bit 0 is the entry's +2 gating word.
            assert_eq!(
                host.on_item(
                    op(0x18),
                    &operands(&[
                        1, 4140, 7730, 1800, 1800, 0x2F, 3, 0, 255, 5040, -910, 8630, 0, 22, 0x81,
                        1,
                    ]),
                ),
                StepResult::Continue
            );
        }
        assert!(state.room_actions[1].unwrap().reach_animation);

        // Bit 0 clear (with other flags set) leaves the viewer instant.
        let mut state = GameState::new(RoomId::parse("1000").unwrap(), &room);
        state.apply_flag(7, 22, 0);
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_item(
                    op(0x18),
                    &operands(&[
                        1, 4140, 7730, 1800, 1800, 0x2F, 3, 0, 255, 5040, -910, 8630, 0, 22, 0x81,
                        0x8000,
                    ]),
                ),
                StepResult::Continue
            );
        }
        assert!(!state.room_actions[1].unwrap().reach_animation);
    }

    #[test]
    fn aot_reset_rewrites_the_reach_gate() {
        // Room 10D: the statue's items are set with the reach gate, then
        // reset to an item with a zero +2 word once the statue turns, so the
        // original opens the viewer without the reach animation.
        let room = RoomState {
            item_count: 1,
            ..RoomState::default()
        };
        let mut state = GameState::new(RoomId::parse("1000").unwrap(), &room);
        state.apply_flag(7, 22, 0);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(
                op(0x18),
                &operands(&[
                    1, 4140, 7730, 1800, 1800, 0x2F, 3, 0, 255, 5040, -910, 8630, 0, 22, 0x81, 1,
                ]),
            );
            assert!(host.state().room_actions[1].unwrap().reach_animation);
            host.on_room_action(op(0x12), &operands(&[1, 4, 0x81, 0, 1, 0]));
            assert!(!host.state().room_actions[1].unwrap().reach_animation);
            // A nonzero first word arms it again.
            host.on_room_action(op(0x12), &operands(&[1, 4, 0x81, 1, 0, 0]));
            assert!(host.state().room_actions[1].unwrap().reach_animation);
            // `aot_set` writes the same word.
            host.on_room_action(op(0x0D), &operands(&[2, 0, 0, 100, 100, 4, 0x81, 1, 0, 0]));
            assert!(host.state().room_actions[2].unwrap().reach_animation);
        }
    }

    #[test]
    fn a_gated_item_action_queues_the_reach_instead_of_the_viewer() {
        let mut state = item_game("1000", 1);
        let mut action = item_action(3, 0x33, 1, [0, 0, 10, 10]);
        action.reach_animation = true;
        state.room_actions[3] = Some(action);
        state.message_flags = MESSAGE_FLAGS_INITIAL;

        assert!(state.arm_item_pickup(3));
        assert_eq!(state.health_status & 0x80, 0x80, "the reach lock is raised");
        assert_eq!(state.message_flags & 0x40, 0, "the message ready bit drops");
        assert!(
            !state.flags[5].bit(MSF_MENU_ITEM_VIEW),
            "the viewer flag is not raised yet"
        );
        assert_eq!(
            state.take_pending_reach(),
            Some(ReachRequest {
                slot: 3,
                handler: HANDLER_ITEM
            })
        );
        assert!(state.take_pending_reach().is_none(), "the request is taken");
    }

    #[test]
    fn an_ungated_item_action_opens_the_viewer_immediately() {
        let mut state = item_game("1000", 1);
        state.room_actions[3] = Some(item_action(3, 0x33, 1, [0, 0, 10, 10]));
        state.message_flags = MESSAGE_FLAGS_INITIAL;

        assert!(state.arm_item_pickup(3));
        assert!(state.flags[5].bit(MSF_MENU_ITEM_VIEW));
        assert_eq!(state.health_status & 0x80, 0, "no reach lock");
        assert!(state.pending_reach.is_none());
    }

    #[test]
    fn complete_reach_raises_the_entrys_flag_and_releases_the_lock() {
        let mut state = item_game("1000", 1);
        state.room_actions[3] = Some(item_action(3, 0x33, 1, [0, 0, 10, 10]));
        state.health_status = 0x80;
        state.message_flags &= !0x0040;

        assert!(state.complete_reach(ReachRequest {
            slot: 3,
            handler: HANDLER_ITEM
        }));
        assert!(state.flags[5].bit(MSF_MENU_ITEM_VIEW));
        assert_eq!(state.health_status & 0x80, 0, "the reach lock clears");
        assert_eq!(state.message_flags & 0x40, 0x40, "the ready bit returns");

        // The document handler raises the file screen instead.
        state.clear_item_view_flags();
        state.health_status = 0x80;
        assert!(state.complete_reach(ReachRequest {
            slot: 3,
            handler: HANDLER_DOCUMENT
        }));
        assert!(state.flags[5].bit(MSF_PICKUP_SCREEN));
        assert_eq!(state.health_status & 0x80, 0);
    }

    #[test]
    fn room_entry_drops_a_pending_reach_and_its_lock() {
        let mut state = item_game("1000", 1);
        state.health_status = 0x80;
        state.pending_reach = Some(ReachRequest {
            slot: 3,
            handler: HANDLER_ITEM,
        });
        state.enter_room(RoomId::parse("101").unwrap(), &RoomState::default());
        assert!(state.pending_reach.is_none());
        assert_eq!(state.health_status & 0x80, 0, "the reach lock clears");
    }

    #[test]
    fn room_entry_ends_the_gas_drain_but_not_the_poisons() {
        let mut state = item_game("1000", 1);
        state.health_status = 0x40 | 0x20 | 0x02;
        state.enter_room(RoomId::parse("101").unwrap(), &RoomState::default());
        assert_eq!(state.health_status, 0x22);
    }

    #[test]
    fn item_handler_derives_from_the_item_id() {
        assert_eq!(item_handler(0x00), HANDLER_ITEM);
        assert_eq!(item_handler(0x4D), HANDLER_ITEM);
        assert_eq!(item_handler(0x4E), HANDLER_PICKUP_KEY);
        assert_eq!(item_handler(0x53), HANDLER_PICKUP_KEY);
        assert_eq!(item_handler(0x54), HANDLER_DOCUMENT);
        assert_eq!(item_handler(0xFF), HANDLER_DOCUMENT);

        for (item, handler) in [
            (0x33, HANDLER_ITEM),
            (0x4E, HANDLER_PICKUP_KEY),
            (0x50, HANDLER_PICKUP_KEY),
            (0x60, HANDLER_DOCUMENT),
        ] {
            let mut state = item_game("1000", 1);
            {
                let mut host = ScdGameHost::new(&mut state);
                assert_eq!(
                    host.on_item(
                        op(0x18),
                        &operands(&item_values(item, 0, 0xFF, [10, -20, 30]))
                    ),
                    StepResult::Continue
                );
            }
            let action = state.room_actions[0].expect("item action");
            assert_eq!(action.kind, RoomActionKind::Item);
            assert_eq!(action.sce, handler);
            assert_eq!(action.handler, handler);
            assert_eq!(state.items.record(0).unwrap().flag, 1);
        }
    }

    #[test]
    fn item_aot_set_hides_taken_items_but_still_counts_them() {
        let mut state = item_game("1000", 1);
        state.mark_item_taken(1);
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_item(op(0x18), &operands(&item_values(0x33, 0, 0xFF, [1, 2, 3]))),
                StepResult::Continue
            );
        }
        // The record is built with its drawn bit clear and consumes a build
        // order tag; its action is registered inert.
        assert_eq!(state.items.built, 1);
        assert_eq!(state.items.record(0).unwrap().flag, 0);
        assert!(!state.items.record(0).unwrap().active());
        let action = state.room_actions[0].expect("the zone is kept");
        assert_eq!((action.handler, action.kind), (0, RoomActionKind::Other));
    }

    #[test]
    fn item_aot_set_keeps_an_emptied_slot_inert() {
        // A generated game empties a slot with item 0: nothing is built and
        // nothing can be picked up, even when a script re-arms the zone.
        let mut state = item_game("1000", 1);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&item_values(0, 0, 0xFF, [1, 2, 3])));
        }
        assert_eq!(state.items.built, 0, "nothing is built");
        assert!(state.room_item_present(1), "the room-items bit is left");
        let kept = state.room_actions[0].expect("the zone is kept");
        assert_eq!((kept.handler, kept.kind), (0, RoomActionKind::Other));
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_room_action(
                op(0x12),
                &operands(&[0, i64::from(HANDLER_ITEM), 0x81, 0, 3, 0]),
            );
        }
        assert_eq!(state.room_actions[0].unwrap().handler, 0, "no pickup");
    }

    #[test]
    fn item_aot_set_skips_the_ink_ribbons_a_character_needs_none_of() {
        // A flag bit not yet marked taken; the skip must strike it.
        let mut state = item_game("1001", 1);
        assert!(state.room_item_present(1));
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_item(op(0x18), &operands(&item_values(0x2F, 0, 0xFF, [1, 2, 3]))),
                StepResult::Continue
            );
        }
        assert_eq!(state.items.built, 0, "the ribbon is not built");
        assert!(state.items.records[0] == crate::objects::ItemRecord::default());
        assert!(!state.room_item_present(1), "the ribbon is marked taken");
        // Its zone is kept inert, so a typewriter can take it over, but it
        // cannot be re-armed as the ribbon.
        let kept = state.room_actions[0].expect("the zone is kept");
        assert_eq!((kept.handler, kept.kind), (0, RoomActionKind::Other));
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_room_action(
                op(0x12),
                &operands(&[0, i64::from(HANDLER_ITEM), 0x81, 0, 3, 0]),
            );
        }
        assert_eq!(
            state.room_actions[0].unwrap().handler,
            0,
            "no ribbon pickup"
        );
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_room_action(
                op(0x12),
                &operands(&[0, i64::from(HANDLER_TYPEWRITER), 0x81, 0, 0, 0]),
            );
        }
        assert_eq!(
            state.room_actions[0].unwrap().kind,
            RoomActionKind::Typewriter
        );
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_room_action(
                op(0x12),
                &operands(&[0, i64::from(HANDLER_ITEM), 0x81, 0, 3, 0]),
            );
        }
        assert_eq!(
            state.room_actions[0].unwrap().kind,
            RoomActionKind::Typewriter,
            "the typewriter stays"
        );

        // A second playthrough skips it too.
        let mut state = item_game("1001", 1);
        state.apply_flag(0, SCENARIO_FLAG_SECOND_PLAYTHROUGH, 0);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&item_values(0x2F, 0, 0xFF, [1, 2, 3])));
        }
        assert_eq!(state.items.built, 0);

        // A Jill who needs ink ribbons gets them.
        let mut state = item_game("1001", 1);
        state.player_options.jill_ink_ribbons = true;
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&item_values(0x2F, 0, 0xFF, [1, 2, 3])));
        }
        assert_eq!(state.items.built, 1);
        assert_eq!(state.items.record(0).unwrap().flag, 1);
        assert!(state.room_actions[0].is_some());

        // Chris gets them by default, and not with his option off.
        let mut state = item_game("1000", 1);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&item_values(0x2F, 0, 0xFF, [1, 2, 3])));
        }
        assert_eq!(state.items.built, 1);
        let mut state = item_game("1000", 1);
        state.player_options.no_chris_ink_ribbons = true;
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&item_values(0x2F, 0, 0xFF, [1, 2, 3])));
        }
        assert_eq!(state.items.built, 0);
        assert!(!state.room_item_present(1));
    }

    #[test]
    fn item_aot_set_darkens_the_map_pairs_palette_once() {
        use crate::model::{Texture8, Tmd};
        use crate::objects::ObjectAsset;

        let texture = || Texture8 {
            width: 1,
            height: 1,
            indices: vec![0],
            palettes: vec![[255, 82, 74, 255]],
            stp: Vec::new(),
        };
        let mut room = RoomState {
            item_count: 2,
            item_models: vec![
                ObjectAsset {
                    pair_index: 0,
                    hd_name: None,
                    turned_cells: 0,
                    redrawn_cells: Vec::new(),
                    colour_rows: None,
                    model: Tmd::default(),
                    texture: texture(),
                },
                ObjectAsset {
                    pair_index: 1,
                    hd_name: None,
                    turned_cells: 0,
                    redrawn_cells: Vec::new(),
                    colour_rows: None,
                    model: Tmd::default(),
                    texture: texture(),
                },
            ],
            ..RoomState::default()
        };
        let mut state = GameState::new(RoomId::parse("1000").unwrap(), &room);
        {
            let mut host = ScdGameHost::new(&mut state);
            // The ordinary item first, then the courtyard map on the other
            // pair; a second declaration of the same pair must not re-darken.
            host.on_item(op(0x18), &operands(&item_values(0x33, 0, 0xFF, [0, 0, 0])));
            host.on_item(op(0x18), &operands(&item_values(0x50, 1, 0xFF, [0, 0, 0])));
            host.on_item(op(0x18), &operands(&item_values(0x50, 1, 0xFF, [0, 0, 0])));
        }
        assert_eq!(state.item_palette_edits, vec![1]);
        // The edit lands with the room pass, not inside the host.
        assert_eq!(room.item_models[0].texture.palettes[0], [255, 82, 74, 255]);
        assert_eq!(room.item_models[1].texture.palettes[0], [255, 82, 74, 255]);
        state.apply_room_edits(&mut room);
        assert_eq!(room.item_models[0].texture.palettes[0], [255, 82, 74, 255]);
        assert_eq!(room.item_models[1].texture.palettes[0], [180, 8, 0, 255]);
        assert!(state.item_palette_edits.is_empty());
    }

    #[test]
    fn item_opcodes_write_the_record_through_the_host() {
        let mut state = item_game("1000", 2);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(
                op(0x18),
                &operands(&item_values(0x33, 1, 0xFF, [10, -20, 30])),
            );
            // `objtbl_b_set` table 1 writes byte 0 wholesale.
            assert_eq!(
                host.on_model(op(0x35), &operands(&[1, 1, 0x0F])),
                StepResult::Continue
            );
            assert_eq!(host.state().items.record(1).unwrap().flag, 0x0F);
            // `eml_rot` selector 1 names item 1 and writes X/Z only.
            assert_eq!(
                host.on_model(op(0x3B), &operands(&[1, 0x1111, 0x2222])),
                StepResult::Continue
            );
            let record = host.state().items.record(1).unwrap();
            assert_eq!(record.rotation, [0x1111, 0, 0x2222]);
            // An inactive record keeps its rotation.
            host.state_mut().items.record_mut(1).unwrap().flag = 0;
            assert_eq!(
                host.on_model(op(0x3B), &operands(&[1, 0x3333, 0x4444])),
                StepResult::Continue
            );
            assert_eq!(
                host.state().items.record(1).unwrap().rotation,
                [0x1111, 0, 0x2222]
            );
        }
        assert!(state.placeholders.is_empty());
    }

    #[test]
    fn objtbl_table_1_routes_to_items_and_the_water_tank_stays_omodel() {
        let room = RoomState {
            omodel_slot_count: 1,
            item_count: 1,
            ..RoomState::default()
        };
        let mut state = GameState::new(RoomId::parse("1000").unwrap(), &room);
        state.objects.record_mut(0).unwrap().flag = 1;
        state.items.record_mut(0).unwrap().flag = 1;
        {
            let mut host = ScdGameHost::new(&mut state);
            // Table 1 writes the item byte and leaves the omodel alone.
            host.on_model(op(0x35), &operands(&[1, 0, 0x40]));
            assert_eq!(host.state().items.record(0).unwrap().flag, 0x40);
            assert_eq!(host.state().objects.record(0).unwrap().flag, 1);
            // Table 0 writes the omodel byte and leaves the item alone.
            host.on_model(op(0x35), &operands(&[0, 0, 0x20]));
            assert_eq!(host.state().objects.record(0).unwrap().flag, 0x20);
            assert_eq!(host.state().items.record(0).unwrap().flag, 0x40);
            // An unknown table writes nothing.
            host.on_model(op(0x35), &operands(&[2, 0, 0x80]));
            assert_eq!(host.state().objects.record(0).unwrap().flag, 0x20);
            assert_eq!(host.state().items.record(0).unwrap().flag, 0x40);
        }

        // The water-tank entry's forced clear fires before the table selector,
        // so a table-1 write to object 5 still zeroes the omodel only.
        let tank = RoomState {
            omodel_slot_count: 6,
            item_count: 6,
            ..RoomState::default()
        };
        let mut state = GameState::new(RoomId::parse("40D0").unwrap(), &tank);
        state.objects.record_mut(5).unwrap().flag = 0x41;
        state.items.record_mut(5).unwrap().flag = 0x41;
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_model(op(0x35), &operands(&[1, 5, 0x40]));
        }
        assert_eq!(state.objects.record(5).unwrap().flag, 0);
        assert_eq!(state.items.record(5).unwrap().flag, 0x41);
    }

    #[test]
    fn model_flag_set_writes_the_item_byte_without_touching_the_sparkle() {
        let mut state = item_game("1000", 1);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&item_values(0x33, 0, 0xFF, [0, 0, 0])));
            // A wholesale write, not a bit op: 0x80 stays 0x80.
            assert_eq!(
                host.on_item(op(0x19), &operands(&[0, 0x80])),
                StepResult::Continue
            );
            assert_eq!(host.state().items.record(0).unwrap().flag, 0x80);
        }
        // Clearing the byte leaves the record's sparkle handle alone: the
        // original only writes byte 0, so the billboard expires on its own.
        state.items.record_mut(0).unwrap().sparkle = 7;
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_item(op(0x19), &operands(&[0, 0])),
                StepResult::Continue
            );
            // A missing record is inert, not a placeholder.
            assert_eq!(
                host.on_item(op(0x19), &operands(&[9, 1])),
                StepResult::Continue
            );
        }
        let record = state.items.record(0).unwrap();
        assert_eq!(record.flag, 0);
        assert_eq!(
            record.sparkle, 7,
            "model_flag_set must not free the sparkle"
        );
        assert!(state.placeholders.is_empty());
    }

    #[test]
    fn ck_counter_type_2_uses_the_item_record_position() {
        let mut state = item_game("1000", 1);
        state.items.record_mut(0).unwrap().pos = [300, 1000, 400];
        assert!(state.distance_test(2, 500));
        assert!(!state.distance_test(2, 499));
        // The index is the spec's high byte.
        assert!(!state.distance_test(0x0102, 1000));
    }

    #[test]
    fn actor_motion_type_3_uses_the_item_record_position() {
        let mut state = item_game("1000", 1);
        state.items.record_mut(0).unwrap().pos = [77, 5, 88];
        state.selected_entity = 0;
        let mut host = ScdGameHost::new(&mut state);
        // flags 0x93: target type 3, index 0.
        let insn = actor_bytes(&[0x81, 0x93, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00]);
        assert_eq!(dispatch_actor(&mut host, &insn), StepResult::Continue);
        let entity = host.state().entities[0];
        assert_eq!(entity.target, [77, 5, 88]);
        assert_eq!(entity.target_entity, None);
    }

    #[test]
    fn enter_room_resizes_and_clears_the_item_table() {
        let mut state = item_game("1000", 2);
        state.items.build(
            &operands(&item_values(0x33, 0, 0xFF, [0, 0, 0])),
            true,
            state.id,
        );
        assert_eq!(state.items.built, 1);
        state.item_palette_edits.push(0);

        let room = RoomState {
            item_count: 3,
            ..RoomState::default()
        };
        state.enter_room(RoomId::parse("1010").unwrap(), &room);
        assert_eq!(state.items.records.len(), 3);
        assert_eq!(state.items.built, 0);
        assert_eq!(state.items.last_asset, None);
        assert!(
            state
                .items
                .records
                .iter()
                .all(|record| *record == crate::objects::ItemRecord::default())
        );
        assert!(state.item_palette_edits.is_empty());
    }

    /// A room with one item pair and a locked desk in slot 0 whose item edge
    /// is slot 1. The desk's first word is lock bit 5, its second the item
    /// action slot and its third camera cut 3.
    fn desk_game() -> GameState {
        let mut state = item_game("1000", 1);
        {
            let mut host = ScdGameHost::new(&mut state);
            let mut values = item_values(0x0C, 0, 0xFF, [10, -20, 30]);
            values[0] = 1;
            host.on_item(op(0x18), &operands(&values));
            host.on_room_action(
                op(0x0D),
                &operands(&[0, 0, 0, 100, 100, 0x0E, 0x81, 5, 1, 3]),
            );
        }
        state
    }

    #[test]
    fn aot_set_classifies_the_desk_handler() {
        let state = desk_game();
        assert_eq!(state.room_actions[0].unwrap().kind, RoomActionKind::Desk);
        assert_eq!(state.room_actions[0].unwrap().handler, HANDLER_DESK);
    }

    #[test]
    fn desk_gates_on_its_flow_the_menu_field_and_the_message_window() {
        let mut state = desk_game();
        state.add_item(ITEM_DESK_KEY, 1);

        // Every bit of the pending menu field blocks the interaction.
        for sel in MSF_SCRIPT_ONLY_14..=MSF_PICKUP_SCREEN {
            state.flags[5] = FlagBank::default();
            state.flags[5].apply(sel, 0);
            assert!(state.menu_pending(), "sel {sel}");
            assert!(!state.check_desk(0), "sel {sel}");
            assert_eq!(state.desk.state, 0);
        }
        state.flags[5] = FlagBank::default();

        // An active message window or an open pause menu blocks it too.
        state.message.active = true;
        assert!(!state.check_desk(0));
        state.message.active = false;
        state.message_menu = true;
        assert!(!state.check_desk(0));
        state.message_menu = false;

        // A desk already mid-flow ignores a second probe.
        state.desk.state = 3;
        assert!(!state.check_desk(0));
        state.desk.state = 0;

        // With the key held the prompt arms.
        assert!(state.check_desk(0));
        assert_eq!(state.desk.state, 1);
        assert_eq!(state.desk.action, Some(0));
    }

    #[test]
    fn a_closing_menu_clears_the_script_raised_bit_and_frees_the_desk() {
        // Room 301's crank: set(FG_STATUS, F_STATUS_11), which nothing clears
        // but the original's `menu_restore_game_state`.
        for close in [
            GameState::clear_item_view_flags,
            GameState::clear_menu_field,
        ] {
            let mut state = desk_game();
            state.add_item(ITEM_DESK_KEY, 1);
            state.apply_flag(5, MSF_SCRIPT_ONLY_14, 0);
            assert!(!state.check_desk(0), "the raised bit blocks the desk");
            close(&mut state);
            assert!(!state.menu_pending());
            assert!(state.check_desk(0), "the desk opens once a menu closed");
        }
    }

    #[test]
    fn a_script_raised_menu_mode_5_is_consumed_and_frees_the_desk() {
        let mut state = desk_game();
        state.add_item(ITEM_DESK_KEY, 1);
        assert!(!state.take_unhandled_menu_mode(), "nothing raised");
        // Room 204's script after the Richard scene: set(FG_STATUS, F_STATUS_16).
        state.apply_flag(5, MSF_MENU_MODE_5, 0);
        assert!(!state.check_desk(0), "the raised mode blocks the desk");
        assert!(state.take_unhandled_menu_mode());
        assert!(!state.flags[5].bit(MSF_MENU_MODE_5));
        assert!(state.check_desk(0), "the desk opens once it is consumed");
    }

    #[test]
    fn desk_refuses_when_its_room_item_is_already_taken() {
        let mut state = desk_game();
        state.add_item(ITEM_DESK_KEY, 1);
        state.mark_item_taken(1);
        assert!(!state.check_desk(0));
        assert_eq!(state.desk.state, 0);
        assert!(state.message.id.is_none());
    }

    #[test]
    fn desk_turns_away_the_masked_character_id() {
        let mut state = desk_game();
        state.add_item(ITEM_DESK_KEY, 1);
        // Rebecca's turn: the player id is 3 whatever the RDT digit says.
        state.entities[0].id = 3;
        assert!(state.check_desk(0));
        assert_eq!(state.message.id, Some(MESSAGE_DESK_CHARACTER));
        assert_eq!(state.desk.state, 0);
        state.cancel_message();

        // The two PC characters are not turned away, nor the wardrobe's
        // outfit ids (8 and 9 mask to them): with the key the prompt arms.
        for id in [0, 1, 8, 9] {
            state.entities[0].id = id;
            state.message = MessageWindow::default();
            assert!(state.check_desk(0), "player {id}");
            assert_eq!(state.desk.state, 1, "player {id}");
            assert_eq!(state.desk.action, Some(0));
            state.desk = DeskFlow::default();
        }
    }

    #[test]
    fn desk_locked_refuses_without_the_key_or_lockpick() {
        let mut state = desk_game();
        assert!(state.check_desk(0));
        assert_eq!(state.message.id, Some(MESSAGE_DESK_LOCKED));
        assert_eq!(state.desk.state, 0);
        state.cancel_message();

        // Jill's lockpick scenario flag substitutes for the desk key.
        state.apply_flag(BANK_SCENARIO, SCENARIO_FLAG_HAS_LOCKPICK, 0);
        assert!(state.check_desk(0));
        assert_eq!(state.desk.state, 1);
    }

    #[test]
    fn desk_accepts_a_held_lockpick_outside_authentic_mode() {
        // Chris with the lockpick in his inventory but no scenario flag.
        let mut state = desk_game();
        state.id.player_flag = 0;
        state.add_item(ITEM_LOCK_PICK, 1);
        assert!(state.check_desk(0));
        assert_eq!(state.desk.state, 1);
        assert_eq!(state.desk_key_item(), ITEM_LOCK_PICK);

        // Authentic mode only honours the scenario flag.
        let mut state = desk_game();
        state.player_options.authentic = true;
        state.add_item(ITEM_LOCK_PICK, 1);
        assert!(state.check_desk(0));
        assert_eq!(state.message.id, Some(MESSAGE_DESK_LOCKED));
        assert_eq!(state.desk.state, 0);
    }

    #[test]
    fn jill_opens_a_desk_with_a_small_key() {
        let mut state = desk_game();
        state.id.player_flag = 1;
        state.add_item(ITEM_DESK_KEY, 1);
        assert!(state.check_desk(0));
        assert_eq!(state.desk.state, 1);
        assert_eq!(state.desk_key_item(), ITEM_DESK_KEY);
    }

    #[test]
    fn desk_prompt_names_the_selected_key() {
        // The desk key path.
        let mut state = desk_game();
        state.add_item(ITEM_DESK_KEY, 1);
        state.check_desk(0);
        state.check_desk_state();
        assert_eq!(state.message.id, Some(MESSAGE_DESK_PROMPT));
        assert_eq!(state.desk.state, 3);
        assert_eq!(state.selected_item, Some(ITEM_DESK_KEY));

        // The lockpick path, and state 2 behaves like state 1.
        let mut state = desk_game();
        state.apply_flag(BANK_SCENARIO, SCENARIO_FLAG_HAS_LOCKPICK, 0);
        state.desk.action = Some(0);
        state.desk.state = 2;
        state.check_desk_state();
        assert_eq!(state.message.id, Some(MESSAGE_DESK_PROMPT));
        assert_eq!(state.selected_item, Some(ITEM_LOCK_PICK));
        assert_eq!(state.desk.state, 3);
    }

    #[test]
    fn desk_key_turn_unlocks_on_yes_and_closes_on_no() {
        // Yes: raise the lock bit, play the key-turn SE and show 0xC3.
        let mut state = desk_game();
        state.add_item(ITEM_DESK_KEY, 1);
        state.check_desk(0);
        state.check_desk_state();
        // Dismissed as the yes/no window leaves it: bit 7 clear, answer bit 0.
        state.message.active = false;
        state.message.set_menu_choice_id(0);
        state.check_desk_state();
        assert!(state.flag_test(BANK_LOCKS, 5, false), "the lock bit is set");
        assert_eq!(state.message.id, Some(MESSAGE_KEY_TURN));
        assert_eq!(state.sfx_requests, vec![SE_DESK_UNLOCK]);
        assert_eq!(state.desk.state, 0);

        // No: close without touching the lock or the SE queue.
        let mut state = desk_game();
        state.add_item(ITEM_DESK_KEY, 1);
        state.check_desk(0);
        state.check_desk_state();
        state.message.active = false;
        state.message.set_menu_choice_id(1);
        state.check_desk_state();
        assert!(!state.flag_test(BANK_LOCKS, 5, false));
        assert_ne!(state.message.id, Some(MESSAGE_KEY_TURN));
        assert!(state.sfx_requests.is_empty());
        assert_eq!(state.desk.state, 0);
    }

    #[test]
    fn desk_unlocked_open_marks_the_model_cuts_and_counts_the_pan() {
        let mut state = desk_game();
        state.apply_flag(BANK_LOCKS, 5, 0);
        state.set_camera_cut(1);
        assert!(state.check_desk(0));
        assert_eq!(state.desk.state, 35);
        assert_eq!(state.camera.current_cut, 3, "the desk camera wins");
        assert_eq!(state.desk.saved_camera, Some(1));
        assert_eq!(state.sfx_requests, vec![SE_DESK_OPEN]);
        assert_eq!(state.items.record(0).unwrap().flag & 1, 1, "model opened");

        // 35 counts down to 5 over 30 frames. The desk camera holds across
        // the whole pan, not just the arming frame.
        for frame in 1..=15 {
            state.check_desk_state();
            assert_eq!(state.desk.state, 35 - frame);
            assert_eq!(state.camera.current_cut, 3, "pan frame {frame}");
        }
        for _ in 0..15 {
            state.check_desk_state();
        }
        assert_eq!(state.desk.state, 5);
        assert_eq!(
            state.camera.current_cut, 3,
            "the camera holds through state 5"
        );
        assert!(state.inventory.is_empty(), "no award before state 5");
        state.check_desk_state();
        assert_eq!(state.desk.state, 4);
        // State 5 opens the take viewer on the drawer's item and puts back the
        // gates the open cleared; the prompt's yes branch awards it.
        assert!(state.inventory.is_empty(), "the viewer decides the award");
        assert_eq!(
            state.item_view_request(),
            Some(ItemViewRequest {
                slot: 1,
                kind: ItemViewKind::Take,
            })
        );
        assert_eq!(state.message_flags & 0x0045, 0x0045);
        assert!(state.take_message_item());
        state.clear_item_view_flags();
        assert_eq!(state.inventory.len(), 1);
        assert_eq!(state.inventory[0].id, 0x0C);
        assert_eq!(state.inventory[0].quantity, 1);
        assert!(!state.room_item_present(1), "the room-items bit is cleared");
        assert!(
            state.room_actions[1].is_none_or(|a| a.handler == 0),
            "the item edge is consumed"
        );
        state.check_desk_state();
        assert_eq!(state.desk.state, 0);
        assert_eq!(state.camera.current_cut, 1, "the room camera returns");
        assert_eq!(state.items.record(0).unwrap().flag & 1, 0);
    }

    #[test]
    fn desk_state_4_restores_the_camera_and_closes_the_model() {
        let mut state = desk_game();
        state.items.record_mut(0).unwrap().flag = 1;
        state.set_camera_cut(3);
        state.desk.state = 4;
        state.desk.action = Some(0);
        state.desk.saved_camera = Some(2);
        state.check_desk_state();
        assert_eq!(state.camera.current_cut, 2);
        assert_eq!(state.desk.state, 0);
        assert_eq!(state.items.record(0).unwrap().flag & 1, 0);
    }

    #[test]
    fn desk_guardhouse_save_room_resets_jills_first_playthrough() {
        let mut state = desk_game();
        state.id = RoomId {
            stage: STAGE_GUARDHOUSE,
            room: ROOM_GUARDHOUSE_SAVE,
            player_flag: 1,
            mansion2: false,
        };
        state.desk.state = 35;
        state.check_desk_state();
        assert_eq!(state.desk.state, 0, "Jill's first playthrough resets it");

        // A second playthrough runs the countdown.
        state.apply_flag(BANK_SCENARIO, SCENARIO_FLAG_SECOND_PLAYTHROUGH, 0);
        state.desk.state = 35;
        state.check_desk_state();
        assert_eq!(state.desk.state, 34);

        // Chris is never reset, nor is another room.
        state.flags[0].apply(SCENARIO_FLAG_SECOND_PLAYTHROUGH, 1);
        state.id.player_flag = 0;
        state.desk.state = 35;
        state.check_desk_state();
        assert_eq!(state.desk.state, 34);
        state.id.room = 0x0B;
        state.desk.state = 35;
        state.check_desk_state();
        assert_eq!(state.desk.state, 34);
    }

    #[test]
    fn desk_action_key_probe_arms_the_flow() {
        let mut state = desk_game();
        state.add_item(ITEM_DESK_KEY, 1);
        // The reach probe lands 600 units along +X, inside the desk box.
        state.interact([-500, 0, 50], 0, true);
        assert_eq!(state.desk.state, 1);

        // The direct `room_action` opcode path arms the same flow.
        let mut state = desk_game();
        state.add_item(ITEM_DESK_KEY, 1);
        assert!(state.run_room_action(0, HANDLER_DESK));
        assert_eq!(state.desk.state, 1);
    }

    /// Install one single-frame `0x0B` sparkle sprite on `depth` with the
    /// transform flag set, so a tick projects the spawn.
    fn install_sparkle_sprite(state: &mut GameState, depth: u8) {
        use crate::effects::fixtures::{block, sprite};
        let mut raw = block(1, 0, 0);
        raw[14..16].copy_from_slice(&0x0002u16.to_le_bytes());
        let mut rows: [Vec<Vec<[u8; 24]>>; 8] = std::array::from_fn(|_| Vec::new());
        rows[usize::from(depth & 7)] = vec![vec![raw]];
        state
            .weapon_effects
            .sprites
            .push(sprite(EFFECT_ITEM_SPARKLE, rows));
    }

    /// A room with one camera cut so `tick_effects` projects.
    fn camera_room() -> RoomState {
        use crate::state::Cut;
        RoomState {
            cuts: vec![Cut {
                index: 0,
                pos: [0, 0, 0],
                look_at: [0, 0, 1000],
                fov: 200,
                ..Cut::default()
            }],
            ..RoomState::default()
        }
    }

    #[test]
    fn absolute_item_sparkle_anchors_on_the_item_matrix_with_the_bias() {
        for (flags, bias) in [(0x8700u16, 0), (0x8710, -32), (0x8720, -64)] {
            let mut state = item_game("1000", 1);
            install_sparkle_sprite(&mut state, objects::sparkle_effect_id(flags));
            let mut values = item_values(0x33, 0, 0xFF, [100, -200, 300]);
            values[15] = i64::from(flags);
            {
                let mut host = ScdGameHost::new(&mut state);
                assert_eq!(
                    host.on_item(op(0x18), &operands(&values)),
                    StepResult::Continue
                );
            }
            let record = *state.items.record(0).unwrap();
            assert_ne!(record.sparkle, 0, "flags {flags:#06x} spawned no sparkle");
            let effect = *state.effects.slot(usize::from(record.sparkle)).unwrap();
            assert_eq!(effect.effect_type, EFFECT_ITEM_SPARKLE);
            assert_eq!(effect.depth_group, objects::sparkle_effect_id(flags));
            assert_eq!(effect.attach, effects::Attach::Item(0));
            assert_eq!(effect.local_offset, [0, bias as i16, 0]);

            // The tick lands the billboard on the item's own position plus
            // the vertical bias (the Y rotation seed here is zero).
            state.tick_effects(&mut camera_room());
            let effect = *state.effects.slot(usize::from(record.sparkle)).unwrap();
            for (axis, expected) in [100, -200 + bias as i16, 300].iter().enumerate() {
                assert!(
                    (i32::from(effect.pos[axis]) - i32::from(*expected)).abs() <= 1,
                    "flags {flags:#06x} axis {axis}: {:?} is not {expected}",
                    effect.pos
                );
            }
            assert_eq!(effect.sprite_offset, [100, -200, 300]);
        }
    }

    #[test]
    fn parented_item_sparkle_lands_on_the_item() {
        // The player parent: the sparkle resolves the item's composed frame,
        // so it sits at the item's world position plus the vertical bias.
        let mut state = item_game("1000", 1);
        install_sparkle_sprite(&mut state, 0x13);
        state.entities[0].pos = [1000, 0, 2000];
        let mut values = item_values(0x29, 0, 0xFE, [50, 10, 20]);
        values[15] = 0x8210; // effect nibble 0x200 -> 0x13, bias byte 0x10 -> -32
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&values));
        }
        let record = *state.items.record(0).unwrap();
        let effect = *state.effects.slot(usize::from(record.sparkle)).unwrap();
        assert_eq!(effect.attach, effects::Attach::Item(0));
        assert_eq!(effect.local_offset, [0, -32, 0]);
        let item_world = objects::item_world_transform(
            &state.items,
            &state.objects,
            0,
            state.entities[0].pos,
            state.entities[0].angle,
        );
        state.tick_effects(&mut camera_room());
        let effect = *state.effects.slot(usize::from(record.sparkle)).unwrap();
        for (axis, expected) in [item_world.t[0], item_world.t[1] - 32, item_world.t[2]]
            .iter()
            .enumerate()
        {
            assert!(
                (i32::from(effect.pos[axis]) - expected).abs() <= 1,
                "player sparkle {:?} is not {expected} on axis {axis}",
                effect.pos
            );
        }

        // The omodel parent, even while its record is inactive (the original
        // reads the matrix pointer regardless of the active flag).
        let mut state = item_game("1000", 1);
        install_sparkle_sprite(&mut state, 0x13);
        state.objects.reset(1);
        {
            let parent = state.objects.record_mut(0).unwrap();
            parent.flag = 0;
            parent.pos = [500, 0, 600];
        }
        let mut values = item_values(0x37, 0, 0x00, [50, 10, 20]);
        values[15] = 0x8210;
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&values));
        }
        let record = *state.items.record(0).unwrap();
        let effect = *state.effects.slot(usize::from(record.sparkle)).unwrap();
        assert_eq!(effect.attach, effects::Attach::Item(0));
        assert_eq!(effect.local_offset, [0, -32, 0]);
        let item_world = objects::item_world_transform(
            &state.items,
            &state.objects,
            0,
            state.entities[0].pos,
            state.entities[0].angle,
        );
        state.tick_effects(&mut camera_room());
        let effect = *state.effects.slot(usize::from(record.sparkle)).unwrap();
        for (axis, expected) in [item_world.t[0], item_world.t[1] - 32, item_world.t[2]]
            .iter()
            .enumerate()
        {
            assert!(
                (i32::from(effect.pos[axis]) - expected).abs() <= 1,
                "omodel sparkle {:?} is not {expected} on axis {axis}",
                effect.pos
            );
        }
    }

    #[test]
    fn sparkle_frees_on_the_ordinary_pickup_but_not_on_model_flag_set_or_maps() {
        let mut state = item_game("1000", 1);
        install_sparkle_sprite(&mut state, 0x1C);
        let mut values = item_values(0x33, 0, 0xFF, [0, 0, 0]);
        values[15] = 0x8700;
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&values));
        }
        let record = *state.items.record(0).unwrap();
        assert_ne!(record.sparkle, 0);
        assert_eq!(state.effects.active_count(), 1);

        // `model_flag_set` clears byte 0 but leaves the pool slot live.
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_item(op(0x19), &operands(&[0, 0])),
                StepResult::Continue
            );
        }
        assert_eq!(state.items.record(0).unwrap().sparkle, record.sparkle);
        assert_eq!(state.effects.active_count(), 1);

        // The map pick-up path only clears the model and the room-items bit;
        // it never frees the effect pool either.
        let mut state = item_game("1000", 1);
        install_sparkle_sprite(&mut state, 0x1C);
        let mut values = item_values(0x4E, 0, 0xFF, [0, 0, 0]);
        values[15] = 0x8700;
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&values));
        }
        let map_sparkle = state.items.record(0).unwrap().sparkle;
        assert_ne!(map_sparkle, 0, "the map site spawns its billboard too");
        assert_eq!(state.effects.active_count(), 1);
        assert!(state.pick_up_map(0));
        assert_eq!(state.items.record(0).unwrap().flag, 0);
        assert_eq!(state.items.record(0).unwrap().sparkle, map_sparkle);
        assert_eq!(state.effects.active_count(), 1);
        assert!(!state.room_item_present(1));

        // The ordinary award frees it and clears the room-items bit.
        let mut state = item_game("1000", 1);
        install_sparkle_sprite(&mut state, 0x1C);
        let mut values = item_values(0x33, 0, 0xFF, [0, 0, 0]);
        values[15] = 0x8700;
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&values));
        }
        assert_eq!(state.effects.active_count(), 1);
        assert!(state.pick_up(0));
        assert_eq!(state.items.record(0).unwrap().sparkle, 0);
        assert_eq!(state.effects.active_count(), 0);
        assert_eq!(
            state.effects.free_slots(),
            crate::effects::EFFECT_POOL_SIZE as u8
        );
        assert!(!state.room_item_present(1));
        assert!(state.room_actions[0].is_none_or(|a| a.handler == 0));
    }

    #[test]
    fn every_map_pickup_raises_its_owned_bit() {
        for (item, index) in [
            (0x4Eu8, 0u8),
            (0x4F, 1),
            (0x50, 2),
            (0x51, 3),
            (0x52, 4),
            (0x53, 5),
        ] {
            let mut state = item_game("1000", 1);
            let mut values = item_values(item, 0, 0xFF, [0, 0, 0]);
            values[15] = 0;
            {
                let mut host = ScdGameHost::new(&mut state);
                host.on_item(op(0x18), &operands(&values));
            }
            assert!(state.pick_up_map(0), "item {item:#04x} picks up");
            assert!(
                state.flags[usize::from(BANK_ROOM_FLAGS)].bit(ROOM_FLAG_MAP_BASE + index),
                "item {item:#04x} raises the owned bit {index}"
            );
            assert_eq!(state.last_picked_item, Some(item));
            assert!(!state.room_item_present(1), "the room bit is cleared");
        }
    }

    #[test]
    fn include_key_prompts_unless_the_key_is_equipped() {
        let mut state = item_game("1000", 1);
        let mut action = item_action(0, 0x33, 1, [0, 0, 1, 1]);
        action.handler = HANDLER_INCLUDE_KEY;
        action.sce = HANDLER_INCLUDE_KEY;
        state.room_actions[0] = Some(action);
        assert!(state.run_room_action(0, HANDLER_INCLUDE_KEY));
        assert_eq!(state.message.id, Some(MESSAGE_INCLUDE_KEY));
        assert_eq!(state.message_item_slot, Some(0));
        assert!(state.message.active);

        // The equipped key is the action's item: the prompt is skipped.
        let mut state = item_game("1000", 1);
        state.room_actions[0] = Some(action);
        state.set_equipped(Some(0x33));
        assert!(!state.run_room_action(0, HANDLER_INCLUDE_KEY));
        assert!(!state.message.active, "the prompt must be skipped");
    }

    #[test]
    fn set_key_flag_arms_the_viewer_without_awarding() {
        let mut state = item_game("1000", 1);
        state.room_actions[0] = Some(item_action(0, 0x42, 2, [0, 0, 1, 1]));
        assert!(state.run_room_action(0, HANDLER_ITEM));
        assert!(
            state.flags[5].bit(MSF_MENU_ITEM_VIEW),
            "the item-viewer menu mode is pending"
        );
        assert_eq!(state.message_item_slot, Some(0));
        assert!(
            state.inventory.is_empty(),
            "the viewer owns the award now, not the probe"
        );
        assert!(state.room_actions[0].is_some());

        // The yes/no prompt's post-action awards through `pick_up`.
        assert!(state.take_message_item());
        assert_eq!(
            state.inventory,
            vec![InventoryItem {
                id: 0x42,
                quantity: 2
            }]
        );
        assert!(state.room_actions[0].is_none_or(|a| a.handler == 0));
    }

    #[test]
    fn item_view_request_reads_the_pending_flags() {
        let mut state = item_game("1000", 1);
        state.room_actions[0] = Some(item_action(0, 0x42, 1, [0, 0, 1, 1]));
        assert_eq!(state.item_view_request(), None);

        assert!(state.arm_item_pickup(0));
        assert_eq!(
            state.item_view_request(),
            Some(ItemViewRequest {
                slot: 0,
                kind: ItemViewKind::Take,
            })
        );
        state.clear_item_view_flags();
        assert_eq!(state.item_view_request(), None);

        let mut action = item_action(1, 0x60, 1, [0, 0, 1, 1]);
        action.handler = HANDLER_DOCUMENT;
        state.room_actions[1] = Some(action);
        assert!(state.arm_document(1));
        assert_eq!(
            state.item_view_request(),
            Some(ItemViewRequest {
                slot: 1,
                kind: ItemViewKind::Document,
            })
        );
        // A missing action clears the request instead of latching the flag.
        state.room_actions[1] = None;
        assert_eq!(state.item_view_request(), None);
    }

    /// `MSF_MENU_KEY_DEPLETED` is the original's main-menu mode 1: over a
    /// selected id above `ITEM_OIL` it becomes mode 6's discard prompt, over
    /// anything else (or no selection, id 0) it stays the put-down prompt
    /// (MainMenu.cpp:366). 116's rack and 308's hook raise it over the
    /// shotgun and the flamethrower.
    #[test]
    fn menu_mode_one_puts_down_a_weapon_and_discards_a_key() {
        let depleted = |selected: Option<u8>| {
            let mut state = item_game("1000", 1);
            state.select_item(selected);
            state.apply_flag(5, MSF_MENU_KEY_DEPLETED, 0);
            state.item_view_request().map(|request| request.kind)
        };
        // The shotgun (0x03) and the flamethrower (0x06).
        assert_eq!(depleted(Some(0x03)), Some(ItemViewKind::PutDown));
        assert_eq!(depleted(Some(0x06)), Some(ItemViewKind::PutDown));
        assert_eq!(
            depleted(Some(ITEM_SWORD_KEY)),
            Some(ItemViewKind::DiscardKey)
        );
        assert_eq!(
            depleted(Some(ITEM_DESK_KEY - 1)),
            Some(ItemViewKind::DiscardKey)
        );
        assert_eq!(depleted(Some(ITEM_OIL)), Some(ItemViewKind::PutDown));
        // Past the door keys the test is still `> ITEM_OIL`.
        assert_eq!(
            depleted(Some(ITEM_DESK_KEY)),
            Some(ItemViewKind::DiscardKey)
        );
        assert_eq!(depleted(Some(0x4C)), Some(ItemViewKind::DiscardKey));
        assert_eq!(depleted(None), Some(ItemViewKind::PutDown));
    }

    /// The put-down prompt's Yes (global 0xC4, post-action 1) takes a held
    /// weapon out of the inventory, unequips it and records it as the used
    /// item, which the room script's `testitem` reads.
    #[test]
    fn the_put_down_post_action_uses_the_selected_weapon() {
        let mut state = game();
        let room = room_with_messages(&[&[0x0C, 0x08, 0x00, 0x0A, 0x01]]);
        state.add_item(0x03, 7);
        state.set_equipped(Some(0x03));
        state.select_item(Some(0x03));
        state.apply_flag(5, MSF_MENU_KEY_DEPLETED, 0);
        state.show_message(0, 0);
        confirm_yes_no(&mut state, &room);
        assert!(!state.has_item(0x03), "the shotgun is on the rack");
        assert_eq!(state.equipped, None);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_USED_ITEM)], 0x03);
    }

    #[test]
    fn pickup_fits_follows_the_free_slot_and_merge_rules() {
        let mut state = item_game("1000", 1);
        state.room_actions[0] = Some(item_action(0, 0x33, 1, [0, 0, 1, 1]));
        assert!(state.pickup_fits(0), "a free slot fits any item");

        // Fill every slot with distinct non-stackable items.
        for item in [0x41, 0x42, 0x43, 0x44, 0x45, 0x46] {
            state.add_item(item, 1);
        }
        assert_eq!(state.inventory.len(), state.inventory_capacity());
        assert!(!state.pickup_fits(0), "a full pack refuses a new stack");

        // A stackable item that merges into an existing stack still fits.
        state.room_actions[1] = Some(item_action(1, 0x0B, 5, [0, 0, 1, 1]));
        assert!(!state.pickup_fits(1), "no clip stack is held");
        state.inventory[0] = InventoryItem {
            id: 0x0B,
            quantity: 0xF8,
        };
        assert!(!state.pickup_fits(1), "the merge would pass the 251 cap");
        state.inventory[0].quantity = 5;
        assert!(state.pickup_fits(1), "the clip merges into its stack");
    }

    #[test]
    fn radio_pickup_raises_the_scenario_flag_without_an_award() {
        let mut state = item_game("1000", 1);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&item_values(0x4D, 0, 0xFF, [1, 2, 3])));
            assert_eq!(
                host.state().room_actions[0].unwrap().handler,
                HANDLER_ITEM,
                "the radio derives the ordinary pickup handler"
            );
        }
        assert!(!state.flag_test(BANK_SCENARIO, SCENARIO_FLAG_HAS_RADIO, false));
        assert!(state.run_room_action(0, HANDLER_ITEM));
        assert!(
            state.flags[5].bit(MSF_MENU_ITEM_VIEW),
            "the probe arms the viewer first"
        );
        assert!(
            state.inventory.is_empty(),
            "the radio is never an inventory item"
        );
        assert!(!state.flag_test(BANK_SCENARIO, SCENARIO_FLAG_HAS_RADIO, false));
        // The prompt's award branch reaches the radio's flag-only path.
        assert!(state.take_message_item());
        assert!(state.flag_test(BANK_SCENARIO, SCENARIO_FLAG_HAS_RADIO, false));
        assert_eq!(state.last_picked_item, None, "no picked-item record either");
        assert_eq!(
            state.items.record(0).unwrap().flag,
            0,
            "the model tears down"
        );
        assert!(!state.room_item_present(1));
        assert!(state.room_actions[0].is_none_or(|a| a.handler == 0));

        // The message-driven award path reaches the same branch.
        let mut state = item_game("1000", 1);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&item_values(0x4D, 0, 0xFF, [1, 2, 3])));
        }
        state.message_item_slot = Some(0);
        assert!(state.take_message_item());
        assert!(state.flag_test(BANK_SCENARIO, SCENARIO_FLAG_HAS_RADIO, false));
        assert!(state.inventory.is_empty());
    }

    #[test]
    fn flag_bank_set_maps_the_banks_and_limits_five_and_six() {
        for (bank, bit) in [
            (0u8, 5u8),
            (1, 5),
            (2, 5),
            (3, 5),
            (4, 5),
            (7, 5),
            (8, 0x82),
            (9, 5),
            // Banks 5/6 drop the selector's high three bits.
            (5, 0x25),
            (6, 0x25),
        ] {
            let mut state = item_game("1000", 1);
            {
                let mut host = ScdGameHost::new(&mut state);
                host.on_room_action(
                    op(0x0D),
                    &operands(&[
                        0,
                        0,
                        0,
                        1,
                        1,
                        i64::from(HANDLER_FLAG_BANK_SET),
                        1,
                        i64::from(bank),
                        i64::from(bit),
                        1,
                    ]),
                );
            }
            assert!(
                state.run_room_action(0, HANDLER_FLAG_BANK_SET),
                "bank {bank} bit {bit:#x}"
            );
            let sel = if bank == 5 || bank == 6 {
                bit & 0x1F
            } else {
                bit
            };
            if bank == 6 {
                // Bank 6 is the dword view over the message words: selector 5
                // is the MSB-first mask `0x400` of `g_short_message_flags`.
                assert_eq!(state.short_message_flags & 0x400, 0x400);
            } else {
                assert!(state.flags[usize::from(bank)].bit(sel));
            }
            if bank == 5 {
                assert!(
                    !state.flags[usize::from(bank)].bit(bit),
                    "bank {bank} reached past its first dword"
                );
            }

            // A zero value clears the same bit.
            {
                let mut host = ScdGameHost::new(&mut state);
                host.on_room_action(
                    op(0x0D),
                    &operands(&[
                        0,
                        0,
                        0,
                        1,
                        1,
                        i64::from(HANDLER_FLAG_BANK_SET),
                        1,
                        i64::from(bank),
                        i64::from(bit),
                        0,
                    ]),
                );
            }
            assert!(state.run_room_action(0, HANDLER_FLAG_BANK_SET));
            if bank == 6 {
                assert_eq!(state.short_message_flags & 0x400, 0, "the clear landed");
            } else {
                assert!(!state.flags[usize::from(bank)].bit(sel));
            }
        }

        // The default arm folds unknown banks onto the item-use bank.
        let mut state = item_game("1000", 1);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_room_action(
                op(0x0D),
                &operands(&[0, 0, 0, 1, 1, i64::from(HANDLER_FLAG_BANK_SET), 1, 12, 3, 1]),
            );
        }
        assert!(state.run_room_action(0, HANDLER_FLAG_BANK_SET));
        assert!(state.flags[usize::from(BANK_ITEM_USE)].bit(3));
    }

    #[test]
    fn flag_bank_set_reads_the_full_selector_word() {
        // A 16-bit selector past the bank's last dword is refused, not
        // truncated to its low byte.
        let mut state = item_game("1000", 1);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_room_action(
                op(0x0D),
                &operands(&[
                    0,
                    0,
                    0,
                    1,
                    1,
                    i64::from(HANDLER_FLAG_BANK_SET),
                    1,
                    7,
                    0x120,
                    1,
                ]),
            );
        }
        assert!(!state.run_room_action(0, HANDLER_FLAG_BANK_SET));
        assert!(
            !state.flags[7].bit(0x20),
            "0x120 must not truncate to the 0x20 bit"
        );

        // The bank word is 16-bit too: 0x100 is not bank 0, it is the
        // default item-use arm.
        let mut state = item_game("1000", 1);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_room_action(
                op(0x0D),
                &operands(&[
                    0,
                    0,
                    0,
                    1,
                    1,
                    i64::from(HANDLER_FLAG_BANK_SET),
                    1,
                    0x100,
                    3,
                    1,
                ]),
            );
        }
        assert!(state.run_room_action(0, HANDLER_FLAG_BANK_SET));
        assert!(state.flags[usize::from(BANK_ITEM_USE)].bit(3));
        assert!(
            !state.flags[0].bit(3),
            "0x100 must not fold onto the scenario bank"
        );
    }

    /// `St_get_file`'s case 6 writes the area's first data word to
    /// `WORD_0098eaea` (variable 3), as the item path's sub 3 does.
    #[test]
    fn taking_a_file_writes_its_area_word_to_variable_3() {
        let mut game = GameState {
            is_re2_room: true,
            ..GameState::default()
        };
        game.room_actions[4] = Some(RoomAction {
            slot: 4,
            kind: RoomActionKind::Item,
            zone: [0, 0, 100, 100],
            sce: 2,
            handler: 0,
            flags: 0,
            params: [0x05, 0, 0x20, 0xFF, 0, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        let action = game.room_actions[4].unwrap();
        game.take_re2_file(action);
        assert_eq!(game.re2.vars[crate::scd2::host::VAR_TAKEN_ITEM], 0x05);
        assert!(game.re2.flag(crate::scd2::host::ITEM_BANK, 0x20));
    }

    #[test]
    fn document_handler_files_the_entry_without_an_inventory_award() {
        let mut state = item_game("1000", 1);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&item_values(0x60, 0, 0xFF, [1, 2, 3])));
        }
        assert_eq!(state.room_actions[0].unwrap().handler, HANDLER_DOCUMENT);
        assert!(state.run_room_action(0, HANDLER_DOCUMENT));
        assert!(
            state.flags[5].bit(MSF_PICKUP_SCREEN),
            "the pick-up screen mode is pending"
        );
        assert_eq!(state.message_item_slot, Some(0));
        assert!(
            state.inventory.is_empty(),
            "a document never enters the inventory"
        );
        assert!(state.room_actions[0].is_some());

        // The screen's completion files the entry and consumes the action.
        assert!(state.take_document(0));
        assert!(state.file_collected(1), "the FILE bit is raised");
        assert_eq!(
            state.last_picked_item,
            Some(0x60),
            "the picked id is recorded"
        );
        assert_eq!(state.items.record(0).unwrap().flag, 0, "the model clears");
        assert!(state.room_actions[0].is_none_or(|a| a.handler == 0));
        assert_eq!(
            state.last_interaction.map(|interaction| interaction.kind),
            Some(RoomActionKind::Item),
            "the handler records the interaction"
        );
    }

    #[test]
    fn a_pickup_records_which_aot_was_picked_until_the_frame_ends() {
        let mut state = item_game("1000", 2);
        state.room_actions[0] = Some(item_action(0, 0x02, 1, [0, 0, 100, 100]));
        state.room_actions[2] = Some(item_action(2, 0x03, 1, [0, 0, 100, 100]));
        let byte = |state: &GameState, index: u8| state.state_bytes[usize::from(index)];
        assert!(state.pick_up(2));
        assert_eq!(byte(&state, STATE_BYTE_PICKED_ITEM), 0x03);
        assert_eq!(byte(&state, STATE_BYTE_PICKED_AOT), 3, "AOT 2, plus one");
        state.room_state_reset();
        assert_eq!(byte(&state, STATE_BYTE_PICKED_AOT), 0);
        // A later pickup of another AOT names that AOT, not the first.
        assert!(state.pick_up(0));
        assert_eq!(byte(&state, STATE_BYTE_PICKED_ITEM), 0x02);
        assert_eq!(byte(&state, STATE_BYTE_PICKED_AOT), 1, "AOT 0, plus one");
    }

    #[test]
    fn map_handler_raises_the_room_flag_and_never_awards() {
        let mut state = item_game("1000", 1);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&item_values(0x50, 0, 0xFF, [1, 2, 3])));
        }
        assert_eq!(state.room_actions[0].unwrap().handler, HANDLER_PICKUP_KEY);
        assert!(state.run_room_action(0, HANDLER_PICKUP_KEY));
        assert!(
            state.inventory.is_empty(),
            "a map never enters the inventory"
        );
        assert!(
            state.flags[usize::from(BANK_ROOM_FLAGS)].bit(ROOM_FLAG_MAP_BASE + 2),
            "the courtyard map's owned bit is raised"
        );
        assert!(!state.room_item_present(1));
        assert_eq!(state.items.record(0).unwrap().flag, 0);
        assert_eq!(state.last_picked_item, Some(0x50));
        assert!(state.room_actions[0].is_none_or(|a| a.handler == 0));
    }

    #[test]
    fn the_room_items_polarity_matches_new_game() {
        let mut state = item_game("1000", 1);
        // Start from the shipped new-game bank ("bit set = item still here")
        // and add the fixture's selector 1, which the shipped pattern clears.
        // Selector `0xFF` is set in it, so this still covers the real
        // 0xFF-selector build.
        state.flags[7]
            .bytes_mut()
            .copy_from_slice(&crate::engine::NEW_GAME_ROOM_ITEMS);
        state.apply_flag(7, 1, 0);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&item_values(0x33, 0, 0xFF, [1, 2, 3])));
        }
        assert!(
            state.room_actions[0].is_some(),
            "a new-game bit registers the action"
        );
        assert_eq!(state.items.record(0).unwrap().flag, 1);

        // The pickup clears the bit.
        assert!(state.pick_up(0));
        assert!(!state.room_item_present(1));
        assert!(!state.flag_test(7, 1, false));

        // `0xFF` is a real selector, not a sentinel (two shipped builds use
        // it): the all-set bank marks it present and clearing it takes.
        assert!(state.room_item_present(0xFF));
        state.mark_item_taken(0xFF);
        assert!(!state.room_item_present(0xFF));

        // A reload keeps it cleared: flags survive a room entry.
        let room = RoomState {
            item_count: 1,
            ..RoomState::default()
        };
        state.enter_room(RoomId::parse("1010").unwrap(), &room);
        assert!(!state.room_item_present(1), "the clear survived the reload");
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&item_values(0x33, 0, 0xFF, [1, 2, 3])));
        }
        assert!(
            state.room_actions[0].is_none_or(|a| a.handler == 0),
            "a taken item does not come back"
        );
        assert_eq!(state.items.record(0).unwrap().flag, 0);
    }

    #[test]
    fn item_pickup_stacks_and_consumes_the_action() {
        let mut state = game();
        // 0x0B (handgun clip) is in the stackable ammunition range.
        state.room_actions[0] = Some(item_action(0, 0x0B, 3, [0, 0, 100, 100]));
        state.room_actions[1] = Some(item_action(1, 0x0B, 2, [0, 0, 100, 100]));

        state.interact([-550, 0, 50], 0, false);
        assert!(
            state.inventory.is_empty(),
            "no pickup without the action key"
        );

        // Action-key entries fire the first match only, as in the original;
        // the next press reaches the second stack. Each probe arms the item
        // viewer; the prompt's post-action is what awards.
        state.interact([-550, 0, 50], 0, true);
        assert!(state.flags[5].bit(MSF_MENU_ITEM_VIEW));
        assert!(state.inventory.is_empty(), "the probe only arms");
        assert!(state.take_message_item());
        assert_eq!(
            state.inventory,
            vec![InventoryItem {
                id: 0x0B,
                quantity: 3
            }]
        );
        assert_eq!(state.last_picked_item, Some(0x0B));
        assert_eq!(state.item_events, vec![0x0B]);

        state.interact([-550, 0, 50], 0, true);
        assert!(state.take_message_item());
        assert_eq!(
            state.inventory,
            vec![InventoryItem {
                id: 0x0B,
                quantity: 5
            }]
        );
        assert_eq!(state.item_events, vec![0x0B, 0x0B]);
        assert!(
            state
                .room_actions
                .iter()
                .all(|a| a.is_none_or(|a| a.handler == 0))
        );

        state.interact([-550, 0, 50], 0, true);
        assert_eq!(
            state.inventory[0].quantity, 5,
            "consumed actions do not fire again"
        );
    }

    #[test]
    fn placeholder_kinds_record_an_interaction() {
        let mut state = game();
        state.room_actions[3] = Some(RoomAction {
            slot: 3,
            kind: RoomActionKind::ItemBox,
            zone: [0, 0, 100, 100],
            sce: HANDLER_ITEMBOX,
            handler: HANDLER_ITEMBOX,
            flags: 0x81,
            params: [0; 8],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        state.interact([-550, 0, 50], 0, true);
        assert!(state.inventory.is_empty());
        assert_eq!(
            state.last_interaction,
            Some(RoomInteraction {
                slot: 3,
                kind: RoomActionKind::ItemBox,
                message: None,
            })
        );
    }

    #[test]
    fn probed_flag_bank_actions_arm_the_item_use_flags() {
        // The room 11A crest wall: an `aot_set` entry with flags 1 writing
        // bank 9 selector 19 arms crest item 0x2E's use flag on every probe.
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_room_action(
                    op(0x0D),
                    &operands(&[3, 0, 0, 100, 100, 7, 0x01, 9, 19, 1,])
                ),
                StepResult::Continue
            );
        }
        let crest = state.room_actions[3].expect("the crest probe entry");
        assert_eq!(crest.kind, RoomActionKind::FlagBankSet);
        state.interact([-550, 0, 50], 0, false);
        assert!(state.item_use_flag(0x2E), "the probe armed the crest flag");
        assert_eq!(
            state.use_item(0x2E),
            UseResult::Used {
                healed: false,
                cured: false,
            },
            "the armed crest is usable"
        );

        // The action-press variant (flags 0x81) writes bank 4 selector 32 only
        // on the press edge.
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_room_action(op(0x0D), &operands(&[3, 0, 0, 100, 100, 7, 0x81, 4, 32, 1]));
        }
        state.interact([-550, 0, 50], 0, false);
        assert!(!state.flags[4].bit(32), "0x81 waits for the action press");
        state.interact([-550, 0, 50], 0, true);
        assert!(state.flags[4].bit(32), "the press set the SYS bit");
    }

    #[test]
    fn message_action_sets_the_message() {
        let mut state = game();
        state.room_actions[4] = Some(RoomAction {
            slot: 4,
            kind: RoomActionKind::Message,
            zone: [0, 0, 100, 100],
            sce: HANDLER_MESSAGE,
            handler: HANDLER_MESSAGE,
            flags: 0x81,
            params: [HANDLER_MESSAGE, 0x81, 170, 0, 79, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        state.interact([-550, 0, 50], 0, true);
        assert_eq!(state.message.id, Some(170));
        assert_eq!(state.message.pause, 79);
        assert!(state.message.active);
        assert_eq!(
            state.last_interaction,
            Some(RoomInteraction {
                slot: 4,
                kind: RoomActionKind::Message,
                message: Some(170),
            })
        );
    }

    #[test]
    fn locked_door_needs_the_key_and_unlocks_for_good() {
        let mut state = game();
        let mut locked = door(1, 0x80 | 5);
        locked.key = 0x34;
        state.room_actions[0] = Some(door_action(locked));
        state.doors[0] = Some(locked);

        // Without the key: "it's locked" (message 200 + key index).
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_none());
        assert_eq!(state.message.id, Some(LOCKED_MESSAGE + 1));
        assert!(state.message.active);

        // With the key: the turn queues the key-turn prompt and raises the lock
        // flag, but the key stays in the inventory until the prompt dismisses
        // (`check_event_item_usage`). (The locked message must be read first: a
        // live window refuses the next prompt, exactly like the original's
        // set_message_display.)
        state.cancel_message();
        state.add_item(0x34, 1);
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_none());
        assert_eq!(state.message.id, Some(0xC3));
        assert!(state.has_item(0x34), "the key survives the prompt");
        assert_eq!(state.selected_item, Some(0x34));
        assert!(state.flag_test(2, 5, false));
        assert!(
            state.sfx_requests.contains(&DOOR_CUE_KEY_TURN),
            "the turn queued its cue"
        );

        // Dismissing the prompt consumes the key (one unit); the door-key
        // range keeps an empty stack behind and raises the depletion flag.
        state.cancel_message();
        assert!(state.check_event_item_usage());
        assert_eq!(state.item_count(0x34), 0, "the key is consumed");
        assert!(
            state
                .inventory
                .iter()
                .any(|stack| stack.id == 0x34 && stack.quantity == 0),
            "the depleted key slot remains"
        );
        assert!(state.flags[5].bit(MSF_MENU_KEY_DEPLETED));
        assert!(!state.event_item_used);

        // The next probe walks through.
        state.cancel_message();
        state.interact([-550, 0, 50], 0, true);
        assert_eq!(
            state.transition,
            Some(RoomTransition {
                target: RoomId {
                    stage: 1,
                    room: 1,
                    player_flag: 1,
                    mansion2: false,
                },
                pos: [555, 0, 666],
                angle: 1024,
            })
        );
    }

    #[test]
    fn door_lock_flag_already_set_opens_without_a_key() {
        let mut state = game();
        let locked = door(1, 0x80 | 5);
        state.room_actions[0] = Some(door_action(locked));
        state.doors[0] = Some(locked);

        assert!(state.apply_flag(2, 5, 0));
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_some());
    }

    #[test]
    fn full_byte_mode_uses_the_whole_lock_byte_as_the_flag() {
        use crate::scd::opcode::system::BR_LOCK_FULL_BYTE;
        for lock in [0x41u8, 0x7F, 0xC5, 0xFF, 5] {
            let mut state = game();
            state.apply_flag(5, BR_LOCK_FULL_BYTE, 0);
            let mut locked = door(1, lock);
            locked.key = 0x34;
            state.room_actions[0] = Some(door_action(locked));
            state.doors[0] = Some(locked);

            // Locked without its flag, with no 0x80 bit needed.
            state.interact([-550, 0, 50], 0, true);
            assert!(state.transition.is_none(), "{lock:#X}");
            assert_eq!(state.message.id, Some(LOCKED_MESSAGE + 1), "{lock:#X}");
            state.cancel_message();

            // The key turn raises exactly this flag.
            state.add_item(0x34, 1);
            state.interact([-550, 0, 50], 0, true);
            assert!(state.flag_test(BANK_LOCKS, lock, false), "{lock:#X}");
            assert_eq!(
                (0..=255u8)
                    .filter(|&bit| state.flag_test(BANK_LOCKS, bit, false))
                    .count(),
                1,
                "{lock:#X}"
            );
            state.cancel_message();
            state.interact([-550, 0, 50], 0, true);
            assert!(state.transition.is_some(), "{lock:#X}");
        }

        // A flag raised from a script opens it; byte 0 is never locked.
        let mut state = game();
        state.apply_flag(5, BR_LOCK_FULL_BYTE, 0);
        let locked = door(1, 0xC5);
        state.room_actions[0] = Some(door_action(locked));
        state.doors[0] = Some(locked);
        state.apply_flag(BANK_LOCKS, 0xC5, 0);
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_some());

        let mut state = game();
        state.apply_flag(5, BR_LOCK_FULL_BYTE, 0);
        let open = door(1, 0);
        state.room_actions[0] = Some(door_action(open));
        state.doors[0] = Some(open);
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_some());
    }

    #[test]
    fn full_byte_mode_drops_rebeccas_refusal() {
        use crate::scd::opcode::system::BR_LOCK_FULL_BYTE;
        // 0x40 is flag 64 here, not a restriction: with it raised, Rebecca
        // (player flag 3) walks through.
        let mut state = game();
        state.apply_flag(5, BR_LOCK_FULL_BYTE, 0);
        let locked = door(1, 0x40);
        state.room_actions[0] = Some(door_action(locked));
        state.doors[0] = Some(locked);
        state.apply_flag(BANK_LOCKS, 0x40, 0);
        state.id.player_flag = 3;
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_some());
        assert_ne!(state.message.id, Some(0xD6));
    }

    #[test]
    fn vanilla_mode_masks_the_lock_byte() {
        // With the flag clear 0xC5 is "locked, Rebecca refused, flag 5".
        let mut state = game();
        let locked = door(1, 0xC5);
        state.room_actions[0] = Some(door_action(locked));
        state.doors[0] = Some(locked);
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_none());
        state.apply_flag(BANK_LOCKS, 5, 0);
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_some());
        // Flag 0xC5 would not have opened it.
        let mut state = game();
        state.room_actions[0] = Some(door_action(locked));
        state.doors[0] = Some(locked);
        state.apply_flag(BANK_LOCKS, 0xC5, 0);
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_none());
    }

    #[test]
    fn unlocked_door_with_a_character_restriction() {
        // Lock byte 0x40: bit 7 clear, so the door is not locked. The
        // original's character test (`door_try_enter`) bars only the player
        // entity id 3, Rebecca during one of her turns.
        let mut state = game();
        let restricted = door(1, 0x40);
        state.room_actions[0] = Some(door_action(restricted));
        state.doors[0] = Some(restricted);

        // Jill (id 1) walks through: 0x40 does not bar her.
        state.entities[0].id = 1;
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_some());
        assert_ne!(state.message.id, Some(0xD6));

        // Chris walks through too.
        state.entities[0].id = 0;
        state.transition = None;
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_some());

        // Rebecca is refused, whatever the room variant.
        state.entities[0].id = 3;
        state.transition = None;
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_none());
        assert_eq!(state.message.id, Some(0xD6));
    }

    #[test]
    fn sword_key_lock_accepts_jills_lockpick() {
        let mut state = game();
        let mut locked = door(1, 0x80 | 7);
        locked.key = ITEM_SWORD_KEY;
        state.room_actions[0] = Some(door_action(locked));
        state.doors[0] = Some(locked);

        // Jill without the lockpick: the special "no lockpick" message.
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_none());
        assert_eq!(state.message.id, Some(0xD5));

        // With the scenario flag: the lock turns without an inventory item.
        state.cancel_message();
        assert!(state.apply_flag(0, SCENARIO_FLAG_HAS_LOCKPICK, 0));
        state.interact([-550, 0, 50], 0, true);
        assert_eq!(state.message.id, Some(0xC3));
        assert!(state.flag_test(2, 7, false));
    }

    #[test]
    fn sword_key_lock_accepts_a_held_lockpick_outside_authentic_mode() {
        let sword_door = |state: &mut GameState| {
            let mut locked = door(1, 0x80 | 7);
            locked.key = ITEM_SWORD_KEY;
            state.room_actions[0] = Some(door_action(locked));
            state.doors[0] = Some(locked);
        };
        for (player_flag, authentic, flag, held, opens) in [
            // Chris: the flag or a held lockpick, but only outside authentic.
            (0, false, false, true, true),
            (0, false, true, false, true),
            (0, true, false, true, false),
            (0, true, true, false, false),
            (0, false, false, false, false),
            // Jill: a held lockpick counts outside authentic; the flag always.
            (1, false, false, true, true),
            (1, true, false, true, false),
            (1, true, true, false, true),
        ] {
            let mut state = game();
            sword_door(&mut state);
            state.id.player_flag = player_flag;
            state.player_options.authentic = authentic;
            if flag {
                state.apply_flag(BANK_SCENARIO, SCENARIO_FLAG_HAS_LOCKPICK, 0);
            }
            if held {
                state.add_item(ITEM_LOCK_PICK, 1);
            }
            state.interact([-550, 0, 50], 0, true);
            let case = (player_flag, authentic, flag, held);
            assert_eq!(state.flag_test(BANK_LOCKS, 7, false), opens, "{case:?}");
            if opens {
                assert_eq!(state.message.id, Some(MESSAGE_KEY_TURN), "{case:?}");
                assert_eq!(state.selected_item, Some(ITEM_LOCK_PICK), "{case:?}");
                // Dismissing the prompt never consumes the lockpick.
                state.cancel_message();
                assert!(state.check_event_item_usage(), "{case:?}");
                assert_eq!(state.has_item(ITEM_LOCK_PICK), held, "{case:?}");
            } else if player_flag == 1 {
                assert_eq!(state.message.id, Some(MESSAGE_NO_LOCKPICK), "{case:?}");
            } else {
                assert_eq!(state.message.id, Some(LOCKED_MESSAGE), "{case:?}");
            }
        }

        // Without a lockpick a held sword key turns for Chris, and for Jill
        // outside authentic mode.
        for (player_flag, authentic, opens) in [
            (0, false, true),
            (0, true, true),
            (1, false, true),
            (1, true, false),
        ] {
            let mut state = game();
            sword_door(&mut state);
            state.id.player_flag = player_flag;
            state.player_options.authentic = authentic;
            state.add_item(ITEM_SWORD_KEY, 1);
            state.interact([-550, 0, 50], 0, true);
            let case = (player_flag, authentic);
            assert_eq!(state.flag_test(BANK_LOCKS, 7, false), opens, "{case:?}");
            if opens {
                assert_eq!(state.selected_item, Some(ITEM_SWORD_KEY), "{case:?}");
                // Dismissing the prompt consumes the sword key.
                state.cancel_message();
                assert!(state.check_event_item_usage(), "{case:?}");
                assert_eq!(state.item_count(ITEM_SWORD_KEY), 0, "{case:?}");
            } else {
                assert_eq!(state.message.id, Some(MESSAGE_NO_LOCKPICK), "{case:?}");
            }
        }

        // Holding both, either character turns the lockpick and keeps the key.
        for player_flag in [0, 1] {
            let mut state = game();
            sword_door(&mut state);
            state.id.player_flag = player_flag;
            state.add_item(ITEM_SWORD_KEY, 1);
            state.add_item(ITEM_LOCK_PICK, 1);
            state.interact([-550, 0, 50], 0, true);
            assert_eq!(state.selected_item, Some(ITEM_LOCK_PICK));
            state.cancel_message();
            assert!(state.check_event_item_usage());
            assert_eq!(state.item_count(ITEM_SWORD_KEY), 1);
            assert!(state.has_item(ITEM_LOCK_PICK));
        }
    }

    #[test]
    fn other_side_key_unlocks_on_the_first_probe() {
        let mut state = game();
        let mut locked = door(1, 0x80 | 9);
        locked.key = 0xFE;
        state.room_actions[0] = Some(door_action(locked));
        state.doors[0] = Some(locked);

        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_none());
        assert_eq!(state.message.id, Some(0xD4));
        assert!(state.flag_test(2, 9, false));

        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_some());
    }

    #[test]
    fn dead_key_door_stays_locked() {
        let mut state = game();
        let mut locked = door(1, 0x80 | 9);
        locked.key = 0xFF;
        state.room_actions[0] = Some(door_action(locked));
        state.doors[0] = Some(locked);

        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_none());
        assert_eq!(state.message.id, Some(MESSAGE_LOCKED_KEY));
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_none());
    }

    #[test]
    fn unlocked_door_transitions_without_a_flag() {
        let mut state = game();
        state.room_actions[0] = Some(door_action(door(0x1F, 0)));
        state.doors[0] = Some(door(0x1F, 0));
        state.interact([-550, 0, 50], 0, true);
        let transition = state.transition.expect("transition");
        assert_eq!(transition.target.room, 0x1F);
        assert_eq!(transition.pos, [555, 0, 666]);
    }

    #[test]
    fn cross_stage_door_destination_encoding() {
        let mut state = game();
        // 0x41 = stage index (0x41 >> 5) - 1 = 1 -> stage 2, room 1.
        state.room_actions[0] = Some(door_action(door(0x41, 0)));
        state.doors[0] = Some(door(0x41, 0));
        state.interact([-550, 0, 50], 0, true);
        let target = state.transition.expect("transition").target;
        assert_eq!(target.stage, 2);
        assert_eq!(target.room, 1);

        // With the second-visit scenario flag, a door into the mansion leads
        // to the room's second visit: 0x20 -> stage 1, room 0, mansion2.
        let mut state = game();
        assert!(state.apply_flag(0, SCENARIO_FLAG_MANSION2, 0));
        state.room_actions[0] = Some(door_action(door(0x20, 0)));
        state.doors[0] = Some(door(0x20, 0));
        state.interact([-550, 0, 50], 0, true);
        let target = state.transition.expect("transition").target;
        assert_eq!((target.stage, target.room, target.mansion2), (1, 0, true));
        // ... but not a door out of it.
        let to = state.door_destination(target, 0x60).unwrap();
        assert_eq!((to.stage, to.mansion2), (3, false));
        // The flag alone picks the visit: without it a door inside the
        // second visit leads to the first, and the original's stage 6 and 7
        // rows are stages 1 and 2.
        let state = game();
        let inside = state.door_destination(target, 0x05).unwrap();
        assert_eq!((inside.stage, inside.room, inside.mansion2), (1, 5, false));
        let named = state.door_destination(target, 0xE7).unwrap();
        assert_eq!((named.stage, named.room, named.mansion2), (2, 7, false));
        let first = state.door_destination(state.id, 0x41).unwrap();
        assert_eq!((first.stage, first.mansion2), (2, false));
    }

    #[test]
    fn door_probe_flags_select_the_trigger() {
        // 0x41: probed every frame at the player position, no action key.
        let mut state = game();
        let mut auto = door(1, 0);
        auto.sub_type = 0x41;
        state.room_actions[0] = Some(door_action(auto));
        state.doors[0] = Some(auto);
        state.interact([50, 0, 50], 0, false);
        assert!(state.transition.is_some(), "0x41 doors trigger on walk-in");

        // 0xC1: action key, player position (not the reach point).
        let mut state = game();
        let mut pos_key = door(1, 0);
        pos_key.sub_type = 0xC1;
        state.room_actions[0] = Some(door_action(pos_key));
        state.doors[0] = Some(pos_key);
        state.interact([-550, 0, 50], 0, true);
        assert!(
            state.transition.is_none(),
            "the player, not the reach point, must be in the zone"
        );
        state.interact([50, 0, 50], 0, true);
        assert!(state.transition.is_some());

        // 0x00: neither probe fires it.
        let mut state = game();
        let mut dead = door(1, 0);
        dead.sub_type = 0x00;
        state.room_actions[0] = Some(door_action(dead));
        state.doors[0] = Some(dead);
        state.interact([50, 0, 50], 0, true);
        assert!(state.transition.is_none());
    }

    #[test]
    fn out_of_range_door_target_is_ignored() {
        let mut state = game();
        state.room_actions[0] = Some(door_action(door(0xFF, 0)));
        state.doors[0] = Some(door(0xFF, 0));
        state.interact([-550, 0, 50], 0, true);
        assert!(state.transition.is_none());
        assert_eq!(state.message.id, None);
    }

    #[test]
    fn run_room_action_handler_zero_is_inert() {
        let mut state = game();
        state.room_actions[1] = Some(item_action(1, 7, 1, [0, 0, 100, 100]));
        state.room_actions[1].as_mut().unwrap().handler = 0;
        state.interact([-550, 0, 50], 0, true);
        assert!(state.inventory.is_empty());

        assert!(!state.run_room_action(1, 0));
        assert!(!state.run_room_action(9, 4));
    }

    #[test]
    fn give_item_arms_the_viewer_and_awards_on_close() {
        let mut state = game();
        state.apply_flag(7, 23, 0);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(
                op(0x18),
                &operands(&[2, 0, 0, 1, 1, 0x42, 1, 1, 255, 0, 0, 0, 0, 23, 0, 0]),
            );
            assert_eq!(
                host.on_room_action(op(0x2D), &operands(&[2, i64::from(HANDLER_ITEM), 0])),
                StepResult::Finished
            );
        }
        // Armed, not awarded: the viewer owns the award now.
        assert!(state.inventory.is_empty());
        assert_eq!(state.got_item_slot, Some(2));
        assert!(state.flags[5].bit(MSF_MENU_GOT_ITEM));
        assert!(state.flags[5].bit(MSF_MENU_ITEM_VIEW));
        assert!(state.room_actions[2].is_some());
        assert!(state.menu_pending(), "the pending bits gate other probes");
        assert_eq!(
            state.item_view_request(),
            Some(ItemViewRequest {
                slot: 2,
                kind: ItemViewKind::GotItem,
            })
        );

        // Closing the viewer awards the item and consumes the action.
        assert!(state.close_got_item_viewer());
        assert_eq!(
            state.inventory,
            vec![InventoryItem {
                id: 0x42,
                quantity: 1
            }]
        );
        assert_eq!(state.last_picked_item, Some(0x42));
        assert!(state.room_actions[2].is_none_or(|a| a.handler == 0));
        assert!(!state.flags[5].bit(MSF_MENU_GOT_ITEM));
        assert!(!state.flags[5].bit(MSF_MENU_ITEM_VIEW));
        assert_eq!(state.got_item_slot, None);
    }

    /// `item_aot_set` slot 6: water (0x15), quantity 1, room-items flag 5.
    fn water_item_aot(state: &mut GameState) {
        let mut host = ScdGameHost::new(state);
        host.on_item(
            op(0x18),
            &operands(&[6, 0, 0, 1, 1, 0x15, 1, 5, 255, 0, 0, 0, 0, 0x41, 0, 0]),
        );
    }

    /// `give_item(slot, 4, 0)`, then the viewer opens and closes: whether the
    /// viewer opened and whether it awarded.
    fn give_and_close(state: &mut GameState, slot: u8) -> (bool, bool) {
        {
            let mut host = ScdGameHost::new(state);
            host.on_room_action(
                op(0x2D),
                &operands(&[i64::from(slot), i64::from(HANDLER_ITEM), 0]),
            );
        }
        let opened = state
            .item_view_request()
            .is_some_and(|r| r.kind == ItemViewKind::GotItem);
        let awarded = state.close_got_item_viewer();
        (opened, awarded)
    }

    #[test]
    fn give_item_awards_again_from_a_slot_an_earlier_award_disarmed() {
        // Room 409's taps: one `item_aot_set` at init, then a `give_item` of
        // the same AOT on every fill. `room_event_take_item` reads the
        // entry's item record (+8) without testing the handler byte.
        let mut state = game();
        water_item_aot(&mut state);
        for fill in 1..=3u8 {
            assert_eq!(give_and_close(&mut state, 6), (true, true), "fill {fill}");
            assert_eq!(state.inventory.len(), usize::from(fill));
            assert!(state.inventory.iter().all(|i| i.id == 0x15));
            assert!(!state.flags[5].bit(MSF_MENU_GOT_ITEM));
            let action = state.room_actions[6].expect("the entry stays");
            assert_eq!(action.handler, 0, "each award disarms it again");
        }
    }

    #[test]
    fn give_item_awards_from_an_item_record_an_aot_reset_kept() {
        // `aot_reset` rewrites the entry's bytes 0..7 and keeps the record
        // pointer, so the original's award still reads the item from it.
        let mut state = game();
        water_item_aot(&mut state);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_room_action(
                op(0x12),
                &operands(&[6, i64::from(HANDLER_MESSAGE), 0x81, 3, 0, 0, 0]),
            );
        }
        assert_eq!(state.room_actions[6].unwrap().kind, RoomActionKind::Message);
        assert_eq!(give_and_close(&mut state, 6), (true, true));
        assert_eq!(state.inventory[0].id, 0x15);
    }

    #[test]
    fn give_item_on_an_entry_without_an_item_record_awards_nothing() {
        // An `aot_set` entry's record is its own operands, not an item: the
        // viewer stays shut and nothing is added.
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_room_action(
                op(0x0D),
                &operands(&[
                    2,
                    100,
                    200,
                    300,
                    400,
                    i64::from(HANDLER_MESSAGE),
                    0x81,
                    7,
                    8,
                    9,
                ]),
            );
        }
        assert_eq!(give_and_close(&mut state, 2), (false, false));
        assert!(state.inventory.is_empty());
    }

    #[test]
    fn aot_on_arms_the_viewer_for_an_item_action() {
        let mut state = game();
        state.room_actions[3] = Some(item_action(3, 0x42, 1, [0, 0, 1, 1]));
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_room_action(op(0x24), &operands(&[3, i64::from(HANDLER_ITEM), 0])),
                StepResult::Continue
            );
        }
        assert!(state.flags[5].bit(MSF_MENU_ITEM_VIEW));
        assert_eq!(state.message_item_slot, Some(3));
        assert!(
            state.room_actions[3].is_some_and(|a| a.handler != 0),
            "the probe does not take it"
        );
        assert!(
            state.take_message_item(),
            "the award path still consumes it"
        );
        assert_eq!(state.last_picked_item, Some(0x42));
        assert!(state.room_actions[3].is_none_or(|a| a.handler == 0));
    }

    #[test]
    fn test_and_remove_item_opcodes() {
        let mut state = game();
        state.add_item(7, 2);
        state.record_used_item(7);
        state.state_bytes[usize::from(STATE_BYTE_PICKED_ITEM)] = 9;
        state.equipped = Some(5);

        let mut host = ScdGameHost::new(&mut state);
        assert_eq!(
            host.on_flow(op(0x10), &operands(&[7])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x10), &operands(&[8])),
            StepResult::Finished
        );
        assert_eq!(
            host.on_flow(op(0x11), &operands(&[9])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x11), &operands(&[7])),
            StepResult::Finished
        );
        // `testitem 0`/`testpickup 0` are true before any use/pick, because
        // the conditions compare against the raw byte rather than an Option.
        assert_eq!(
            host.on_flow(op(0x10), &operands(&[0])),
            StepResult::Finished
        );
        assert_eq!(
            host.on_flow(op(0x11), &operands(&[0])),
            StepResult::Finished
        );
        let mut fresh = game();
        let mut fresh_host = ScdGameHost::new(&mut fresh);
        assert_eq!(
            fresh_host.on_flow(op(0x10), &operands(&[0])),
            StepResult::Continue
        );
        assert_eq!(
            fresh_host.on_flow(op(0x11), &operands(&[0])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x1A), &operands(&[7])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x1A), &operands(&[8])),
            StepResult::Finished
        );
        assert_eq!(
            host.on_flow(op(0x1D), &operands(&[5])),
            StepResult::Continue
        );
        // `item_remove` (0x2C) clears the WHOLE slot, not one unit.
        assert_eq!(
            host.on_item(op(0x2C), &operands(&[7])),
            StepResult::Continue
        );
        assert!(!host.state().has_item(7));
        assert_eq!(host.state().item_count(7), 0);
        assert_eq!(
            host.on_item(op(0x2C), &operands(&[7])),
            StepResult::Finished
        );
    }

    #[test]
    fn item_remove_clears_the_whole_slot_and_compacts() {
        let mut state = game();
        state.add_item(0x0B, 5);
        state.add_item(0x41, 1);
        state.add_item(0x44, 1);
        state.select_item(Some(0x44));
        state.set_equipped(Some(0x0B));

        assert!(state.item_remove(0x0B));
        assert_eq!(
            state.inventory,
            vec![
                InventoryItem {
                    id: 0x41,
                    quantity: 1,
                },
                InventoryItem {
                    id: 0x44,
                    quantity: 1,
                },
            ],
            "the slot is removed and the rest compacts"
        );
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_TOTAL_HELD)], 2);
        assert_eq!(
            state.state_bytes[usize::from(STATE_BYTE_SELECTED_ITEM)],
            0x44
        );
        assert_eq!(
            state.equipped,
            Some(0x41),
            "the original remaps the equipped slot index, so the next item becomes equipped"
        );
        assert!(!state.item_remove(0x0B), "an absent item reports false");

        // The original's slot scan ignores quantity, so the zero-quantity
        // starting knife is cleared too.
        state.inventory.push(InventoryItem { id: 1, quantity: 0 });
        assert!(state.item_remove(1));
        assert!(state.inventory.iter().all(|stack| stack.id != 1));

        // The one-unit consume stays for the use/combine paths.
        state.add_item(0x0B, 2);
        assert!(state.remove_item(0x0B));
        assert_eq!(state.item_count(0x0B), 1);
        assert!(state.remove_item(0x0B));
        assert!(!state.has_item(0x0B));
    }

    #[test]
    fn unequipping_keeps_the_last_weapon_bank_loaded() {
        let mut state = game();
        assert_eq!(state.player_banks().weapon, 2, "the boot loads the Beretta");
        state.set_equipped(Some(10));
        assert_eq!(state.player_banks().weapon, 10);
        // `menu_update_equipped_weapon` clears the weapon id without
        // `LoadSoundBank`, so the launcher's sounds stay loaded.
        state.set_equipped(None);
        assert_eq!(state.equipped_weapon_id, 0);
        assert_eq!(state.player_banks().weapon, 10);
        state.set_equipped(Some(2));
        assert_eq!(state.player_banks().weapon, 2);
    }

    #[test]
    fn item_remove_keeps_an_equipped_copy_in_another_slot() {
        let mut state = game();
        // A spilled stack can leave two stacks of the same item; the equipped
        // marker only clears when the removal takes the last copy.
        state.inventory.push(InventoryItem {
            id: 0x0B,
            quantity: 5,
        });
        state.inventory.push(InventoryItem {
            id: 0x0B,
            quantity: 3,
        });
        state.rebuild_slots();
        state.set_equipped(Some(0x0B));
        assert!(state.item_remove(0x0B));
        assert_eq!(state.item_count(0x0B), 3);
        assert_eq!(state.equipped, Some(0x0B), "another stack still holds it");
    }

    #[test]
    fn task_kill_queues_the_event_slot() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_room_action(op(0x44), &operands(&[3])),
                StepResult::Continue
            );
        }
        assert_eq!(state.pending_event_requests, vec![EventRequest::Kill(3)]);
        assert!(
            !state.placeholders.contains_key(&0x44),
            "0x44 must not record a placeholder"
        );
    }

    #[test]
    fn item_record_transfer_moves_quantities_both_ways() {
        let mut state = item_game("1000", 1);
        let mut values = item_values(0x20, 0, 0, [1, 2, 3]);
        values[6] = 3;
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&values));
            let record = host.state().room_actions[0].unwrap();
            assert_eq!(record.item_id(), 0x20);
            assert_eq!(record.item_quantity(), 3);

            // mode 0: the record's quantity goes to BioCard 0x20C.
            assert_eq!(
                host.on_item(op(0x4C), &operands(&[0, 0, 0x0C])),
                StepResult::Continue
            );
            assert_eq!(host.state().state_bytes[0x0C], 3);

            // mode 1: the state byte goes back into the record.
            host.state_mut().state_bytes[0x0C] = 7;
            assert_eq!(
                host.on_item(op(0x4C), &operands(&[1, 0, 0x0C])),
                StepResult::Continue
            );
            assert_eq!(host.state().room_actions[0].unwrap().item_quantity(), 7);

            // mode 2: the held quantity lands in both.
            host.state_mut().add_item(0x20, 5);
            assert_eq!(
                host.on_item(op(0x4C), &operands(&[2, 0, 0x0C])),
                StepResult::Continue
            );
            assert_eq!(host.state().state_bytes[0x0C], 5);
            assert_eq!(host.state().room_actions[0].unwrap().item_quantity(), 5);

            // The second carried quantity is a separate byte.
            assert_eq!(
                host.on_item(op(0x4C), &operands(&[0, 0, 0x0D])),
                StepResult::Continue
            );
            assert_eq!(host.state().state_bytes[0x0D], 5);
        }

        // A missing action or an out-of-range field is a quiet no-op.
        let mut state = game();
        assert_eq!(
            state.transfer_item_record(&operands(&[1, 3, 0x0C])),
            StepResult::Continue
        );
        assert_eq!(
            state.transfer_item_record(&operands(&[0, 3, 0xFF])),
            StepResult::Continue
        );

        // mode 2 with the item not held leaves both sides alone.
        let mut state = item_game("1000", 1);
        {
            let mut host = ScdGameHost::new(&mut state);
            host.on_item(op(0x18), &operands(&values));
        }
        state.state_bytes[0x0C] = 9;
        assert_eq!(
            state.transfer_item_record(&operands(&[2, 0, 0x0C])),
            StepResult::Continue
        );
        assert_eq!(state.state_bytes[0x0C], 9);
        assert_eq!(state.room_actions[0].unwrap().item_quantity(), 3);
    }

    #[test]
    fn ck_item_count_groups_and_compare_modes() {
        let mut state = game();
        // One stack per grouped id: 2, 3, 4, 5, 6, 7, 8, 9.
        for (item, quantity) in [
            (2u8, 4u8),
            (3, 5),
            (4, 6),
            (5, 7),
            (6, 8),
            (7, 9),
            (8, 1),
            (9, 2),
        ] {
            state.add_item(item, quantity);
        }

        let mut host = ScdGameHost::new(&mut state);
        // Group 0x0B is item 2 alone (total 4): all six modes.
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0B, 0, 4])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0B, 0, 5])),
            StepResult::Finished
        );
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0B, 1, 3])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0B, 2, 4])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0B, 3, 5])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0B, 4, 4])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0B, 5, 3])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0B, 5, 4])),
            StepResult::Finished
        );
        // An unknown mode is false.
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0B, 6, 4])),
            StepResult::Finished
        );

        // The remaining groups sum their own ids.
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0C, 0, 5])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0D, 0, 13])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0F, 0, 8])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x10, 0, 12])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x11, 0, 12])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x12, 0, 12])),
            StepResult::Continue
        );
        // 0x0E selects no family, and an unheld group reports false even when
        // the compare would hold.
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0E, 0, 0])),
            StepResult::Finished
        );
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0E, 4, 100])),
            StepResult::Finished
        );
        // An exact item id is not a family selector: item 2 held, search 2.
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[2, 0, 4])),
            StepResult::Finished
        );

        // The any-family (0x0A) total is the LAST stack's quantity, not the
        // sum, exactly like the original's overwrite-instead-of-add loop.
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0A, 0, 2])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0A, 0, 42])),
            StepResult::Finished
        );

        let mut empty = game();
        let mut host = ScdGameHost::new(&mut empty);
        assert_eq!(
            host.on_flow(op(0x22), &operands(&[0x0A, 0, 0])),
            StepResult::Finished
        );
    }

    #[test]
    fn enter_room_preserves_inventory_and_flags() {
        let mut state = game();
        state.add_item(3, 2);
        state.apply_flag(0, 1, 0);
        state.room_actions[0] = Some(item_action(0, 3, 1, [0, 0, 1, 1]));
        state.doors[0] = Some(door(1, 0));
        state.message.id = Some(4);
        state.camera.current_cut = 2;

        let next = RoomId {
            stage: 2,
            room: 3,
            player_flag: 1,
            mansion2: false,
        };
        state.enter_room(next, &RoomState::default());

        assert_eq!(state.id, next);
        assert_eq!(state.state_bytes[0], 2);
        assert_eq!(state.state_bytes[1], 3);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_ROOM_CAMERA)], 0);
        assert_eq!(state.inventory[0].quantity, 2);
        assert!(state.flags[0].bit(1));
        assert!(state.room_actions.iter().all(Option::is_none));
        assert!(state.doors.iter().all(Option::is_none));
        assert_eq!(state.message.id, None);
        assert_eq!(state.camera.current_cut, 0);
    }

    /// `g_EnemiesList` is a static array: a room load only tears the live
    /// status bits down, so a slot respawned in the destination inherits the
    /// scratch the outgoing room left behind (the original's `cmd_enemy_set`
    /// never clears it).
    #[test]
    fn enter_room_keeps_the_enemy_slots_scratch() {
        let mut state = game();
        state.entities[1].id = 0x24;
        state.entities[1].action_ticks_counter = 1;
        state.entities[1].move_speed_current = 93;
        state.entities[1].status_flags = 1;
        state.clear_room_entities();

        state.enter_room(
            RoomId {
                stage: 1,
                room: 5,
                player_flag: 0,
                mansion2: false,
            },
            &RoomState::default(),
        );

        assert_eq!(state.entities[1].action_ticks_counter, 1);
        assert_eq!(state.entities[1].move_speed_current, 93);
        assert_eq!(state.entities[1].status_flags, 0, "the teardown cleared it");
    }

    #[test]
    fn ink_decision_follows_flag_122_only_under_br_ink_flag() {
        assert!(ink_ribbons_needed(true, true, false));
        assert!(!ink_ribbons_needed(true, false, true));
        assert!(ink_ribbons_needed(false, false, true));
        assert!(!ink_ribbons_needed(false, true, false));
    }

    #[test]
    fn yawn_poison_decision() {
        use YawnPoison::*;
        // Flag clear: always the original.
        for door in [false, true] {
            for seen in [false, true] {
                assert_eq!(yawn_bite_poison(false, door, seen), Original);
            }
        }
        // Door rando: always ordinary.
        assert_eq!(yawn_bite_poison(true, true, true), Ordinary);
        assert_eq!(yawn_bite_poison(true, true, false), Ordinary);
        // No door rando: original only once room 100 is visited.
        assert_eq!(yawn_bite_poison(true, false, false), Ordinary);
        assert_eq!(yawn_bite_poison(true, false, true), Original);
    }

    #[test]
    fn enter_room_raises_the_visited_bit_for_the_stage_group() {
        let mut state = game();
        // Stage 1 is map group 0 (base 0): room 1 -> bit 1.
        let id = RoomId {
            stage: 1,
            room: 1,
            player_flag: 0,
            mansion2: false,
        };
        state.enter_room(id, &RoomState::default());
        assert!(state.room_visited(id));
        assert!(state.flags[usize::from(BANK_ROOM_FLAGS)].bit(1));
        // Stage 3 (group 2, base 63): room 0x10 -> bit 79.
        let id = RoomId {
            stage: 3,
            room: 0x10,
            player_flag: 0,
            mansion2: false,
        };
        state.enter_room(id, &RoomState::default());
        assert!(state.room_visited(id));
        assert!(state.flags[usize::from(BANK_ROOM_FLAGS)].bit(63 + 0x10));
        // Stage 6 wraps to group 0 like the original's `stageId % 5`.
        let id = RoomId {
            stage: 1,
            room: 1,
            player_flag: 0,
            mansion2: true,
        };
        state.enter_room(id, &RoomState::default());
        assert!(state.room_visited(id));
        assert!(state.flags[usize::from(BANK_ROOM_FLAGS)].bit(1));
    }

    #[test]
    fn add_item_merges_stackables_and_forces_ribbons_to_three() {
        let mut state = game();
        state.add_item(0x0B, 10);
        state.add_item(0x0B, 4);
        assert_eq!(
            state.inventory,
            vec![InventoryItem {
                id: 0x0B,
                quantity: 14
            }]
        );
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_TOTAL_HELD)], 1);

        state.add_item(0x2F, 1);
        assert_eq!(state.item_count(0x2F), 3, "ribbons are always taken three");
        state.add_item(0x2F, 2);
        assert_eq!(state.item_count(0x2F), 6);

        state.add_item(1, 1);
        state.add_item(1, 1);
        assert_eq!(state.item_count(1), 2, "non-stackables take new slots");
    }

    #[test]
    fn add_item_caps_a_merge_and_spills_the_remainder() {
        let mut state = game();
        state.add_item(0x0B, 0xFA);
        state.add_item(0x0B, 5);
        assert_eq!(state.inventory[0].quantity, 0xFA);
        assert_eq!(
            state.inventory[1],
            InventoryItem {
                id: 0x0B,
                quantity: 5
            }
        );
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_TOTAL_HELD)], 2);
    }

    #[test]
    fn inventory_capacity_follows_the_character() {
        let chris = GameState::new(RoomId::parse("1000").unwrap(), &RoomState::default());
        assert_eq!(chris.inventory_capacity(), INVENTORY_SLOTS_CHRIS);
        let jill = game();
        assert_eq!(jill.inventory_capacity(), INVENTORY_SLOTS_JILL);
    }

    #[test]
    fn document_flags_live_at_the_file_bit_base() {
        assert_eq!(file_index(0x5E), None);
        assert_eq!(file_index(0x5F), Some(0));
        assert_eq!(file_index(0x6E), Some(15));
        assert_eq!(file_index(0x6F), None);

        let mut state = game();
        for index in 0..FILE_COUNT as u8 {
            assert!(!state.file_collected(index), "bit {index} starts clear");
        }
        state.set_file_collected(0, true);
        state.set_file_collected(15, true);
        assert!(state.file_collected(0));
        assert!(!state.file_collected(1));
        assert!(state.file_collected(15));
        // The bits are the room-flags bank's 0x82 block: 0x82 and 0x91.
        assert!(state.flags[usize::from(BANK_ROOM_FLAGS)].bit(0x82));
        assert!(state.flags[usize::from(BANK_ROOM_FLAGS)].bit(0x91));
        assert!(state.document_collected(0x5F));
        assert!(!state.document_collected(0x60));
        assert!(!state.document_collected(1));

        state.set_file_collected(0, false);
        assert!(!state.file_collected(0));
        assert!(!state.flags[usize::from(BANK_ROOM_FLAGS)].bit(0x82));
    }

    #[test]
    fn a_document_pickup_raises_its_file_flag_but_other_items_do_not() {
        let mut state = game();
        let action = item_action(3, 0x60, 1, [0, 0, 100, 100]);
        state.room_actions[3] = Some(action);
        state.pick_up(3);
        assert!(state.file_collected(1));
        assert_eq!(state.last_picked_item, Some(0x60));

        // A non-document pickup leaves the whole file block clear.
        let action = item_action(4, 0x41, 1, [0, 0, 100, 100]);
        state.room_actions[4] = Some(action);
        state.pick_up(4);
        assert!(state.file_collected(1), "the earlier bit stays");
        for index in 0..FILE_COUNT as u8 {
            if index != 1 {
                assert!(!state.file_collected(index));
            }
        }
    }

    #[test]
    fn item_box_swap_deposits_withdraws_and_clears_equipped() {
        let mut state = game();
        state.add_item(0x41, 1); // spray, not stackable
        state.set_equipped(Some(0x41));

        // Deposit the spray into box slot 5.
        assert!(state.item_box_swap(5, 0));
        assert!(state.inventory.is_empty());
        assert_eq!(
            state.item_box[5],
            InventoryItem {
                id: 0x41,
                quantity: 1
            }
        );
        assert_eq!(state.equipped, None, "the equipped item left the inventory");
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_EQUIPPED)], 0);

        // Withdraw it back into the (now empty) slot.
        assert!(state.item_box_swap(5, 0));
        assert_eq!(state.inventory.len(), 1);
        assert_eq!(state.inventory[0].id, 0x41);
        assert_eq!(state.item_box[5].id, 0);

        // An empty-to-empty swap is a no-op.
        assert!(!state.item_box_swap(6, 5));
    }

    #[test]
    fn item_box_swap_exchanges_raw_slots_verbatim() {
        let mut state = game();
        state.add_item(1, 1); // knife in slot 0
        state.add_item(0x0B, 10); // handgun ammo in slot 1
        state.add_item(0x0C, 20); // a second, different stackable in slot 2
        state.item_box[0] = InventoryItem {
            id: 0x0B,
            quantity: 30,
        };

        // The swap is verbatim: the knife lands in the box and the box ammo
        // lands in the vacated player slot as its own stack, never merging into
        // the ammo stack already held.
        assert!(state.item_box_swap(0, 0));
        assert_eq!(state.item_box[0].id, 1);
        assert_eq!(state.item_box[0].quantity, 1);
        assert_eq!(state.inventory.len(), 3);
        assert_eq!(state.inventory[0].id, 0x0B);
        assert_eq!(state.inventory[0].quantity, 30);
        assert_eq!(state.item_count(0x0B), 40, "10 + 30, no merge");

        // An emptied box slot swaps back verbatim and the player slot clears.
        state.item_box[0] = InventoryItem::default();
        assert!(state.item_box_swap(0, 0));
        assert!(state.item_box[0].id == 0x0B && state.item_box[0].quantity == 30);
        assert_eq!(state.inventory.len(), 2, "the withdrawn 30 left the player");
        assert_eq!(state.item_count(0x0B), 10);
    }

    #[test]
    fn an_item_box_swap_never_touches_a_quantity_cap() {
        let mut state = game();
        state.add_item(0x0B, 0xF0);
        state.item_box[0] = InventoryItem {
            id: 0x0B,
            quantity: 0xF0,
        };

        // The raw exchange keeps the rounds in their own slots; nothing caps.
        assert!(state.item_box_swap(0, 0));
        assert_eq!(state.inventory.len(), 1);
        assert_eq!(state.inventory[0].quantity, 0xF0);
        assert_eq!(state.item_box[0].quantity, 0xF0);
    }

    #[test]
    fn menu_use_applies_heals_cures_and_health_status_mirroring() {
        let mut state = game();
        state.max_health = 96;
        state.entities[0].health = 20;
        assert_eq!(
            state.use_item(0x44),
            UseResult::Used {
                healed: true,
                cured: false
            }
        );
        assert_eq!(state.entities[0].health, 20 + 96 / 3);
        // A spray at full health does nothing but is used up outside
        // authentic mode (the authentic refusal is tested below).
        state.entities[0].health = 96;
        assert_eq!(
            state.use_item(0x41),
            UseResult::Used {
                healed: false,
                cured: false
            }
        );
        assert_eq!(state.entities[0].health, 96);

        // Poison cures clear their bit and reach the BioCard byte.
        state.set_health_status(0x22);
        assert_eq!(
            state.use_item(0x45),
            UseResult::Used {
                healed: false,
                cured: true
            }
        );
        assert_eq!(state.health_status, 0x20);
        assert_eq!(
            state.state_bytes[usize::from(STATE_BYTE_HEALTH_STATUS)],
            0x20
        );

        // The serum clears the 0x20 poison and the scenario-2 marker.
        state.set_health_status(0x22);
        state.apply_flag(1, SCENARIO2_FLAG_YAWN_POISONED, 0);
        assert_eq!(
            state.use_item(0x42),
            UseResult::Used {
                healed: false,
                cured: true
            }
        );
        assert_eq!(state.health_status, 0x02);
        assert!(!state.flag_test(1, SCENARIO2_FLAG_YAWN_POISONED, false));

        // setb on the health-status byte mirrors into the field too.
        state.set_byte(STATE_BYTE_HEALTH_STATUS, 0x10);
        assert_eq!(state.health_status, 0x10);
    }

    /// The heal items the menu takes at full health outside authentic mode:
    /// every item whose definition restores health.
    const FULL_HEALTH_ITEMS: [u8; 8] = [0x41, 0x44, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x4B];

    #[test]
    fn full_health_items_are_used_up_without_effect_outside_authentic_mode() {
        let mut state = game();
        state.max_health = 96;
        state.entities[0].health = 96;
        state.set_health_status(0);
        for item in FULL_HEALTH_ITEMS {
            assert_eq!(
                state.use_item(item),
                UseResult::Used {
                    healed: false,
                    cured: false
                },
                "item {item:#04x} at full health"
            );
        }
        assert_eq!(state.entities[0].health, 96);

        // A blue herb is used up while the player is not poisoned, at any health.
        state.entities[0].health = 20;
        assert_eq!(
            state.use_item(items::ITEM_BLUE_HERB),
            UseResult::Used {
                healed: false,
                cured: false
            }
        );
        assert_eq!(state.entities[0].health, 20);

        // Poisoned, the blue herb still refuses the 0x20 poison it cannot cure.
        state.set_health_status(0x20);
        assert_eq!(state.use_item(items::ITEM_BLUE_HERB), UseResult::Unusable);
        state.set_health_status(0x02);
        assert_eq!(
            state.use_item(items::ITEM_BLUE_HERB),
            UseResult::Used {
                healed: false,
                cured: true
            }
        );

        // The fast `0x40` drain is not herb poison, so the herb is used up
        // without curing anything and the status byte is unchanged.
        state.set_health_status(0x40);
        assert_eq!(
            state.use_item(items::ITEM_BLUE_HERB),
            UseResult::Used {
                healed: false,
                cured: false
            }
        );
        assert_eq!(state.health_status, 0x40);

        // The blue-herb mixes at full health are used up without curing the 0x20
        // poison, which only the serum clears. With the 0x02 poison they cure it.
        state.entities[0].health = 96;
        state.set_health_status(0x20);
        for item in [
            items::ITEM_GREEN_BLUE_HERB,
            items::ITEM_GREEN_RED_BLUE_HERB,
            items::ITEM_GREEN_GREEN_BLUE_HERB,
        ] {
            assert_eq!(
                state.use_item(item),
                UseResult::Used {
                    healed: false,
                    cured: false
                },
                "item {item:#04x} poisoned with 0x20 at full health"
            );
            assert_eq!(state.health_status, 0x20);
        }
        state.set_health_status(0x02);
        assert_eq!(
            state.use_item(items::ITEM_GREEN_RED_BLUE_HERB),
            UseResult::Used {
                healed: false,
                cured: true
            }
        );
        assert_eq!(state.health_status, 0);
    }

    #[test]
    fn authentic_mode_refuses_full_health_items_and_an_unpoisoned_blue_herb() {
        let mut state = game();
        state.max_health = 96;
        state.entities[0].health = 96;
        state.set_health_status(0);
        state.player_options.authentic = true;
        for item in FULL_HEALTH_ITEMS {
            assert_eq!(
                state.use_item(item),
                UseResult::Unusable,
                "item {item:#04x} at full health"
            );
        }
        assert_eq!(state.use_item(items::ITEM_BLUE_HERB), UseResult::Unusable);

        // Below full health the heals still apply in authentic mode.
        state.entities[0].health = 20;
        assert_eq!(
            state.use_item(items::ITEM_GREEN_HERB),
            UseResult::Used {
                healed: true,
                cured: false
            }
        );
        assert_eq!(state.entities[0].health, 20 + 96 / 3);

        // A cure still applies in authentic mode. The blue herb and the blue
        // mixes clear the 0x02 poison, and none of them clears the 0x20 poison.
        for item in [
            items::ITEM_BLUE_HERB,
            items::ITEM_GREEN_BLUE_HERB,
            items::ITEM_GREEN_RED_BLUE_HERB,
            items::ITEM_GREEN_GREEN_BLUE_HERB,
        ] {
            state.entities[0].health = 96;
            state.set_health_status(0x02);
            assert_eq!(
                state.use_item(item),
                UseResult::Used {
                    healed: false,
                    cured: true
                },
                "item {item:#04x} cures the 0x02 poison in authentic mode"
            );
            assert_eq!(state.health_status, 0);
            state.set_health_status(0x20);
            assert_eq!(
                state.use_item(item),
                UseResult::Unusable,
                "item {item:#04x} refuses the 0x20 poison in authentic mode"
            );
            assert_eq!(state.health_status, 0x20);
        }
    }

    #[test]
    fn the_serum_and_red_herb_stay_refused_at_full_health() {
        let mut state = game();
        state.max_health = 96;
        state.entities[0].health = 96;
        state.set_health_status(0);
        // Neither is in the full-health list, and with no poison set the serum
        // has nothing to cure.
        for item in [0x42, 0x43] {
            assert_eq!(
                state.use_item(item),
                UseResult::Unusable,
                "item {item:#04x}"
            );
        }
    }

    /// The debug menu's player choice changes RE 1's maximums (Chris 140,
    /// Jill 96, Rebecca 88) and clamps the health to them. An RE 2 player's
    /// maximum is `Player_set`'s, so in an RE 2 room the choice leaves both.
    #[test]
    fn a_player_choice_keeps_an_re2_players_life() {
        let mut state = GameState::new(RoomId::parse("100").unwrap(), &RoomState::default());
        state.is_re2_room = true;
        state.max_health = RE2_MAX_HEALTH;
        state.entities[0].health = 180;
        for character in [1, 3, 0] {
            state.apply_player_choice(PlayerChoice {
                character,
                costume: 0,
            });
            assert_eq!(state.max_health, RE2_MAX_HEALTH, "choice {character}");
            assert_eq!(state.entities[0].health, 180, "choice {character}");
        }

        // RE 1's rules as they were.
        let mut state = GameState::new(RoomId::parse("100").unwrap(), &RoomState::default());
        state.entities[0].health = 140;
        state.apply_player_choice(PlayerChoice {
            character: 1,
            costume: 0,
        });
        assert_eq!((state.max_health, state.entities[0].health), (96, 96));
        state.apply_player_choice(PlayerChoice {
            character: 3,
            costume: 0,
        });
        assert_eq!((state.max_health, state.entities[0].health), (88, 88));
    }

    #[test]
    fn a_new_state_derives_its_maximum_and_a_heal_changes_health() {
        let chris_id = RoomId::parse("100").unwrap();
        let jill_id = RoomId {
            player_flag: 1,
            ..chris_id
        };
        let mut chris = GameState::new(chris_id, &RoomState::default());
        assert_eq!(chris.max_health, 140);
        let mut jill = GameState::new(jill_id, &RoomState::default());
        assert_eq!(jill.max_health, 96);
        assert_eq!(character_max_health(0), 140);
        assert_eq!(character_max_health(1), 96);

        // The derived maximum makes a heal actually raise the health: a green
        // herb restores one third of 96 from 20.
        jill.entities[0].health = 20;
        assert_eq!(
            jill.use_item(0x44),
            UseResult::Used {
                healed: true,
                cured: false
            }
        );
        assert_eq!(jill.entities[0].health, 20 + 32);

        chris.entities[0].health = 20;
        assert_eq!(
            chris.use_item(0x44),
            UseResult::Used {
                healed: true,
                cured: false
            }
        );
        assert_eq!(chris.entities[0].health, 20 + 140 / 3);
    }

    #[test]
    fn the_serum_counts_as_used_with_only_the_secondary_poison_flag() {
        // The original's 0x10 cure nibble marks the item used whenever either
        // poison flag is up; with only 0x02 set nothing is cleared but the
        // serum is still consumed (blue EKG flush).
        let mut state = game();
        state.entities[0].health = state.max_health;
        state.set_health_status(0x02);
        assert_eq!(
            state.use_item(0x42),
            UseResult::Used {
                healed: false,
                cured: true
            }
        );
        assert_eq!(state.health_status, 0x02, "the 0x02 bit is left alone");

        // The 0x02 cure nibble does not count when only the 0x20 bit is set.
        state.set_health_status(0x20);
        assert_eq!(state.use_item(0x45), UseResult::Unusable);

        // No poison at all: unusable.
        state.set_health_status(0);
        assert_eq!(state.use_item(0x42), UseResult::Unusable);
    }

    #[test]
    fn mark_examined_raises_the_lookup_class_bit() {
        // Item 0x33 (the sword key) has name class 3.
        let mut state = game();
        assert!(!crate::message::examined_bit(&state.examined_flags(), 3));
        state.mark_examined(0x33);
        assert!(crate::message::examined_bit(&state.examined_flags(), 3));
        assert_eq!(state.examined_flags(), [0, 0, 0, 0x10]);

        // Real-name items (name class 0x80) are never tracked.
        state.mark_examined(0x44);
        assert!(!crate::message::examined_bit(&state.examined_flags(), 4));
        assert_eq!(state.examined_flags(), [0, 0, 0, 0x10]);
    }

    #[test]
    fn menu_use_flags_gate_keys_and_the_red_book() {
        let mut state = game();
        assert_eq!(state.use_item(0x33), UseResult::Unusable);
        assert_eq!(state.use_item(0x3E), UseResult::Unusable);
        assert!(!state.item_use_flag(0x33));

        state.set_item_use_flag(0x33, true);
        assert!(state.item_use_flag(0x33));
        assert_eq!(
            state.use_item(0x33),
            UseResult::Used {
                healed: false,
                cured: false
            }
        );

        // Only the red book passes the flag check; the other books do not.
        state.set_item_use_flag(0x3E, true);
        assert_eq!(
            state.use_item(0x3E),
            UseResult::Used {
                healed: false,
                cured: false
            }
        );
        assert_eq!(state.use_item(0x40), UseResult::Unusable);
        assert_eq!(state.use_item(1), UseResult::Unusable, "weapons never use");
    }

    #[test]
    fn loading_other_rounds_keeps_the_equipped_launcher_equipped() {
        // The empty flame-loaded launcher takes explosive rounds and turns
        // into the explosive-loaded item in the same slot: the equipped
        // marker (a slot index in the original) follows it.
        let mut state = game();
        state.add_item(0x09, 0);
        state.add_item(0x10, 6);
        state.set_equipped(Some(0x09));
        assert!(matches!(
            state.combine_slots(0, 1),
            CombineResult::Applied { .. }
        ));
        assert_eq!(state.inventory[0].id, 0x07);
        assert_eq!(state.equipped, Some(0x07));
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_EQUIPPED)], 0x07);
    }

    #[test]
    fn combine_effects_transfer_ammo_and_merge_quantities() {
        // Effect 1: the gun takes the clip's rounds up to its maximum.
        let mut state = game();
        state.add_item(0x02, 1);
        state.add_item(0x0B, 30);
        assert!(matches!(
            state.combine_slots(0, 1),
            CombineResult::Applied { .. }
        ));
        assert_eq!(state.inventory[0].quantity, 15);
        assert_eq!(state.inventory[1].quantity, 16);

        // Effect 2: the clip's table takes the gun's rounds instead.
        let mut state = game();
        state.add_item(0x0B, 20);
        state.add_item(0x02, 7);
        assert!(matches!(
            state.combine_slots(0, 1),
            CombineResult::Applied { .. }
        ));
        assert_eq!(state.inventory[0].id, 0x0B);
        // The target (Beretta) fills to its maximum, 20 + 7 - 15 stay.
        assert_eq!(state.inventory[0].quantity, 20 + 7 - 15);
        assert_eq!(state.inventory[1].quantity, 15);

        // Effect 6 fills the cursor weapon from the target ammo, but refuses
        // when the weapon already holds rounds.
        let mut state = game();
        state.add_item(0x07, 1); // loaded weapon
        state.add_item(0x11, 5); // its ammo
        assert_eq!(state.combine_slots(0, 1), CombineResult::NoRecipe);
        assert_eq!(state.inventory[0].id, 0x07);
        assert_eq!(state.inventory[0].quantity, 1, "the loaded rounds stay");
        assert_eq!(state.inventory[1].quantity, 5, "the ammo stays");

        // Empty cursor: the same recipe transfers the target's rounds.
        state.inventory[0].quantity = 0;
        assert!(matches!(
            state.combine_slots(0, 1),
            CombineResult::Applied { .. }
        ));
        assert_eq!(state.inventory[0].quantity, 5);

        // Effect 7 fills the target weapon from the cursor ammo, but refuses
        // when the weapon already holds rounds (the reverse pair).
        let mut state = game();
        state.add_item(0x10, 4); // ammo
        state.add_item(0x08, 2); // loaded weapon
        assert_eq!(state.combine_slots(0, 1), CombineResult::NoRecipe);
        assert_eq!(state.inventory[0].quantity, 4, "the ammo stays");

        // Empty target: the recipe transfers the cursor's rounds into it.
        state.inventory[1].quantity = 0;
        assert!(matches!(
            state.combine_slots(0, 1),
            CombineResult::Applied { .. }
        ));
        let weapon = state
            .inventory
            .iter()
            .find(|slot| slot.id == 0x07)
            .expect("the target weapon stays");
        assert_eq!(weapon.quantity, 4);
        assert!(!state.inventory.iter().any(|slot| slot.id == 0x10));

        // The chemical flag effect, in the drug storehouse (409).
        let mut state = game();
        state.id = RoomId::parse("409").unwrap();
        assert!(state.is_drug_store());
        state.add_item(0x15, 1);
        state.add_item(0x18, 1);
        assert_eq!(
            state.combine_slots(0, 1),
            CombineResult::Applied {
                herb: false,
                chemical: true
            }
        );
        assert!(state.flag_test(0, SCENARIO_FLAG_CHEMICAL_COMBINE, false));

        // Outside the drug store the same recipe is refused untouched, in
        // room 309 too (the caves' stage digit is the guardhouse's 0-based
        // stage, which the check used to compare against).
        for room in [None, Some("309")] {
            let mut state = game();
            if let Some(room) = room {
                state.id = RoomId::parse(room).unwrap();
            }
            assert!(!state.is_drug_store());
            state.add_item(0x15, 1);
            state.add_item(0x18, 1);
            assert_eq!(state.combine_slots(0, 1), CombineResult::NeedsDrugStore);
            assert_eq!(state.inventory[0].id, 0x15);
            assert_eq!(state.inventory[1].id, 0x18);
        }

        // Water onto UMB No.2 makes NP-003 there, leaving an empty bottle.
        let mut state = game();
        state.id = RoomId::parse("409").unwrap();
        state.add_item(0x14, 1);
        state.add_item(0x15, 1);
        assert!(matches!(
            state.combine_slots(0, 1),
            CombineResult::Applied { .. }
        ));
        assert_eq!((state.inventory[0].id, state.inventory[1].id), (0x13, 0x1A));
    }

    #[test]
    fn item_writers_update_their_state_bytes_and_conditions() {
        let mut state = game();
        state.select_item(Some(0x42));
        state.record_used_item(0x42);
        state.set_equipped(Some(0x42));
        assert_eq!(state.selected_item, Some(0x42));
        assert_eq!(state.last_used_item, Some(0x42));
        assert_eq!(state.equipped, Some(0x42));
        assert_eq!(
            state.state_bytes[usize::from(STATE_BYTE_SELECTED_ITEM)],
            0x42
        );
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_USED_ITEM)], 0x42);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_EQUIPPED)], 0x42);
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_flow(op(0x10), &operands(&[0x42])),
                StepResult::Continue
            );
            assert_eq!(
                host.on_flow(op(0x1D), &operands(&[0x42])),
                StepResult::Continue
            );
        }

        state.select_item(None);
        state.set_equipped(None);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_SELECTED_ITEM)], 0);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_EQUIPPED)], 0);
        assert_eq!(state.selected_item, None);
        assert_eq!(state.equipped, None);
    }

    #[test]
    fn pickup_writes_the_picked_item_and_total_state_bytes() {
        let mut state = game();
        let mut action = item_action(0, 0x42, 2, [0, 0, 100, 100]);
        action.room_items_flag = 7;
        state.room_actions[0] = Some(action);
        state.apply_flag(7, 7, 0);
        state.interact([-550, 0, 50], 0, true);
        assert!(state.take_message_item(), "the armed prompt awards");
        assert_eq!(state.last_picked_item, Some(0x42));
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_PICKED_ITEM)], 0x42);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_TOTAL_HELD)], 1);
        assert!(
            !state.room_item_present(7),
            "the pickup clears the room-items bit"
        );
    }

    #[test]
    fn cutnext_and_cutcurr_mirror_the_camera_bytes() {
        let mut state = game();
        {
            let mut host = ScdGameHost::new(&mut state);
            assert_eq!(
                host.on_camera(op(0x09), &operands(&[3])),
                StepResult::Continue
            );
            assert_eq!(
                host.state().state_bytes[usize::from(STATE_BYTE_ROOM_CAMERA)],
                3
            );
            assert_eq!(host.state().state_bytes[usize::from(STATE_BYTE_CUT)], 0);
            assert_eq!(
                host.on_camera(op(0x0A), &operands(&[])),
                StepResult::Continue
            );
            assert_eq!(
                host.state().state_bytes[usize::from(STATE_BYTE_ROOM_CAMERA)],
                0
            );
        }
    }

    #[test]
    #[ignore = "requires a real RE1 installation via ARKLAY_RE1_ROOT"]
    fn room_1001_init_registers_its_room_actions() {
        let Ok(root) = std::env::var("ARKLAY_RE1_ROOT") else {
            return;
        };
        let path = std::path::Path::new(&root).join("JPN/STAGE1/ROOM1001.RDT");
        let data = std::fs::read(&path).expect("read ROOM1001.RDT");
        let id = RoomId::parse("1001").unwrap();
        let room = crate::rdt::parse(&data, id).unwrap();
        let scripts = crate::scd::reader::parse(&data).unwrap();

        let mut state = GameState::new(id, &room);
        // The new-game room-items bank ("still here") registers the item
        // edges; Jill's ink ribbons on keep ROOM1001's ink ribbon, which she
        // otherwise skips.
        state.flags[7]
            .bytes_mut()
            .copy_from_slice(&crate::engine::NEW_GAME_ROOM_ITEMS);
        state.player_options.jill_ink_ribbons = true;
        {
            let mut command_vm = crate::scd::vm::CommandVm::new(&scripts);
            let mut host = ScdGameHost::new(&mut state);
            command_vm.run_init(&mut host);
        }

        let occupied: Vec<u8> = (0..ROOM_ACTION_SLOTS)
            .filter(|&slot| state.room_actions[slot].is_some())
            .map(|slot| slot as u8)
            .collect();
        assert_eq!(occupied, vec![0, 1, 2, 3, 4, 5, 7]);
        let kinds: Vec<RoomActionKind> = occupied
            .iter()
            .map(|&slot| state.room_actions[usize::from(slot)].unwrap().kind)
            .collect();
        assert_eq!(
            kinds,
            vec![
                RoomActionKind::Door,
                RoomActionKind::Item,
                RoomActionKind::ItemBox,
                RoomActionKind::Item,
                RoomActionKind::Item,
                RoomActionKind::Event,
                RoomActionKind::Typewriter,
            ]
        );

        let stored = state.doors[0].expect("door slot 0");
        assert_eq!(stored.zone, [2700, 500, 1700, 1800]);
        assert_eq!(stored.next_room, 1);
        assert_eq!(stored.next_pos, [8700, 0, 7900]);
        assert_eq!(stored.next_angle, 1024);
        assert_eq!(stored.lock, 0);
        assert_eq!(stored.key, 0);

        let ribbon = state.room_actions[1].unwrap();
        assert_eq!(ribbon.item_id(), 0x2F);
        assert_eq!(ribbon.item_quantity(), 3);
        let serum = state.room_actions[3].unwrap();
        assert_eq!(serum.item_id(), 0x42);
        assert_eq!(serum.item_quantity(), 1);
        assert_eq!(serum.item_model(), 1);
    }

    #[test]
    #[ignore = "requires a real RE1 installation via ARKLAY_RE1_ROOT"]
    fn room_1001_events_run_and_dir_set_moves_the_player() {
        let Ok(root) = std::env::var("ARKLAY_RE1_ROOT") else {
            return;
        };
        let path = std::path::Path::new(&root).join("JPN/STAGE1/ROOM1001.RDT");
        let data = std::fs::read(&path).expect("read ROOM1001.RDT");
        let id = RoomId::parse("1001").unwrap();
        let room = crate::rdt::parse(&data, id).unwrap();
        let scripts = crate::scd::reader::parse(&data).unwrap();

        let mut state = GameState::new(id, &room);
        let mut command_vm = crate::scd::vm::CommandVm::new(&scripts);
        let mut event_vm = EventVm::new(&scripts);
        {
            let mut host = ScdGameHost::new(&mut state);
            command_vm.run_init(&mut host);
        }
        // A fresh state has the flags that gate `evt_exec` clear, so start
        // event_00 directly in a free slot.
        event_vm.start(9, 0);
        for _ in 0..30 {
            {
                let mut host = ScdGameHost::new(&mut state);
                command_vm.run_main(&mut host);
            }
            for request in std::mem::take(&mut state.pending_event_requests) {
                event_vm.apply(request);
            }
            {
                let mut host = ScdGameHost::new(&mut state);
                event_vm.step(&mut host);
            }
            state.advance_frame();
        }

        let entity = state.entities[0];
        assert_eq!(entity.pos, [6800, 0, 9000], "dir_set position applied");
        assert_eq!(entity.angle, 2048);
        assert_eq!(entity.flags & 0x40, 0x40, "act_flag_op ran");
        assert_eq!(entity.health, 96, "tw_set_sel ran");
    }

    #[test]
    fn typewriter_prompts_follow_the_ribbon_and_playthrough_rules() {
        // Chris without a ribbon: refused with the no-ribbon message.
        let mut chris = GameState::new(RoomId::parse("1000").unwrap(), &RoomState::default());
        assert!(!chris.check_typewriter());
        assert_eq!(chris.message.id, Some(MESSAGE_TYPEWRITER_NO_RIBBON));
        assert_eq!(chris.typewriter, TypewriterFlow::Idle);

        // Chris with a ribbon: the ribbon prompt, and a confirmed save says
        // the write must consume one.
        let mut chris = GameState::new(RoomId::parse("1000").unwrap(), &RoomState::default());
        chris.add_item(items::ITEM_INK_RIBBONS, 1);
        assert!(chris.check_typewriter());
        assert_eq!(chris.message.id, Some(MESSAGE_TYPEWRITER_RIBBON_PROMPT));
        assert_eq!(
            chris.typewriter,
            TypewriterFlow::Prompt { ink_ribbon: true }
        );
        // The answer only lands once the window dismissed.
        assert_eq!(chris.take_typewriter_confirm(), None);
        chris.message = MessageWindow::default();
        chris.message.set_menu_choice_id(0x00);
        assert_eq!(chris.take_typewriter_confirm(), Some(true));
        assert_eq!(chris.typewriter, TypewriterFlow::Idle);

        // Jill's first playthrough saves without a ribbon and gets the
        // progress prompt.
        let mut jill = GameState::new(RoomId::parse("1001").unwrap(), &RoomState::default());
        assert!(jill.check_typewriter());
        assert_eq!(jill.message.id, Some(MESSAGE_TYPEWRITER_SAVE_PROMPT));
        assert_eq!(
            jill.typewriter,
            TypewriterFlow::Prompt { ink_ribbon: false }
        );
        jill.message = MessageWindow::default();
        jill.message.set_menu_choice_id(0x00);
        assert_eq!(jill.take_typewriter_confirm(), Some(false));

        // A decline clears the flow without a save.
        let mut jill = GameState::new(RoomId::parse("1001").unwrap(), &RoomState::default());
        assert!(jill.check_typewriter());
        jill.message = MessageWindow::default();
        jill.message.set_menu_choice_id(0x01);
        assert_eq!(jill.take_typewriter_confirm(), None);
        assert_eq!(jill.typewriter, TypewriterFlow::Idle);

        // A second playthrough keeps the rule.
        let mut jill = GameState::new(RoomId::parse("1001").unwrap(), &RoomState::default());
        jill.apply_flag(0, SCENARIO_FLAG_SECOND_PLAYTHROUGH, 0);
        assert!(jill.check_typewriter());
        assert_eq!(jill.message.id, Some(MESSAGE_TYPEWRITER_SAVE_PROMPT));
    }

    #[test]
    fn the_ink_ribbon_options_swap_the_rule() {
        // Jill with ink ribbons on needs one like Chris, and spends it.
        let mut jill = GameState::new(RoomId::parse("1001").unwrap(), &RoomState::default());
        jill.player_options.jill_ink_ribbons = true;
        assert!(!jill.check_typewriter());
        assert_eq!(jill.message.id, Some(MESSAGE_TYPEWRITER_NO_RIBBON));
        let mut jill = GameState::new(RoomId::parse("1001").unwrap(), &RoomState::default());
        jill.player_options.jill_ink_ribbons = true;
        jill.add_item(items::ITEM_INK_RIBBONS, 1);
        assert!(jill.check_typewriter());
        assert_eq!(jill.message.id, Some(MESSAGE_TYPEWRITER_RIBBON_PROMPT));
        assert_eq!(jill.typewriter, TypewriterFlow::Prompt { ink_ribbon: true });

        // Chris with ink ribbons off saves like the Japanese Jill: without
        // one, and keeping one he holds.
        let mut chris = GameState::new(RoomId::parse("1000").unwrap(), &RoomState::default());
        chris.player_options.no_chris_ink_ribbons = true;
        chris.add_item(items::ITEM_INK_RIBBONS, 1);
        assert!(chris.check_typewriter());
        assert_eq!(chris.message.id, Some(MESSAGE_TYPEWRITER_SAVE_PROMPT));
        assert_eq!(
            chris.typewriter,
            TypewriterFlow::Prompt { ink_ribbon: false }
        );

        // So does a second playthrough.
        let mut chris = GameState::new(RoomId::parse("1000").unwrap(), &RoomState::default());
        chris.player_options.no_chris_ink_ribbons = true;
        chris.apply_flag(0, SCENARIO_FLAG_SECOND_PLAYTHROUGH, 0);
        assert!(chris.check_typewriter());
        assert_eq!(chris.message.id, Some(MESSAGE_TYPEWRITER_SAVE_PROMPT));
    }

    #[test]
    fn consuming_a_ribbon_records_the_use_and_compacts_the_inventory() {
        let mut state = game();
        state.add_item(items::ITEM_INK_RIBBONS, 1);
        assert_eq!(state.item_count(items::ITEM_INK_RIBBONS), 3);
        state.consume_ink_ribbon();
        assert_eq!(state.item_count(items::ITEM_INK_RIBBONS), 2);
        assert_eq!(state.last_used_item, Some(items::ITEM_INK_RIBBONS));
        state.consume_ink_ribbon();
        state.consume_ink_ribbon();
        assert!(!state.has_item(items::ITEM_INK_RIBBONS));
        assert!(state.inventory.is_empty());
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_TOTAL_HELD)], 0);
    }

    #[test]
    fn the_save_counter_clamps_at_ninety_nine() {
        let mut state = game();
        state.state_bytes[usize::from(STATE_BYTE_SAVES)] = 98;
        state.increment_saves();
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_SAVES)], 99);
        state.increment_saves();
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_SAVES)], 99);
    }

    #[test]
    fn the_play_timer_advances_once_per_gameplay_frame() {
        let mut state = game();
        assert_eq!(state.play_timer(), 0, "a fresh state starts at zero");
        for _ in 0..120 {
            state.advance_frame();
        }
        assert_eq!(state.play_timer(), 120, "one tick per 30 Hz frame");
        assert_eq!(
            state.state_bytes[usize::from(STATE_BYTE_PLAY_TIMER)..][..4],
            [120, 0, 0, 0],
            "the timer lives in the little-endian state image"
        );

        // The timer saturates instead of wrapping past its 32-bit maximum.
        state.set_play_timer(u32::MAX);
        state.advance_frame();
        assert_eq!(state.play_timer(), u32::MAX);
    }

    // ------------------------------------------------------------------
    // Pushables, climbables and the item-box lid.
    // ------------------------------------------------------------------

    fn object_record(pos: [i32; 3], extents: [i16; 3]) -> crate::objects::ObjectRecord {
        crate::objects::ObjectRecord {
            flag: crate::objects::OBJECT_FLAG_ACTIVE,
            pos,
            committed: [pos[0] as i16, pos[1] as i16, pos[2] as i16],
            half_extents: extents,
            radius: 100,
            ..crate::objects::ObjectRecord::default()
        }
    }

    fn pushed_game(records: Vec<crate::objects::ObjectRecord>) -> GameState {
        let mut state = game();
        state.objects.records = records;
        state.objects.built = state.objects.records.len() as u8;
        state
    }

    fn push_player() -> PlayerState {
        let mut player =
            crate::player::spawn(RoomId::parse("1000").unwrap(), &RoomState::default());
        player.pos = [0, 0, 0];
        player.angle = 0;
        player.input.up = true;
        player
    }

    #[test]
    fn the_push_probe_counts_nine_frames_then_raises_the_bit() {
        let room = RoomState::default();
        let mut state = pushed_game(vec![object_record([500, 0, 0], [100, 100, 100])]);
        let mut player = push_player();

        for tick in 1..=8 {
            state.tick_objects(&room, &mut player);
            assert_eq!(
                state.objects.records[0].push_counter, tick,
                "counter at tick {tick}"
            );
            assert!(!state.object_push);
        }
        state.tick_objects(&room, &mut player);
        assert!(
            state.object_push,
            "the push bit is raised on the ninth frame"
        );
        assert_eq!(state.objects.records[0].push_counter, 8);
        assert!(state.flags[5].bit(MSF_OBJECT_PUSH));
        // The player-facing snap and the resolve out of the object.
        assert_eq!(player.angle, 0, "(0 + 0x200) & 0xC00 = 0");
        assert_eq!(player.pos[0], -22, "resolved to objX - extX");

        // Releasing forward clears the counter and the bit.
        player.input.up = false;
        state.tick_objects(&room, &mut player);
        assert_eq!(state.objects.records[0].push_counter, 0);
        assert!(!state.object_push);
        assert!(!state.flags[5].bit(MSF_OBJECT_PUSH));
    }

    #[test]
    fn the_floor_probe_parks_the_counter_and_vetoes_the_push() {
        let mut room = RoomState::default();
        room.collision.quadrants[0].push(crate::state::CollisionRect {
            x_max: 3000,
            z_max: 3000,
            x_min: 500,
            z_min: 0,
            kind: 1,
            flags: 0x300,
        });
        // The object's first probe endpoint sits inside the wall.
        let mut record = object_record([500, 0, 0], [100, 100, 100]);
        record.probe = [[0, 0], [0, 0]];
        record.radius = 100;
        let mut state = pushed_game(vec![record]);
        let mut player = push_player();

        for _ in 0..9 {
            state.tick_objects(&room, &mut player);
        }
        assert!(!state.object_push, "a blocked object cannot start a push");
        assert_eq!(state.objects.records[0].push_counter, 10);
        assert_eq!(state.objects.records[0].pos, [500, 0, 0]);

        // A record with the skip bit ignores the wall.
        state.objects.records[0].flag |= crate::objects::OBJECT_FLAG_SKIP_FLOOR_PROBE;
        state.objects.records[0].push_counter = 0;
        for _ in 0..9 {
            state.tick_objects(&room, &mut player);
        }
        assert!(state.object_push);
    }

    #[test]
    fn the_floor_probe_skips_soft_and_stair_volumes_and_pushes_endpoints() {
        let state = game();
        let mut room = RoomState::default();
        room.collision.quadrants[0].push(crate::state::CollisionRect {
            x_max: 3000,
            z_max: 3000,
            x_min: 0,
            z_min: 0,
            kind: 5,
            flags: 0x300,
        });

        // The shape-5 stair/corridor volume over the endpoint vetoes nothing.
        let mut record = object_record([500, 0, 0], [100, 100, 100]);
        record.probe = [[0, 0], [0, 0]];
        record.radius = 100;
        assert!(!state.object_floor_probe(&room, &mut record));
        assert_eq!(record.pos, [500, 0, 0]);

        // Nor does a shape-4 soft zone.
        room.collision.quadrants[0][0].kind = 4;
        let mut record = object_record([500, 0, 0], [100, 100, 100]);
        record.probe = [[0, 0], [0, 0]];
        record.radius = 100;
        assert!(!state.object_floor_probe(&room, &mut record));
        assert_eq!(record.pos, [500, 0, 0]);

        // A push-only shape-1 record (no 0x300 flag bits) displaces the
        // endpoint and the object but still reports clear.
        room.collision.quadrants[0][0] = crate::state::CollisionRect {
            x_max: 3000,
            z_max: 3000,
            x_min: 500,
            z_min: 0,
            kind: 1,
            flags: 0,
        };
        let mut record = object_record([500, 0, 0], [100, 100, 100]);
        record.probe = [[0, 0], [0, 0]];
        record.radius = 100;
        assert!(!state.object_floor_probe(&room, &mut record));
        assert_eq!(record.pos, [500, 0, -118], "the endpoint push displaced it");
        assert_ne!(
            record.flag & crate::objects::OBJECT_FLAG_PUSH_Z,
            0,
            "the Z push set the object's push-axis bit"
        );

        // With the blocking flag bits the same record vetoes the push.
        room.collision.quadrants[0][0].flags = 0x300;
        let mut record = object_record([500, 0, 0], [100, 100, 100]);
        record.probe = [[0, 0], [0, 0]];
        record.radius = 100;
        assert!(state.object_floor_probe(&room, &mut record));
    }

    #[test]
    fn a_second_object_in_the_way_vetoes_the_push() {
        let room = RoomState::default();
        let other = object_record([560, 0, 0], [100, 100, 100]);
        let mut state = pushed_game(vec![object_record([500, 0, 0], [100, 100, 100]), other]);
        let mut player = push_player();
        for _ in 0..9 {
            state.tick_objects(&room, &mut player);
        }
        assert_eq!(state.objects.records[0].push_counter, 10);
        assert_eq!(
            state.objects.records[0].pos,
            [500, 0, 0],
            "the push honoured the veto"
        );
        // The original raises the bit for the frame the push start began on,
        // then the parked counter (11) drops it again.
        state.tick_objects(&room, &mut player);
        assert!(!state.object_push, "the parked counter ended the push");
    }

    #[test]
    fn the_object_probe_runs_the_mask_four_actions() {
        let room = RoomState::default();
        let mut state = pushed_game(vec![object_record([2000, 0, 0], [100, 100, 100])]);
        // A message action with only flag bit 2 set, over the player's reach.
        state.room_actions[0] = Some(RoomAction {
            slot: 0,
            kind: RoomActionKind::Message,
            zone: [400, 0, 200, 200],
            sce: HANDLER_MESSAGE,
            handler: HANDLER_MESSAGE,
            flags: 0x04,
            params: [2, 0, 7, 0, 0, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        let mut player = push_player();
        player.pos = [0, 0, 0];
        player.angle = 0;
        state.tick_objects(&room, &mut player);
        let fired = state.last_interaction;
        assert_eq!(
            fired.map(|interaction| interaction.kind),
            Some(RoomActionKind::Message),
            "the object-side pass fires mask-4 entries"
        );

        // The player's own pass (mask 1) must not fire the mask-4 entry.
        let mut state = pushed_game(vec![object_record([2000, 0, 0], [100, 100, 100])]);
        state.room_actions = [None; ROOM_ACTION_SLOTS];
        state.room_actions[0] = Some(RoomAction {
            slot: 0,
            kind: RoomActionKind::Message,
            zone: [400, 0, 200, 200],
            sce: HANDLER_MESSAGE,
            handler: HANDLER_MESSAGE,
            flags: 0x04,
            params: [2, 0, 7, 0, 0, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        let player = push_player();
        state.interact(player.pos, player.angle, false);
        assert!(state.last_interaction.is_none(), "mask 1 ignores bit 2");

        // The mask-4 pass clears the object record's own zone bit, never the
        // player's.
        let room = RoomState::default();
        let mut state = pushed_game(vec![object_record([0, 0, 0], [1, 1, 1])]);
        state.entities[0].zone_flags = 0x20;
        state.objects.records[0].zone_flags = 0x20;
        let mut player = push_player();
        player.pos = [0, 0, 0];
        state.tick_objects(&room, &mut player);
        assert_eq!(
            state.entities[0].zone_flags & 0x20,
            0x20,
            "the object-side pass cleared the player's zone bit"
        );
        assert_eq!(
            state.objects.records[0].zone_flags & 0x20,
            0,
            "the object's own zone bit must clear"
        );
    }

    #[test]
    fn a_push_beyond_nine_frames_moves_the_object_once_the_animation_runs() {
        // The player walks into the object; with the push behaviour running
        // the probe's displacement is kept and the object slides.
        let room = RoomState::default();
        let mut state = pushed_game(vec![object_record([500, 0, 0], [100, 100, 100])]);
        let mut player = push_player();
        for _ in 0..9 {
            state.tick_objects(&room, &mut player);
        }
        assert!(state.object_push);
        player.locked = crate::player::LockedAction::Push;
        player.object_push = true;
        for _ in 0..5 {
            player.pos[0] += 40;
            state.tick_objects(&room, &mut player);
        }
        assert!(
            state.objects.records[0].pos[0] > 500,
            "the shelf slid to {}",
            state.objects.records[0].pos[0]
        );
        assert_eq!(
            state.objects.records[0].committed[0] as i32,
            state.objects.records[0].pos[0]
        );
    }

    #[test]
    fn the_object_pass_mirrors_the_resolved_player_onto_entity_zero() {
        // The object pass resolves the live player entity in the original; the
        // port must mirror the corrected `player` back onto entity 0 or the
        // next frame's `sync_player` puts the player back inside the object.
        let room = RoomState::default();
        let mut state = pushed_game(vec![object_record([500, 0, 0], [100, 100, 100])]);
        let mut player = push_player();
        for _ in 0..9 {
            state.tick_objects(&room, &mut player);
        }
        assert!(state.object_push);
        player.locked = crate::player::LockedAction::Push;
        player.object_push = true;

        for tick in 0..40 {
            player.pos[0] += 40;
            state.tick_objects(&room, &mut player);
            assert_eq!(
                state.entities[0].pos, player.pos,
                "entity 0 must hold the resolved player (tick {tick})"
            );
            assert!(
                player.pos[0] <= state.objects.records[0].pos[0],
                "the player crossed the object centre (tick {tick}): {:?} vs {:?}",
                player.pos,
                state.objects.records[0].pos
            );
        }
    }

    #[test]
    fn the_climb_scan_latches_a_vault_and_the_second_press_flips_the_side() {
        let room = RoomState::default();
        let mut record = object_record([400, 0, 0], [100, 100, 100]);
        record.flag |= crate::objects::OBJECT_FLAG_CLIMBABLE;
        record.rotation[1] = 0x800;
        let mut state = pushed_game(vec![record]);
        let mut player = push_player();
        player.input.action_pressed = true;

        state.player_action_press(&mut player);
        state.tick_objects(&room, &mut player);
        assert!(player.vault_bit);
        assert_eq!(player.locked, crate::player::LockedAction::Vault);
        assert_eq!(player.attack_direction, -1);
        assert!(state.flags[5].bit(MSF_DOOR_TRANSITION));

        // A second press after the climb finished (the warp cleared `locked`
        // but the transition bit stays latched on the approach side) verifies
        // the facing: settling onto the object's yaw flips the vault to the
        // return side and restarts the sequence. The original's frame-0
        // dispatch only runs while the sequence is not (animFrameId back to
        // 0), so the press is ignored mid-climb.
        player.locked = crate::player::LockedAction::None;
        player.angle = 0x800;
        player.input.action_pressed = true;
        state.player_action_press(&mut player);
        state.tick_objects(&room, &mut player);
        assert!(player.vault_bit);
        assert!(player.vault_return);
        assert_eq!(player.action_state, 0, "the sequence restarts");
        assert_eq!(state.entities[0].zone_flags & 0x10, 0x10);
        assert!(
            state.flags[5].bit(MSF_DOOR_TRANSITION),
            "the transition bit is re-raised"
        );
    }

    #[test]
    fn the_item_box_lid_ramps_settles_and_resets() {
        let mut state = pushed_game(vec![object_record([0, 0, 0], [10, 10, 10])]);
        state.room_actions[0] = Some(RoomAction {
            slot: 0,
            kind: RoomActionKind::ItemBox,
            zone: [0, 0, 0, 0],
            sce: HANDLER_ITEMBOX,
            handler: HANDLER_ITEMBOX,
            flags: 0x01,
            params: [HANDLER_ITEMBOX, 0x01, 0, 0, 0, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        // params word 1 (entry +4) is the lid slot: bytes 4/5.
        state.room_actions[0].as_mut().unwrap().params[4] = 0;

        assert!(state.open_itembox(0));
        assert_eq!(state.itembox.state, 1);
        assert_eq!(
            state.message_flags,
            MESSAGE_FLAGS_INITIAL & !0x0045,
            "arming the lid clears the three bits"
        );
        assert!(
            !state.open_itembox(0),
            "the box cannot re-arm while opening"
        );

        let mut minimum = 0;
        let mut settled = None;
        for tick in 0..80 {
            state.check_itembox_state();
            minimum = minimum.min(state.objects.records[0].rotation[2]);
            if state.take_itembox_open() {
                settled = Some(tick);
                break;
            }
        }
        assert!(minimum < -199, "the lid only reached {minimum}");
        assert_eq!(settled, Some(40), "the lid settles on the 41st call");
        assert_eq!(
            state.objects.records[0].rotation[2], -441,
            "the lid stays open at the settle"
        );
        assert!(state.flags[5].bit(MSF_MENU_MODE_ITEMBOX));
        assert_eq!(
            state.message_flags, 0xFFFF,
            "the settle restores the whole ready word"
        );

        // The UI closes: state 4 restores the angle and drops the flag.
        state.reset_itembox();
        assert_eq!(state.itembox.state, 4);
        state.check_itembox_state();
        assert_eq!(state.objects.records[0].rotation[2], 0);
        assert_eq!(state.itembox.state, 0);
        assert!(!state.flags[5].bit(MSF_MENU_MODE_ITEMBOX));
    }

    #[test]
    fn the_item_box_gate_refuses_while_a_message_is_up() {
        let mut state = pushed_game(vec![]);
        state.show_message(1, 0);
        assert!(!state.open_itembox(0));
        state.message.active = false;
        state.room_actions[0] = Some(RoomAction {
            slot: 0,
            kind: RoomActionKind::ItemBox,
            zone: [0, 0, 0, 0],
            sce: HANDLER_ITEMBOX,
            handler: HANDLER_ITEMBOX,
            flags: 0x01,
            params: [0; 8],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        assert!(state.open_itembox(0));
    }

    #[test]
    fn the_item_box_gate_refuses_while_the_player_is_attacked() {
        let mut state = pushed_game(vec![]);
        state.room_actions[0] = Some(RoomAction {
            slot: 0,
            kind: RoomActionKind::ItemBox,
            zone: [0, 0, 0, 0],
            sce: HANDLER_ITEMBOX,
            handler: HANDLER_ITEMBOX,
            flags: 0x01,
            params: [0; 8],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });

        // `open_itembox` (0x0041b990) requires isBeingAttackedFlag == 0, so
        // both the grab/bite value and the scripted-pose high bit refuse to
        // arm the lid. The check is at arm time: a lid already opening still
        // settles and opens if the player is attacked during its animation.
        for flag in [1, 0x80] {
            state.entities[0].is_being_attacked = flag;
            assert!(
                !state.open_itembox(0),
                "the box armed with is_being_attacked={flag:#04x}"
            );
            assert_eq!(state.itembox.state, 0);
        }

        state.entities[0].is_being_attacked = 0;
        assert!(
            state.open_itembox(0),
            "the box arms once the player is clear"
        );
    }

    #[test]
    fn model_op_variant_zero_is_gated_off_for_objects() {
        let mut state = pushed_game(vec![object_record([0, 0, 0], [1, 1, 1])]);
        // The object selector rebases to a value with bit 7 set, which the
        // texture queue can never hold, so no object is tinted.
        state.model_tint(&operands(&[0, 0x00, 0x01, 0x01, 0xFF, 0xFF, 0xFF]));
        state.model_tint(&operands(&[0, 0x00, 0, 0, 0x05, 0xFB, 0xFF]));
        state.model_tint(&operands(&[1, 0x00, 0, 0, 1, 2, 3]));
        assert_eq!(state.objects.records[0].tint, [0; 3]);
        assert_eq!(state.objects.records[0].light_scale, 0);
        assert_eq!(state.objects.records[0].shade(), [255, 255, 255]);
    }

    #[test]
    fn scene_setup_stores_the_mirror_and_writes_the_flag_bits() {
        let mut state = game();
        // Plane Z = 5700, span 4100..10000, enabled: room 1120's command.
        state.scene_setup(&operands(&[0x01, 4100, 10000, 5700]));
        assert_eq!(state.mirror.extent_min, 4100);
        assert_eq!(state.mirror.extent_max, 10000);
        assert_eq!(state.mirror.plane, 5700);
        assert!(state.mirror_enabled());
        assert!(!state.mirror_axis_x());

        // Plane X stored disabled; a later plain set enables it.
        state.scene_setup(&operands(&[0x02, 4000, 6300, 12500]));
        assert!(!state.mirror_enabled(), "mode 0 leaves the pass disabled");
        assert!(state.mirror_axis_x());
        assert!(state.flags[5].apply(MSF_MIRROR_ENABLE, 0));
        assert!(state.mirror_enabled());
    }

    #[test]
    fn objs_hide_tints_the_player_dark_red() {
        let mut state = game();
        assert_eq!(state.player_tint, [255, 255, 255]);
        state.player_joint_tint();
        assert_eq!(state.player_tint, [0x30, 0, 0]);
    }

    // ------------------------------------------------------------------
    // M16 slice 7: searches and conditions.
    // ------------------------------------------------------------------

    #[test]
    fn item_searches_count_zero_quantity_stacks() {
        let mut state = game();
        // The starting-knife shape: id present, quantity 0.
        state.add_item(1, 0);
        assert!(state.has_item(1), "the slot counts as held");
        assert_eq!(state.item_count(1), 0);

        let mut host = ScdGameHost::new(&mut state);
        assert_eq!(
            host.on_flow(op(0x1A), &operands(&[1])),
            StepResult::Continue
        );
        assert_eq!(
            host.on_flow(op(0x1A), &operands(&[2])),
            StepResult::Finished
        );
        // `item_remove` clears the whole zero-quantity slot; the one-unit
        // `remove_item` path never can.
        assert!(!host.state_mut().remove_item(1));
        assert!(host.state_mut().has_item(1));
        assert_eq!(
            host.on_item(op(0x2C), &operands(&[1])),
            StepResult::Continue
        );
        assert!(!host.state().has_item(1));
    }

    #[test]
    fn ck_bits_applies_the_invert_byte() {
        let mut state = game();
        state.state_words[usize::from(STATE_WORD_DPAD_HELD)] = 0x0001;
        let mut host = ScdGameHost::new(&mut state);
        // Mask set and held.
        assert_eq!(
            host.on_flow(op(0x38), &operands(&[0, 1])),
            StepResult::Continue
        );
        // Mask clear.
        assert_eq!(
            host.on_flow(op(0x38), &operands(&[0, 2])),
            StepResult::Finished
        );
        // Invert flips both.
        assert_eq!(
            host.on_flow(op(0x38), &operands(&[1, 1])),
            StepResult::Finished
        );
        assert_eq!(
            host.on_flow(op(0x38), &operands(&[1, 2])),
            StepResult::Continue
        );
    }

    #[test]
    fn ck_tween_wraps_the_direction_range() {
        let mut state = game();
        state.entities[0].angle = 0x0F00;
        let mut host = ScdGameHost::new(&mut state);
        // The range 0x0E00..=0x0100 wraps through zero and contains 0x0F00.
        assert_eq!(
            host.on_flow(op(0x3F), &operands(&[0, 0x0E00, 0x0100])),
            StepResult::Continue
        );
        // 0x0500 lies outside the wrapped range.
        host.state_mut().entities[0].angle = 0x0500;
        assert_eq!(
            host.on_flow(op(0x3F), &operands(&[0, 0x0E00, 0x0100])),
            StepResult::Finished
        );
        // A non-wrapping range still works.
        host.state_mut().entities[0].angle = 0x0800;
        assert_eq!(
            host.on_flow(op(0x3F), &operands(&[0, 0x0400, 0x0C00])),
            StepResult::Continue
        );
    }

    #[test]
    fn setb_cmpb_setw_cmpw_alias_the_flag_banks() {
        let mut state = game();
        // Shipped index 57 lands in scenarioFlags2[5].
        state.set_byte(57, 0x80);
        assert_eq!(state.flags[1].bytes()[5], 0x80);
        assert!(state.compare_byte(57, 0, 0x80));
        // Shipped index 82 lands in scenarioFlags2[30].
        state.set_byte(82, 0x01);
        assert_eq!(state.flags[1].bytes()[30], 0x01);
        assert!(state.compare_byte(82, 1, 0));
        // Word 24 is scenarioFlags2's ninth word (bytes 16/17).
        state.set_word(24, 0x1234);
        assert_eq!(state.flags[1].bytes()[16], 0x34);
        assert_eq!(state.flags[1].bytes()[17], 0x12);
        assert!(state.compare_word(24, 0, 0x1234));
        // Word 32 is g_LocksFlags' first word.
        state.set_word(32, 0x0002);
        assert_eq!(state.flags[2].bytes()[0], 0x02);
        assert_eq!(state.flags[2].bytes()[1], 0x00);
        // A state-block index still hits the block directly.
        state.set_byte(STATE_BYTE_ROOM_CAMERA, 3);
        assert_eq!(state.camera.current_cut, 3);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_ROOM_CAMERA)], 3);
    }

    /// A state with the four [`GameState::room_state_reset`] fields seeded and
    /// the first system-flag word armed so its survival is observable.
    fn seeded_room_state() -> GameState {
        let mut state = game();
        state.state_bytes[usize::from(STATE_BYTE_PICKED_ITEM)] = 9;
        state.state_bytes[usize::from(STATE_BYTE_PICKED_AOT)] = 3;
        state.state_bytes[usize::from(STATE_BYTE_USED_ITEM)] = 8;
        state.state_bytes[usize::from(STATE_BYTE_FWD_ACTION)] = 7;
        state.flags[usize::from(BANK_SYSTEM)].bytes_mut()[4] = 0xAA;
        state.flags[usize::from(BANK_SYSTEM)].bytes_mut()[0] = 0x55;
        state
    }

    /// The shared assertions for the per-frame reset and the room load.
    fn assert_room_state_cleared(state: &GameState) {
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_PICKED_ITEM)], 0);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_PICKED_AOT)], 0);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_USED_ITEM)], 0);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_FWD_ACTION)], 0);
        assert_eq!(
            state.flags[usize::from(BANK_SYSTEM)].bytes()[4],
            0,
            "g_SysFlags[1] is cleared by the room reset"
        );
    }

    #[test]
    fn enter_room_resets_the_room_state_fields() {
        // The four clears are [`GameState::room_state_reset`], shared with the
        // per-frame reset; assert the method directly and then through a load.
        let mut state = seeded_room_state();
        state.room_state_reset();
        assert_room_state_cleared(&state);
        assert_eq!(
            state.flags[usize::from(BANK_SYSTEM)].bytes()[0],
            0x55,
            "the first system word survives a frame (room_state_reset only clears [1])"
        );

        let mut state = seeded_room_state();
        state.state_words[1] = 5;
        state.special_light_masks = [1, 2, 3];
        state.rand_state = 0x1234_5678;
        state.got_item_slot = Some(4);
        state.event_item_used = true;

        state.enter_room(RoomId::parse("1010").unwrap(), &RoomState::default());

        assert_room_state_cleared(&state);
        assert_eq!(
            state.flags[usize::from(BANK_SYSTEM)].bytes()[0..4],
            [0; 4],
            "the first system word (FG_ROOM 0-31) does not survive a door"
        );
        assert_eq!(state.state_words[1], 0xFFFF, "the light parks at -1");
        assert_eq!(state.state_words[2], 0);
        assert_eq!(state.special_light_masks, [0; 3]);
        assert_eq!(
            state.rand_state, 0x1234_5678,
            "the random stream is process-global and survives a room load"
        );
        assert_eq!(state.got_item_slot, None);
        assert!(!state.event_item_used);
    }

    #[test]
    fn probe_masks_split_the_player_and_object_passes() {
        let mut state = game();
        // A bit-2-only item zone: mask 1 never sees it, mask 4 does.
        let mut action = item_action(1, 0x41, 1, [0, 0, 1000, 1000]);
        action.flags = 0x04;
        state.room_actions[1] = Some(action);

        state.probe_actions([0, 0, 0], 0, 1, [0, 0, 0], false);
        assert!(state.inventory.is_empty(), "the player pass skips bit 2");

        state.probe_actions([0, 0, 0], 0, 4, [0, 0, 50], false);
        assert!(
            state.flags[5].bit(MSF_MENU_ITEM_VIEW),
            "the object pass dispatches bit 2"
        );
        assert!(state.inventory.is_empty(), "the viewer owns the award now");
        assert!(state.pick_up(1), "the award path still consumes it");
        assert!(state.has_item(0x41));
        assert!(state.room_actions[1].is_none_or(|a| a.handler == 0));
    }

    #[test]
    fn an_object_in_a_water_area_leaves_the_players_water_alone() {
        let mut state = game();
        state.is_re2_room = true;
        // Room 302's water area, shrunk to a box round the origin. Its level
        // is the first two params, 76 and 255, which is -180.
        state.room_actions[2] = Some(RoomAction {
            slot: 2,
            kind: RoomActionKind::Other,
            zone: [-1000, -1000, 2000, 2000],
            sce: crate::scd2::host::SCE_WATER,
            handler: 1,
            flags: 0x4F,
            params: [76, 255, 0, 0, 0, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        // An object stands in the water and the player is out of it. The object
        // pass hits the area at the object's position, but `Sce_Water` sets
        // its caller's level, so the player's stays.
        state.objects = crate::objects::ObjectTable::new(1);
        let object = state.objects.record_mut(0).unwrap();
        object.be_flg = 1;
        object.pos = [0, 0, 0];
        state.sce_at_check(AreaCaller::Object(0), OBJECT_AREA_MASK, false);
        assert_eq!(state.objects.record(0).unwrap().at_sce_no, 2);
        assert_eq!(state.re2.player.water, 0);

        // The player's own pass sets it while the player is inside the box.
        let player = AreaCaller::Player {
            pos: [0, 0, 0],
            angle: 0,
        };
        state.sce_at_check(player, PLAYER_AREA_MASK, false);
        assert_eq!(state.state_bytes[usize::from(STATE_BYTE_ENT_ACTION)], 3);
        assert_eq!(state.re2.player.water, -180);
    }

    /// `St_get_item` (`0x4FD6F0`) kills the twinkle whose row is the taken
    /// area's own size (its action byte's bits 5 and 6, 0 being 1), on its
    /// object's matrix: with two item areas of different sizes on one object,
    /// the object's byte (`+0x145`) holds the last one's, and taking the
    /// first must kill its own twinkle, not the row the other gave (#921).
    #[test]
    fn an_item_take_kills_the_twinkle_of_its_own_areas_size() {
        let mut state = game();
        state.is_re2_room = true;
        state.objects.records = vec![
            crate::objects::ObjectRecord {
                flag: 1,
                be_flg: 0x11,
                // Colour 1 (row 15), as a later area on the object left it.
                item_flags: 0xA0,
                ..Default::default()
            };
            4
        ];
        // The taken area's colour is 2: row 23.
        let action = RoomAction {
            slot: 8,
            kind: RoomActionKind::Other,
            zone: [-100, -100, 200, 200],
            sce: crate::scd2::host::SCE_AUTO,
            handler: 1,
            flags: 0x31,
            params: [0x14, 15, 25, 3, 0xC0, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        };
        state.room_actions[8] = Some(action);
        state.re2.effects.test_enter_room_with(5, 23);
        let on_3 = state
            .re2
            .effects
            .call_on_object(5, 23, 0x2800, 3, [0; 3])
            .unwrap();
        let on_2 = state
            .re2
            .effects
            .call_on_object(5, 23, 0x2800, 2, [0; 3])
            .unwrap();
        // What `Sce_kirakira_set` started by the object's own byte.
        let other_row = state
            .re2
            .effects
            .call_on_object(5, 15, 0x2800, 3, [0; 3])
            .unwrap();
        state.take_re2_item(action, None);
        assert!(!state.re2.effects.test_live(on_3), "its own row's goes");
        assert!(state.re2.effects.test_live(on_2), "another object's stays");
        assert!(
            state.re2.effects.test_live(other_row),
            "another row's stays"
        );
        assert_eq!(state.objects.record(3).unwrap().be_flg, 0);

        // No colour bits is colour 1, and an area with no twinkle kills none.
        for (flags, dies) in [(0x80, true), (0x20, false)] {
            let mut state = game();
            state.is_re2_room = true;
            state.re2.effects.test_enter_room_with(5, 15);
            let twinkle = state
                .re2
                .effects
                .call_on_object(5, 15, 0x2800, 3, [0; 3])
                .unwrap();
            let action = RoomAction {
                params: [0x14, 15, 25, 3, flags, 0, 0, 0],
                ..action
            };
            state.take_re2_item(action, None);
            assert_eq!(!state.re2.effects.test_live(twinkle), dies, "{flags:#x}");
        }
    }

    /// `Sce_Water` sets a script character's `Water` from the enemies'
    /// pass, as room 405's area 4 does Leon's on his walk through the water
    /// while Ada is the player (`Snd_se_walk` then splashes).
    #[test]
    fn a_script_character_in_a_water_area_takes_its_level() {
        let mut state = game();
        state.is_re2_room = true;
        state.room_actions[4] = Some(RoomAction {
            slot: 4,
            kind: RoomActionKind::Other,
            zone: [-1000, -1000, 2000, 2000],
            sce: crate::scd2::host::SCE_WATER,
            handler: 1,
            flags: 0x4F,
            params: [240, 251, 0, 0, 0, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        let body = crate::player::spawn(crate::state::RoomId::default(), &RoomState::default());
        let leon = crate::scd2::host::Character {
            id: 0x47,
            model: 0x47,
            em_set: (0, 0, crate::scd2::host::NO_ENEMY_FLAG),
            arms: crate::scd2::host::Arms::default(),
            be_flg: 1,
            work: crate::player2::Work::default(),
            body,
            kind: 0,
            kage: None,
            l_spl: 0,
            dir_spl: 0,
            start: (0, 0),
            sound_type: 0,
            distance: 0,
            area: crate::scd2::host::NO_AREA,
            with_room: false,
            held_bank: None,
            partner: None,
            zombie: None,
        };
        state.re2.characters.0 = vec![Some(Box::new(leon))];
        state.sce_at_check(AreaCaller::Character(0), ENEMY_AREA_MASK, false);
        let leon = state.re2.characters.0[0].as_ref().unwrap();
        assert_eq!(leon.area, 4);
        assert_eq!(leon.work.water, -1040);
        assert_eq!(state.re2.player.water, 0, "the caller's, not the player's");
    }

    /// `Sce_at_check` (`0x4E9150`) takes an area's floor against the
    /// caller's `nFloor`, not its height: a scene character whose work is on
    /// another floor sets off no area of the floor it stands at the height
    /// of (#920). `Sce_em_set`'s operand and member 17 writing that byte is
    /// `scd2::host`'s `a_scene_characters_floor_is_sce_em_sets_or_member_17s`.
    #[test]
    fn a_scene_characters_areas_go_by_its_floor_not_its_height() {
        let mut state = game();
        state.is_re2_room = true;
        // An enemies' area (`Sat` 0x42, by body) on floor 0, round the origin.
        state.room_actions[4] = Some(RoomAction {
            slot: 4,
            kind: RoomActionKind::Other,
            zone: [-1000, -1000, 2000, 2000],
            sce: crate::scd2::host::SCE_FLAG_CHANGE,
            handler: 1,
            flags: 0x42,
            params: [5, 0, 8, 0, 1, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        state.re2.gates[4].floor = Some(0);
        let body = crate::player::spawn(crate::state::RoomId::default(), &RoomState::default());
        assert_eq!(body.pos[1], 0, "at floor 0's height");
        let mut work = crate::player2::Work::default();
        work.floor = 10;
        let marvin = crate::scd2::host::Character {
            id: 0x4A,
            model: 0x4A,
            em_set: (0, 0, crate::scd2::host::NO_ENEMY_FLAG),
            arms: crate::scd2::host::Arms::default(),
            be_flg: 1,
            work,
            body,
            kind: 0,
            kage: None,
            l_spl: 0,
            dir_spl: 0,
            start: (0, 0),
            sound_type: 0,
            distance: 0,
            area: crate::scd2::host::NO_AREA,
            with_room: false,
            held_bank: None,
            partner: None,
            zombie: None,
        };
        state.re2.characters.0 = vec![Some(Box::new(marvin))];
        state.sce_at_check(AreaCaller::Character(0), ENEMY_AREA_MASK, false);
        let marvin = state.re2.characters.0[0].as_mut().unwrap();
        assert_eq!(marvin.area, crate::scd2::host::NO_AREA, "floor 10");
        assert!(!state.re2.flag(5, 8));

        let marvin = state.re2.characters.0[0].as_mut().unwrap();
        marvin.work.floor = 0;
        state.sce_at_check(AreaCaller::Character(0), ENEMY_AREA_MASK, false);
        assert_eq!(state.re2.characters.0[0].as_ref().unwrap().area, 4);
        assert!(state.re2.flag(5, 8), "floor 0");
    }

    #[test]
    fn a_flag_change_area_sets_its_flag_while_the_player_is_in_it() {
        let mut state = game();
        state.is_re2_room = true;
        // Room 102's area 2 (`aot_set 2, 6, 65, ...`): flag 5:8 on, by body.
        state.room_actions[2] = Some(RoomAction {
            slot: 2,
            kind: RoomActionKind::Other,
            zone: [-1000, -1000, 2000, 2000],
            sce: crate::scd2::host::SCE_FLAG_CHANGE,
            handler: 1,
            flags: 0x41,
            params: [5, 0, 8, 0, 1, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        let at = |pos| AreaCaller::Player { pos, angle: 0 };
        state.sce_at_check(at([5000, 0, 5000]), PLAYER_AREA_MASK, false);
        assert!(!state.re2.flag(5, 8));
        state.sce_at_check(at([0, 0, 0]), PLAYER_AREA_MASK, false);
        assert!(state.re2.flag(5, 8));
        // A third word of 0 clears it.
        if let Some(action) = state.room_actions[2].as_mut() {
            action.params[4] = 0;
        }
        state.sce_at_check(at([0, 0, 0]), PLAYER_AREA_MASK, false);
        assert!(!state.re2.flag(5, 8));
    }

    /// Room 704's area 10 (`aot_set 10, 6, 65, ..., 1, 0, 24, 0, 0, 0`) clears
    /// `fg_status`'s `0x80`, which the aim has just raised: the view follows
    /// an aiming player there. Outside it, and for another flag of the bank or
    /// a set, the aim holds it.
    #[test]
    fn an_area_that_clears_the_view_hold_frees_an_aiming_players_view() {
        for (pos, flag, set, held) in [
            ([0, 0, 0], 24, 0, false),
            ([5000, 0, 5000], 24, 0, true),
            ([0, 0, 0], 23, 0, true),
            ([0, 0, 0], 24, 1, true),
        ] {
            let mut state = game();
            state.is_re2_room = true;
            state.re2.player.aim_for_test();
            assert!(state.re2.player.holds_view());
            state.room_actions[10] = Some(RoomAction {
                slot: 10,
                kind: RoomActionKind::Other,
                zone: [-1000, -1000, 2000, 2000],
                sce: crate::scd2::host::SCE_FLAG_CHANGE,
                handler: 1,
                flags: 0x41,
                params: [1, 0, flag, 0, set, 0, 0, 0],
                item_data: None,
                room_items_flag: 0xFF,
                reach_animation: false,
            });
            let player = AreaCaller::Player { pos, angle: 0 };
            state.sce_at_check(player, PLAYER_AREA_MASK, false);
            assert_eq!(state.re2.player.holds_view(), held, "{pos:?} {flag} {set}");
            // An area after it that sets the bit has the last word.
            let mut setting = state.room_actions[10].unwrap();
            (setting.slot, setting.params) = (11, [1, 0, 24, 0, 1, 0, 0, 0]);
            setting.zone = [-9000, -9000, 18000, 18000];
            state.room_actions[11] = Some(setting);
            state.sce_at_check(player, PLAYER_AREA_MASK, false);
            assert!(state.re2.player.holds_view(), "{pos:?} {flag} {set}");
        }
    }

    /// `Sce_Door` returns 0, so a door doesn't end `Sce_at_check`'s walk of
    /// the other areas (0x4E9150): on the tick a door is taken by its press
    /// or by walking in, a flag area later in the table still sets its flag,
    /// and a second door the walk reaches doesn't replace the first.
    #[test]
    fn a_ticks_door_leaves_the_later_areas_answering() {
        let re2_door = |slot: u8, room: u8, sub_type: u8| Door {
            slot,
            zone: [-1000, -1000, 2000, 2000],
            sub_type,
            re2: Some(crate::scd2::host::Re2Door {
                stage: 1,
                room,
                cut: 0,
                floor: 0,
            }),
            ..door(room, 0)
        };
        let flag_area = RoomAction {
            slot: 3,
            kind: RoomActionKind::Other,
            zone: [-1000, -1000, 2000, 2000],
            sce: crate::scd2::host::SCE_FLAG_CHANGE,
            handler: 1,
            flags: 0x41,
            params: [5, 0, 8, 0, 1, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        };
        // The first door by its press (`Sat` 0x10 at the body), then by
        // walking in.
        for (first, press) in [(0xC1, true), (0x41, false)] {
            let mut state = game();
            state.is_re2_room = true;
            for door in [re2_door(1, 0x0A, first), re2_door(2, 0x0B, 0x41)] {
                state.room_actions[usize::from(door.slot)] = Some(door_action(door));
                state.doors[usize::from(door.slot)] = Some(door);
            }
            state.room_actions[3] = Some(flag_area);
            state.interact([0, 0, 0], 0, press);
            assert_eq!(
                state.transition.as_ref().map(|t| t.target.room),
                Some(0x0A),
                "the first door queued is taken (press {press})"
            );
            assert!(
                state.re2.flag(5, 8),
                "the flag area answers (press {press})"
            );
            // The tick runs to its end, which is what the trace shows (room
            // 606's door before the player has a place).
            assert_eq!(state.door_yield, None);
        }
    }

    /// An RE2 area whose handler raises flag `5:bit` (`Sce_Flg_chg`), or
    /// does `bit` points of damage (`Sce_Damage`).
    fn push_area(slot: u8, sce: u8, flags: u8, zone: [i16; 4], bit: u8) -> RoomAction {
        RoomAction {
            slot,
            kind: RoomActionKind::Other,
            zone,
            sce,
            handler: 1,
            flags,
            params: [5, 0, bit, 0, 1, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        }
    }

    /// The areas after a push see it whoever's walk they are in and wherever
    /// it was made: `Sce_at`'s second pass works its point ahead out again
    /// from the pushed `Pos`, an area on the player's own work (`Super`
    /// 0xC0) has moved with it, and a script's area pushed before `Sce_at`.
    #[test]
    fn a_damage_areas_push_carries_over_to_the_next_pass() {
        use crate::scd2::host::{SCE_DAMAGE, SCE_FLAG_CHANGE};
        let fire = |flags| push_area(6, SCE_DAMAGE, flags, [-110, -100, 200, 200], 0);
        // The body from 0 to 200, the point ahead from 620 to 820.
        let left = push_area(1, SCE_FLAG_CHANGE, 0x41, [-1000, -1000, 1010, 2000], 1);
        let ahead = push_area(2, SCE_FLAG_CHANGE, 0x21, [700, -1000, 500, 2000], 2);
        let room = |actions: &[RoomAction]| {
            let mut state = game();
            state.is_re2_room = true;
            state.entities[0].health = 200;
            for action in actions {
                state.room_actions[usize::from(action.slot)] = Some(*action);
            }
            state
        };

        // Pushed in the action areas' pass.
        let mut state = room(&[left, ahead, fire(0xC1)]);
        state.interact([0, 0, 0], 0, true);
        assert!(!state.re2.flag(5, 1));
        assert!(state.re2.flag(5, 2));

        // Pushed by a script, once, before either pass.
        let mut state = room(&[left, ahead]);
        state
            .re2
            .pending_damage
            .push(([-110, -100, 200, 200], 0, 10));
        let mut pos = [0, 0, 0];
        state.interact(pos, 0, false);
        assert!(!state.re2.flag(5, 1));
        assert!(state.re2.flag(5, 2));
        assert_eq!(state.entities[0].health, 190);
        state.take_re2_damage(&mut pos);
        assert_eq!(pos, [200, 0, 0]);
        assert_eq!(state.entities[0].health, 190);

        // An area the player's work carries.
        let mut state = room(&[]);
        state.re2.gates[3].parent = Some(0xC0);
        let zone = [-10, -10, 20, 20];
        assert_eq!(state.re2_area_gate(3, zone).1, zone);
        state.re2.damage_pushed = Some([200, 0, 0]);
        assert_eq!(state.re2_area_gate(3, zone).1, [190, -10, 20, 20]);
    }

    /// `Sce_at_check` (0x4E9150) tests each area with the live `Pos`, which
    /// `Sce_Damage` has pushed by then, but with the point ahead it worked
    /// out before its walk.
    #[test]
    fn a_damage_areas_push_moves_the_body_the_later_areas_test() {
        let area = push_area;
        let flag = crate::scd2::host::SCE_FLAG_CHANGE;
        let mut state = game();
        state.is_re2_room = true;
        state.entities[0].health = 200;
        // The player stands at 0 facing +X, just past the fire's centre, so
        // the push is along +X.
        let fire = area(
            1,
            crate::scd2::host::SCE_DAMAGE,
            0x41,
            [-110, -100, 200, 200],
            0,
        );
        state.room_actions[1] = Some(fire);
        // Left by the push, entered by it, and one only the point ahead of
        // the pushed body would reach.
        state.room_actions[2] = Some(area(2, flag, 0x41, [-1000, -1000, 1010, 2000], 1));
        state.room_actions[3] = Some(area(3, flag, 0x41, [10, -1000, 500, 2000], 2));
        state.room_actions[4] = Some(area(4, flag, 0x21, [630, -1000, 2000, 2000], 3));
        state.room_actions[5] = Some(area(5, flag, 0x21, [610, -1000, 20, 2000], 4));

        let mut pos = [0, 0, 0];
        state.interact(pos, 0, false);
        assert!(!state.re2.flag(5, 1), "the push took the body out of it");
        assert!(state.re2.flag(5, 2), "and into this one");
        assert!(!state.re2.flag(5, 3), "the point ahead isn't pushed");
        assert!(state.re2.flag(5, 4));
        state.take_re2_damage(&mut pos);
        assert!(pos[0] > 10, "the player takes the push: {pos:?}");
        let pushed = pos;
        state.take_re2_damage(&mut pos);
        assert_eq!(pos, pushed, "once");
    }

    /// `Sce_Door` (0x4E9460) in a stopped pass (the status open's room
    /// ticks): an open door only sets `Game` to 1, which `Game_loop` doesn't
    /// take to `Set_door` under the open's `fg_status & 0x8000`, so nothing
    /// is queued. A locked door's own work (here a 0xFE door's unlock) is
    /// done in the handler, so it acts as in play. The walk goes on to the
    /// areas after the door.
    #[test]
    fn a_door_in_a_stopped_pass_only_sets_game_to_1() {
        use crate::scd2::host::KEY_UNLOCK;
        let re2_door = |slot: u8, lock: u8, key: u8| Door {
            slot,
            zone: [-1000, -1000, 2000, 2000],
            sub_type: 0x41,
            key,
            re2: Some(crate::scd2::host::Re2Door {
                stage: 1,
                room: 0x0A,
                cut: 0,
                floor: 0,
            }),
            ..door(0x0A, lock)
        };
        let flag_area = RoomAction {
            slot: 3,
            kind: RoomActionKind::Other,
            zone: [-1000, -1000, 2000, 2000],
            sce: crate::scd2::host::SCE_FLAG_CHANGE,
            handler: 1,
            flags: 0x41,
            params: [5, 0, 8, 0, 1, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        };
        let with_door = |door: Door| {
            let mut state = game();
            state.is_re2_room = true;
            state.room_actions[usize::from(door.slot)] = Some(door_action(door));
            state.doors[usize::from(door.slot)] = Some(door);
            state.room_actions[3] = Some(flag_area);
            state
        };

        let mut state = with_door(re2_door(1, 0, 0));
        state.re2_stopped_area_pass([0, 0, 0], 0);
        assert!(state.transition.is_none(), "the door is dropped");
        assert!(state.re2.stopped_door, "`Game` is 1");
        assert!(state.re2.flag(5, 8), "the later area answers");
        assert_eq!(state.re2.player.at_sce, 3);
        state.re2.stopped_door = false;
        state.interact([0, 0, 0], 0, false);
        assert!(state.transition.is_some(), "play's pass takes it");
        assert!(!state.re2.stopped_door);

        // A door unlocked from this side: `Sce_Door` raises its bit itself.
        let mut state = with_door(re2_door(1, 0x80 | 5, KEY_UNLOCK));
        state.re2_stopped_area_pass([0, 0, 0], 0);
        assert!(state.transition.is_none());
        assert!(!state.re2.stopped_door, "a lock doesn't set `Game`");
        assert_ne!(state.re2.door_locks[0] & (0x8000_0000 >> 5), 0, "unlocked");
        state.re2_stopped_area_pass([0, 0, 0], 0);
        assert!(state.re2.stopped_door, "now open, it sets `Game`");
        assert!(state.transition.is_none());
    }

    /// `Sce_at` (0x4EA0D0): with `fg_status`'s 0x200000 up, the first action
    /// area that holds the player answers (`Sce_at_check(pPl, 1, 0x10)`
    /// returns on it); every other area answers each tick, check or not.
    #[test]
    fn re2s_check_answers_the_first_action_area_and_every_other_one() {
        let mut state = game();
        state.is_re2_room = true;
        let area = |slot: u8, flags: u8, bit: u8| RoomAction {
            slot,
            kind: RoomActionKind::Other,
            zone: [-1000, -1000, 2000, 2000],
            sce: crate::scd2::host::SCE_FLAG_CHANGE,
            handler: 1,
            flags,
            params: [5, 0, bit, 0, 1, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        };
        // Two action areas (`sat` 0x10, at the body), and one that isn't in a
        // slot below them.
        state.room_actions[1] = Some(area(1, 0x41, 10));
        state.room_actions[2] = Some(area(2, 0xC1, 8));
        state.room_actions[3] = Some(area(3, 0xC1, 9));
        state.interact([0, 0, 0], 0, false);
        assert!(!state.re2.flag(5, 8) && !state.re2.flag(5, 9));
        assert!(state.re2.flag(5, 10));
        assert_eq!(state.re2.vars[crate::scd2::host::VAR_BODY_AREA], 1);
        state.re2.vars[crate::scd2::host::VAR_BODY_AREA] = 0;
        state.interact([0, 0, 0], 0, true);
        assert!(state.re2.flag(5, 8), "the first action area");
        assert!(!state.re2.flag(5, 9), "only the first");
        // Each pass writes the area it matches into the variable the scripts
        // read. The plain pass runs second, so slot 1 is the last written. One
        // pass over the slots, or the plain pass first, would leave slot 2.
        assert_eq!(state.re2.vars[crate::scd2::host::VAR_BODY_AREA], 1);
    }

    #[test]
    fn door_check_handlers_latch_the_approach_side() {
        let mut state = game();
        state.room_actions[0] = Some(RoomAction {
            slot: 0,
            kind: RoomActionKind::DoorCheck,
            zone: [0, 0, 1000, 1000],
            sce: HANDLER_DOOR_CHECK,
            handler: HANDLER_DOOR_CHECK,
            // Bit 0 probes every frame, bit 0x40 probes the entity position
            // itself rather than 600 units ahead of the facing.
            flags: 0x41,
            params: [HANDLER_DOOR_CHECK, 0x01, 0, 0, 0, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        // Right of centre (X >= width/2) facing +X picks the -1 side; the
        // entry's +2 word bit 0 is clear, so the turn-away bit lands.
        state.entities[0].pos = [800, 0, 500];
        state.entities[0].angle = 0x400;
        state.message_flags |= 0x0040;
        state.probe_actions([800, 0, 500], 0x400, 1, [800, 0, 500], false);
        assert_eq!(state.entities[0].zone_flags & 0x20, 0x20);
        assert_eq!(state.entities[0].zone_flags & 0x10, 0x10);
        assert_eq!(
            state.message_flags & 0x0040,
            0,
            "the interaction bit clears"
        );
        assert!(state.flags[5].bit(MSF2_DOOR_TURN_PENDING));

        // Looking away leaves the side unresolved but still marks the zone.
        state.entities[0].zone_flags = 0;
        state.entities[0].angle = 0;
        state.flags[5].apply(MSF2_DOOR_TURN_PENDING, 1);
        state.probe_actions([800, 0, 500], 0, 1, [800, 0, 500], false);
        assert_eq!(state.entities[0].zone_flags & 0x20, 0x20);
        assert_eq!(state.entities[0].zone_flags & 0x10, 0, "no side resolved");
        assert!(state.flags[5].bit(MSF2_DOOR_TURN_PENDING));
    }

    #[test]
    fn an_action_key_door_check_starts_the_in_room_stairway() {
        let mut state = game();
        // Room 203's balcony stairs: an action-key (0x81) `check_door` zone.
        state.room_actions[4] = Some(RoomAction {
            slot: 4,
            kind: RoomActionKind::DoorCheck,
            zone: [20220, 23900, 3540, 3500],
            sce: HANDLER_DOOR_CHECK,
            handler: HANDLER_DOOR_CHECK,
            flags: 0x81,
            params: [HANDLER_DOOR_CHECK, 0x81, 0, 0, 0, 0, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        let mut player =
            crate::player::spawn(RoomId::parse("2030").unwrap(), &RoomState::default());
        player.pos = [19747, 0, 25650];
        player.angle = 0;
        state.sync_entity_from_player(&player);
        state.message_flags |= 0x0040;

        // The per-frame pass never fires an action-key entry.
        state.interact(player.pos, player.angle, false);
        state.player_zone_behavior(&mut player, false);
        assert_eq!(player.locked, crate::player::LockedAction::None);

        // The press probe marks the zone from the near side, facing in, and
        // the zone branch starts behaviour 0x11 on the same tick.
        state.check_action_object(player.pos, player.angle);
        assert_eq!(state.entities[0].zone_flags & 0x70, 0x20);
        assert_eq!(state.entities[0].action_ticks_counter, 1);
        state.player_zone_behavior(&mut player, true);
        assert_eq!(player.locked, crate::player::LockedAction::Stairs);
        assert_eq!(player.attack_direction, 1);
        assert!(!player.stairs_reverse && !player.stairs_side_z);
        assert_eq!(state.entities[0].is_being_attacked, 0x80);
        assert_eq!(state.message_flags & 0x0040, 0);
        assert!(state.flags[5].bit(MSF2_DOOR_TURN_PENDING));

        // The warp's release returns the message bit and consumes the latch.
        player.locked = crate::player::LockedAction::None;
        player.door_release = true;
        state.tick_objects(&RoomState::default(), &mut player);
        assert_eq!(state.message_flags & 0x0040, 0x0040);
        assert!(!state.flags[5].bit(MSF2_DOOR_TURN_PENDING));
        assert!(!player.door_release);
    }

    #[test]
    fn the_zone_branch_defers_to_a_push_without_a_press() {
        let mut state = game();
        let mut player =
            crate::player::spawn(RoomId::parse("2070").unwrap(), &RoomState::default());
        // A script's `aot_on` of `check_door_side` raised 0x60 with no press.
        state.entities[0].zone_flags = 0x60;
        player.object_push = true;
        state.player_zone_behavior(&mut player, false);
        assert_eq!(player.locked, crate::player::LockedAction::None);

        // A stairwell door's pending room change raises no zone flag, so
        // there is nothing to start.
        player.object_push = false;
        state.entities[0].zone_flags = 0;
        state.transition = Some(RoomTransition {
            target: RoomId::parse("10B0").unwrap(),
            pos: [0, 0, 0],
            angle: 0,
        });
        state.player_zone_behavior(&mut player, false);
        assert_eq!(player.locked, crate::player::LockedAction::None);

        // A script's zone flag with no transition still starts the stairway.
        state.transition = None;
        state.entities[0].zone_flags = 0x60;
        state.player_zone_behavior(&mut player, false);
        assert_eq!(player.locked, crate::player::LockedAction::Stairs);
        assert!(player.stairs_side_z);
    }

    // ------------------------------------------------------------------
    // M16 slice 8: scripted room effects and player ops.
    // ------------------------------------------------------------------

    #[test]
    fn light_fade_state_machine_signs_masks_and_ramp() {
        let mut state = game();
        let id = RoomId::parse("1010").unwrap();
        // Delta > 0 fades up from 0; the mask bits force B, G and R.
        state.light_fade_set(3, 0x0100, 0b111);
        assert_eq!(
            state.state_bytes[usize::from(STATE_BYTE_SPECIAL_LIGHT_R)],
            3
        );
        assert_eq!(state.state_words[1], 0);
        assert_eq!(state.state_words[2], 0x0100);
        assert_eq!(state.special_light_masks, [0xFF, 0xFF, 0xFF]);
        assert_eq!(
            state.special_light_rect(id, 0),
            None,
            "intensity 0 is invisible"
        );
        state.advance_special_light();
        assert_eq!(state.state_words[1], 0x0100);
        // state >> 7 is the raw intensity; the rect saturates the mask and
        // the r&3 variant 3 halves the alpha.
        assert_eq!(
            state.special_light_rect(id, 0),
            Some(SpecialLight {
                color: [255, 255, 255],
                alpha: 1,
                draws: 1,
            })
        );

        // Delta < 0 fades down from 0x7FFF and stops drawing once negative.
        state.light_fade_set(1, -0x400, 0b100);
        assert_eq!(state.state_words[1], 0x7FFF);
        assert_eq!(state.special_light_masks, [0, 0, 0xFF]);
        for _ in 0..40 {
            state.advance_special_light();
        }
        assert!((state.state_words[1] as i16) < 0);
        assert_eq!(state.special_light_rect(id, 0), None);
        // A parked state does not advance.
        let parked = state.state_words[1];
        state.advance_special_light();
        assert_eq!(state.state_words[1], parked);

        // A zero delta rewrites the channels but leaves the live state.
        state.state_words[1] = 0x2000;
        state.light_fade_set(2, 0, 0);
        assert_eq!(state.state_words[1], 0x2000);
        assert_eq!(state.special_light_masks, [0, 0, 0]);
        assert_eq!(state.special_light_rect(id, 0), None);
    }

    #[test]
    fn special_light_overlay_variants_follow_the_room_and_camera() {
        let mut state = game();
        let mut id = RoomId::parse("1010").unwrap();
        state.state_words[1] = 0x2000;
        state.special_light_masks = [0, 0, 0xFF];

        // Variant 0/1: the saturated red mask at the full intensity.
        state.light_fade_set(0, 0, 0);
        state.special_light_masks = [0, 0, 0xFF];
        assert_eq!(
            state.special_light_rect(id, 0),
            Some(SpecialLight {
                color: [255, 0, 0],
                alpha: 0x40,
                draws: 1,
            })
        );

        // Variant 2 is the black veil; it keeps the level as its alpha.
        state.light_fade_set(2, 0, 0);
        state.special_light_masks = [0, 0, 0xFF];
        assert_eq!(
            state.special_light_rect(id, 0),
            Some(SpecialLight {
                color: [0, 0, 0],
                alpha: 0x40,
                draws: 1,
            })
        );

        // The courtyard fountain doubles the raw channels before saturation,
        // which doubles the alpha too.
        id = RoomId::from_room_and_player("305", 0).unwrap();
        state.light_fade_set(0, 0, 0);
        state.special_light_masks = [0, 0, 0x40];
        assert_eq!(
            state.special_light_rect(id, 3),
            Some(SpecialLight {
                color: [255, 0, 0],
                alpha: 0x80,
                draws: 1,
            })
        );

        // The guardhouse control room draws the rect twice.
        id = RoomId::from_room_and_player("411", 0).unwrap();
        state.special_light_masks = [0, 0, 0xFF];
        assert_eq!(
            state.special_light_rect(id, 0).map(|light| light.draws),
            Some(2)
        );

        // The suppression list: the courtyard garden, water gate, falls,
        // fountain camera 0, boulder passage camera 1, the laboratory entry
        // and the elevator camera 0 never draw it.
        for (room, camera) in [
            ("300", 0),
            ("301", 0),
            ("302", 0),
            ("305", 0),
            ("30F", 1),
            ("310", 0),
            ("500", 0),
        ] {
            let suppressed = RoomId::from_room_and_player(room, 0).unwrap();
            assert_eq!(
                state.special_light_rect(suppressed, camera),
                None,
                "ROOM{room} camera {camera} must suppress the fade"
            );
        }
        // The same rooms at other cameras still draw.
        assert!(
            state
                .special_light_rect(RoomId::from_room_and_player("305", 0).unwrap(), 1)
                .is_some()
        );
    }

    #[test]
    fn room_lights_set_feeds_lighting_from_room() {
        let mut state = game();
        let mut values = vec![0i64];
        for light in 0..3i64 {
            values.extend_from_slice(&[
                100 + light,
                200 + light,
                300 + light,
                0x10 + light,
                0x20,
                0x30,
                7,
                0x400,
            ]);
        }
        values.extend_from_slice(&[0x111, 0x222, 0x333]);
        assert_eq!(values.len(), 28);
        state.room_lights_set(&operands(&values));
        let mut room = RoomState::default();
        state.apply_room_edits(&mut room);

        let lighting = crate::render::Lighting::from_room(&room);
        assert_eq!(lighting.ambient, [0x111, 0x222, 0x333]);
        assert_eq!(lighting.lights[0].pos, [100, 200, 300]);
        assert_eq!(lighting.lights[0].color, [0x10, 0x20, 0x30]);
        assert_eq!(lighting.lights[0].kind, 7);
        assert_eq!(lighting.lights[0].radius, 0x400);
        assert_eq!(lighting.lights[2].pos, [102, 202, 302]);
        assert_eq!(lighting.lights[2].color, [0x12, 0x20, 0x30]);
    }

    #[test]
    fn a_cut_s_own_light_overrides_the_room_s() {
        use crate::state::{CameraLight, Cut};

        let own = CameraLight {
            ambient: [0x100, 0x200, 0x300],
            lights: [crate::state::Light {
                pos: [1, 2, 3],
                ..Default::default()
            }; 3],
        };
        let mut room = RoomState {
            cuts: vec![
                Cut::default(),
                Cut {
                    light: Some(own),
                    ..Cut::default()
                },
            ],
            ambient: [7, 8, 9],
            ..RoomState::default()
        };
        let lighting = crate::render::Lighting::from_room(&room);
        assert_eq!(
            (lighting.ambient, lighting.lights),
            (room.ambient, room.lights)
        );
        room.current_cut = 1;
        let lighting = crate::render::Lighting::from_room(&room);
        assert_eq!(
            (lighting.ambient, lighting.lights),
            (own.ambient, own.lights)
        );
    }

    #[test]
    fn cut_zone_set_rewrites_the_camera_zone() {
        use crate::state::{Cut, Zone};

        let mut room = RoomState {
            cuts: vec![Cut::default(); 3],
            zones: vec![
                Zone {
                    cam_to: 0,
                    cam_from: 0,
                    corners: [[0; 2]; 4],
                },
                Zone {
                    cam_to: 1,
                    cam_from: 0,
                    corners: [[0, 0], [0, 100], [100, 100], [100, 0]],
                },
            ],
            ..RoomState::default()
        };
        let mut state = game();
        state.cut_zone_set(&operands(&[1, 0, 2]));
        state.apply_room_edits(&mut room);
        assert_eq!(room.zones[1].cam_from, 0);
        assert_eq!(room.zones[1].cam_to, 2);

        // The rewrite is visible to the zone walk: cut 0 -> 2 inside the quad.
        assert_eq!(crate::player::camera_for_position(&room, 0, [50, 0, 50]), 2);
    }

    #[test]
    fn player_ops_apply_the_shipped_subcommands() {
        let mut state = game();
        let mut host = ScdGameHost::new(&mut state);
        // 0x2B: behavior byte 2 -> action state 4, attackAnim 40, frame 3.
        assert_eq!(
            host.on_player(op(0x2B), &operands(&[2, 40, 3])),
            StepResult::Continue
        );
        {
            let entity = &host.state().entities[0];
            assert_eq!(entity.state(), 8);
            assert_eq!(entity.action_behavior, 0);
            assert_eq!(entity.action_state, 4);
            assert_eq!(entity.attack_anim, 40);
            assert_eq!(entity.animation_id, 40, "the state driver reads this");
            assert_eq!(entity.animation_frame_id, 3);
        }

        // 0x33 sub 0 clears the equipped item.
        host.state_mut().set_equipped(Some(5));
        host.state_mut().entities[0].attack_anim = 9;
        host.on_player(op(0x33), &operands(&[0, 0]));
        assert_eq!(host.state().equipped, None);
        assert_eq!(host.state().entities[0].attack_anim, 0);

        // sub 3 writes/or/xors the player flags byte.
        host.on_player(op(0x33), &operands(&[3, 0x40]));
        assert_eq!(host.state().player_flags, 0x40);
        host.on_player(op(0x33), &operands(&[3, 0x0140]));
        assert_eq!(host.state().player_flags, 0x40);
        host.on_player(op(0x33), &operands(&[3, 0x0240]));
        assert_eq!(host.state().player_flags, 0x00);

        // sub 4 forces action 1/6, sub 5 the facing, sub 7 the idle reset.
        host.on_player(op(0x33), &operands(&[4, 0]));
        assert_eq!(host.state().entities[0].action_behavior, 1);
        assert_eq!(host.state().entities[0].action_state, 6);
        host.on_player(op(0x33), &operands(&[5, 0x0800]));
        assert_eq!(host.state().entities[0].angle, 0x0800);
        host.on_player(op(0x33), &operands(&[7, 0]));
        assert_eq!(host.state().entities[0].state(), 1);
        assert_eq!(host.state().entities[0].action_state, 2);
        assert_eq!(host.state().entities[0].animation_id, 0);

        // sub 1 enters the being-attacked state: state 1, frame word 0,
        // behavior 0 and action state 1.
        host.on_player(op(0x33), &operands(&[1, 0x20]));
        let entity = host.state().entities[0];
        assert_eq!(entity.state(), 1);
        assert_eq!(entity.is_being_attacked, 0x20);
        assert_eq!(entity.action_behavior, 0);
        assert_eq!(entity.action_state, 1);
        assert_eq!(entity.animation_id, 0);

        // sub 8 writes/or/xors the health-status flags.
        host.state_mut().set_health_status(0x02);
        host.on_player(op(0x33), &operands(&[8, 0x0120]));
        assert_eq!(host.state().health_status, 0x22);
        host.on_player(op(0x33), &operands(&[8, 0x0220]));
        assert_eq!(host.state().health_status, 0x02);
        host.on_player(op(0x33), &operands(&[8, 0x0222]));
        assert_eq!(host.state().health_status, 0x20);

        // sub 9 toggles the joint flags, sub 10 the unk_e0 bit.
        host.on_player(op(0x33), &operands(&[9, 0x0005]));
        assert_eq!(host.state().entities[0].joint_flags, 0x0005);
        host.on_player(op(0x33), &operands(&[9, 0x0005]));
        assert_eq!(host.state().entities[0].joint_flags, 0);
        host.on_player(op(0x33), &operands(&[10, 0x0100]));
        assert_eq!(host.state().entities[0].unk_e0 & 0x40, 0x40);
        host.on_player(op(0x33), &operands(&[10, 0]));
        assert_eq!(host.state().entities[0].unk_e0 & 0x40, 0);
    }

    #[test]
    fn evt_work_set_selects_models_and_act_motion_resolves_them() {
        let mut state = game();
        state.objects.records = vec![object_record([100, 0, 200], [10, 10, 10])];
        state.items.reset(1);
        state.items.record_mut(0).unwrap().pos = [300, 0, 400];

        assert!(state.select_entity(2, 0));
        assert_eq!(state.selected_model, Some(ModelTarget::Object(0)));
        assert_eq!(state.selected_entity, ENTITY_NONE);
        assert!(state.select_entity(3, 0));
        assert_eq!(state.selected_model, Some(ModelTarget::Item(0)));

        // `act_motion` with the live-target flag resolves both tables.
        state.selected_entity = 0;
        state.entities[0].target = [0; 3];
        let motion = actor_op(0x81).unwrap();
        assert_eq!(
            state.apply_act_motion(motion, &operands(&[0x93, 2, 0, 0, 0, 0])),
            StepResult::Continue
        );
        assert_eq!(state.entities[0].target, [100, 0, 200]);
        assert_eq!(
            state.apply_act_motion(motion, &operands(&[0x93, 3, 0, 0, 0, 0])),
            StepResult::Continue
        );
        assert_eq!(state.entities[0].target, [300, 0, 400]);

        // A plain `evt_work_set` to an entity clears the model selection.
        assert!(state.select_entity(0, 0));
        assert_eq!(state.selected_model, None);
        assert_eq!(state.selected_entity, 0);
    }

    /// One main-VM block from `(op, byte length, operands)` triples, with the
    /// instruction offsets laid out consecutively from `base`.
    fn main_block(base: usize, insns: &[(&'static Op, usize, Vec<i64>)]) -> crate::scd::ir::Block {
        let mut offset = base;
        let mut block = crate::scd::ir::Block {
            offset: base,
            size: 0,
            insns: Vec::new(),
            trailing: Vec::new(),
        };
        for (op, len, values) in insns {
            block
                .insns
                .push(insn(offset, op, Decoded::Command(op), *len, values));
            offset += len;
        }
        block
    }

    /// Run one synthetic main-script block against `state`. A false condition
    /// at depth 0 ends the block, so a marker after a false condition stays 0.
    fn run_script_block(
        state: &mut GameState,
        base: usize,
        insns: &[(&'static Op, usize, Vec<i64>)],
    ) {
        let scripts = Scripts {
            main: vec![main_block(base, insns)],
            ..Scripts::default()
        };
        let mut command_vm = crate::scd::vm::CommandVm::new(&scripts);
        let mut host = ScdGameHost::new(state);
        command_vm.run_main(&mut host);
    }

    #[test]
    fn a_synthetic_script_runs_every_slice_condition() {
        let mut state = game();
        state.add_item(1, 0); // knife-style zero-quantity stack
        state.add_item(2, 4);
        state.record_used_item(7);
        state.state_words[usize::from(STATE_WORD_DPAD_HELD)] = 0x0001;
        state.entities[0].angle = 0x0F00;

        // `setb`/`cmpb` aliasing: write scenarioFlags2[5] through index 57.
        run_script_block(
            &mut state,
            0x1000,
            &[
                (op(0x08), 4, vec![57, 0x80, 0]),
                (op(0x06), 4, vec![57, 0, 0x80]),
                (op(0x08), 4, vec![21, 1, 0]),
            ],
        );
        assert_eq!(state.state_bytes[21], 1);
        assert_eq!(state.flags[1].bytes()[5], 0x80);

        // `testitem 7` is true; `testitem 9` is false and stops the block.
        run_script_block(
            &mut state,
            0x2000,
            &[
                (op(0x10), 2, vec![7]),
                (op(0x08), 4, vec![22, 1, 0]),
                (op(0x10), 2, vec![9]),
                (op(0x08), 4, vec![23, 1, 0]),
            ],
        );
        assert_eq!(state.state_bytes[22], 1);
        assert_eq!(state.state_bytes[23], 0, "testitem 9 is false");

        // `testpickup 0` is true before any pick; `testitem 0` is false once
        // the used byte was recorded.
        run_script_block(
            &mut state,
            0x3000,
            &[
                (op(0x11), 2, vec![0]),
                (op(0x08), 4, vec![24, 1, 0]),
                (op(0x10), 2, vec![0]),
                (op(0x08), 4, vec![25, 1, 0]),
            ],
        );
        assert_eq!(state.state_bytes[24], 1);
        assert_eq!(state.state_bytes[25], 0);

        // The knife-held search and the item-count group.
        run_script_block(
            &mut state,
            0x4000,
            &[
                (op(0x1A), 2, vec![1]),
                (op(0x08), 4, vec![26, 1, 0]),
                (op(0x22), 4, vec![0x0B, 0, 4]),
                (op(0x08), 4, vec![27, 1, 0]),
            ],
        );
        assert_eq!(state.state_bytes[26], 1);
        assert_eq!(state.state_bytes[27], 1);

        // The dpad test with the invert byte: held passes, inverted fails.
        run_script_block(
            &mut state,
            0x5000,
            &[
                (op(0x38), 4, vec![0, 1]),
                (op(0x08), 4, vec![28, 1, 0]),
                (op(0x38), 4, vec![1, 1]),
                (op(0x08), 4, vec![29, 1, 0]),
            ],
        );
        assert_eq!(state.state_bytes[28], 1);
        assert_eq!(state.state_bytes[29], 0);

        // The wrap-aware direction range.
        run_script_block(
            &mut state,
            0x6000,
            &[
                (op(0x3F), 6, vec![0, 0x0E00, 0x0100]),
                (op(0x08), 4, vec![30, 1, 0]),
            ],
        );
        assert_eq!(state.state_bytes[30], 1);

        // The `setw` alias: word 24 is scenarioFlags2's ninth word.
        run_script_block(
            &mut state,
            0x7000,
            &[
                (op(0x31), 4, vec![24, 0x1234]),
                (op(0x07), 6, vec![0, 24, 0, 0x1234]),
                (op(0x08), 4, vec![31, 1, 0]),
            ],
        );
        assert_eq!(state.state_bytes[31], 1);
        assert_eq!(state.flags[1].bytes()[16], 0x34);
        assert_eq!(state.flags[1].bytes()[17], 0x12);
    }

    #[test]
    fn a_synthetic_script_arms_the_special_light_and_player_ops() {
        let mut state = game();
        run_script_block(
            &mut state,
            0x1000,
            &[
                // Delta 0x0100 fades up, mask 7 arms all three channels.
                (op(0x1C), 6, vec![3, 0x0100, 7]),
                (op(0x2B), 4, vec![2, 40, 3]),
                (op(0x33), 2, vec![4, 0]),
            ],
        );
        assert_eq!(state.state_words[1], 0, "the fade restarts at 0");
        assert_eq!(state.state_words[2], 0x0100);
        assert_eq!(
            state.state_bytes[usize::from(STATE_BYTE_SPECIAL_LIGHT_R)],
            3
        );
        assert_eq!(state.special_light_masks, [0xFF, 0xFF, 0xFF]);
        assert_eq!(state.entities[0].attack_anim, 40, "0x2B ran");
        assert_eq!(
            state.entities[0].state(),
            8,
            "0x2B entered the script state"
        );
        assert_eq!(state.entities[0].animation_id, 40);
        assert_eq!(state.entities[0].animation_frame_id, 3);
        assert_eq!(state.entities[0].action_behavior, 1, "0x33 sub 4 ran");
        assert_eq!(state.entities[0].action_state, 6);
    }

    #[test]
    fn hunter_scratch_views_compose_and_preserve_their_neighbours() {
        let mut entity = Entity::default();

        // The two target halves share the fixed-position dword.
        entity.set_hunter_target_x(-0x1234);
        assert_eq!(entity.hunter_target_x(), -0x1234);
        entity.set_hunter_target_z(0x1234);
        assert_eq!(entity.hunter_target_z(), 0x1234);
        assert_eq!(entity.hunter_target_x(), -0x1234, "the Z store preserved X");

        // The word views over adjacent bytes.
        entity.set_hunter_joint_sel(0xABCD);
        assert_eq!(entity.hunter_joint_sel(), 0xABCD);
        assert_eq!(entity.action_speed, 0xCD);
        assert_eq!(entity.hit_threshold, 0xAB);
        entity.set_hunter_step_word(0x1234);
        assert_eq!(entity.hunter_step_word(), 0x1234);
        assert_eq!((entity.behavior_step, entity.action_counter), (0x34, 0x12));

        // The signed views and the one-byte aliases.
        entity.set_hunter_speed(-5);
        assert_eq!(entity.hunter_speed(), -5);
        entity.set_hunter_ticks(-2);
        assert_eq!(entity.hunter_ticks(), -2);
        entity.set_hunter_path_latch(-0x1234);
        assert_eq!(entity.hunter_path_latch(), -0x1234);
        entity.set_hunter_grab_word(-3);
        assert_eq!(entity.hunter_grab_word(), -3);
        entity.set_hunter_room_hit(0xFF);
        assert_eq!(entity.hunter_room_hit(), 0xFF);
        entity.set_hunter_pounce_latch(9);
        assert_eq!(entity.hunter_pounce_latch(), 9);
        entity.set_hunter_death_cnt_a(0xFF);
        assert_eq!(entity.hunter_death_cnt_a(), 0xFF);
        entity.set_hunter_death_cnt_b(0xFF);
        assert_eq!(entity.hunter_death_cnt_b(), 0xFF);
        entity.set_hunter_strafe_dir(0xFF);
        assert_eq!(entity.hunter_strafe_dir(), 0xFF);
        entity.set_hunter_approach_cnt(0xFF);
        assert_eq!(entity.hunter_approach_cnt(), 0xFF);
        entity.set_hunter_poise(7);
        assert_eq!(entity.hunter_poise(), 7);
        entity.set_hunter_repause(0x3C);
        assert_eq!(entity.hunter_repause(), 0x3C);

        // The leap flag shares the crow's altitude word; the byte above it
        // survives.
        entity.alt_bias = 0x1200;
        entity.set_hunter_leap_flag(0xFF);
        assert_eq!(entity.hunter_leap_flag(), 0xFF);
        assert_eq!(entity.alt_bias as u16 & 0xFF00, 0x1200);

        // The shared one-shot and scratch defaults. Only a hunter grab raises
        // the grab/death one-shot: its image value in Bio.exe is zero.
        let state = GameState::default();
        assert_eq!(state.attract_room_camera_id(), 0x1F);
        assert!(!state.hunter_grab_one_shot);
        assert_eq!(state.player_distance_z, 0);
        assert_eq!(state.player_displacement, 0);
        assert_eq!(state.scaled_down_dist, 0);
        assert_eq!(state.hunter_scream_latch, 0);
        assert_eq!(state.hunter_intro_jump_kind, 0);
    }

    /// `Sce_Message` (`0x4E97D0`) passes `Mess_set` the area's third word as
    /// the stop word, which `Mess_disp`'s first pass raises after the tick's
    /// moves and the dismissal takes down.
    #[test]
    fn an_area_message_holds_the_world_from_mess_disp_until_it_closes() {
        let mut state = GameState::new(RoomId::parse("2000").unwrap(), &RoomState::default());
        state.is_re2_room = true;
        *state.re2.fg_stop_mut() = 0x0100_0000;
        state.fire_re2_area(RoomAction {
            slot: 2,
            kind: RoomActionKind::Message,
            zone: [0, 0, 2000, 2000],
            sce: crate::scd2::host::SCE_MESSAGE,
            handler: 0,
            flags: 0,
            params: [3, 0, 0, 0, 0xFF, 0xFF, 0, 0],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        assert!(state.message.active);
        // The rest of `Game_loop`, `Esp_move` too, runs without it.
        assert_eq!(*state.re2.fg_stop_mut(), 0x0100_0000);
        assert!(!state.re2.effects_stopped());
        assert!(state.raise_re2_message_stop());
        assert_eq!(*state.re2.fg_stop_mut(), 0xFFFF_0000 | 0x0100_0000);
        assert!(!state.raise_re2_message_stop(), "once");
        state.message.active = false;
        state.release_re2_message_stop();
        assert_eq!(*state.re2.fg_stop_mut(), 0x0100_0000);
    }

    /// `update_message` is `Mess_disp`: its first pass raises the stop word
    /// `Mess_set` kept and drops `fg_status`'s `0x40`, and says so, so the
    /// tick's `Esp_move` still runs without it; it doesn't raise it again.
    #[test]
    fn the_message_windows_first_pass_raises_the_stop_word_once() {
        use crate::scd2::host::{STATUS_BANK, STATUS_HOLD};
        let room = room_with_messages(&[&[0x0C, 0x01, 0x00]]);
        let text = Text::default();
        let mut state = GameState::new(RoomId::parse("2000").unwrap(), &RoomState::default());
        state.is_re2_room = true;
        *state.re2.fg_stop_mut() = 0x0100_0000;
        state.show_re2_message(0);
        state.set_re2_message_stop(0xFF00);
        assert!(state.re2.flag(STATUS_BANK, STATUS_HOLD));
        assert_eq!(*state.re2.fg_stop_mut(), 0x0100_0000);
        state.update_message(MessageInput::default(), &room, &text);
        assert!(state.re2_message_stop_raised);
        assert!(!state.re2.flag(STATUS_BANK, STATUS_HOLD));
        assert_eq!(*state.re2.fg_stop_mut(), 0xFF00_0000 | 0x0100_0000);
        state.update_message(MessageInput::default(), &room, &text);
        assert!(!state.re2_message_stop_raised);
    }

    /// `Mess_set` keeps `fg_stop` for every message it takes, a stop word of
    /// 0 too, and the dismissal puts it back; a message cancelled before its
    /// first pass leaves no word for the next.
    #[test]
    fn a_message_without_a_stop_word_still_puts_fg_stop_back() {
        let mut state = GameState::new(RoomId::parse("2000").unwrap(), &RoomState::default());
        state.is_re2_room = true;
        state.show_re2_message(3);
        state.set_re2_message_stop(0);
        // A script holds its own scheduler while the line shows.
        *state.re2.fg_stop_mut() = 0x0200_0000;
        state.cancel_message();
        assert_eq!(*state.re2.fg_stop_mut(), 0);
        state.show_re2_message(3);
        state.set_re2_message_stop(0xFFFF);
        state.cancel_message();
        state.show_re2_message(3);
        assert!(
            !state.raise_re2_message_stop(),
            "the cancelled word is gone"
        );
        assert_eq!(*state.re2.fg_stop_mut(), 0);
    }

    /// `Mess_set` puts every in-play message at `0xB90022` (x 34, y 185):
    /// a room's message (attr `0x300`) and the executable's own (attr
    /// `0x100`), whichever delays it keeps; the get-item window's and the
    /// status screen's stay at the font's place (`0xAF0010`).
    #[test]
    fn in_play_messages_draw_where_mess_set_puts_them() {
        let mut state = GameState::new(RoomId::parse("2000").unwrap(), &RoomState::default());
        state.is_re2_room = true;

        state.show_re2_message(3);
        assert!(state.message.active);
        assert_eq!(state.message.origin(), Some((34, 185)));

        state.message = MessageWindow::default();
        state.show_re2_door_message(crate::scd2::host::door_message(
            crate::scd2::host::DOOR_UNLOCKED,
        ));
        assert_eq!(state.message.origin(), Some((34, 185)));

        state.message = MessageWindow::default();
        state.show_re2_global(crate::scd2::host::MESSAGE_TAKE);
        assert!(state.message.active);
        assert_eq!(state.message.origin(), None);

        // A request refused while one is up leaves the open one's place.
        state.show_re2_message(3);
        assert_eq!(state.message.origin(), None);
    }
}
