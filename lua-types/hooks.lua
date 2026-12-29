---@meta arklay.hooks

-- Lua hooks: the scripts a pack carries under `lua/**.lua`.
--
-- This file is the source of the "Lua hooks" page of the
-- documentation, and a LuaLS definition file for linting and completion in
-- an editor. `arklay mod lua-types --out DIR` writes every definition file
-- the engine ships; add DIR to your editor's `workspace.library`.
--
-- Doc comments (`---`) are the documentation. A `-- #` line starts a group
-- on the page; plain comments like this one are not published.

---A pack opts into scripting by carrying `lua/**.lua` entries. The manifest's
---`lua` list selects and orders them; without one, every `lua/` entry runs in
---lowercased-path order. In a layered run each layer contributes its own list
---(the base first, then each mod in applied order), so a mod names its hooks
---in its own manifest.
---
---Each chunk is compiled and run once when the session opens. The engine then
---calls the global functions below if a chunk defines them:
---
---```lua
---local granted = false
---
---function on_init(api)
---    api:register_save_screen("script/mine.lua")  -- before any room
---end
---
---function on_room_load(api)
---    api:log("entered " .. api:room())
---    api:flag_set(0, 2, true)          -- bank 0, bit 2, set
---end
---
---function on_tick(api, tick)           -- tick is the completed fixed-tick count
---    if tick >= 30 and not granted then
---        granted = true
---        api:give_item(0x0F)
---    end
---end
---
---function on_message(api, id)          -- raised by the preceding tick
---    return id + 1                     -- nil/nothing keeps the original id
---end
---```
---
---## Sandbox and errors
---
---The VM loads the base, `string` and `table` libraries only: `os`, `io`,
---`package`, `debug`, `coroutine` and `math` do not exist, so there is no
---filesystem, network, clock or scheduling access. The base library's
---`dofile`, `loadfile`, `load` and `collectgarbage` globals are set to nil
---before any chunk runs, so a hook cannot load a file (or a binary chunk) or
---drive the collector, and the state carries a 16 MiB allocation ceiling. An
---instruction-budget hook aborts a script that runs away (the call errors out
---within a few million instructions). Every load or call error is logged once
---with a `[lua]` prefix and disables only the failing hook or chunk; the game
---session always continues. A pack with no `lua/` entries loads no VM, and
---runs stay byte-identical.
---
---Hooks cannot spawn enemies: the hook API has no such operation by
---construction. Entity behaviour is the separate enemy-script surface.

-- # Hook functions

