//! Sandboxed Lua 5.4 scripting hooks.
//!
//! A pack opts into scripting by carrying `lua/**.lua` entries: the mod
//! manifest's `lua` list (ordered) or, when it names none, every `lua/` entry
//! sorted by lowercased path. Each chunk is compiled and run once when the
//! session opens; the global functions `on_room_load(api)`, `on_tick(api, tick)`
//! and `on_message(api, id)` are then looked up and called by the engine:
//!
//! - `on_room_load` runs after a room's state exists and before its first tick;
//! - `on_tick` runs after every fixed room tick, with the completed tick count;
//! - `on_message` runs when a message was raised during the tick, with its id
//!   word ([`crate::text::message_index`]), and may return a replacement id
//!   word (nothing/nil keeps the original).
//!
//! The `api` argument is the live [`GameState`](crate::game::GameState) exposed as a scoped userdata
//! through [`mlua::Lua::scope`]: the author-facing hook methods
//! (`api:room()`, `api:flag_get`/`api:flag_set`,
//! `api:item_count`/`api:give_item`/`api:item_remove`, `api:kill_event`,
//! `api:message`, `api:log`) plus the coarser state-authoring methods the
//! authoring seam (`Authoring::setup_script`/`save_out`) uses (inventory slots, the
//! item box, player health/position/character, room identity/camera, FILE and
//! item-use flags, raw flag banks, state bytes and the static room-music
//! tables). Methods use Lua's colon
//! syntax (`api:flag_set(0, 1, true)`); `lua-types/hooks.lua` is the full table.
//!
//! The sandbox loads only the base, `string` and `table` libraries, so `os`,
//! `io`, `package`, `debug`, `coroutine` and `math` do not exist; the base
//! library's `dofile`, `loadfile`, `load` and `collectgarbage` globals are set
//! to nil before any chunk runs. An instruction-budget hook aborts a script
//! that runs away, a memory limit bounds allocation, and every load or call
//! error is logged once and disables only the failing hook (or skips the
//! failing chunk), never the game session. A pack with no Lua entries loads
//! no VM: every hook is a no-op and captures stay byte-identical.

mod imp {
    use std::cell::{Cell, RefCell};
    use std::collections::HashSet;
    use std::rc::Rc;

    use anyhow::Result;
    use mlua::{
        FromLuaMulti, Function, HookTriggers, Lua, LuaOptions, StdLib, Table, UserData,
        UserDataMethods, Value, VmState,
    };

    use crate::budget;
    use crate::game::GameState;
    use crate::pack::Pack;
    use crate::state::RoomId;

    /// Lua instructions between two budget-hook calls.
    const HOOK_INTERVAL: u32 = 10_000;
    /// Instructions one hook call may execute before the budget aborts it.
    const CALL_BUDGET: u64 = 5_000_000;
    /// Allocation ceiling for the sandboxed state, in bytes.
    const MEMORY_LIMIT: usize = 16 * 1024 * 1024;
    /// Message pause word the Lua `api:message` accessor requests.
    const MESSAGE_PAUSE: u16 = 0;

    /// Base-library globals removed before any chunk runs.
    ///
    /// mlua always opens Lua's base library, and Lua 5.4's base contains the
    /// filesystem loaders (`dofile`, `loadfile`) plus `load` (which can parse
    /// binary chunks) and the GC control; none of them belong in a sandboxed
    /// hook. The library bindings the API uses (`string`, `table`, `print`,
    /// `assert`, ...) stay.
    const REMOVED_GLOBALS: [&str; 4] = ["dofile", "loadfile", "load", "collectgarbage"];

    /// The per-call instruction budget, shared with the VM's hook callback.
    #[derive(Debug, Default)]
    pub(crate) struct Budget {
        /// Instructions left in the current call.
        remaining: Cell<u64>,
    }

    impl Budget {
        /// Start a fresh call budget.
        pub(crate) fn begin(&self) {
            self.remaining.set(CALL_BUDGET);
        }

        /// Charge one hook interval; `true` when the budget is exhausted.
        fn charge(&self) -> bool {
            let remaining = self.remaining.get();
            if remaining == 0 {
                return true;
            }
            self.remaining
                .set(remaining.saturating_sub(u64::from(HOOK_INTERVAL)));
            false
        }
    }

    /// Create the sandboxed state every scripting VM shares: base, `string`
    /// and `table` only, the filesystem/loader globals removed, the 16 MiB
    /// allocation ceiling and the instruction-budget hook installed.
    ///
    /// Returns the state and the per-call budget the caller resets before each
    /// script call. Shared by the mod-hook VM ([`LuaVm`]) and the enemy-script
    /// host so both enforce exactly the same sandbox.
    pub(crate) fn new_sandboxed_state() -> Result<(Lua, Rc<Budget>)> {
        let lua = Lua::new_with(StdLib::STRING | StdLib::TABLE, LuaOptions::default())
            .map_err(|err| anyhow::anyhow!("failed to create the Lua state: {err}"))?;
        {
            let globals = lua.globals();
            for name in REMOVED_GLOBALS {
                globals.set(name, Value::Nil).map_err(|err| {
                    anyhow::anyhow!("failed to remove the Lua global {name}: {err}")
                })?;
            }
        }
        lua.set_memory_limit(MEMORY_LIMIT)
            .map_err(|err| anyhow::anyhow!("failed to set the Lua memory limit: {err}"))?;
        let budget = Rc::new(Budget::default());
        let hook_budget = Rc::clone(&budget);
        lua.set_hook(
            HookTriggers::new().every_nth_instruction(HOOK_INTERVAL),
            move |_lua, _debug| {
                if hook_budget.charge() {
                    Err(mlua::Error::RuntimeError(
                        "instruction budget exceeded".to_string(),
                    ))
                } else {
                    Ok(VmState::Continue)
                }
            },
        );
        Ok((lua, budget))
    }

    /// The hook functions looked up once after every chunk has run.
    #[derive(Default)]
    struct Hooks {
        init: Option<Function>,
        room_load: Option<Function>,
        tick: Option<Function>,
        message: Option<Function>,
    }

    /// A sandboxed Lua VM bound to one open pack.
    pub struct LuaVm {
        lua: Lua,
        budget: Rc<Budget>,
        hooks: RefCell<Hooks>,
    }

    impl LuaVm {
        /// Load the pack's Lua hooks, or `None` when it has no `lua/` entries.
        ///
        /// The manifest's `lua` list selects and orders the chunks; without
        /// one, every `lua/**.lua` entry runs in lowercased-path order. A chunk
        /// that fails to load or run is logged and skipped; only a failure to
        /// create the Lua state fails the call.
        pub fn load(pack: &Pack) -> Result<Option<LuaVm>> {
            let paths = hook_paths(pack);
            if paths.is_empty() {
                return Ok(None);
            }
            budget::check_len(paths.len(), budget::MAX_LUA_CHUNKS, "lua chunk count")?;
            let (lua, budget) = new_sandboxed_state()?;

            for path in &paths {
                let bytes = match pack.read(path) {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        crate::warning!("[lua] cannot read hook {path}: {err:#}");
                        continue;
                    }
                };
                budget::check_len(
                    bytes.len(),
                    budget::MAX_LUA_CHUNK,
                    &format!("lua chunk {path} size"),
                )?;
                budget.begin();
                if let Err(err) = lua.load(&*bytes).set_name(path.clone()).exec() {
                    crate::warning!("[lua] failed to run {path}: {err}");
                }
            }

            let globals = lua.globals();
            let lookup = |name: &str| match globals.get::<Value>(name) {
                Ok(Value::Function(function)) => Some(function),
                _ => None,
            };
            let hooks = Hooks {
                init: lookup("on_init"),
                room_load: lookup("on_room_load"),
                tick: lookup("on_tick"),
                message: lookup("on_message"),
            };
            Ok(Some(Self {
                lua,
                budget,
                hooks: RefCell::new(hooks),
            }))
        }

        /// An empty VM with no pack hooks, for the setup-script authoring seam
        /// on a pack that carries no `lua/` entries: the chunk still runs in
        /// the same sandbox and the same authoring API.
        pub fn empty() -> Result<LuaVm> {
            let (lua, budget) = new_sandboxed_state()?;
            Ok(Self {
                lua,
                budget,
                hooks: RefCell::new(Hooks::default()),
            })
        }

        /// Run a setup-script chunk against `game`.
        ///
        /// The chunk is called with the `api` userdata as its first argument
        /// (`local api = ...`). Unlike the hook calls, a failure is returned
        /// to the caller: the authoring seam must not silently produce a save.
        pub fn run_setup(&self, game: &mut GameState, bytes: &[u8], name: &str) -> Result<()> {
            budget::check_len(
                bytes.len(),
                budget::MAX_LUA_CHUNK,
                &format!("setup script {name} size"),
            )?;
            let function = self
                .lua
                .load(bytes)
                .set_name(name.to_string())
                .into_function()
                .map_err(|err| anyhow::anyhow!("{name}: {err}"))?;
            self.budget.begin();
            self.lua
                .scope(|scope| {
                    let api = scope.create_userdata_ref_mut(game)?;
                    function.call::<()>(api)
                })
                .map_err(|err| anyhow::anyhow!("{name}: {err}"))
        }

        /// Run `on_init(api)` once the pack's chunks have run, before any
        /// room. A pack uses it to register things the engine reads before a
        /// session exists, such as a save/load screen.
        pub fn call_init(&self, game: &mut GameState) {
            let Some(function) = self.hooks.borrow().init.clone() else {
                return;
            };
            if let Err(err) = self.call::<Value>(&function, game, Value::Nil) {
                crate::warning!("[lua] on_init disabled: {err}");
                self.hooks.borrow_mut().init = None;
            }
        }

        /// Run `on_room_load(api)` after the room state exists.
        pub fn call_room_load(&self, game: &mut GameState, id: RoomId) {
            debug_assert_eq!(game.id, id, "the hook runs for the state's own room");
            let Some(function) = self.hooks.borrow().room_load.clone() else {
                return;
            };
            if let Err(err) = self.call::<Value>(&function, game, Value::Nil) {
                crate::warning!("[lua] on_room_load disabled: {err}");
                self.hooks.borrow_mut().room_load = None;
            }
        }

        /// Run `on_tick(api, tick)` after one fixed room tick.
        pub fn call_tick(&self, game: &mut GameState, tick: u64) {
            let Some(function) = self.hooks.borrow().tick.clone() else {
                return;
            };
            if let Err(err) = self.call::<Value>(&function, game, tick) {
                crate::warning!("[lua] on_tick disabled: {err}");
                self.hooks.borrow_mut().tick = None;
            }
        }

        /// Run `on_message(api, id)` and return the replacement id it asks for.
        ///
        /// A hook that was never defined, returns nothing (or nil), or fails
        /// with an error returns `None`, leaving the raised message untouched.
        pub fn filter_message(&self, game: &mut GameState, id: u16) -> Option<u16> {
            let function = self.hooks.borrow().message.clone()?;
            match self.call::<Option<i64>>(&function, game, id) {
                Ok(Some(value)) => Some(value.clamp(0, i64::from(u16::MAX)) as u16),
                Ok(None) => None,
                Err(err) => {
                    crate::warning!("[lua] on_message disabled: {err}");
                    self.hooks.borrow_mut().message = None;
                    None
                }
            }
        }