---Called once the pack's scripts have loaded and before any room. It is where
---a pack registers things the engine reads outside a room, such as the
---save/load screen ([`api:register_save_screen`](#HookApi.register_save_screen)).
---
---The app runs it once in a throwaway VM and scratch state before the title
---appears; every session's own VM runs it again over its live state.
---@param api HookApi
function on_init(api) end

---Called once a room's state exists (RDT, init script and room edits
---applied) and before its first tick. It runs again on every room entry,
---including a door transition; the Lua globals themselves persist for the
---session.
---
---The room-load camera scan runs after it, so `api:set_room_camera` only
---sticks when the room's init script holds the camera lock; otherwise the cut
---is re-homed from camera 0 at the player's position, exactly like the
---original's `room_set`.
---@param api HookApi
function on_room_load(api) end

---Called after every fixed 30 Hz room tick, before that tick's audio
---dispatch.
---@param api HookApi
---@param tick integer `game.frame`, the number of completed room ticks.
function on_tick(api, tick) end

---Called when the tick raised a message, with its id word (see the `.akscr`
---pages). The window's bytes are resolved on the next tick, so the returned
---id is the one displayed.
---@param api HookApi
---@param id integer The message id word.
---@return integer? id The replacement id word, clamped to `0..=65535`; `nil` keeps the original.
function on_message(api, id) end

-- source: src/lua.rs#GameState
---The live game state behind a scoped userdata, passed to every hook. Only
---these methods exist; call them with Lua colon syntax (`api:room()`).
---
---The state-authoring methods (`set_*`, `clear_inventory`, `item_box_*`)
---exist for authoring test states (a driver script's `game` edits and
---`save_game`): a mod may
---use them too, but they are deliberately coarse. `set_room` only rewrites
---the identity the save block serialises; it does not load another room.
---@class HookApi
local HookApi = {}

-- # Reading state

---The room id (`"106"`, or a generated room's `"09-40"`).
---@return string room
function HookApi:room() end

---The id of the original room the room plays as (its `<room origin>`), its
---own id when it has none.
---@return string room
function HookApi:origin() end

---Whether the run was started with `--authentic` (the original's item rules).
---@return boolean
function HookApi:authentic() end

---The room id's stage number.
---@return integer
function HookApi:stage() end

---The player character: `0` Chris (RE 2: Leon), `1` Jill (RE 2: Claire).
---@return integer
function HookApi:character() end

---The player's position.
---@return integer x
---@return integer y
---@return integer z
function HookApi:player_pos() end

---The player's facing, `0..4096` per full turn.
---@return integer
function HookApi:player_angle() end

---The player's health.
---@return integer
function HookApi:health() end

---RE 2's enemies in play, as the oracle trace's `zm` field writes them
---(`oracle/trace-v1.md`): `slot:id,x,y,z,angle,...,life,...` rows joined by
---`;`, or `-` when there are none or the room isn't RE 2's. A driver script
---(`arklay script`) reads it to time a fight.
---@return string
function HookApi:re2_zombies() end

---The player's maximum health.
---@return integer
function HookApi:max_health() end

---The selected camera cut.
---@return integer
function HookApi:camera() end

---The session's completed fixed-tick count.
---@return integer
function HookApi:frame() end

---Whether the current room runs on the RE 2 engine.
---@return boolean
function HookApi:is_re2() end

---The held item stacks in slot order.
---@return { id: integer, quantity: integer }[]
function HookApi:inventory() end

---Whether a flag bit is set. In an RE 2 room this reads RE 2's flag banks,
---numbered as the room scripts' `ck` numbers them (bank 4's 0 is `ck(4, 0, 1)`);
---elsewhere, RE 1's.
---@param bank integer
---@param bit integer
---@return boolean
function HookApi:flag_get(bank, bit) end

---The total held quantity of an item.
---@param item integer The item id.
---@return integer
function HookApi:item_count(item) end

-- # Flags

---Set or clear a flag bit. In an RE 2 room this writes RE 2's flag banks, as
---`set_re2_flag` does; elsewhere, RE 1's.
---@param bank integer
---@param bit integer
---@param value? boolean Defaults to `true`, so `api:flag_set(0, 1)` sets the bit.
function HookApi:flag_set(bank, bit, value) end

---Overwrite a bank's raw bytes, for state the named methods do not reach.
---@param bank integer
---@param bytes string|integer[] A string, or a sequence table of byte values.
function HookApi:set_flag_bank(bank, bytes) end

---Write one BioCard state-image byte.
---@param index integer
---@param value integer
function HookApi:set_state_byte(index, value) end

---Name a game bank's bit for the debug menu's FLAGS screen
---(`game/flags.lua`). A bit can take one name per player.
---@param bank integer
---@param bit integer
---@param name string
---@param description? string
function HookApi:set_flag_name(bank, bit, name, description) end

---Set or clear a FILE-tab document's collected bit.
---@param item integer A file document's item id, `0x5F..=0x6E`.
---@param value? boolean Defaults to `true`.
function HookApi:set_file_collected(item, value) end

---Set or clear a key, special or chemical item's use flag.
---@param item integer
---@param value? boolean Defaults to `true`.
function HookApi:set_item_use_flag(item, value) end

-- # Inventory and item box

---Add items through the normal merge rules.
---@param item integer
---@param quantity? integer Defaults to one.
function HookApi:give_item(item, quantity) end

---Clear the whole inventory slot holding the item.
---@param item integer
function HookApi:item_remove(item) end

---Replace a player slot's stack. A slot past the held run appends; the
---inventory compacts so no empty slot survives.
---@param slot integer Errors when out of range for the character.
---@param id integer The item id; `0` drops the stack.
---@param quantity? integer Defaults to one.
function HookApi:set_item_slot(slot, id, quantity) end

---Replace RE 2's eleventh slot, the lighter's or the lockpick's.
---@param id integer The item id; `0` empties it.
---@param quantity? integer Defaults to one.
function HookApi:set_personal_item(id, quantity) end

---Replace one of Rebecca's six partner slots.
---@param slot integer `0..6`.
---@param id integer The item id; `0` empties it.
---@param quantity? integer Defaults to one.
function HookApi:set_partner_slot(slot, id, quantity) end

---Empty the inventory and clear the equipped and selected item.
function HookApi:clear_inventory() end

---Equip an item, deriving the weapon id from it.
---@param id integer? The item id; `nil` or `0` unequips.
function HookApi:set_equipped(id) end

---Set the weapon id the firing model uses, without touching the equipped
---item.
---@param id integer
function HookApi:set_equipped_weapon(id) end

---Replace one of the 48 item-box slots.
---@param slot integer `0..48`.
---@param id integer
---@param quantity? integer Defaults to one.
function HookApi:item_box_set(slot, id, quantity) end

---Empty the whole item box.
function HookApi:item_box_clear() end

---Replace one of RE 2's 64 item box slots.
---@param slot integer `0..64`.
---@param id integer
---@param count integer
---@param mark? integer `3` for a two-slot weapon; defaults to `0`.
function HookApi:set_re2_box_slot(slot, id, count, mark) end

---Put a file in one of RE 2's 24 file slots (`File_tag_bk`: three
---binders of eight).
---@param index integer `0..24`.
---@param file integer The file's number; `0xFF` empties the slot.
function HookApi:set_re2_file(index, file) end

---Sets RE 2's key-repeat counter (`Pad_set`'s, `0x533938`). A recording's start leaves it at some phase of the title's repeat (8 at the oracle's tick 343); the repeat's setting isn't changed.
---@param count integer
function HookApi:set_re2_pad_repeat(count) end

-- # Player

---Set the player's health and its BioCard copy.
---@param hp integer
function HookApi:set_health(hp) end

---Set the player's maximum health.
---@param hp integer
function HookApi:set_max_health(hp) end

---Set the health-status flags, poison bits included.
---@param byte integer
function HookApi:set_health_status(byte) end

---Set the player entity's position. In an RE 2 room this follows the same
---request as a script's `pos_set`, so it holds during a session too.
---@param x integer
---@param y integer
---@param z integer
function HookApi:set_player_pos(x, y, z) end

---Set the player's 12-bit yaw.
---@param degrees integer
function HookApi:set_player_angle(degrees) end

---Select the character: identity, model and entity id. The variant selects
---the room RDT, so a script that changes it usually also picks a room booted
---for that character.
---@param id integer `0` Chris, `1` Jill.
function HookApi:set_character(id) end

-- # Room

---Rewrite the room identity the save block records (authoring only). The
---session keeps running the room it booted, like a save written while the
---block is edited.
---@param stage integer
---@param room integer
---@param mansion2? boolean Names a mansion room's second visit.
function HookApi:set_room(stage, room, mansion2) end

---Select the room camera cut.
---@param cut integer
function HookApi:set_room_camera(cut) end

---Deactivate a running event slot.
---@param slot integer
function HookApi:kill_event(slot) end

---Request a room or global message by its id word.
---@param id integer
function HookApi:message(id) end

-- # Music

---Define one preset of up to three numeric music tracks. The track id names
---`bgm/<id:03x>`; the group id is a logical preset, not a file. An empty group
---is silent. More than three tracks, or group `0xFF` (reserved for "no
---group"), raises an error.
---@param group integer
---@param tracks { [1]: integer, [2]: boolean? }[] Up to three `{ track, loop }` pairs.
function HookApi:set_music_group(group, tracks) end

---Replace a room's up-to-four group variants. A stage or room outside the
---music table, or more than four groups, raises an error.
---@param stage integer The 1-based stage digit, `1..=5`.
---@param room integer
---@param groups integer[]
---@param options? { mansion2: boolean? } `mansion2` sets a mansion room's second visit's row.
function HookApi:set_room_music(stage, room, groups, options) end

---Write the saved per-room music state byte (variant, mode and channel
---mask).
---@param stage integer The 1-based stage digit, `1..=5`.
---@param room integer
---@param state integer
---@param options? { mansion2: boolean? } `mansion2` writes the second visit's byte.
function HookApi:set_room_music_state(stage, room, state, options) end

-- # RE 2 state

---Set one bit of RE 2's flag banks, numbered as `ck` and `set` number them.
---Between a driver script's boot and its first tick, the room's scripts start
---again if any bit changed, but for bank 11's 24 to 31: those are the message
---window's own state, and are only written.
---@param bank integer
---@param index integer
---@param value? boolean Defaults to `true`.
function HookApi:set_re2_flag(bank, index, value) end

---RE 2's script variable `n` (`scd_variables[n]`), as `save` writes it.
---@param n integer 0 to 255.
---@return integer
function HookApi:re2_var(n) end

---Write RE 2's script variable `n`, as a script's `save(n, value)` does.
---Variable 32 (`scd_var_next_pld`) is the character the next room's load
---makes the player; see `re2_change_player`.
---@param n integer 0 to 255.
---@param value integer
function HookApi:set_re2_var(n, value) end

---Set the partner's life in RE 2 (`saved_splayer_health`, 200 at a new game),
---which a partner takes as a room's load places them. It changes nobody
---already in the room.
---@param life integer
function HookApi:set_re2_partner_life(life) end

---Poison or cure RE 2's player (`poison_status`). While poisoned, each of the
---player's moves counts the timer down, and the move that finds it at 0 takes
---a life (never the last one) and starts it again at 30.
---@param poisoned boolean
---@param timer? integer `poison_timer`, 30 by default: a life goes on the move after that many. Not used when curing.
function HookApi:set_re2_poison(poisoned, timer) end

---RE 2's player character (`pPl.Id`): 0 Leon, 1 Claire, 0xE Ada, 0xF
---Sherry. A new game and a load set it from the scenario or the save.
---@return integer
function HookApi:re2_player() end

---Make the player character `id` at once, as `Set_room` does on the load
---after a `save(32, id)`: Ada or Sherry take their fixed items and full life
---and the scenario's character's items, life and poison are stashed; back,
---they are restored. Then `Pl_init` runs, and the model and clips follow on
---the next tick. For a setup script that starts as Ada.
---@param id integer
---@return boolean changed Whether the player changed.
function HookApi:re2_change_player(id) end

---Set where RE 2's `Rnd` stream stands. Only a new game seeds it and a door
---does not, so this is for a room reached any other way than the original
---was.
---@param value integer
function HookApi:set_re2_rnd(value) end

---Set RE 2's play clock: the seconds played (`GameSeconds`) and the count to
---the next one (`FrameCurrent`, which goes up 2 a frame in play and makes a
---second at 60). A save's time, the results' clear time and Extreme Battle's stage
---times read it. It runs from the new game, so a room started any other way
---than the original reached it begins with whatever a script gives it here.
---@param seconds integer
---@param frame integer
function HookApi:set_re2_play_clock(seconds, frame) end

---Set `Sce_rnd_set`'s random state, like `set_re2_rnd`.
---@param value integer
function HookApi:set_re2_sce_rnd(value) end

---Set `Pl_neck`'s count (`BYTE_0053a7d8`): the ticks until the player's head
---next looks for someone to turn to. It is a static that only counts, so a
---warp's start leaves it wherever the original's boot and load left it.
---@param count integer
function HookApi:set_re2_neck_wait(count) end

---The oracle's `--no-enemies`: switch off every enemy slot (`enemy_work`'s,
---not the partner's) at the top of each tick and before a trace's line (bit 0
---of `be_flg`) except the kept ones, so a long route compares
---the player alone. The regression runner makes this call itself for a run
---recorded with `--no-enemies`.
---@param keep? string[] Slots to keep: `"ROOM:SLOT"` in that room only, the room in three hex digits, e.g. `"101:0"` (`--keep-enemy-in`), or `"SLOT"` in every room (`--keep-enemy`).
---@param room? integer Only in the rooms of this number, the room within its stage whatever the stage (`--no-enemies-room`).
function HookApi:set_re2_no_enemies(keep, room) end

---Set the `Dest` the next zombie placed in that slot of that room starts
---with, which the original takes from whatever its new work's memory held.
---arklay follows that memory from a new game's rooms (`heap2`), so only a
---run that starts from a warp or a save, whose memory isn't known, needs it;
---it wins over what arklay's memory holds. Slot 255 is the partner's, as
---`sce_em_set` names it: her `Dest` shows the memory's until her first move.
---An enemy another one makes in the slot during play (`Set_enemy_work`, the
---G adult's embryos) takes it too, unless it is a dead one taken back, which
---keeps its own.
---@param pair string `"ROOM:SLOT"`, the room in three hex digits.
---@param x integer
---@param z integer
function HookApi:set_re2_enemy_dest(pair, x, z) end

---The clock's work (the self-destruct count down, or an extra mode's count
---up) for a start in a room it already runs in, with its seconds in script
---variable 35: the first pass goes on from here, without starting the second
---again or taking one back for the room's arrival. The clock's bit
---(`fg_status`'s `0x8000000`, flag 1:4) has to be up when the room starts:
---a first pass with it down forgets these, and the bit's next raise begins
---a second as it always does.
---@param pass integer the pass in the second, 0 to 30
---@param digit integer the last place's digit (the count up's counter), 0 to 30
function HookApi:set_re2_clock(pass, digit) end

---The speeds (`Spd_x`, `Spd_y`, `Spd_z`) the next zombie a room's
---`sce_em_set` places in a slot starts with, or the next one another enemy
---makes there during play, which the original takes from whatever its new
---work's memory held.
---@param pair string `"ROOM:SLOT"`, the room in three hex digits.
---@param x integer
---@param y integer
---@param z integer
function HookApi:set_re2_enemy_speed(pair, x, y, z) end

---The nine words of its stack frame the original's route search
---(`kara_rootck2`) works an enemy's destination out from when it finds no
---route: from a guide area with no links, such as room 212's walkway. The
---original never writes them there, so they hold what the session's
---drawing left on the stack, and a run hands over its own recording's (the
---trace's `rk`): whether the edge runs along z (0 or 1), the point on the
---edge, the point after it, and the edge's two corners, x and z each. A
---word is 32 bits, signed or not.
---@param ... integer
function HookApi:set_re2_root_stack(...) end

---The `D_life_u` the next character (an id of 0x40 or more) a room's
---`sce_em_set` places in a slot starts with, which the original takes from
---whatever its new work's memory held. The inits of ids 0x41, 0x43, 0x45, 0x4F
---and 0x5A clear it, whatever is given here; nothing of any other character
---writes it until a hit. Slot 32 is the partner's.
---@param pair string `"ROOM:SLOT"`, the room in three hex digits.
---@param value integer
function HookApi:set_re2_enemy_life_u(pair, value) end

---The `L_spl` (its distance from the partner) and `Dir_spl` (the way from it to
---her) the next enemy another one makes in a slot during play starts with, which
---the original leaves as its new work's memory held them until a partner looks
---at it.
---@param pair string `"ROOM:SLOT"`, the room in three hex digits.
---@param l_spl integer 32 bits; the top two are its place on her list.
---@param dir_spl? integer 0 when left out.
function HookApi:set_re2_enemy_spl(pair, l_spl, dir_spl) end

---A script variable of the next zombie a room's `sce_em_set` places in a
---slot, or another enemy makes there, for a work byte the script keeps in a
---variable and the original leaves as the work's memory held it (`Em_27`'s
---history of `Cdir_y`, the turn of an ivy's vine until its first move). Given
---again for the same variable, it is for the enemy placed there after that one.
---@param pair string `"ROOM:SLOT"`, the room in three hex digits.
---@param index integer The variable.
---@param value integer
function HookApi:set_re2_enemy_var(pair, index, value) end

-- # Screens and logging

---Run `entry` as the save/load screen instead of the ported original.
---@param entry string? A pack path; `nil` restores the original.
function HookApi:register_save_screen(entry) end

---Write one `[lua]` line to stderr.
---@param text string
function HookApi:log(text) end