        /// Call one hook with the scoped `api` userdata bound to `game`.
        fn call<R: FromLuaMulti>(
            &self,
            function: &Function,
            game: &mut GameState,
            args: impl mlua::IntoLua,
        ) -> mlua::Result<R> {
            self.budget.begin();
            self.lua.scope(|scope| {
                let api = scope.create_userdata_ref_mut(game)?;
                function.call((api, args))
            })
        }
    }

    /// Run a one-shot chunk in a fresh sandbox, called as `(api, arg)`.
    ///
    /// The new-game seed uses it: the chunk sees the same authoring API as a
    /// hook, but no pack hooks are loaded and its globals are dropped after.
    pub(crate) fn run_chunk(game: &mut GameState, bytes: &[u8], name: &str, arg: u8) -> Result<()> {
        budget::check_len(bytes.len(), budget::MAX_LUA_CHUNK, &format!("{name} size"))?;
        let (lua, budget) = new_sandboxed_state()?;
        let function = lua
            .load(bytes)
            .set_name(name.to_string())
            .into_function()
            .map_err(|err| anyhow::anyhow!("{name}: {err}"))?;
        budget.begin();
        lua.scope(|scope| {
            let api = scope.create_userdata_ref_mut(game)?;
            function.call::<()>((api, arg))
        })
        .map_err(|err| anyhow::anyhow!("{name}: {err}"))
    }

    /// Evaluate a data chunk that returns a list of strings, in the sandbox
    /// and without the authoring API: `return { "Seg. 1", "Seg. 2" }`.
    pub(crate) fn eval_strings(bytes: &[u8], name: &str) -> Result<Vec<String>> {
        budget::check_len(bytes.len(), budget::MAX_LUA_CHUNK, &format!("{name} size"))?;
        let (lua, budget) = new_sandboxed_state()?;
        let function = lua
            .load(bytes)
            .set_name(name.to_string())
            .into_function()
            .map_err(|err| anyhow::anyhow!("{name}: {err}"))?;
        budget.begin();
        let table: mlua::Table = function
            .call(())
            .map_err(|err| anyhow::anyhow!("{name}: {err}"))?;
        table
            .sequence_values::<String>()
            .collect::<mlua::Result<Vec<String>>>()
            .map_err(|err| anyhow::anyhow!("{name}: {err}"))
    }

    /// The hook paths to load: the manifest's ordered list, or every
    /// `lua/**.lua` entry in lowercased-path order.
    fn hook_paths(pack: &Pack) -> Vec<String> {
        // Every layer may name its hooks: the base first, then each mod in
        // applied order, so a mod's manifest list is honoured like the base's.
        // A layer that names none contributes its own `lua/**.lua` entries in
        // lowercased-path order, which is exactly the single-pack rule.
        let mut paths: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for layer in std::iter::once(pack).chain(pack.overrides()) {
            let candidates: Vec<String> =
                match layer.manifest().filter(|manifest| !manifest.lua.is_empty()) {
                    Some(manifest) => manifest.lua.clone(),
                    None => discovered_hooks(layer.own_paths()),
                };
            for path in candidates {
                if seen.insert(path.to_ascii_lowercase()) {
                    paths.push(path);
                }
            }
        }
        paths
    }

    /// Every `lua/**.lua` entry of `paths`, in lowercased-path order.
    fn discovered_hooks<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<String> {
        let mut paths: Vec<String> = paths
            .filter(|path| path.len() > 4)
            .filter(|path| path[..4].eq_ignore_ascii_case("lua/"))
            .filter(|path| path.to_ascii_lowercase().ends_with(".lua"))
            .map(str::to_owned)
            .collect();
        paths.sort_by_key(|path| path.to_ascii_lowercase());
        paths
    }

    /// The music table row of `stage` and `room` (1-based stage, a mansion
    /// room's second visit when the options say `mansion2 = true`).
    fn music_row(stage: u8, room: u8, options: Option<&Table>) -> mlua::Result<usize> {
        let mansion2 = match options {
            Some(options) => options.get::<Option<bool>>("mansion2")?.unwrap_or(false),
            None => false,
        };
        if !(1..=crate::state::RoomId::RE1_STAGES).contains(&stage) {
            return Err(mlua::Error::RuntimeError(format!(
                "music stage {stage} is out of range (1-{})",
                crate::state::RoomId::RE1_STAGES
            )));
        }
        if room > crate::state::RoomId::MAX_ROOM {
            return Err(mlua::Error::RuntimeError(format!(
                "music room {room:#04x} is out of range"
            )));
        }
        let id = crate::state::RoomId {
            stage,
            room,
            player_flag: 0,
            mansion2: false,
        };
        if mansion2 && !id.is_mansion() {
            return Err(mlua::Error::RuntimeError(format!(
                "stage {stage} has no second visit"
            )));
        }
        Ok(id.with_visit(mansion2).table_row())
    }

    /// The author-facing API: the live game state with a fixed method set.
    impl UserData for GameState {
        fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
            // `room()` is read-only: the three hex digits of the room id (the
            // long form, `09-40`, for a generated game's own rooms).
            methods.add_method("room", |_lua, game, ()| Ok(game.id.room3()));
            // `origin()` is read-only: the room id of the original room this
            // room was made from, `room()` for a room without an origin.
            methods.add_method("origin", |_lua, game, ()| Ok(game.origin().room3()));

            // `authentic()` is read-only: whether the run was started with
            // `--authentic`, the original's item rules.
            methods.add_method("authentic", |_lua, game, ()| {
                Ok(game.player_options.authentic)
            });

            // The read-only player and room getters below are what a driver
            // script (`arklay script`) inspects between ticks; hooks may use
            // them too.

            // `player_pos()`: the player entity's `x, y, z`.
            methods.add_method("player_pos", |_lua, game, ()| {
                let [x, y, z] = game.entities[0].pos;
                Ok((x, y, z))
            });

            // `player_angle()`: the player's facing, `0..4096` per turn.
            methods.add_method("player_angle", |_lua, game, ()| {
                Ok(game.entities[0].angle & 0x0FFF)
            });

            methods.add_method("health", |_lua, game, ()| Ok(game.entities[0].health));

            // `re2_zombies()`: RE 2's enemies in play as the oracle trace's
            // `zm` field writes them (`-` for none, or outside an RE 2 room).
            methods.add_method("re2_zombies", |_lua, game, ()| {
                Ok(if game.is_re2_room {
                    game.re2.zombie_trace()
                } else {
                    "-".to_string()
                })
            });

            methods.add_method("max_health", |_lua, game, ()| Ok(game.max_health));

            // `character()`: 0 Chris/Leon, 1 Jill/Claire.
            methods.add_method("character", |_lua, game, ()| Ok(game.id.player_flag));

            // `stage()`: the room id's stage number.
            methods.add_method("stage", |_lua, game, ()| Ok(game.id.stage));

            // `camera()`: the selected camera cut.
            methods.add_method("camera", |_lua, game, ()| Ok(game.camera.current_cut));

            // `frame()`: the session's completed fixed-tick count.
            methods.add_method("frame", |_lua, game, ()| Ok(game.frame));

            // `is_re2()`: whether the room runs on the RE 2 engine.
            methods.add_method("is_re2", |_lua, game, ()| Ok(game.is_re2_room));

            // `inventory()`: the held stacks in slot order, as
            // `{ {id = ..., quantity = ...}, ... }`.
            methods.add_method("inventory", |lua, game, ()| {
                let items = lua.create_table()?;
                for (index, stack) in game.inventory.iter().enumerate() {
                    let item = lua.create_table()?;
                    item.set("id", stack.id)?;
                    item.set("quantity", stack.quantity)?;
                    items.set(index + 1, item)?;
                }
                Ok(items)
            });

            // `flag_get(bank, bit)`: in an RE 2 room, a bit of RE 2's flag
            // banks (the scripts' `ck` numbering), else of RE 1's.
            methods.add_method("flag_get", |_lua, game, (bank, bit): (u8, u8)| {
                if game.is_re2_room {
                    return Ok(game.re2_flag(bank, bit));
                }
                Ok(game
                    .flags
                    .get(usize::from(bank))
                    .is_some_and(|flags| flags.bit(bit)))
            });

            // `flag_set(bank, bit, value)`: `value` defaults to true, so
            // `api:flag_set(0, 1)` sets the bit. In an RE 2 room it writes RE 2's
            // banks, as `set_re2_flag` does.
            methods.add_method_mut(
                "flag_set",
                |_lua, game, (bank, bit, value): (u8, u8, Option<bool>)| {
                    let value = value.unwrap_or(true);
                    if game.is_re2_room {
                        game.set_re2_flag(bank, bit, u8::from(value));
                        if bank == 1 && bit == 1 {
                            game.re2.scenario_b = value;
                        }
                        return Ok(());
                    }
                    if let Some(flags) = game.flags.get_mut(usize::from(bank)) {
                        flags.apply(bit, if value { 0 } else { 1 });
                    }
                    Ok(())
                },
            );

            methods.add_method("item_count", |_lua, game, item: u8| {
                Ok(game.item_count(item))
            });

            // `give_item(item[, quantity])`: the quantity defaults to one, so
            // the original one-argument form is unchanged.
            methods.add_method_mut(
                "give_item",
                |_lua, game, (item, quantity): (u8, Option<u8>)| {
                    game.add_item(item, quantity.unwrap_or(1));
                    Ok(())
                },
            );

            methods.add_method_mut("item_remove", |_lua, game, item: u8| {
                Ok(game.item_remove(item))
            });

            // `set_item_slot(slot, id[, quantity])`: replace the stack in a
            // player slot (or drop it with id 0). An index past the held run
            // appends; the inventory compacts so no empty slot survives.
            methods.add_method_mut(
                "set_item_slot",
                |_lua, game, (slot, id, quantity): (usize, u8, Option<u8>)| {
                    let capacity = game.inventory_capacity();
                    if slot >= capacity {
                        return Err(mlua::Error::RuntimeError(format!(
                            "inventory slot {slot} is out of range (0..{capacity})"
                        )));
                    }
                    let stack = crate::game::InventoryItem {
                        id,
                        quantity: quantity.unwrap_or(1),
                    };
                    let slot = if slot < game.inventory.len() {
                        game.inventory[slot] = stack;
                        slot
                    } else {
                        game.inventory.push(stack);
                        game.inventory.len() - 1
                    };
                    // A two-slot weapon's halves hold one count.
                    if game.is_re2_room && id != 0 {
                        game.sync_re2_wide(slot);
                    }
                    game.rebuild_slots();
                    Ok(())
                },
            );

            // `set_personal_item(id[, quantity])`: RE2's eleventh slot, the
            // lighter's or the lockpick's (id 0 empties it).
            methods.add_method_mut(
                "set_personal_item",
                |_lua, game, (id, quantity): (u8, Option<u8>)| {
                    game.re2.personal_item = [id, if id == 0 { 0 } else { quantity.unwrap_or(1) }];
                    Ok(())
                },
            );

            // `set_partner_slot(slot, id[, quantity])`: replace one of
            // Rebecca's six slots (id 0 empties it).
            methods.add_method_mut(
                "set_partner_slot",
                |_lua, game, (slot, id, quantity): (usize, u8, Option<u8>)| {
                    let Some(stack) = game.rebecca_inventory.get_mut(slot) else {
                        return Err(mlua::Error::RuntimeError(format!(
                            "partner slot {slot} is out of range (0..{})",
                            crate::game::INVENTORY_SLOTS_CHRIS
                        )));
                    };
                    *stack = crate::game::InventoryItem {
                        id,
                        quantity: if id == 0 { 0 } else { quantity.unwrap_or(1) },
                    };
                    Ok(())
                },
            );

            methods.add_method_mut("clear_inventory", |_lua, game, ()| {
                game.inventory.clear();
                game.set_equipped(None);
                game.select_item(None);
                game.rebuild_slots();
                Ok(())
            });

            methods.add_method_mut("set_equipped", |_lua, game, item: Option<u8>| {
                game.set_equipped(item.filter(|item| *item != 0));
                Ok(())
            });

            methods.add_method_mut("set_equipped_weapon", |_lua, game, id: u8| {
                game.equipped_weapon_id = id;
                Ok(())
            });

            methods.add_method_mut(
                "item_box_set",
                |_lua, game, (slot, id, quantity): (usize, u8, Option<u8>)| {
                    if slot >= crate::game::ITEM_BOX_SLOTS {
                        return Err(mlua::Error::RuntimeError(format!(
                            "item box slot {slot} is out of range (0..{})",
                            crate::game::ITEM_BOX_SLOTS
                        )));
                    }
                    game.item_box[slot] = crate::game::InventoryItem {
                        id,
                        quantity: quantity.unwrap_or(1),
                    };
                    Ok(())
                },
            );

            // `set_re2_box_slot(slot, id, count[, mark])`: one of RE2's
            // `Item_boxwork` slots, the oracle's `--box`; mark 3 for a
            // two-slot weapon.
            methods.add_method_mut(
                "set_re2_box_slot",
                |_lua, game, (slot, id, count, mark): (usize, u8, u8, Option<u8>)| {
                    let Some(entry) = game.re2.item_box.get_mut(slot) else {
                        return Err(mlua::Error::RuntimeError(format!(
                            "item box slot {slot} is out of range (0..{})",
                            crate::game::itembox2::BOX_SLOTS
                        )));
                    };
                    *entry = [id, count, mark.unwrap_or(0)];
                    Ok(())
                },
            );
            // `set_re2_file(index, file)`: byte `index` of RE2's
            // `File_tag_bk` (binder `index / 8`, slot `index % 8`), the
            // oracle's `--file`; file `0xFF` clears it.
            methods.add_method_mut("set_re2_file", |_lua, game, (index, file): (usize, u8)| {
                let Some(entry) = game.re2.files.get_mut(index) else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "file slot {index} is out of range (0..{})",
                        crate::scd2::host::FILE_SLOTS
                    )));
                };
                *entry = file;
                Ok(())
            });

            // `set_re2_pad_repeat(count)`: `Pad_set`'s repeat counter
            // (`0x533938`), which a recording's start leaves at some phase of
            // the title's repeat; the setting itself isn't changed.
            methods.add_method_mut("set_re2_pad_repeat", |_lua, game, count: u8| {
                game.pad_repeat.count = count;
                Ok(())
            });

            methods.add_method_mut("item_box_clear", |_lua, game, ()| {
                game.item_box =
                    [crate::game::InventoryItem::default(); crate::game::ITEM_BOX_SLOTS];
                Ok(())
            });

            methods.add_method_mut("set_health", |_lua, game, health: i16| {
                game.entities[0].health = health;
                game.set_health_copy(health);
                Ok(())
            });

            methods.add_method_mut("set_max_health", |_lua, game, health: i16| {
                game.max_health = health;
                Ok(())
            });

            methods.add_method_mut("set_health_status", |_lua, game, status: u8| {
                game.set_health_status(status);
                Ok(())
            });

            methods.add_method_mut(
                "set_player_pos",
                |_lua, game, (x, y, z): (i32, i32, i32)| {
                    game.entities[0].pos = [x, y, z];
                    // An RE2 room's player follows the same request as a
                    // script's `pos_set`, so it holds during a session too.
                    if game.is_re2_room {
                        game.re2.pending_player.pos = Some([x, y, z]);
                        game.re2.pending_player.warp = Some([x, y, z]);
                        game.re2.player.floor = crate::sca::floor_of(y);
                    }
                    Ok(())
                },
            );

            methods.add_method_mut("set_player_angle", |_lua, game, degrees: i32| {
                game.entities[0].angle = degrees as u16 & 0x0FFF;
                if game.is_re2_room {
                    game.re2.pending_player.angle = Some(degrees as u16 & 0x0FFF);
                }
                Ok(())
            });

            // `set_character(id)`: 0 Chris, 1 Jill. The variant selects the
            // room RDT, so a script that changes it usually also picks a room
            // booted for that character.
            methods.add_method_mut("set_character", |_lua, game, id: u8| {
                let id = id & 1;
                game.id.player_flag = id;
                game.state_bytes[usize::from(crate::game::STATE_BYTE_CHARACTER)] = id;
                game.state_bytes[usize::from(crate::game::STATE_BYTE_CHARACTER_MODEL)] = id;
                game.entities[0].id = id;
                game.sync_variant_flags();
                // RE2's `pPl.Id` and `scd_var_next_pld` follow.
                game.set_re2_player_id(id);
                Ok(())
            });

            // `set_room(stage, room[, mansion2])`: authoring-only. It
            // retargets the room identity the save block records; the
            // session keeps running the room it booted, like a save written
            // while the block is edited.
            methods.add_method_mut(
                "set_room",
                |_lua, game, (stage, room, mansion2): (u8, u8, Option<bool>)| {
                    game.id.stage = stage;
                    game.id.room = room;
                    game.id = game.id.with_visit(mansion2.unwrap_or(false));
                    game.state_bytes[0] = stage;
                    game.state_bytes[1] = room;
                    // The scenario flag carries the visit into the save.
                    game.sync_variant_flags();
                    Ok(())
                },
            );

            methods.add_method_mut("set_room_camera", |_lua, game, cut: usize| {
                game.set_camera_cut(cut);
                Ok(())
            });

            // `set_file_collected(item[, value])`: the FILE-tab document item
            // ids (0x5F..=0x6E) map to the saved file bits.
            methods.add_method_mut(
                "set_file_collected",
                |_lua, game, (item, value): (u8, Option<bool>)| {
                    let Some(index) = crate::game::file_index(item) else {
                        return Err(mlua::Error::RuntimeError(format!(
                            "item 0x{item:02X} is not a file document (0x5F..=0x6E)"
                        )));
                    };
                    game.set_file_collected(index, value.unwrap_or(true));
                    Ok(())
                },
            );

            methods.add_method_mut(
                "set_item_use_flag",
                |_lua, game, (item, value): (u8, Option<bool>)| {
                    game.set_item_use_flag(item, value.unwrap_or(true));
                    Ok(())
                },
            );

            // `set_re2_flag(bank, index, value)`: one bit of RE2's flag banks;
            // the room's scripts start again from it after a setup script.
            methods.add_method_mut(
                "set_re2_flag",
                |_lua, game, (bank, index, value): (u8, u8, Option<bool>)| {
                    let value = value.unwrap_or(true);
                    game.set_re2_flag(bank, index, u8::from(value));
                    // A room's start writes `FG_STATUS_SCENARIO` from this.
                    if bank == 1 && index == 1 {
                        game.re2.scenario_b = value;
                    }
                    Ok(())
                },
            );

            // `re2_var(n)`: RE2's script variable `n` (`scd_variables`).
            methods.add_method("re2_var", |_lua, game, index: u8| {
                Ok(game.re2.vars[usize::from(index)])
            });

            // `set_re2_var(n, value)`: write RE2's script variable `n`, as a
            // script's `save` does. Variable 32 picks the player the next
            // room's load makes.
            methods.add_method_mut("set_re2_var", |_lua, game, (index, value): (u8, u16)| {
                game.re2.author_var(index, value);
                Ok(())
            });

            // `set_re2_partner_life(life)`: `saved_splayer_health`, the life
            // RE2's partner gets as a room places them.
            methods.add_method_mut("set_re2_partner_life", |_lua, game, life: i16| {
                game.re2.partner_life = life;
                Ok(())
            });

            // `set_re2_poison(poisoned, timer)`: RE2's `poison_status`, and
            // `poison_timer`: the move that finds it at 0 takes a life.
            methods.add_method_mut(
                "set_re2_poison",
                |_lua, game, (poisoned, timer): (bool, Option<u8>)| {
                    game.re2.player.poisoned = poisoned;
                    game.re2.player.poison_timer = if poisoned { timer.unwrap_or(0x1E) } else { 0 };
                    Ok(())
                },
            );

            // `re2_player()`: RE2's player character, `pPl.Id`.
            methods.add_method("re2_player", |_lua, game, ()| Ok(game.re2.pl_id));

            // `re2_change_player(id)`: `Set_room`'s change of player at once,
            // then `Pl_init`.
            methods.add_method_mut("re2_change_player", |_lua, game, id: u8| {
                let changed = crate::game::pl_change2::change_player(game, id);
                if changed {
                    crate::player2::pl_init(&mut game.re2.player);
                    crate::player2::wear_pendant(&mut game.re2);
                }
                Ok(changed)
            });

            // `set_re2_rnd(value)`: where RE2's `Rnd` stream stands, which only
            // a new game seeds and a door doesn't: for a room reached any other
            // way than the original was.
            methods.add_method_mut("set_re2_rnd", |_lua, game, value: u16| {
                game.re2.rnd = crate::zombie2::Rnd(value);
                Ok(())
            });

            // `set_re2_play_clock(seconds, frame)`: RE2's play clock, `GameSeconds`
            // and `WinMain`'s count to the next second (`FrameCurrent`: 2 a
            // frame in play, a second at 60), which run from the new game:
            // for a room reached any other way than the original was.
            methods.add_method_mut(
                "set_re2_play_clock",
                |_lua, game, (seconds, frame): (u32, u32)| {
                    game.set_re2_play_clock(seconds, frame);
                    Ok(())
                },
            );

            // `set_re2_neck_wait(count)`: `BYTE_0053a7d8`, the ticks until
            // `Pl_neck` next looks for a head to turn to. It's a static that
            // only counts, so a warp's start leaves it wherever the original's
            // boot and load left it.
            methods.add_method_mut("set_re2_neck_wait", |_lua, game, count: u8| {
                game.re2.player.neck.wait = count;
                Ok(())
            });

            // `set_re2_no_enemies({"101:0", "1", ...}, room)`: the oracle's
            // `--no-enemies`, switching off every enemy slot before each tick
            // (`GameState::apply_re2_no_enemies`) but the kept `"ROOM:SLOT"`
            // pairs (room in three hex digits, `--keep-enemy-in`) and bare `"SLOT"`s
            // (in every room, `--keep-enemy`), and with `room`
            // (`--no-enemies-room`) only in the rooms of that number, so a
            // long route compares the player alone.
            methods.add_method_mut(
                "set_re2_no_enemies",
                |_lua, game, (keep, room): (Option<Vec<String>>, Option<u8>)| {
                    let mut kept = Vec::new();
                    for entry in keep.unwrap_or_default() {
                        let parsed = match entry.split_once(':') {
                            Some((room, slot)) => u16::from_str_radix(room, 16)
                                .ok()
                                .zip(slot.parse::<usize>().ok())
                                .map(|(room, slot)| (Some(room), slot)),
                            None => entry.parse::<usize>().ok().map(|slot| (None, slot)),
                        };
                        let Some(parsed) = parsed else {
                            return Err(mlua::Error::RuntimeError(format!(
                                "set_re2_no_enemies: {entry:?} is not ROOM:SLOT or SLOT"
                            )));
                        };
                        kept.push(parsed);
                    }
                    game.re2_no_enemies = Some(crate::game::Re2NoEnemies { keep: kept, room });
                    Ok(())
                },
            );

            // `set_re2_clock(pass, digit)`: the clock's work (the
            // self-destruct count down, an extra mode's count up) in a room
            // it already runs in: the pass in the second and the last
            // place's digit, as a recording's `clk` has them after variable
            // 35.
            methods.add_method_mut("set_re2_clock", |_lua, game, (pass, digit): (i16, i16)| {
                // A recording's pass runs 0 to 30 and its last place's
                // counter no further.
                if !(0..=30).contains(&pass) || !(0..=30).contains(&digit) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "set_re2_clock: pass {pass} and digit {digit} are not 0 to 30"
                    )));
                }
                game.set_re2_clock(pass, digit);
                Ok(())
            });

            // `set_re2_enemy_dest("ROOM:SLOT", x, z)`: the `Dest` the next
            // zombie placed in that slot of that room starts with, which the
            // original takes from whatever its new work's memory held, for a
            // run whose memory `crate::heap2` doesn't know (a warp, a save).
            methods.add_method_mut(
                "set_re2_enemy_dest",
                |_lua, game, (pair, x, z): (String, i16, i16)| {
                    let parsed = pair.split_once(':').and_then(|(room, slot)| {
                        Some((
                            u16::from_str_radix(room, 16).ok()?,
                            slot.parse::<usize>().ok()?,
                        ))
                    });
                    let Some((room, slot)) = parsed else {
                        return Err(mlua::Error::RuntimeError(format!(
                            "set_re2_enemy_dest: {pair:?} is not ROOM:SLOT"
                        )));
                    };
                    game.re2_enemy_dest.push((room, slot, [x, z]));
                    Ok(())
                },
            );

            // `set_re2_enemy_speed("ROOM:SLOT", x, y, z)`: the speeds the next
            // zombie placed in that slot of that room starts with, which the
            // original takes from whatever its new work's memory held.
            methods.add_method_mut(
                "set_re2_enemy_speed",
                |_lua, game, (pair, x, y, z): (String, i16, i16, i16)| {
                    let parsed = pair.split_once(':').and_then(|(room, slot)| {
                        Some((
                            u16::from_str_radix(room, 16).ok()?,
                            slot.parse::<usize>().ok()?,
                        ))
                    });
                    let Some((room, slot)) = parsed else {
                        return Err(mlua::Error::RuntimeError(format!(
                            "set_re2_enemy_speed: {pair:?} is not ROOM:SLOT"
                        )));
                    };
                    game.re2_enemy_speed.push((room, slot, [x, y, z]));
                    Ok(())
                },
            );

            // `set_re2_root_stack(along_z, edge_x, edge_z, next_x, next_z,
            // first_x, first_z, second_x, second_z)`: the nine words of
            // `kara_rootck2`'s frame that a search with no route takes
            // `Dest` from, as a recording's `rk` lists them.
            methods.add_method_mut(
                "set_re2_root_stack",
                |_lua, game, words: mlua::Variadic<i64>| {
                    let words: Vec<i32> = words.iter().map(|word| *word as i32).collect();
                    let Ok(words) = <[i32; 9]>::try_from(words) else {
                        return Err(mlua::Error::RuntimeError(
                            "set_re2_root_stack: nine words, as a trace's rk lists them".into(),
                        ));
                    };
                    game.re2.root_stack = crate::zombie2::RootStack::from_words(words);
                    Ok(())
                },
            );

            // `set_re2_enemy_life_u("ROOM:SLOT", value)`: the `D_life_u` the next
            // character placed in that slot of that room starts with, which the
            // original takes from whatever its new work's memory held.
            methods.add_method_mut(
                "set_re2_enemy_life_u",
                |_lua, game, (pair, value): (String, u8)| {
                    let parsed = pair.split_once(':').and_then(|(room, slot)| {
                        Some((
                            u16::from_str_radix(room, 16).ok()?,
                            slot.parse::<usize>().ok()?,
                        ))
                    });
                    let Some((room, slot)) = parsed else {
                        return Err(mlua::Error::RuntimeError(format!(
                            "set_re2_enemy_life_u: {pair:?} is not ROOM:SLOT"
                        )));
                    };
                    game.re2_enemy_life_u.push((room, slot, value));
                    Ok(())
                },
            );

            // `set_re2_enemy_spl("ROOM:SLOT", l_spl, dir_spl)`: the `L_spl` and
            // `Dir_spl` the next enemy another one makes in that slot of that
            // room starts with, which the original leaves as its new work's
            // memory held them.
            methods.add_method_mut(
                "set_re2_enemy_spl",
                |_lua, game, (pair, l_spl, dir_spl): (String, u32, Option<u16>)| {
                    let parsed = pair.split_once(':').and_then(|(room, slot)| {
                        Some((
                            u16::from_str_radix(room, 16).ok()?,
                            slot.parse::<usize>().ok()?,
                        ))
                    });
                    let Some((room, slot)) = parsed else {
                        return Err(mlua::Error::RuntimeError(format!(
                            "set_re2_enemy_spl: {pair:?} is not ROOM:SLOT"
                        )));
                    };
                    let spl = (l_spl, dir_spl.unwrap_or(0));
                    game.re2_enemy_spl.push((room, slot, spl));
                    Ok(())
                },
            );

            // `set_re2_enemy_var("ROOM:SLOT", index, value)`: a script variable
            // of the next zombie placed in that slot of that room.
            methods.add_method_mut(
                "set_re2_enemy_var",
                |_lua, game, (pair, index, value): (String, usize, i32)| {
                    let parsed = pair.split_once(':').and_then(|(room, slot)| {
                        Some((
                            u16::from_str_radix(room, 16).ok()?,
                            slot.parse::<usize>().ok()?,
                        ))
                    });
                    let Some((room, slot)) = parsed else {
                        return Err(mlua::Error::RuntimeError(format!(
                            "set_re2_enemy_var: {pair:?} is not ROOM:SLOT"
                        )));
                    };
                    game.re2_enemy_vars.push((room, slot, index, value));
                    Ok(())
                },
            );

            // `set_re2_sce_rnd(value)`: the same for `Sce_rnd_set`'s state.
            methods.add_method_mut("set_re2_sce_rnd", |_lua, game, value: u32| {
                game.re2.random = value;
                Ok(())
            });

            // `set_flag_bank(bank, bytes)`: the raw bytes of one bank, from a
            // Lua string or a sequence table of byte values, for state the
            // named methods do not reach.
            methods.add_method_mut("set_flag_bank", |_lua, game, (bank, value): (u8, Value)| {
                let Some(flags) = game.flags.get_mut(usize::from(bank)) else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "flag bank {bank} is out of range (0..{})",
                        crate::game::FLAG_BANK_COUNT
                    )));
                };
                let raw: Vec<u8> = match value {
                    Value::String(text) => text.as_bytes().to_vec(),
                    Value::Table(table) => table
                        .sequence_values::<u8>()
                        .collect::<mlua::Result<Vec<u8>>>()?,
                    other => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "set_flag_bank expects a string or table of bytes, got {}",
                            other.type_name()
                        )));
                    }
                };
                let count = raw.len().min(crate::game::FLAG_BANK_BYTES);
                flags.bytes_mut()[..count].copy_from_slice(&raw[..count]);
                Ok(())
            });

            // `set_music_group(group, { { track, loop }, ... })` defines one
            // preset of up to three tracks. The track id names `bgm/<id:03x>`;
            // the group id is a logical preset, not a file.
            methods.add_method_mut(
                "set_music_group",
                |_lua, game, (group, tracks): (u8, Table)| {
                    let mut value = crate::music::MusicGroup::default();
                    for (count, entry) in tracks.sequence_values::<Table>().enumerate() {
                        let entry = entry?;
                        if count >= crate::game::BGM_CHANNELS {
                            return Err(mlua::Error::RuntimeError(
                                "a music group has at most three tracks".to_string(),
                            ));
                        }
                        let track: u16 = entry.get(1)?;
                        let looped: Option<bool> = entry.get(2)?;
                        value.tracks[count] = Some(track);
                        value.loops[count] = looped.unwrap_or(false);
                    }
                    game.music
                        .set_group(group, value)
                        .map_err(|err| mlua::Error::RuntimeError(err.to_string()))
                },
            );

            // `set_flag_name(bank, bit, name[, description])` names a bit of a
            // game bank for the debug menu (`game/flags.lua`).
            methods.add_method_mut(
                "set_flag_name",
                |_lua, game, (bank, bit, name, description): (u8, u8, String, Option<String>)| {
                    if usize::from(bank) >= crate::game::FLAG_BANK_COUNT {
                        return Err(mlua::Error::RuntimeError(format!(
                            "set_flag_name: no flag bank {bank}"
                        )));
                    }
                    game.flag_names
                        .add(bank, bit, &name, description.as_deref().unwrap_or(""));
                    Ok(())
                },
            );

            // `set_room_music(stage, room, { group, ... }[, { mansion2 = true }])`
            // replaces a room's up-to-four group variants. Stage is the
            // 1-based stage digit; `mansion2` names a mansion room's second
            // visit, which has a row of its own.
            methods.add_method_mut(
                "set_room_music",
                |_lua, game, (stage, room, groups, options): (u8, u8, Table, Option<Table>)| {
                    let row = music_row(stage, room, options.as_ref())?;
                    let groups = groups
                        .sequence_values::<u8>()
                        .collect::<mlua::Result<Vec<_>>>()?;
                    game.music
                        .set_room(row, usize::from(room), &groups)
                        .map_err(|err| mlua::Error::RuntimeError(err.to_string()))
                },
            );

            // `set_room_music_state(stage, room, state[, { mansion2 = true }])`
            // writes the saved per-room byte (group variant, mode and channel
            // mask).
            methods.add_method_mut(
                "set_room_music_state",
                |_lua, game, (stage, room, state, options): (u8, u8, u8, Option<Table>)| {
                    let row = music_row(stage, room, options.as_ref())?;
                    game.room_bgm[row * 32 + usize::from(room)] = state;
                    Ok(())
                },
            );

            methods.add_method_mut(
                "set_state_byte",
                |_lua, game, (index, value): (usize, u8)| {
                    let Some(byte) = game.state_bytes.get_mut(index) else {
                        return Err(mlua::Error::RuntimeError(format!(
                            "state byte {index} is out of range (0..{})",
                            crate::game::STATE_BYTES
                        )));
                    };
                    *byte = value;
                    Ok(())
                },
            );

            methods.add_method_mut("kill_event", |_lua, game, slot: u8| {
                game.pending_event_requests
                    .push(crate::scd::host::EventRequest::Kill(slot));
                Ok(())
            });

            methods.add_method_mut("message", |_lua, game, id: u16| {
                game.show_message_word(id, MESSAGE_PAUSE);
                Ok(())
            });

            // `register_save_screen(entry)`: the pack entry the engine runs
            // as the save/load screen instead of the ported original; `nil`
            // clears a registration. The entry is read when a screen opens, so
            // a missing one falls back with a warning rather than failing here.
            methods.add_method_mut(
                "register_save_screen",
                |_lua, game, entry: Option<String>| {
                    match entry {
                        Some(entry) if entry.is_empty() => {
                            return Err(mlua::Error::RuntimeError(
                                "register_save_screen needs a pack entry path".to_string(),
                            ));
                        }
                        Some(entry) if entry.contains('\0') => {
                            return Err(mlua::Error::RuntimeError(
                                "register_save_screen entry contains a NUL byte".to_string(),
                            ));
                        }
                        Some(entry) => game.save_screen = Some(entry),
                        None => game.save_screen = None,
                    }
                    Ok(())
                },
            );

            methods.add_method("log", |_lua, _game, text: mlua::String| {
                eprintln!("[lua] {}", text.to_string_lossy());
                Ok(())
            });
        }
    }
}

pub use imp::LuaVm;

pub(crate) use imp::run_chunk;
pub(crate) use imp::{Budget, new_sandboxed_state};

mod scripts {
    include!(concat!(env!("OUT_DIR"), "/game_scripts.rs"));
}
/// The checked-in game scripts (`games/re1/game/**.lua`) as `(entry, source)`
/// pairs. `pack convert game` packs them; a pack that predates them falls back to
/// these copies.
pub use scripts::GAME_SCRIPTS;

/// The pack entry that seeds a new game's start inventory.
pub const NEW_GAME_ENTRY: &str = "game/new_game.lua";

/// Seed a new game's start inventory from the pack's [`NEW_GAME_ENTRY`].
///
/// The chunk is called as `(api, character)` over the live new-game state,
/// after [`seed_initial_state`]. A pack without the entry runs the checked-in
/// copy; a mod's script that fails is logged and the checked-in copy runs
/// instead, over a re-cleared inventory, so a new game always starts with
/// items.
pub fn seed_new_game_inventory(
    pack: &crate::pack::Pack,
    game: &mut crate::game::GameState,
    character: u8,
) {
    let builtin = GAME_SCRIPTS
        .iter()
        .find(|(entry, _)| *entry == NEW_GAME_ENTRY)
        .map(|(_, source)| source.as_bytes())
        .expect("build.rs embeds game/new_game.lua");
    let partner = game.rebecca_inventory;
    if pack.contains(NEW_GAME_ENTRY) {
        match pack.read(NEW_GAME_ENTRY) {
            Ok(bytes) => match imp::run_chunk(game, &bytes, NEW_GAME_ENTRY, character) {
                Ok(()) => return,
                Err(err) => crate::warning!("[lua] {err}; using the shipped start items"),
            },
            Err(err) => crate::warning!("[lua] cannot read {NEW_GAME_ENTRY}: {err:#}"),
        }
        game.inventory.clear();
        game.rebuild_slots();
        game.rebecca_inventory = partner;
    }
    if let Err(err) = imp::run_chunk(game, builtin, NEW_GAME_ENTRY, character) {
        crate::warning!("[lua] built-in {NEW_GAME_ENTRY}: {err}");
    }
}

/// Seed the shipped fresh-state data from the pack's
/// [`crate::music::INITIAL_STATE_ENTRY`].
///
/// A new game keeps the item box it writes; direct room/headless boots clear
/// the box afterwards. The chunk runs over a snapshot of the state; a failing
/// pack script is rolled back and the embedded copy runs instead, so a broken
/// mod cannot leave a half-written room-BGM table or item box behind.
pub fn seed_initial_state(
    pack: &crate::pack::Pack,
    game: &mut crate::game::GameState,
    character: u8,
) {
    let builtin = GAME_SCRIPTS
        .iter()
        .find(|(entry, _)| *entry == crate::music::INITIAL_STATE_ENTRY)
        .map(|(_, source)| source.as_bytes())
        .expect("build.rs embeds game/initial_state.lua");
    let before = game.clone();
    if pack.contains(crate::music::INITIAL_STATE_ENTRY) {
        match pack.read(crate::music::INITIAL_STATE_ENTRY) {
            Ok(bytes) => {
                match imp::run_chunk(game, &bytes, crate::music::INITIAL_STATE_ENTRY, character) {
                    Ok(()) => return,
                    Err(err) => {
                        crate::warning!("[lua] {err}; using the shipped new-game state");
                        *game = before.clone();
                    }
                }
            }
            Err(err) => {
                crate::warning!(
                    "[lua] cannot read {}: {err:#}",
                    crate::music::INITIAL_STATE_ENTRY
                );
                *game = before.clone();
            }
        }
    }
    if let Err(err) = imp::run_chunk(game, builtin, crate::music::INITIAL_STATE_ENTRY, character) {
        crate::warning!(
            "[lua] built-in {}: {err}",
            crate::music::INITIAL_STATE_ENTRY
        );
    }
}

/// The pack entry that names the debug ROOM SELECT's stage tabs.
pub const STAGE_NAMES_ENTRY: &str = "game/stages.lua";

/// The stage tab names the pack gives, from its [`STAGE_NAMES_ENTRY`]: a
/// chunk returning the names in stage order (`return { "Seg. 1", "Seg. 2" }`,
/// stage 1 first). Empty for a pack without the entry, or whose entry fails
/// (logged): the tabs then take the language's stage names.
pub fn stage_names(pack: &crate::pack::Pack) -> Vec<String> {
    if !pack.contains(STAGE_NAMES_ENTRY) {
        return Vec::new();
    }
    let names = pack
        .read(STAGE_NAMES_ENTRY)
        .map_err(|err| anyhow::anyhow!("cannot read {STAGE_NAMES_ENTRY}: {err:#}"))
        .and_then(|bytes| imp::eval_strings(&bytes, STAGE_NAMES_ENTRY));
    names.unwrap_or_else(|err| {
        eprintln!("[lua] {err}; using the language's stage names");
        Vec::new()
    })
}

/// Resolve a sandboxed `require(name)` to a lowercased pack entry, or `None`
/// when no candidate exists (by `contains`) or the path escapes the pack root.
///
/// `name` is a pack path with the `.lua` suffix optional: `/a/b` is absolute
/// from the pack root, `./b` and `../a/b` are relative to `base_dir` (the
/// requiring module's directory), and a bare `a/b` is tried as an exact entry
/// first and relative to `base_dir` second.
pub(crate) fn resolve_module(
    contains: impl Fn(&str) -> bool,
    base_dir: &str,
    name: &str,
) -> Option<String> {
    if name.is_empty() || name.contains('\0') {
        return None;
    }
    let rooted = name.starts_with('/');
    let relative = name.starts_with("./") || name.starts_with("../");
    let raw = name.trim_start_matches('/');
    let mut candidates: Vec<String> = Vec::new();
    if rooted {
        candidates.push(raw.to_string());
    } else if relative {
        candidates.push(join_path(base_dir, raw));
    } else {
        candidates.push(raw.to_string());
        candidates.push(join_path(base_dir, raw));
    }
    for candidate in candidates {
        let candidate = if candidate.to_ascii_lowercase().ends_with(".lua") {
            candidate
        } else {
            format!("{candidate}.lua")
        };
        let Some(normalized) = normalize_path(&candidate) else {
            continue;
        };
        if contains(&normalized) {
            return Some(normalized);
        }
    }
    None
}

/// `base/name`, or `name` from the pack root when `base` is empty.
fn join_path(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_string()
    } else {
        format!("{base}/{name}")
    }
}

/// The directory part of a pack entry (`enemy/20/enemy.lua` -> `enemy/20`).
pub(crate) fn dir_of(path: &str) -> String {
    path.rsplit_once('/')
        .map_or(String::new(), |(dir, _)| dir.to_string())
}

/// Normalize `/`-separated path segments and lowercase the result.
/// Returns `None` for an empty path or one escaping the pack root.
fn normalize_path(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/").to_ascii_lowercase())
}

/// The save/load screen entry a pack's scripts register, if any.
///
/// The app needs the registration before any session exists (the title's LOAD
/// GAME and the load screen both run first), so this loads the pack's hooks in
/// a throwaway VM and runs `on_init` over a scratch state. Only a
/// registration is read from it: the state is dropped, and every session keeps
/// its own VM and its own state.
pub fn registered_save_screen(pack: &crate::pack::Pack) -> Option<String> {
    let vm = match LuaVm::load(pack) {
        Ok(Some(vm)) => vm,
        Ok(None) => return None,
        Err(err) => {
            crate::warning!("warning: Lua hooks unavailable: {err:#}");
            return None;
        }
    };
    let mut probe = crate::game::GameState::default();
    vm.call_init(&mut probe);
    probe.save_screen
}

/// Compile a Lua source entry without running it, for the pack verifier.
///
/// The check the engine's reader performs is "the sandboxed state can compile
/// this chunk"; the source-size cap is applied by the caller.
pub fn verify_source(bytes: &[u8]) -> anyhow::Result<()> {
    crate::budget::check_len(bytes.len(), crate::budget::MAX_LUA_CHUNK, "lua source")?;
    let (lua, _budget) = new_sandboxed_state()?;
    lua.load(bytes)
        .into_function()
        .map_err(|err| anyhow::anyhow!("lua compile: {err}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::budget;
    use crate::game::GameState;
    use crate::pack::Pack;

    #[test]
    fn a_packs_stage_names_come_from_its_stages_script() {
        let none = pack(&[]);
        assert!(stage_names(&none).is_empty());
        let named = pack(&[(
            STAGE_NAMES_ENTRY,
            b"-- tabs
local names = {}
for n = 1, 3 do names[n] = 'Seg. ' .. n end
return names",
        )]);
        assert_eq!(stage_names(&named), ["Seg. 1", "Seg. 2", "Seg. 3"]);
        // A script that fails, or returns no names, leaves the language's.
        let broken = pack(&[(STAGE_NAMES_ENTRY, b"return nope(")]);
        assert!(stage_names(&broken).is_empty());
        let wrong = pack(&[(STAGE_NAMES_ENTRY, b"return 7")]);
        assert!(stage_names(&wrong).is_empty());
        let runaway = pack(&[(STAGE_NAMES_ENTRY, b"while true do end")]);
        assert!(stage_names(&runaway).is_empty());
    }

    /// Build an in-memory pack from the given `(path, bytes)` entries.
    fn pack(entries: &[(&str, &[u8])]) -> Pack {
        use crate::pack::PackWriter;

        let mut writer = PackWriter::new();
        for (path, data) in entries {
            writer.add(path, data.to_vec()).unwrap();
        }
        Pack::from_bytes(writer.to_bytes().unwrap()).unwrap()
    }

    fn lua_pack(manifest_lua: &[&str], scripts: &[(&str, &str)]) -> Pack {
        use crate::manifest;

        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        let manifest = manifest::Manifest {
            kind: manifest::PackKind::Mod,
            base: Some("re1".to_string()),
            lua: manifest_lua.iter().map(|path| path.to_string()).collect(),
            ..manifest::Manifest::base("demo")
        };
        entries.push((manifest::ENTRY.to_string(), manifest.render().into_bytes()));
        for (path, source) in scripts {
            entries.push(((*path).to_string(), source.as_bytes().to_vec()));
        }
        let borrowed: Vec<(&str, &[u8])> = entries
            .iter()
            .map(|(path, data)| (path.as_str(), data.as_slice()))
            .collect();
        pack(&borrowed)
    }

    #[test]
    fn a_broken_initial_state_falls_back_to_the_embedded_copy() {
        let pack = pack(&[(crate::music::INITIAL_STATE_ENTRY, b"error('boom')")]);
        let mut game = GameState::default();
        seed_initial_state(&pack, &mut game, 0);
        assert_eq!(game.room_bgm[0], 0x40);
        assert_eq!(game.item_box[0].id, 0x0B);
        assert_eq!(game.item_box[0].quantity, 15);
        assert_eq!(game.flags[7].bytes()[3], 0xBF);
    }

    /// A setup hands the count-up clock a pass and a digit of 0 to 30, as a
    /// recording's `clk` has them; anything else is refused.
    #[test]
    fn a_setups_clock_takes_a_pass_and_a_digit_of_0_to_30() {
        let vm = LuaVm::empty().unwrap();
        let mut game = GameState::default();
        let ok = b"local api = ... api:set_re2_clock(30, 30)";
        vm.run_setup(&mut game, ok, "ok").unwrap();
        for bad in ["31, 0", "0, 31", "-1, 0", "0, -1"] {
            let chunk = format!("local api = ... api:set_re2_clock({bad})");
            let refused = vm.run_setup(&mut game, chunk.as_bytes(), "bad");
            assert!(refused.is_err(), "{bad}");
        }
    }

    #[test]
    fn music_api_builds_groups_rooms_and_state() {
        let source = br#"
            local api = ...
            api:set_music_group(0x0B, { { 0x013, true } })
            api:set_music_group(0x09, {})
            api:set_room_music(1, 0x00, { 0x0B, 0x09 })
            api:set_room_music_state(1, 0x00, 0x40)
        "#;
        let mut game = GameState::default();
        run_chunk(&mut game, source, "music.lua", 0).unwrap();
        assert_eq!(game.music.group(0x0B).unwrap().tracks[0], Some(0x013));
        assert!(game.music.group(0x0B).unwrap().loops[0]);
        assert_eq!(game.music.group(0x09).unwrap().tracks, [None; 3]);
        assert_eq!(game.music.group_for(0, 0x00, 0x08), Some(0x0B));
        assert_eq!(game.music.group_for(0, 0x00, 0x09), Some(0x09));
        assert_eq!(game.room_bgm[0], 0x40);
    }

    #[test]
    fn on_init_registers_a_save_screen_for_the_app_and_the_session() {
        let source = r#"
function on_init(api)
    api:register_save_screen("script/mine.lua")
end
"#;
        let pack = lua_pack(&["lua/init.lua"], &[("lua/init.lua", source)]);
        // The app reads the registration from a throwaway VM and state.
        assert_eq!(
            registered_save_screen(&pack).as_deref(),
            Some("script/mine.lua")
        );

        // A session's own VM runs the same hook over its live state.
        let vm = LuaVm::load(&pack).unwrap().expect("a Lua VM");
        let mut game = GameState::default();
        assert_eq!(game.save_screen, None);
        vm.call_init(&mut game);
        assert_eq!(game.save_screen.as_deref(), Some("script/mine.lua"));
        // `nil` clears a registration.
        let clear = lua_pack(
            &["lua/init.lua"],
            &[(
                "lua/init.lua",
                "function on_init(api) api:register_save_screen(nil) end",
            )],
        );
        let vm = LuaVm::load(&clear).unwrap().expect("a Lua VM");
        let mut game = GameState::default();
        game.save_screen = Some("script/mine.lua".to_string());
        vm.call_init(&mut game);
        assert_eq!(game.save_screen, None);
        assert!(registered_save_screen(&clear).is_none());
    }

    #[test]
    fn register_save_screen_rejects_a_bad_entry() {
        let pack = lua_pack(
            &["lua/init.lua"],
            &[(
                "lua/init.lua",
                "function on_init(api) api:register_save_screen(\"\") end",
            )],
        );
        let vm = LuaVm::load(&pack).unwrap().expect("a Lua VM");
        let mut game = GameState::default();
        // The failure disables the hook rather than failing the session.
        vm.call_init(&mut game);
        assert_eq!(game.save_screen, None);
    }

    #[test]
    fn every_layer_contributes_its_hooks() {
        // A mod's manifest `lua` list is honoured like the base's, and a layer
        // that names none contributes its discovered `lua/` entries: the mod
        // layer in the repository keeps its `mod.lua` at the pack root and
        // names it, so this is the rule it relies on.
        use crate::manifest::{Manifest, PackKind};
        use crate::pack::PackWriter;

        let dir = std::env::temp_dir();
        let tag = std::process::id();
        // Only the last chunk may define `on_room_load`: the hooks are single
        // globals, so each chunk's definition replaces the previous one. The
        // order the chunks ran in is what the test reads.
        let chunk_a = "order = (order or \"\") .. \"a\"\n";
        let chunk_b = "order = (order or \"\") .. \"b\"\n\
                       function on_room_load(api)\n\
                           api:flag_set(0, 1, order == \"ab\")\n\
                       end\n";
        let mut base_writer = PackWriter::new();
        base_writer
            .add(
                crate::manifest::ENTRY,
                Manifest {
                    id: "re1".to_string(),
                    kind: PackKind::Base,
                    ..Manifest::base("re1")
                }
                .render()
                .into_bytes(),
            )
            .unwrap();
        let base_path = dir.join(format!("arklay-hooks-base-{tag}.akpak"));
        base_writer.write(&base_path).unwrap();

        let mut layer_paths = Vec::new();
        for (index, (id, lua_list, source)) in [
            ("a", vec!["lua/a.lua".to_string()], chunk_a),
            ("b", Vec::new(), chunk_b),
        ]
        .into_iter()
        .enumerate()
        {
            let mut writer = PackWriter::new();
            writer
                .add(
                    crate::manifest::ENTRY,
                    Manifest {
                        id: id.to_string(),
                        kind: PackKind::Mod,
                        base: Some("re1".to_string()),
                        load_order: index as i32 * 10,
                        lua: lua_list,
                        ..Manifest::base(id)
                    }
                    .render()
                    .into_bytes(),
                )
                .unwrap();
            writer
                .add(&format!("lua/{id}.lua"), source.as_bytes().to_vec())
                .unwrap();
            let path = dir.join(format!("arklay-hooks-{id}-{tag}.akpak"));
            writer.write(&path).unwrap();
            layer_paths.push(path);
        }
        let layered = Pack::open_layered(&base_path, &layer_paths).unwrap();
        let vm = LuaVm::load(&layered).unwrap().expect("a Lua VM");
        let mut game = GameState::default();
        let id = game.id;
        vm.call_room_load(&mut game, id);
        assert!(
            game.flags[0].bit(1),
            "the named hook and the discovered one both ran, in layer order"
        );
        for path in layer_paths {
            let _ = std::fs::remove_file(path);
        }
        let _ = std::fs::remove_file(base_path);
    }

    #[test]
    fn a_pack_without_lua_entries_has_no_vm() {
        let pack = pack(&[(
            "manifest.toml",
            b"format = 1\nid = \"x\"\nkind = \"base\"\n",
        )]);
        assert!(LuaVm::load(&pack).unwrap().is_none());
    }

    #[test]
    fn chunks_run_in_manifest_order_then_discovery_order() {
        // Both chunks append their tag to a shared global and the second one
        // reports the final tag through room flags; the manifest chooses which
        // chunk runs first.
        let hook = r#"
order = (order or "") .. "a"

function on_room_load(api)
    api:flag_set(0, 1, order == "ab")
    api:flag_set(0, 2, order == "ba")
end
"#;
        let append_b = r#"order = (order or "") .. "b""#;
        let manifest_pack = lua_pack(
            &["lua/b.lua", "lua/a.lua"],
            &[("lua/a.lua", hook), ("lua/b.lua", append_b)],
        );
        let vm = LuaVm::load(&manifest_pack).unwrap().expect("a Lua VM");
        let mut game = GameState::default();
        let id = game.id;
        vm.call_room_load(&mut game, id);
        assert!(game.flags[0].bit(2), "the manifest list reversed the order");
        assert!(!game.flags[0].bit(1));

        // Without a list the lowercased path order wins.
        let discovered_pack = lua_pack(&[], &[("lua/b.lua", append_b), ("lua/a.lua", hook)]);
        let vm = LuaVm::load(&discovered_pack).unwrap().expect("a Lua VM");
        let mut game = GameState::default();
        let id = game.id;
        vm.call_room_load(&mut game, id);
        assert!(game.flags[0].bit(1), "discovery sorts a before b");
    }

    #[test]
    fn hooks_expose_room_flags_items_kills_messages_and_logs() {
        let source = r#"
function on_room_load(api)
    api:log("room " .. api:room())
    assert(api:flag_get(0, 3) == false)
    api:flag_set(0, 3, true)
    assert(api:flag_get(0, 3) == true)
    api:flag_set(0, 3, false)
    assert(api:flag_get(0, 3) == false)
    api:flag_set(0, 3, true)
    api:give_item(0x0B)
    api:give_item(0x0B)
end

function on_tick(api, tick)
    if tick >= 3 then
        api:kill_event(2)
        api:message(9)
        api:item_remove(0x0B)
    end
end

function on_message(api, id)
    return id + 1
end
"#;
        let pack = lua_pack(&["lua/hooks.lua"], &[("lua/hooks.lua", source)]);
        let vm = LuaVm::load(&pack).unwrap().expect("a Lua VM");

        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("1000").unwrap();
        let id = game.id;
        vm.call_room_load(&mut game, id);
        assert!(game.flags[0].bit(3));
        assert_eq!(game.item_count(0x0B), 2);

        vm.call_tick(&mut game, 1);
        assert!(game.message.id.is_none(), "the tick hook waited for tick 3");
        assert!(game.pending_event_requests.is_empty());

        vm.call_tick(&mut game, 3);
        assert_eq!(
            game.pending_event_requests,
            [crate::scd::host::EventRequest::Kill(2)]
        );
        assert_eq!(game.message.id, Some(9));
        assert_eq!(game.item_count(0x0B), 0, "item_remove clears the slot");

        assert_eq!(vm.filter_message(&mut game, 9), Some(10));
        assert_eq!(vm.filter_message(&mut game, 9), Some(10));
    }

    #[test]
    fn flag_hooks_use_re2s_banks_in_an_re2_room() {
        let source = r#"
function on_room_load(api)
    assert(api:flag_get(4, 0) == false)
    api:flag_set(4, 0, true)
    assert(api:flag_get(4, 0) == true)
    -- The message's own state, bank 11's 24 to 31.
    api:set_re2_flag(11, 31)
    assert(api:flag_get(11, 31) == true)
    api:flag_set(11, 31, false)
    assert(api:flag_get(11, 31) == false)
    api:flag_set(8, 9)
    api:flag_set(4, 3, false)
end
"#;
        let pack = lua_pack(&["lua/hooks.lua"], &[("lua/hooks.lua", source)]);
        let vm = LuaVm::load(&pack).unwrap().expect("a Lua VM");
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.re2.set_flag(4, 3, 1);
        let id = game.id;
        vm.call_room_load(&mut game, id);
        // 108's extinguish raises 4:0 (`set(4, 0, 1)`), the scripts' numbering.
        assert!(game.re2.flag(4, 0));
        assert!(game.re2.flag(8, 9));
        assert!(!game.re2.flag(4, 3));
        assert!(!game.flags[4].bit(0), "RE 1's banks are left alone");
    }

    #[test]
    fn hooks_read_whether_the_run_is_authentic() {
        let source = r#"
function on_room_load(api)
    api:set_max_health(api:authentic() and 1 or 2)
end
"#;
        let pack = lua_pack(&["lua/authentic.lua"], &[("lua/authentic.lua", source)]);
        let vm = LuaVm::load(&pack).unwrap().expect("a Lua VM");

        let mut game = GameState::default();
        let id = crate::state::RoomId::parse("1000").unwrap();
        game.id = id;
        vm.call_room_load(&mut game, id);
        assert_eq!(game.max_health, 2, "a default run is not authentic");

        game.player_options.authentic = true;
        vm.call_room_load(&mut game, id);
        assert_eq!(game.max_health, 1, "--authentic reaches the hooks");
    }

    #[test]
    fn the_sandbox_removes_the_nondeterministic_libraries() {
        let source = r#"
function on_room_load(api)
    assert(os == nil, "os")
    assert(io == nil, "io")
    assert(package == nil, "package")
    assert(debug == nil, "debug")
    assert(coroutine == nil, "coroutine")
    assert(math == nil, "math")
    assert(dofile == nil, "dofile")
    assert(loadfile == nil, "loadfile")
    assert(load == nil, "load")
    assert(collectgarbage == nil, "collectgarbage")
    assert(type(string.upper) == "function", "string")
    assert(type(table.insert) == "function", "table")
    assert(type(print) == "function", "base")
    api:flag_set(0, 4, true)
end
"#;
        let pack = lua_pack(&["lua/sandbox.lua"], &[("lua/sandbox.lua", source)]);
        let vm = LuaVm::load(&pack).unwrap().expect("a Lua VM");
        let mut game = GameState::default();
        let id = game.id;
        vm.call_room_load(&mut game, id);
        assert!(
            game.flags[0].bit(4),
            "the sandbox hook ran with only base/string/table"
        );
    }

    #[test]
    fn the_memory_limit_stops_a_runaway_allocation() {
        let source = r#"
function on_tick(api, tick)
    local huge = string.rep("x", 64 * 1024 * 1024)
    api:flag_set(0, 6, true)
    _ = huge
end
"#;
        let pack = lua_pack(&["lua/memory.lua"], &[("lua/memory.lua", source)]);
        let vm = LuaVm::load(&pack).unwrap().expect("a Lua VM");
        let mut game = GameState::default();
        vm.call_tick(&mut game, 1);
        assert!(
            !game.flags[0].bit(6),
            "the allocation must fail before the flag write"
        );
        // The failed call disables the hook, so it cannot retry the allocation.
        vm.call_tick(&mut game, 2);
        assert!(!game.flags[0].bit(6));
    }

    #[test]
    fn a_failing_call_disables_only_that_hook() {
        let source = r#"
count = 0

function on_tick(api, tick)
    count = count + 1
    api:flag_set(0, count, true)
    error("always fails")
end

function on_room_load(api)
    api:flag_set(0, 9, true)
end
"#;
        let pack = lua_pack(&["lua/fail.lua"], &[("lua/fail.lua", source)]);
        let vm = LuaVm::load(&pack).unwrap().expect("a Lua VM");
        let mut game = GameState::default();

        vm.call_tick(&mut game, 1);
        assert!(game.flags[0].bit(1), "the first call ran before failing");
        vm.call_tick(&mut game, 2);
        assert!(!game.flags[0].bit(2), "the tick hook was disabled");

        // The other hook still runs.
        let id = game.id;
        vm.call_room_load(&mut game, id);
        assert!(game.flags[0].bit(9));
    }

    #[test]
    fn a_runaway_script_hits_the_instruction_budget() {
        let source = r#"
function on_tick(api, tick)
    while true do end
end
"#;
        let pack = lua_pack(&["lua/spin.lua"], &[("lua/spin.lua", source)]);
        let vm = LuaVm::load(&pack).unwrap().expect("a Lua VM");
        let mut game = GameState::default();
        // The budget aborts the loop, so this returns instead of hanging.
        vm.call_tick(&mut game, 1);
        // The hook is disabled after the abort.
        vm.call_tick(&mut game, 2);
    }

    #[test]
    fn rejects_chunks_over_the_source_cap() {
        let source = "x".repeat(budget::MAX_LUA_CHUNK + 1);
        let pack = lua_pack(&["lua/big.lua"], &[("lua/big.lua", &source)]);
        let Err(error) = LuaVm::load(&pack) else {
            panic!("an over-cap chunk must be rejected");
        };
        let message = error.to_string();
        assert!(message.contains("lua chunk"), "{message}");
        assert!(message.contains("limit"), "{message}");
    }

    #[test]
    fn a_broken_chunk_is_skipped_and_the_rest_still_run() {
        let pack = lua_pack(
            &[],
            &[
                ("lua/a_broken.lua", "function on_room_load(api) return"),
                (
                    "lua/b_ok.lua",
                    "function on_room_load(api) api:flag_set(0, 7, true) end",
                ),
            ],
        );
        let vm = LuaVm::load(&pack).unwrap().expect("a Lua VM");
        let mut game = GameState::default();
        let id = game.id;
        vm.call_room_load(&mut game, id);
        assert!(game.flags[0].bit(7));
    }

    #[test]
    fn an_undefined_hook_is_a_noop() {
        let pack = lua_pack(&["lua/none.lua"], &[("lua/none.lua", "local x = 1")]);
        let vm = LuaVm::load(&pack).unwrap().expect("a Lua VM");
        let mut game = GameState::default();
        let id = game.id;
        vm.call_room_load(&mut game, id);
        vm.call_tick(&mut game, 1);
        assert_eq!(vm.filter_message(&mut game, 3), None);
        assert_eq!(game, GameState::default());
    }

    #[test]
    fn identical_packs_produce_identical_hook_effects() {
        let source = r#"
function on_tick(api, tick)
    api:flag_set(1, tick % 8, true)
end
"#;
        let pack = lua_pack(&["lua/d.lua"], &[("lua/d.lua", source)]);
        let mut first = GameState::default();
        let mut second = GameState::default();
        let first_vm = LuaVm::load(&pack).unwrap().expect("a Lua VM");
        let second_vm = LuaVm::load(&pack).unwrap().expect("a Lua VM");
        let first_id = first.id;
        let second_id = second.id;
        first_vm.call_room_load(&mut first, first_id);
        second_vm.call_room_load(&mut second, second_id);
        for tick in 1..=20 {
            first_vm.call_tick(&mut first, tick);
            second_vm.call_tick(&mut second, tick);
        }
        assert_eq!(first, second);
    }

    #[test]
    fn set_re2_no_enemies_takes_the_recorders_keeps_and_room() {
        let vm = LuaVm::empty().unwrap();
        let mut game = GameState::default();
        vm.run_setup(
            &mut game,
            br#"local api = ... api:set_re2_no_enemies({"101:0", "3"}, 0)"#,
            "setup",
        )
        .unwrap();
        assert_eq!(
            game.re2_no_enemies,
            Some(crate::game::Re2NoEnemies {
                keep: vec![(Some(0x101), 0), (None, 3)],
                room: Some(0),
            })
        );
        vm.run_setup(
            &mut game,
            b"local api = ... api:set_re2_no_enemies()",
            "setup",
        )
        .unwrap();
        assert_eq!(game.re2_no_enemies, Some(Default::default()));
        assert!(
            vm.run_setup(
                &mut game,
                br#"local api = ... api:set_re2_no_enemies({"x"})"#,
                "setup"
            )
            .is_err()
        );
    }

    #[test]
    fn set_re2_root_stack_takes_a_traces_nine_words() {
        let vm = LuaVm::empty().unwrap();
        let mut game = GameState::default();
        assert_eq!(game.re2.root_stack, crate::zombie2::RootStack::RECORDED);
        vm.run_setup(
            &mut game,
            b"local api = ... api:set_re2_root_stack(1, 0x150000, 0x147f1f8, 1, 480, 0, 0x41000800, 2, 0xfffffff0)",
            "setup",
        )
        .unwrap();
        assert_eq!(
            game.re2.root_stack,
            crate::zombie2::RootStack {
                along_z: true,
                edge: [0x15_0000, 0x147_F1F8],
                next: [1, 480],
                first: [0, 0x4100_0800],
                // A word is 32 bits, however the trace's hex reads as a number.
                second: [2, -16],
            }
        );
        let short = b"local api = ... api:set_re2_root_stack(0, 1, 2, 3, 4, 5, 6, 7)";
        assert!(vm.run_setup(&mut game, short, "setup").is_err());
    }
}
